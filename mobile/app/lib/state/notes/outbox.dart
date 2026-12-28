/// What was written and is not at the box yet (`docs/notes.md`, "Saving, and two devices at
/// once"): the desktop's rules (`desktop/src/notes/outbox.rs`), with a file for each note.
///
/// Every change goes in here first and leaves when the box has it. The phone may end the app at
/// any moment it is not on show, so a note's file is written with the letter that changed it.
library;

import 'dart:convert';
import 'dart:io';
import 'dart:math' as math;

import 'package:flutter/widgets.dart'
    show StringCharacters, debugPrint, immutable;

import 'api.dart';
import 'text.dart';

/// The text a note was typed over, and its rev.
@immutable
class NoteBase {
  const NoteBase(this.text, this.rev);
  NoteBase.of(Note n) : this(n.body, n.rev);
  final String text;
  final int rev;

  @override
  bool operator ==(Object other) =>
      other is NoteBase && other.text == text && other.rev == rev;
  @override
  int get hashCode => Object.hash(text, rev);
}

/// The box a note was typed for. The same address or the same database is the same box.
@immutable
class NoteBox {
  const NoteBox({this.host, this.epoch});
  final String? host;
  final int? epoch;

  bool isSame(NoteBox o) =>
      (host == null && epoch == null) ||
      (host != null && host == o.host) ||
      (epoch != null && epoch == o.epoch);
}

/// One note's text that is still to be saved.
class NoteDraft {
  NoteDraft({required this.to, required this.box, this.base})
    : text = base?.text ?? '',
      _full = base?.text ?? '';

  /// Where a new one goes: `chat:<sid>` or `org:<person>`.
  final String to;
  NoteBox box;
  String text;

  /// Null: the box has no such note yet.
  NoteBase? base;

  /// What was sent since [base]: the box may have any of it.
  List<String> tried = [];

  /// While [text] says nothing: what the note said. An emptied note is not saved over its words:
  /// it waits until it is left, and then goes with them.
  String? words;

  /// The longest it said since the last save.
  String _full;

  /// The same since the text that is on its way was sent: with its answer that is the last save.
  String _fullSince = '';

  /// The most letters it has had here; past two it is not counted on.
  int _most = 0;

  /// Deleted here: once the box has the text, so that it can be brought back, the note goes.
  bool bin = false;

  /// The note whose text this was till it was typed over whole: once that is left, this goes to
  /// the deleted ones as a note of its own.
  String? over;

  /// Most of it stands in that note again: then there is nothing to put away.
  bool _back = false;

  /// That note is still open.
  bool _held = false;

  /// The last call got no answer.
  bool unsure = false;

  /// The box refused this text (its words); the next change is tried again.
  String? refused;

  /// When it was last typed in, Unix ms.
  int at = 0;

  _Sent? _sending;

  bool get isSending => _sending != null;
  bool get _givenUp => bin && refused != null;
  bool get _emptied => words != null;

  /// A text that was typed over whole and has most of its lines in its note again.
  bool get isBack => _back;

  /// Emptied, unknown to the box, and never more than a slip of the finger: nothing to keep.
  bool get _isNothing =>
      _emptied && base == null && tried.isEmpty && !isSending && _most <= 2;

  void _bin() {
    final last = words;
    if (last != null) {
      text = last;
      words = null;
      refused = null;
    }
    bin = true;
  }

  /// What it says now. Emptied with one key held down, the text shrinks with every step: what is
  /// kept is not the last letter but the longest it said since the last save, what is on its way
  /// among it, or what the box has if that is more.
  void _say(String now) {
    if (!_blank(now)) {
      words = null;
      _full = _longer(_full, now);
      _fullSince = _longer(_fullSince, now);
    } else if (!_blank(text)) {
      words = _longer(_full, base?.text ?? '');
    }
    if (_most <= 2) _most = math.max(_most, _letters(now));
    text = now;
  }

