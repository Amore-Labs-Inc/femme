/// A note while it is written in: what each key and button does to the text and the cursor. Pure
/// functions of a [TextEditingValue], with the desktop's rules (`desktop/src/notes/doc.rs`).
///
/// The phone's keyboard changes the text by itself and only then says what it is now. [typed]
/// reads from that what was done (Enter in a list, a mark taken away) and finishes it; whatever
/// it does not know stays as the keyboard has it. While the keyboard is still composing a word
/// nothing is changed under it.
library;

import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/services.dart';

import 'text.dart';

/// What the buttons make of a line.
enum Turn { check, bullet, heading }

/// One change: [removed] at [at] gave way to [added].
typedef Change = ({int at, String removed, String added});

TextEditingValue _at(String text, int caret) => TextEditingValue(
  text: text,
  selection: TextSelection.collapsed(offset: caret),
);

int _same(String a, String b, int most) {
  var n = 0;
  while (n < most && a.codeUnitAt(n) == b.codeUnitAt(n)) {
    n++;
  }
  return n;
}

int _sameEnd(String a, String b, int most) {
  var n = 0;
  while (n < most &&
      a.codeUnitAt(a.length - 1 - n) == b.codeUnitAt(b.length - 1 - n)) {
    n++;
  }
  return n;
}

/// The one stretch in which [a] and [b] differ. [caret] is where the cursor is in [b]: of two
/// letters that are the same, the one before it is the one that was typed.
Change changeOf(String a, String b, {int caret = -1}) {
  final most = math.min(a.length, b.length);
  var tail = caret < 0 ? _sameEnd(a, b, most) : b.length - caret;
  if (tail > a.length ||
      a.substring(a.length - tail) != b.substring(b.length - tail)) {
    tail = _sameEnd(a, b, most);
  }
  final head = _same(a, b, most - math.min(most, tail));
  return (
    at: head,
    removed: a.substring(head, a.length - tail),
    added: b.substring(head, b.length - tail),
  );
}

/// Newlines one way, and no characters that draw nothing.
String tidy(String text) => text.contains('\r') || text.contains('\u0000')
    ? text
          .replaceAll('\r\n', '\n')
          .replaceAll('\r', '\n')
          .replaceAll('\u0000', '')
    : text;

TextEditingValue _tidied(TextEditingValue v) {
  final text = tidy(v.text);
  if (text.length == v.text.length) return v.copyWith(text: text);
  int moved(int at) => at < 0 ? at : tidy(v.text.substring(0, at)).length;
  return TextEditingValue(
    text: text,
    selection: v.selection.copyWith(
      baseOffset: moved(v.selection.baseOffset),
      extentOffset: moved(v.selection.extentOffset),
    ),
  );
}

/// The value with the cursor where one may be: not inside a mark, which is never shown. A cursor
/// that came from the start of the words by one step to the left goes on to the line before.
TextEditingValue snapped(
  TextEditingValue old,
  TextEditingValue v,
  List<NoteLine> lines,
) {
  final s = v.selection;
  if (!s.isValid || v.isComposingRangeValid && !v.composing.isCollapsed) {
    return v;
  }

  /// An end of a selection inside a mark goes to the words; at the line's start it has the mark
  /// in it, as a whole.
  int edge(int at) {
    final l = lines[lineAt(lines, at)];
    return at > l.start && at < l.words ? l.words : at;
  }

  if (!s.isCollapsed) {
    final then = s.copyWith(
      baseOffset: edge(s.baseOffset),
      extentOffset: edge(s.extentOffset),
    );
    return then == s ? v : v.copyWith(selection: then);
  }
  final i = lineAt(lines, s.extentOffset);
  final l = lines[i];
  if (s.extentOffset >= l.words) return v;
  final back =
      old.text == v.text &&
      old.selection.isCollapsed &&
      old.selection.extentOffset == l.words &&
      s.extentOffset == l.words - 1 &&
      i > 0;
  return v.copyWith(
    selection: TextSelection.collapsed(offset: back ? l.start - 1 : l.words),
  );
}

