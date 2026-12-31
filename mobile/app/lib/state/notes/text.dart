/// What a note's text says (`docs/notes.md`, "The text"): its lines with their marks, and the runs
/// of a line with their style. The same rules as the desktop's (`desktop/src/notes/text.rs`), so a
/// note looks the same on both. Pure: `edit.dart` changes the text, `ui/notes/editor.dart` draws it.
///
/// The marks are Markdown and stay in the text. Places are UTF-16 offsets, as text fields count.
library;

import 'dart:math' as math;

/// The deepest a list is drawn in.
const _deepest = 8;

enum LineKind {
  /// The first line with something in it.
  title,

  /// `# ` to `### `.
  heading,

  /// `- [ ] ` or `- [x] `.
  check,

  /// `- ` or `* `.
  bullet,

  /// `1. `
  number,
  plain,
}

/// One line of the text.
class NoteLine {
  const NoteLine(
    this.start,
    this.end,
    this.kind, {
    required this.words,
    this.depth = 0,
    this.level = 0,
    this.done = false,
  });

  /// Where it is in the text, without its newline.
  final int start, end;
  final LineKind kind;

  /// Where its words start: after the spaces and the mark.
  final int words;

  /// How many steps in a list line is.
  final int depth;

  /// A heading's level (1 to 3), a numbered line's number.
  final int level;

  /// A ticked line.
  final bool done;

  bool get isList =>
      kind == LineKind.check ||
      kind == LineKind.bullet ||
      kind == LineKind.number;
  bool get isEmpty => words == end;
}

final _lead = RegExp(r'^[ \t]*');
final _tick = RegExp(r'^[-*•] \[([ xX])\]( |$)');
final _bullet = RegExp(r'^[-*•] ');
final _number = RegExp(r'^(\d{1,4})\. ');
final _hashes = RegExp(r'^(#{1,3}) ');

NoteLine _mark(String line, int start) {
  final end = start + line.length;
  final lead = _lead.stringMatch(line)!;
  final body = line.substring(lead.length);
  var columns = 0;
  for (final c in lead.codeUnits) {
    columns += c == 0x09 ? 2 : 1;
  }
  final depth = (columns ~/ 2).clamp(0, _deepest);
  NoteLine list(LineKind kind, int mark, {int level = 0, bool done = false}) =>
      NoteLine(
        start,
        end,
        kind,
        words: start + lead.length + mark,
        depth: depth,
        level: level,
        done: done,
      );
  final tick = _tick.firstMatch(body);
  if (tick != null) {
    return list(LineKind.check, tick.end, done: tick[1] != ' ');
  }
  final dot = _bullet.firstMatch(body);
  if (dot != null) return list(LineKind.bullet, dot.end);
  final number = _number.firstMatch(body);
  if (number != null) {
    return list(LineKind.number, number.end, level: int.parse(number[1]!));
  }
  final hashes = _hashes.firstMatch(line);
  if (hashes != null) {
    return NoteLine(
      start,
      end,
      LineKind.heading,
      words: start + hashes.end,
      level: hashes[1]!.length,
    );
  }
  return NoteLine(start, end, LineKind.plain, words: start);
}

/// The lines of [text]: at least one.
List<NoteLine> linesOf(String text) {
  final out = <NoteLine>[];
  var at = 0;
  var titled = false;
  for (final line in text.split('\n')) {
    var l = _mark(line, at);
    if (!titled && line.trim().isNotEmpty) {
      titled = true;
      // a list may start a note: it stays one
      if (!l.isList) {
        l = NoteLine(l.start, l.end, LineKind.title, words: l.words);
      }
    }
    out.add(l);
    at = l.end + 1;
  }
  return out;
}

/// The index of the line [at] is in.
int lineAt(List<NoteLine> lines, int at) {
  var lo = 0, hi = lines.length;
  while (lo < hi) {
    final mid = (lo + hi) >> 1;
    if (lines[mid].start <= at) {
      lo = mid + 1;
    } else {
      hi = mid;
    }
  }
  return lo == 0 ? 0 : lo - 1;
}