  /// The box has what was sent, and it was typed on since.
  void _typedOver(NoteBase now) {
    base = now;
    _full = _longer(now.text, _fullSince);
    if (_emptied) words = _full;
  }

  Map<String, Object?> toJson() => {
    'to': to,
    'host': box.host,
    'epoch': box.epoch,
    'text': text,
    'base': base == null ? null : {'text': base!.text, 'rev': base!.rev},
    'tried': tried,
    'words': words,
    'full': _full,
    'most': _most,
    'bin': bin,
    'over': over,
    'back': _back,
    'unsure': unsure,
    'at': at,
  };

  /// Throws on anything that is not a draft.
  static NoteDraft fromJson(Object? json) {
    final j = json as Map<String, dynamic>;
    final base = j['base'] as Map<String, dynamic>?;
    final d =
        NoteDraft(
            to: j['to'] as String,
            box: NoteBox(host: j['host'] as String?, epoch: j['epoch'] as int?),
            base: base == null
                ? null
                : NoteBase(base['text'] as String, base['rev'] as int),
          )
          ..text = j['text'] as String
          ..tried = (j['tried'] as List).cast<String>().toList()
          ..bin = j['bin'] == true
          ..over = j['over'] as String?
          .._back = j['back'] == true
          // a call may have been on its way when the app ended: look before saving over it
          ..unsure = j['unsure'] == true || (j['tried'] as List).isNotEmpty
          ..words = j['words'] as String?
          // a file from before these were kept has neither: then what it says now is something
          .._full = j['full'] as String? ?? j['text'] as String
          .._most = j['most'] as int? ?? 3
          ..at = j['at'] as int? ?? 0;
    return d;
  }
}

/// Whether two texts are the same but for how their lines end: an older note may have two
/// characters for it at the box, and an answer has one.
bool _same(String a, String b) => a == b || _unix(a) == _unix(b);
String _unix(String t) =>
    t.contains('\r') ? t.replaceAll('\r\n', '\n').replaceAll('\r', '\n') : t;

bool _blank(String text) => text.trim().isEmpty;

/// What the lines of [text] say, the marks at their start aside.
List<String> _lines(String text) => [
  for (final l in linesOf(text))
    if (text.substring(l.words, l.end).trim() case final line
        when line.isNotEmpty)
      line,
];

/// Whether most of the lines of [old] stand in [now]. One alone may be the title both have.
bool _hasMost(String now, String old) {
  final (has, had) = (_lines(now).toSet(), _lines(old));
  return 2 * had.where(has.contains).length > had.length;
}

/// The most letters of one line that are only a few words, spaces too.
const _few = 40;

String _longer(String a, String b) => b.length > a.length ? b : a;

/// How many letters it has, the marks aside, counted as the desktop does: an emoji may be several.
int _letters(String text) =>
    linesOf(text).fold(0, (n, l) => n + plainWords(text, l).runes.length);

/// What is on its way: a text, or (null) a look at what the box has after a call without answer.
class _Sent {
  const _Sent(this.text);
  final String? text;
}

/// What an answer came to.
sealed class Came {
  const Came();
}

/// The box has all of it; the note as it stands there.
class CameSaved extends Came {
  const CameSaved(this.note);
  final Note note;
}

/// The same for a deleted note: it is to go now.
class CameBin extends Came {
  const CameBin(this.note);
  final Note note;
}

/// A deleted note that says something else there by now: it stays.
class CameKept extends Came {
  const CameKept(this.note);
  final Note note;
}

/// There is more to send.
class CameMore extends Came {
  const CameMore();
}

/// Not now: why, and whether trying again may help.
class CameNot extends Came {
  const CameNot(this.why, {required this.again});
  final String why;
  final bool again;
}