/// The keyboard changed [old] to [now]: what the note is then.
TextEditingValue typed(TextEditingValue old, TextEditingValue now) {
  if (now.isComposingRangeValid && !now.composing.isCollapsed) return now;
  final v = _tidied(now);
  if (old.text == v.text || !v.selection.isValid) return v;
  final caret = v.selection.isCollapsed ? v.selection.extentOffset : -1;
  final c = changeOf(old.text, v.text, caret: caret);
  if (caret < 0 || c.at + c.added.length != caret) return v;
  if (c.added.isEmpty) return _erased(old, v, c);
  final marked = !old.selection.isCollapsed && old.selection.isValid;

  // Enter; the keyboard may have put a word right in the same go
  final word = c.added.substring(0, c.added.length - 1);
  if (c.added.endsWith('\n') &&
      !word.contains('\n') &&
      !c.removed.contains('\n') &&
      !marked &&
      (word.isEmpty || c.removed.isNotEmpty)) {
    final before = v.text.replaceRange(caret - 1, caret, '');
    return entered(before, caret - 1);
  }
  if (marked && c.added.length > 1) {
    final link = _linked(old, c);
    if (link != null) return link;
  }
  if (c.added == ' ') return _spaced(v, caret);
  if (c.added.length > 1) return _pasted(old, v, c);
  return v;
}

/// An address pasted over words makes them a link.
TextEditingValue? _linked(TextEditingValue old, Change c) {
  final s = old.selection;
  final words = s.textInside(old.text);
  final url = c.added.trim();
  if (!opensUrl(url) ||
      opensUrl(words) ||
      words.contains(RegExp(r'[\n\[\]]'))) {
    return null;
  }
  // the words and the address may begin or end with the same letters: then this is not all of it
  if (c.at != s.start || c.removed != words) return null;
  final link = '[$words]($url)';
  return _at(
    old.text.replaceRange(s.start, s.end, link),
    s.start + link.length,
  );
}

/// Whole list lines pasted into an empty line of a list take its mark's place.
TextEditingValue _pasted(TextEditingValue old, TextEditingValue v, Change c) {
  if (c.removed.isNotEmpty) return v;
  final lines = linesOf(old.text);
  final l = lines[lineAt(lines, c.at)];
  if (!l.isList || !l.isEmpty || c.at != l.words) return v;
  if (!linesOf(c.added).first.isList) return v;
  final text = v.text.replaceRange(l.start, l.words, '');
  return _at(text, v.selection.extentOffset - (l.words - l.start));
}

/// A mark typed up to [caret] at the start of a line: `[] ` makes a tick of any line, and the mark
/// a list line has already is not there twice.
TextEditingValue _spaced(TextEditingValue v, int caret) {
  final lines = linesOf(v.text);
  final l = lines[lineAt(lines, caret)];
  // `[ ] ` after a dot is a tick by itself: its words start where the cursor is
  final from = math.min(l.words, caret);
  final mark = v.text.substring(from, caret);
  if (mark == '[] ' || mark == '[ ] ') {
    final tick = '${'  ' * l.depth}- [ ] ';
    return _at(
      v.text.replaceRange(l.start, caret, tick),
      l.start + tick.length,
    );
  }
  if (l.isList && (mark == '- ' || mark == '* ')) {
    return _at(v.text.replaceRange(l.words, caret, ''), l.words);
  }
  return v;
}

/// Something was taken away before the cursor: a letter, or with the key held down a word. What
/// begins inside a mark would leave a part of it that nobody sees. From the start of the words
/// it is the mark that goes (or a list line one step out); from further on only the words do.
TextEditingValue _erased(TextEditingValue old, TextEditingValue v, Change c) {
  final s = old.selection;
  final end = c.at + c.removed.length;
  if (!s.isCollapsed || s.extentOffset != end) return v;
  final lines = linesOf(old.text);
  final l = lines[lineAt(lines, end)];
  if (c.at < l.start || c.at >= l.words || end < l.words) return v;
  if (end == l.words) return _unlisted(old.text, l, l.words);
  return _at(old.text.replaceRange(l.words, end, ''), l.words);
}

/// Line [l] one step out, or without its mark.
TextEditingValue _unlisted(String text, NoteLine l, int caret) {
  if (l.isList && l.depth > 0) {
    final lead = text.startsWith('  ', l.start) ? 2 : 1;
    return _at(text.replaceRange(l.start, l.start + lead, ''), caret - lead);
  }
  return _at(
    text.replaceRange(l.start, l.words, ''),
    caret - (l.words - l.start),
  );
}

