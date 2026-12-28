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
          // a call may have been on its way when the app ended: look before saving over it
          ..unsure = j['unsure'] == true || (j['tried'] as List).isNotEmpty
          ..words = j['words'] as String?
          .._full = j['full'] as String
          .._most = j['most'] as int
          ..at = j['at'] as int? ?? 0;
    return d;
  }
}

bool _blank(String text) => text.trim().isEmpty;

String _longer(String a, String b) => b.length > a.length ? b : a;

/// How many letters it has as they are seen, the marks aside: an emoji of several parts is one.
int _letters(String text) =>
    linesOf(text).fold(0, (n, l) => n + plainWords(text, l).characters.length);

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
        }
        continue;
      }
      if (name.endsWith('.json')) _take(f, name);
    }
  }

  final Directory? dir;
  final _drafts = <String, NoteDraft>{};

  /// Of notes that say what the box has again: the longest they said since that was saved. One key
  /// held down goes through that text on its way to nothing.
  final _said = <String, (NoteBase, String)>{};

  /// How many files of this start did not read; they stay in [dir].
  int bad = 0;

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

  /// A deleted note whose words the box refuses: there is nothing to wait for.
  bool isGivenUp(String id) => _drafts[id]?._givenUp ?? false;

  /// Takes [id] out of the bin again.
  void spare(String id) => _drafts[id]?.bin = false;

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
    if (d == null || d.isSending || d.refused != null || d._emptied) {
      return null;
    }
    final base = d.base;
    if (d.unsure && base != null) {
      d._sending = const _Sent(null);
      return readNote(id);
    }
    if (d.tried.lastOrNull != d.text) d.tried.add(d.text);
    d
      .._sending = _Sent(d.text)
      .._fullSince = d.text;
    return base == null
        ? makeNote(id, d.to, d.text)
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

  /// The call [next] gave was answered with [note]. [seen] is the highest rev of it that is known:
  /// the base has rev 0 where the box is to merge.
  Came answered(String id, Note note, {int seen = 0}) {
    final d = _drafts[id];
    if (d == null) return const CameMore();
    final sent = d._sending;
    d
      .._sending = null
      ..unsure = false;
    // an answer from before the base says nothing of what was sent since
    final known =
        note.rev >= math.max(seen, d.base?.rev ?? 0) &&
        d.tried.contains(note.body);
    final text = sent?.text;
    if (text != null && (note.body == text || d.base != null)) {
      if (d.text == text && !d._emptied) return _landed(id, note);
      // The user typed on. What was sent is what they typed over; with somebody else's words
      // merged into it at the box, the old rev has the next save merged too.
      final old = d.base?.rev ?? 0;
      d._typedOver(NoteBase(text, note.body == text ? note.rev : old));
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
    return d.text == note.body ? CameBin(note) : CameKept(note);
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