class NoteOutbox {
  /// The outbox kept in [dir] (null: in memory only), with what is still in there. A file that
  /// does not read is put aside as it is, and the others go on.
  NoteOutbox(this.dir) {
    final dir = this.dir;
    if (dir == null || !dir.existsSync()) return;
    for (final f in dir.listSync().whereType<File>()) {
      final name = f.uri.pathSegments.last;
      if (name.endsWith('.tmp')) {
        // the app ended between writing a note's first file and giving it its name
        final whole = name.substring(0, name.length - 4);
        if (!File('${dir.path}/$whole').existsSync()) {
          _take(f, whole);
        } else {
          // or a later one: it must not be taken for the note once the whole one is sent and gone
          _remove(f);
        }
        continue;
      }
      if (name.endsWith('.json')) _take(f, name);
    }
    // the app was ended: that left every note, too
    for (final MapEntry(key: id, value: d) in _drafts.entries.toList()) {
      if (d.over == null || d.base != null || d.tried.isNotEmpty) continue;
      // the files may be of two letters: what the note says counts
      if (_drafts[d.over] case final note?) {
        d._back = _hasMost(note.text, d.text);
      }
      if (!_goes(d)) {
        _drafts.remove(id);
        try {
          keep(id);
        } on FileSystemException {
          // then it is looked at again at the next start
        }
      }
    }
  }

  final Directory? dir;
  final _drafts = <String, NoteDraft>{};

  /// Of notes that say what the box has again: the longest they said since that was saved. One key
  /// held down goes through that text on its way to nothing.
  final _said = <String, (NoteBase, String)>{};

  /// How many files of this start did not read; they stay in [dir].
  int bad = 0;

  static void _remove(File f) {
    try {
      f.deleteSync();
    } on FileSystemException {
      // it is not there, or stays where it is
    }
  }

  void _take(File f, String name) {
    try {
      final d = NoteDraft.fromJson(jsonDecode(f.readAsStringSync()));
      // the app was ended over an emptied note: it was left
      if (d._isNothing) return f.deleteSync();
      if (d._emptied) d._bin();
      _drafts[name.substring(0, name.length - 5)] = d;
    } catch (e) {
      bad++;
      // not the error's words: they may quote the note
      debugPrint('femme notes: a draft is put aside: ${e.runtimeType}');
      try {
        final at = DateTime.now().millisecondsSinceEpoch;
        f.renameSync('${f.path}.bad-$at');
      } on FileSystemException {
        // it stays where it is
      }
    }
  }

  NoteDraft? operator [](String id) => _drafts[id];
  Iterable<String> get ids => _drafts.keys.toList();
  Iterable<MapEntry<String, NoteDraft>> get drafts => _drafts.entries;

  /// Note [id] reads [text] now.
  void write(
    String id, {
    required String to,
    required NoteBox box,
    NoteBase? base,
    required String text,
    int at = 0,
  }) {
    if (_drafts[awayOf(id)] case final away?) {
      away._back = _hasMost(text, away.text);
    }
    final d = _drafts.putIfAbsent(id, () {
      final d = NoteDraft(to: to, box: box, base: base);
      final said = _said.remove(id);
      if (said != null && said.$1 == base) d._full = said.$2;
      return d;
    });
    d
      ..bin = false
      .._say(text)
      ..refused = null
      ..at = at;
    // With a base the caller has not heard of there is one more call to make: its answer says it.
    final settled = !d.isSending && d.tried.isEmpty && d.base == base;
    final same = d.base == null
        // a note nobody wrote anything in is none
        ? _blank(text)
        : d.base!.text == text;
    if (settled && same && !d._emptied) {
      _drafts.remove(id);
      if (base != null && d._full != base.text) _said[id] = (base, d._full);
    }
  }

  /// The id of the text that was typed over in note [id] since it was opened.
  String? awayOf(String id) {
    for (final MapEntry(:key, value: d) in _drafts.entries) {
      if (d._held && d.over == id) return key;
    }
    return null;
  }