/// The words of a line as they are read: its marks left out.
String plainWords(String text, NoteLine l) {
  final out = StringBuffer();
  for (final r in runsOf(text, l.words, l.end).$1) {
    if (r.markOf == null) out.write(text.substring(r.start, r.end));
  }
  return out.toString().trim();
}

/// What a list says of a note.
typedef Said = ({String title, String snippet, int done, int total});

/// The title, the line after it, and the ticks of [text].
Said saidOf(String text) {
  var title = '', snippet = '';
  var done = 0, total = 0;
  for (final l in linesOf(text)) {
    if (l.kind == LineKind.check) {
      total++;
      if (l.done) done++;
    }
    if (snippet.isNotEmpty) continue;
    final words = plainWords(text, l);
    if (words.isEmpty) continue;
    if (title.isEmpty) {
      title = words;
    } else {
      snippet = words;
    }
  }
  return (title: title, snippet: snippet, done: done, total: total);
}

/// How a stretch of words is drawn.
class RunStyle {
  const RunStyle({
    this.bold = false,
    this.italic = false,
    this.code = false,
    this.link = false,
  });
  final bool bold, italic, code, link;

  RunStyle _with({bool? bold, bool? italic, bool? code, bool? link}) =>
      RunStyle(
        bold: bold ?? this.bold,
        italic: italic ?? this.italic,
        code: code ?? this.code,
        link: link ?? this.link,
      );

  @override
  bool operator ==(Object other) =>
      other is RunStyle &&
      other.bold == bold &&
      other.italic == italic &&
      other.code == code &&
      other.link == link;
  @override
  int get hashCode => Object.hash(bold, italic, code, link);
}

/// A stretch of a line's words in one style.
class Run {
  const Run(this.start, this.end, this.style, [this.markOf]);
  final int start, end;
  final RunStyle style;

  /// Set for a mark: all it belongs to. It is shown only while the caret is in there.
  final (int, int)? markOf;
}

/// A link's words and where it goes.
class NoteLink {
  const NoteLink(this.start, this.end, this.url);
  final int start, end;
  final String url;
}

/// How far a mark's other half is looked for: a pasted line may be very long and full of marks,
/// and is read with every letter.
const _reach = 4000;

/// The runs of [text] from [start] to [end] (one line's words), without a gap, and the links.
(List<Run>, List<NoteLink>) runsOf(String text, int start, int end) {
  final runs = <Run>[];
  final links = <NoteLink>[];
  void put(int from, int to, RunStyle style, (int, int)? mark) {
    if (from >= to) return;
    final last = runs.lastOrNull;
    if (last != null &&
        last.style == style &&
        last.markOf == null &&
        mark == null) {
      runs[runs.length - 1] = Run(last.start, to, style);
    } else {
      runs.add(Run(from, to, style, mark));
    }
  }

  void walk(int start, int end, RunStyle style) {
    var at = start, plain = start;
    while (at < end) {
      final found = _opens(text, at)
          ? _construct(
              text.substring(at, math.min(end, at + _reach)),
              _wordBefore(text, start, at),
              style,
            )
          : null;
      if (found == null) {
        at++;
        continue;
      }
      put(plain, at, style, null);
      final whole = (at, at + found.len);
      final from = at + found.start, to = at + found.end;
      final mark = from == whole.$1 && to == whole.$2 ? null : whole;
      put(whole.$1, from, style, mark);
      if (found.url != null) links.add(NoteLink(from, to, found.url!));
      if (found.style.code || (found.style.link && mark == null)) {
        put(from, to, found.style, null);
      } else {
        walk(from, to, found.style);
      }
      put(to, whole.$2, style, mark);
      at = plain = whole.$2;
    }
    put(plain, end, style, null);
  }

  walk(start, end, const RunStyle());
  return (runs, links);
}

/// Whether something with a style may start at [at] of [text]: `` ` * _ [ `` or an address.
bool _opens(String text, int at) => switch (text.codeUnitAt(at)) {
  0x60 || 0x2A || 0x5F || 0x5B => true,
  0x68 => text.startsWith('http', at),
  _ => false,
};