/// Enter at [caret]: a list goes on, or ends on an empty line.
TextEditingValue entered(String text, int caret) {
  final lines = linesOf(text);
  final l = lines[lineAt(lines, caret)];
  if (!l.isList || caret < l.words) {
    return _at(text.replaceRange(caret, caret, '\n'), caret + 1);
  }
  if (l.isEmpty) return _unlisted(text, l, caret);
  final lead = '  ' * l.depth;
  if (l.kind == LineKind.check && l.done && caret == l.words) {
    // before the words of a done one: an open line above, and it stays done
    final open = '$lead- [ ] \n';
    return _at(text.replaceRange(l.start, l.start, open), caret + open.length);
  }
  final mark = switch (l.kind) {
    LineKind.check => '- [ ] ',
    LineKind.number => '${l.level + 1}. ',
    _ => '- ',
  };
  final next = '\n$lead$mark';
  return _renumbered(
    _at(text.replaceRange(caret, caret, next), caret + next.length),
  );
}

/// The numbers after the cursor's line go on from its own, as long as the list does.
TextEditingValue _renumbered(TextEditingValue v) {
  final caret = v.selection.extentOffset;
  var text = v.text;
  final lines = linesOf(text);
  var i = lineAt(lines, caret);
  final own = lines[i];
  if (own.kind != LineKind.number) return v;
  var n = own.level, moved = 0;
  for (i++; i < lines.length; i++) {
    final l = lines[i];
    if (l.isList && l.depth > own.depth) continue;
    if (l.kind != LineKind.number || l.depth != own.depth) break;
    n++;
    if (l.level == n) continue;
    final from = l.words - 2 - '${l.level}'.length + moved;
    // `007.` is somebody's own way of counting
    if (from < l.start + moved ||
        text.substring(from, l.words + moved) != '${l.level}. ' ||
        (from > 0 && RegExp(r'\d').hasMatch(text[from - 1]))) {
      break;
    }
    text = text.replaceRange(from, l.words - 2 + moved, '$n');
    moved += '$n'.length - '${l.level}'.length;
  }
  return _at(text, caret);
}

/// The indexes of the first and the last line the selection touches.
(int, int) _touched(List<NoteLine> lines, TextSelection s) =>
    (lineAt(lines, s.start), lineAt(lines, s.end));

/// Makes the touched lines what [turn] says, or plain when they all are that already.
TextEditingValue turned(TextEditingValue v, Turn turn) {
  final s = v.selection.isValid
      ? v.selection
      : TextSelection.collapsed(offset: v.text.length);
  final lines = linesOf(v.text);
  final (first, last) = _touched(lines, s);
  final several = last > first;
  bool counts(NoteLine l) => !(several && l.isEmpty);
  final kind = turn == Turn.check ? LineKind.check : LineKind.bullet;
  final meant = lines.sublist(first, last + 1).where(counts);
  final off =
      turn != Turn.heading &&
      meant.isNotEmpty &&
      meant.every((l) => l.kind == kind);
  final out = StringBuffer();
  var start = s.start, end = s.end;
  for (final (i, l) in lines.indexed) {
    if (i > 0) out.write('\n');
    final at = out.length;
    var mark = v.text.substring(l.start, l.words);
    if (i >= first && i <= last && counts(l)) {
      final lead = '  ' * l.depth;
      mark = switch (turn) {
        Turn.heading => switch (l.kind) {
          LineKind.title => '',
          LineKind.heading => l.level == 1 ? '## ' : '',
          _ => '# ',
        },
        _ when off => '',
        Turn.check => '$lead- [ ] ',
        Turn.bullet => '$lead- ',
      };
    }
    out.write(mark);
    // the selection stays on the same words
    int moved(int was) => at + mark.length + math.max(0, was - l.words);
    if (s.start >= l.start && s.start <= l.end) start = moved(s.start);
    if (s.end >= l.start && s.end <= l.end) end = moved(s.end);
    out.write(v.text.substring(l.words, l.end));
  }
  return TextEditingValue(
    text: out.toString(),
    selection: TextSelection(baseOffset: start, extentOffset: end),
  );
}

/// The tick of line [i] changed; the cursor stays where it is.
TextEditingValue ticked(TextEditingValue v, int i) {
  final lines = linesOf(v.text);
  if (i < 0 || i >= lines.length || lines[i].kind != LineKind.check) return v;
  final at = v.text.indexOf('[', lines[i].start) + 1;
  return v.copyWith(
    text: v.text.replaceRange(at, at + 1, lines[i].done ? ' ' : 'x'),
    composing: TextRange.empty,
  );
}