  /// What emptied note [id] said, if that is to be kept though it is written anew. A few words
  /// tried in a new note and erased again are not.
  String? cleared(String id) {
    final d = _drafts[id], words = d?.words;
    if (d == null || words == null) return null;
    final lines = _lines(words);
    final few = lines.length == 1 && lines.single.runes.length <= _few;
    return d.base == null && few ? null : words;
  }

  /// [text] stands in note [id] in place of all of [old], which note [away] will have. The first
  /// such text counts, as long as the note is open and does not have most of it again.
  void typedOver(
    String id,
    String old, {
    required String away,
    required String to,
    required NoteBox box,
    required String text,
    int at = 0,
  }) {
    final first = awayOf(id);
    if (_letters(old) <= 2) return;
    if (first != null && !_drafts[first]!._back) return;
    _drafts[away] = NoteDraft(to: to, box: box)
      ..text = old
      ..at = at
      ..bin = true
      ..over = id
      .._back = _hasMost(text, old)
      .._held = true;
    if (first != null) _drafts.remove(first);
  }

  /// Whether a text typed over is to be put away, now that its note is left: not when most of it
  /// stands there again, nor when the note goes with that text itself.
  bool _goes(NoteDraft d) {
    final note = _drafts[d.over];
    return !d._back && !(note != null && note.bin && note.text == d.text);
  }

  /// Note [id] is left. The id of the text that was typed over in it, and whether it goes to the
  /// deleted ones now; if not, it is dropped.
  (String, bool)? left(String id) {
    _said.remove(id);
    final away = awayOf(id);
    if (away == null) return null;
    final d = _drafts[away]!.._held = false;
    final goes = _goes(d);
    if (!goes) _drafts.remove(away);
    return (away, goes);
  }

  bool isPutAway(String id) => _drafts[id]?.over != null;

  /// Drops what waits for [id]: there is nothing more to do with it.
  void forget(String id) => _drafts.remove(id);

  /// Drops [id] if it was emptied and there is nothing in it to keep.
  bool drop(String id) {
    if (!(_drafts[id]?._isNothing ?? false)) return false;
    _drafts.remove(id);
    return true;
  }

  /// Deletes [id] with what waits for it. False: nothing does.
  bool bin(String id) {
    final d = _drafts[id];
    if (d == null) return false;
    d._bin();
    return true;
  }

  /// Deletes [id], which waits for nothing, where the rev of [base] means nothing any more: its
  /// text goes to the box first, and what is there says whether anybody wrote in it.
  void binAnew(String id, NoteBase base, {required String to, NoteBox? box}) {
    _drafts[id] = NoteDraft(to: to, box: box ?? const NoteBox(), base: base)
      ..bin = true;
  }

  /// A deleted note whose words the box refuses: there is nothing to wait for.
  bool isGivenUp(String id) => _drafts[id]?._givenUp ?? false;

  /// Takes [id] out of the bin again. A text that was typed over is a note like any other then.
  void spare(String id) => _drafts[id]
    ?..bin = false
    ..over = null;

  /// What the box says it is now is another database: no rev of the old one means anything there,
  /// so every save is merged with what is there.
  void newDatabase(NoteBox box) {
    for (final d in _drafts.values) {
      if (!d.box.isSame(box)) continue;
      if (d.box.epoch != null && d.box.epoch != box.epoch && d.base != null) {
        d.base = NoteBase(d.base!.text, 0);
      }
      d.box = box;
    }
  }

  /// The next call for [id], unless one is on its way.
  NoteCall? next(String id) {
    final d = _drafts[id];
    if (d == null ||
        d.isSending ||
        d._held ||
        d.refused != null ||
        d._emptied) {
      return null;
    }
    final base = d.base;
    if ((d.unsure || d.over != null) && base != null) {
      d._sending = const _Sent(null);
      return readNote(id);
    }
    if (d.tried.lastOrNull != d.text) d.tried.add(d.text);
    d
      .._sending = _Sent(d.text)
      .._fullSince = d.text;
    return base == null
        ? (d.over == null ? makeNote : putNoteAway)(id, d.to, d.text)
        : saveNote(id, d.text, base.text, base.rev);
  }