final _wordEnd = RegExp(r'[\p{L}\p{N}]$', unicode: true);
final _wordStart = RegExp(r'^[\p{L}\p{N}]', unicode: true);

bool _wordBefore(String text, int from, int at) =>
    at > from &&
    _wordEnd.hasMatch(text.substring(at - 2 < from ? from : at - 2, at));

/// Something with a style at the start of a text: what it takes, and what is between its marks.
class _Found {
  const _Found(this.len, this.start, this.end, this.style, [this.url]);
  final int len, start, end;
  final RunStyle style;
  final String? url;
}

_Found? _construct(String rest, bool word, RunStyle style) {
  _Found? paired(String mark, RunStyle style) {
    final end = _closing(rest.substring(mark.length), mark);
    if (end == null) return null;
    final m = mark.length;
    return _Found(end + 2 * m, m, m + end, style);
  }

  final two = rest.startsWith('**');
  switch (rest[0]) {
    case '`':
      return paired('`', style._with(code: true));
    case '*' when two && !style.bold:
      return paired('**', style._with(bold: true));
    case '*' when !two && !style.italic:
      return paired('*', style._with(italic: true));
    case '_' when !word && !style.italic:
      final f = paired('_', style._with(italic: true));
      if (f == null) return null;
      final after = rest.substring(f.len);
      return _wordStart.hasMatch(after) ? null : f;
    case '[' when !style.link:
      return _namedLink(rest, style);
    case 'h' when !word && !style.link:
      return _bareLink(rest, style);
  }
  return null;
}

bool _blank(String s) => s.trim().isEmpty;

/// Where [mark] closes in [inside]: what is between is not empty and does not touch the marks with
/// a space.
int? _closing(String inside, String mark) {
  final code = mark == '`';
  if (inside.isEmpty || (!code && _blank(inside[0]))) return null;
  var from = 0;
  while (true) {
    final end = inside.indexOf(mark, from);
    if (end < 0) return null;
    final twice = mark == '*' && inside.startsWith('**', end);
    final spaced = !code && end > 0 && _blank(inside[end - 1]);
    if (end > 0 && !twice && !spaced) {
      // `***both***`: the outer pair closes last
      return mark == '**' && inside.startsWith('***', end) ? end + 1 : end;
    }
    from = end + (twice ? 2 : mark.length);
  }
}

/// Whether [url] is one the app opens.
bool opensUrl(String url) {
  for (final s in const ['https://', 'http://', 'mailto:']) {
    if (url.startsWith(s)) {
      return url.length > s.length && !url.contains(RegExp(r'\s'));
    }
  }
  return false;
}

_Found? _namedLink(String rest, RunStyle style) {
  final close = rest.indexOf('](');
  if (close < 2 || rest.substring(1, close).contains('[')) return null;
  final to = close + 2;
  // an address may hold a pair of brackets of its own
  var open = 0;
  for (var i = to; i < rest.length; i++) {
    if (rest[i] == '(') open++;
    if (rest[i] != ')' || open-- > 0) continue;
    final url = rest.substring(to, i);
    if (!opensUrl(url)) return null;
    return _Found(i + 1, 1, close, style._with(link: true), url);
  }
  return null;
}

final _urlEnd = RegExp(r'[\s<>"`]');

_Found? _bareLink(String rest, RunStyle style) {
  if (!rest.startsWith('http://') && !rest.startsWith('https://')) return null;
  final end = rest.indexOf(_urlEnd);
  var url = end < 0 ? rest : rest.substring(0, end);
  // the sentence's, not the address's
  while (url.isNotEmpty) {
    final c = url[url.length - 1];
    final closes =
        c == ')' && '('.allMatches(url).length < ')'.allMatches(url).length;
    if (!".,;:!?'*_".contains(c) && !closes) break;
    url = url.substring(0, url.length - 1);
  }
  if (!opensUrl(url)) return null;
  return _Found(url.length, 0, url.length, style._with(link: true), url);
}