final _letter = RegExp(r'[\p{L}\p{N}\p{M}]', unicode: true);

/// The word [at] is inside of, or null.
(int, int)? _wordAt(String text, NoteLine l, int at) {
  // letters outside the basic plane take two units, and none of them is asked for here
  bool letter(int i) => i >= l.words && i < l.end && _letter.hasMatch(text[i]);
  if (!letter(at) || !letter(at - 1)) return null;
  var from = at, to = at;
  while (letter(from - 1)) {
    from--;
  }
  while (letter(to)) {
    to++;
  }
  return (from, to);
}

const _bold = '**';

/// Whether [mark] stands right around [from]..[to].
bool _wears(String text, int from, int to, String mark) =>
    from >= mark.length &&
    text.startsWith(mark, from - mark.length) &&
    text.startsWith(mark, to);

/// Makes the selection bold, or the word the cursor is in, or what is typed next; or takes that
/// away again.
TextEditingValue bolded(TextEditingValue v) {
  final s = v.selection;
  if (!s.isValid) return v;
  const m = _bold.length;
  final text = v.text;
  final lines = linesOf(text);
  if (s.isCollapsed) {
    final at = s.extentOffset;
    final l = lines[lineAt(lines, at)];
    // between the two marks of nothing: both go
    if (_wears(text, at, at, _bold)) {
      return _at(text.replaceRange(at - m, at + m, ''), at - m);
    }
    // inside bold words, at their end: what is typed next is outside, and the other way round
    for (final r in runsOf(text, l.words, l.end).$1) {
      final of = r.markOf;
      if (of == null ||
          r.end - r.start != m ||
          !text.startsWith(_bold, r.start)) {
        continue;
      }
      if (r.end == of.$2 && at == r.start) return _at(text, r.end);
      if (r.end == of.$2 && at == r.end) return _at(text, r.start);
    }
    final word = _wordAt(text, l, at);
    if (word == null) {
      return _at(text.replaceRange(at, at, _bold * 2), at + m);
    }
    final (from, to) = word;
    if (_wears(text, from, to, _bold)) {
      return _at(_unwrapped(text, from, to), at - m);
    }
    return _at(_wrapped(text, from, to), at + m);
  }
  // each line on its own: a style does not run over a line's end
  final parts = <(int, int)>[];
  final (first, last) = _touched(lines, s);
  for (final l in lines.sublist(first, last + 1)) {
    var from = math.max(s.start, l.words), to = math.min(s.end, l.end);
    if (from >= to) continue;
    final words = text.substring(from, to);
    from += words.length - words.trimLeft().length;
    to -= words.length - words.trimRight().length;
    if (from < to) parts.add((from, to));
  }
  if (parts.isEmpty) return v;
  final around = parts.every((p) => _wears(text, p.$1, p.$2, _bold));
  final within = parts.every(
    (p) => p.$2 - p.$1 > 2 * m && _wears(text, p.$1 + m, p.$2 - m, _bold),
  );
  var out = text;
  for (final (from, to) in parts.reversed) {
    out = around
        ? _unwrapped(out, from, to)
        : within
        ? _unwrapped(out, from + m, to - m)
        : _wrapped(out, from, to);
  }
  final (a, b, n) = (parts.first.$1, parts.last.$2, parts.length);
  final (start, end) = around
      ? (a - m, b - (2 * n - 1) * m)
      : within
      ? (a, b - 2 * n * m)
      : (a + m, b + (2 * n - 1) * m);
  return TextEditingValue(
    text: out,
    selection: TextSelection(baseOffset: start, extentOffset: end),
  );
}

String _wrapped(String text, int from, int to) =>
    text.replaceRange(to, to, _bold).replaceRange(from, from, _bold);

String _unwrapped(String text, int from, int to) => text
    .replaceRange(to, to + _bold.length, '')
    .replaceRange(from - _bold.length, from, '');

/// Where [at] of [a] is in [b], which came from elsewhere: among the same words.
int movedTo(String a, String b, int at) {
  if (at < 0) return at;
  final c = changeOf(a, b);
  if (at <= c.at) return at;
  final end = c.at + c.removed.length;
  if (at >= end) return at + b.length - a.length;
  return _inItsLine(a, b, at, c.at) ?? c.at + c.added.length;
}