  /// The call [next] gave came to nothing.
  Came failed(String id, NoteTrouble why) {
    final d = _drafts[id];
    if (d == null) return const CameMore();
    d._sending = null;
    switch (why) {
      case NoteLost() || NotesUnknown():
        d.unsure = true;
        return CameNot(why.why, again: true);
      case NoteRefused(status: 404) when d.base != null:
        // the box never had it, or lost it: it is made again
        d
          ..base = null
          ..unsure = false;
        return const CameMore();
      case NoteRefused(:final status):
        if (status >= 500) return CameNot(why.why, again: true);
        d.refused = why.why;
        return CameNot(why.why, again: false);
    }
  }

  /// The call [next] gave was answered with [note]. [seen] is the highest rev of it that was known
  /// when the call left:
  /// the base has rev 0 where the box is to merge.
  Came answered(String id, Note note, {int seen = 0}) {
    final d = _drafts[id];
    if (d == null) return const CameMore();
    final sent = d._sending;
    d
      .._sending = null
      ..unsure = false;
    if (d.over != null) return _putAway(id, d, note);
    // an answer from before the base says nothing of what was sent since
    final known =
        note.rev >= math.max(seen, d.base?.rev ?? 0) &&
        d.tried.any((t) => _same(t, note.body));
    final text = sent?.text;
    final took = text != null && _same(note.body, text);
    if (text != null && (took || d.base != null)) {
      if (d.text == text && !d._emptied) return _landed(id, note);
      // The user typed on. What was sent is what they typed over; with somebody else's words
      // merged into it at the box, the old rev has the next save merged too.
      final old = d.base?.rev ?? 0;
      d._typedOver(NoteBase(text, took ? note.rev : old));
    } else if (text != null && !known) {
      // making it found it there: from a try whose answer was lost, and changed since
      d.base = NoteBase(d.tried.firstOrNull ?? '', 0);
    } else if (known) {
      d.base = NoteBase.of(note);
    }
    // else somebody else changed it: the base stays, and the box merges
    d.tried.clear();
    if (!d._emptied && d.base?.text == d.text && d.base?.rev == note.rev) {
      return _landed(id, note);
    }
    return const CameMore();
  }

  /// The box has the text of [id]; [note] may have another device's words in it too.
  Came _landed(String id, Note note) {
    final d = _drafts.remove(id)!;
    if (!d.bin) return CameSaved(note);
    return _same(d.text, note.body) ? CameBin(note) : CameKept(note);
  }

  /// The box has a text that was typed over. An older daemon made a usual note of it: that waits
  /// here until it is deleted there, unless somebody wrote in it.
  Came _putAway(String id, NoteDraft d, Note note) {
    if (note.isDeleted || !_same(note.body, d.text)) {
      _drafts.remove(id);
      return CameSaved(note);
    }
    d
      ..base = NoteBase.of(note)
      ..tried.clear();
    return CameBin(note);
  }

  /// Writes the file of [id], or takes it away when nothing waits. What is given up is only in
  /// memory, for the way back. Throws a [FileSystemException] when the phone does not take it.
  /// [sync] has the disk write it out now, for when the app may be ended by a dead battery.
  void keep(String id, {bool sync = false}) {
    final dir = this.dir;
    if (dir == null) return;
    final file = File('${dir.path}/$id.json');
    final d = _drafts[id];
    if (d == null || d._givenUp) {
      _remove(File('${file.path}.tmp'));
      if (file.existsSync()) file.deleteSync();
      return;
    }
    if (!dir.existsSync()) dir.createSync(recursive: true);
    // never half a file: written beside it, then put in its place
    File('${file.path}.tmp')
      ..writeAsStringSync(jsonEncode(d.toJson()), flush: sync)
      ..renameSync(file.path);
  }
}