/// The same for a place with changes before and after it: its line stands in [b] as it was. Null:
/// it does not. Up to [same] the two are alike.
int? _inItsLine(String a, String b, int at, int same) {
  int startOf(String t, int at) =>
      at == 0 ? 0 : t.lastIndexOf('\n', at - 1) + 1;
  String lineAt(String t, int start) {
    final end = t.indexOf('\n', start);
    return t.substring(start, end < 0 ? t.length : end);
  }

  final start = startOf(a, at), first = startOf(a, same);
  final line = lineAt(a, start);
  // of lines that say the same, the one with as many of them before it
  var before = 0;
  for (var i = first; i < start; i = a.indexOf('\n', i) + 1) {
    if (lineAt(a, i) == line) before++;
  }
  int? found;
  for (var i = first; ; i++) {
    if (lineAt(b, i) == line) {
      found = i;
      if (before-- == 0) break;
    }
    i = b.indexOf('\n', i);
    if (i < 0) break;
  }
  return found == null ? null : found + at - start;
}

/// [v] with the text [body], as it came from elsewhere.
TextEditingValue taken(TextEditingValue v, String body) => TextEditingValue(
  text: body,
  selection: v.selection.isValid
      ? TextSelection(
          baseOffset: movedTo(v.text, body, v.selection.baseOffset),
          extentOffset: movedTo(v.text, body, v.selection.extentOffset),
        )
      : v.selection,
);

/// The texts the keyboard may believe the field has. It hears of a change made here (a list went
/// on, words came from another device) a moment later, and what it says till then is still about
/// the text before. Each time it says all of the text, so a press is what differs from what it
/// said last, not from the text before the change: else a word it types meanwhile is put in
/// again with every letter. No clock tells when it has heard: the app or the phone may stand still
/// in between. The phone's own answer does, and till it comes any of the texts may be meant.
class KeyboardText {
  KeyboardText(this._answer);

  /// Done once the phone has taken every text it was sent so far. What the keyboard said before
  /// that has come by then.
  final Future<void> Function() _answer;

  /// Another device's words are among the changes.
  bool _hasTheirs = false;

  /// From what it said last to what the field has now, one change at each step.
  final _way = <TextEditingValue>[];

  /// Each text of the field since, the one it has now last: the keyboard may have heard of any.
  final _sent = <_Sent>[];
  int _count = 0;
  bool _isAsking = false;

  /// An app that is only very busy was seen to take 13 s for its answer.
  static const _patience = Duration(seconds: 60);
  static const _breath = Duration(seconds: 1);

  /// The most steps that are kept, and the most text in them.
  static const _most = 64, _mostText = 4 << 20;

  void _clear() {
    _way.clear();
    _sent.clear();
    _hasTheirs = false;
  }

  /// The field had [was] and has [now], and the keyboard is told. [theirs]: another device's words.
  void told(TextEditingValue was, TextEditingValue now, {bool theirs = false}) {
    _hasTheirs |= theirs;
    if (_way.isEmpty) _way.add(was);
    _way.add(now);
    _send(now);
    // several steps in one are less exact, but the first and the last must stay
    while (_way.length > 2 && _isMuch(_way)) {
      _way.removeAt(1);
    }
    while (_sent.length > 1 && _isMuch([for (final s in _sent) s.value])) {
      _sent.removeAt(0);
    }
  }

  void _send(TextEditingValue v) {
    _sent.add(_Sent(v, ++_count));
    if (_isAsking) return;
    _isAsking = true;
    // once the field has sent it: the phone answers in the order it was asked
    scheduleMicrotask(() async {
      _isAsking = false;
      final count = _count;
      try {
        await _answer().timeout(_patience);
      } catch (_) {
        // It never answers? Then it has them by now. But an app that stood still first hears what
        // was said meanwhile.
        await Future<void>.delayed(_breath);
      }
      _took(count);
    });
  }

  /// The phone has the first [count] texts: from here on the keyboard speaks of the last of them,
  /// or of a later one.
  void _took(int count) {
    final at = _sent.lastIndexWhere((s) => !s.isOwn && s.count <= count);
    if (at < 0) return;
    _way
      ..clear()
      ..addAll([for (final s in _sent.skip(at)) s.value]);
    _sent.removeRange(0, at + 1);
    if (_sent.isEmpty) _clear();
  }

  static bool _isMuch(List<TextEditingValue> l) =>
      l.length > _most || l.fold(0, (n, v) => n + v.text.length) > _mostText;

  /// It says [now]. Null: that is about what the [field] has. Else what the field is to have:
  /// the same press made there. The keyboard is to be told of that, and this counts on it.
  TextEditingValue? heard(TextEditingValue field, TextEditingValue now) {
    if (_sent.isEmpty) return null;
    if (_sent.last.value.text != field.text) told(_sent.last.value, field);
    final best = _nearest(field, now);
    final steps = best < 0
        ? _way.toList()
        : [for (final s in _sent.skip(best)) s.value];
    if (best >= 0) _sent.removeRange(0, best + 1);
    _way
      ..clear()
      ..add(now);
    if (steps.first.text == field.text) {
      _said(now);
      return null;
    }
    for (var i = 1; i < steps.length; i++) {
      _way.add(_carried(steps[i - 1], steps[i], _way.last));
    }
    final then = _way.last;
    then == now ? _said(now) : _send(then);
    return then;
  }

  /// The field takes what the keyboard said as it is, so that is not sent. But texts from before
  /// may still reach the keyboard, and then it speaks of those.
  void _said(TextEditingValue now) {
    if (_sent.isNotEmpty && _sent.last.isOwn) _sent.removeLast();
    if (_sent.isEmpty) return _clear();
    _sent.add(_Sent(now, ++_count, isOwn: true));
  }

  /// Which text [now] is about: a place in [_sent], or -1 for what it said last. A press changes
  /// little, so it is the nearest one; of two the later, but of two that are the same the earlier,
  /// for then the later may still be on its way.
  int _nearest(TextEditingValue field, TextEditingValue now) {
    final caret = now.selection.isCollapsed ? now.selection.extentOffset : -1;
    // The very text from before a change: it says it again, or he took a step back and types or
    // pastes the same once more. Only where another device's words would go is it the first.
    final isAgain =
        _hasTheirs &&
        changeOf(field.text, now.text, caret: caret).removed.isNotEmpty;
    double far(int i) {
      final from = i < 0 ? _way.first : _sent[i].value;
      final c = changeOf(from.text, now.text, caret: caret);
      final n = c.removed.length + c.added.length;
      // but a letter taken away again is a press, too
      if (n == 0 && i < _sent.length - 1) {
        return isAgain ? 1.5 : double.infinity;
      }
      return n.toDouble();
    }

    String text(int i) => (i < 0 ? _way.first : _sent[i].value).text;
    var best = _sent.length - 1;
    var least = far(best);
    for (final i in [-1, for (var i = best - 1; i >= 0; i--) i]) {
      final n = far(i);
      if (n < least || (n == least && text(i) == text(best))) {
        (best, least) = (i, n);
      }
    }
    return best;
  }
}

/// The [count]th text of the field. [isOwn]: the keyboard said it itself.
class _Sent {
  const _Sent(this.value, this.count, {this.isOwn = false});
  final TextEditingValue value;
  final int count;
  final bool isOwn;
}

/// What changed from [before] to [now], made to [after].
TextEditingValue _carried(
  TextEditingValue before,
  TextEditingValue after,
  TextEditingValue now,
) {
  final caret = now.selection.isCollapsed ? now.selection.extentOffset : -1;
  final old = changeOf(before.text, now.text, caret: caret);
  if (old.removed.isEmpty && old.added.isEmpty) return after;
  final ours = changeOf(before.text, after.text);
  final end = ours.at + ours.removed.length;
  final grown = after.text.length - before.text.length;
  final to = old.at + old.removed.length;
  final int from;
  // right where ours was put in: on the side of it where the cursor is
  final beside = old.at == end && old.at == ours.at && old.removed.isEmpty;
  if (beside && after.selection.extentOffset <= ours.at) {
    from = old.at;
  } else if (old.at >= end) {
    from = old.at + grown;
  } else if (to <= ours.at) {
    from = old.at;
  } else if (_inItsLine(before.text, after.text, old.at, ours.at) case final at?
      when after.text.startsWith(old.removed, at)) {
    from = at;
  } else {
    // both changed the same letters: what was typed goes in after, and nothing is taken away
    final at = ours.at + ours.added.length;
    return _at(
      after.text.replaceRange(at, at, old.added),
      at + old.added.length,
    );
  }
  return _at(
    after.text.replaceRange(from, from + old.removed.length, old.added),
    from + old.added.length,
  );
}
