/// The notes of the box on the phone (`docs/notes.md`): a copy of all of them, so they open and
/// are found without a connection, and what was typed here and is not at the box yet.
///
/// A letter goes into the [NoteOutbox] and its file before anything else happens with it. It is
/// sent when the typing pauses, when the app leaves the screen, and when the link comes back.
library;

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/widgets.dart';

import '../../net/ids.dart';
import '../../net/link.dart';
import 'api.dart';
import 'outbox.dart';
import 'search.dart';
import 'text.dart';

/// One note as a list shows it.
class NoteHead {
  const NoteHead({
    required this.id,
    required this.scope,
    required this.said,
    required this.at,
    this.waits = false,
    this.refused = false,
  });
  final String id, scope;
  final Said said;

  /// When it changed, Unix ms.
  final int at;

  /// What was typed last is not at the box yet, and that the box does not take it.
  final bool waits, refused;
}

/// The notes of a chat: its own, and apart from them its manager's.
class NoteShelf {
  const NoteShelf(this.own, {this.manager, this.theirs = const []});
  final List<NoteHead> own;

  /// The manager's scope; null for a chat that is filed under none.
  final String? manager;
  final List<NoteHead> theirs;
}

/// What a chat's notes are of, as the box said last.
class _Whose {
  const _Whose(this.scope, this.also, this.manager);
  final String scope;

  /// Chats whose conversation this one goes on with.
  final Set<String> also;
  final String? manager;
}

/// How a note came to be deleted: here, on another device, or typed over whole.
enum Went { here, elsewhere, over }

/// A note that was just deleted.
typedef GoneNote = ({String id, String title, Went how});

/// How long after the last letter a note is sent.
const _pause = Duration(milliseconds: 400);

/// The same while the keyboard is still composing a word: half of it is of no use to the others.
const _pauseComposing = Duration(seconds: 2);
const _again = Duration(seconds: 4);
const _againMost = Duration(seconds: 60);

/// How long a deleted note is listed.
const _listed = Duration(days: 30);

const _changedElsewhere =
    'not deleted: it was changed on another device just now';

class Notes extends ChangeNotifier with WidgetsBindingObserver {
  /// [dir] is where the phone keeps them (null: in memory only), [copyDir] where the copy of what
  /// the box has: it can be asked for again, so it belongs in no backup. [host] says which box the phone
  /// is paired with, [epoch] which database the box has.
  Notes(
    this._link, {
    Directory? dir,
    Directory? copyDir,
    String? Function()? host,
    int? Function()? epoch,
    this._linkState,
    DateTime Function()? now,
  }) : _dir = dir,
       _copyDir = copyDir ?? dir,
       _host = host ?? (() => null),
       _epoch = epoch ?? (() => null),
       _now = now ?? DateTime.now,
       _out = NoteOutbox(dir == null ? null : Directory('${dir.path}/unsent')) {
    _load();
    _linkState?.addListener(_onLink);
    WidgetsBinding.instance.addObserver(this);
    _onLink();
  }

  final Requester _link;
  final Directory? _dir, _copyDir;
  final String? Function() _host;
  final int? Function() _epoch;
  final Listenable? _linkState;
  final DateTime Function() _now;
  final NoteOutbox _out;

  final _notes = <String, Note>{};
  final _said = <String, (Object, Said)>{};
  final _scopes = <String, NoteScope>{};
  final _whose = <String, _Whose>{};
  int _rev = 0;

  /// The box the copy is of.
  NoteBox _box = const NoteBox();

  bool _known = false;
  bool _disposed = false;

  /// Whether the box knows notes. False until it has said so once: a box from before notes shows
  /// no way in. What was typed is never hidden for that.
  bool get isKnown => _known || _out.ids.isNotEmpty;

  /// Whether the box's notes are here, all of them.
  bool get isWhole => _rev > 0;

  /// Why what was typed into a note is not at the box yet, by the note's id.
  final _unsaved = <String, String>{};

  /// What else went wrong; until something else is done with the notes.
  String? notice;

  /// Why the words of [id] are not at the box; null when they are, or on their way.
  String? unsaved(String id) {
    final d = _out[id];
    if (d == null) return null;
    return _isHere(d) ? _unsaved[id] : 'it was written for another box';
  }

  /// The same for all that wait: the first of them, with the note's title.
  String? get waiting {
    for (final MapEntry(key: id, value: d) in _out.drafts) {
      final why = d.refused ?? unsaved(id);
      if (why == null || d.bin) continue;
      final title = saidOf(d.text).title;
      return '${title.isEmpty ? 'A note' : '“$title”'} is only on this phone yet: $why';
    }
    return null;
  }

  /// Why a letter could not be written to the phone itself.
  String? notKept(String id) => _notKept[id];
  final _notKept = <String, String>{};

  /// How many notes have words the box does not have yet.
  int get unsent => _out.drafts.where((d) => !d.value.bin).length;

  /// Drafts of an earlier run that did not read (their files stay).
  int get unreadable => _out.bad;

  GoneNote? gone;

  // ---- what is on show ----

  NoteBox get _here => NoteBox(host: _host(), epoch: _epoch() ?? _box.epoch);

  bool _isHere(NoteDraft d) => d.box.isSame(_here);

  /// The text of [id] as it is here: what was typed last, else the box's.
  String? textOf(String id) => _out[id]?.text ?? _notes[id]?.body;

  /// The note as the box has it, as far as the phone knows.
  Note? operator [](String id) => _notes[id];

  NoteDraft? draft(String id) => _out[id];

  Said _saidOf(String id, String text) {
    final had = _said[id];
    if (had != null && identical(had.$1, text)) return had.$2;
    final said = saidOf(text);
    _said[id] = (text, said);
    return said;
  }

  /// Every note there is, the one changed last first.
  List<NoteHead> get _all {
    final out = <NoteHead>[];
    for (final n in _notes.values) {
      final d = _out[n.id];
      if (n.isDeleted && d == null) continue;
      if (d != null && d.bin) continue;
      out.add(_headOf(n.id, n.scope, d?.text ?? n.body, n.updated, d));
    }
    for (final MapEntry(key: id, value: d) in _out.drafts) {
      if (d.bin || _notes.containsKey(id)) continue;
      out.add(_headOf(id, scopeOf(d.to), d.text, d.at, d));
    }
    out.sort((a, b) {
      final at = b.at.compareTo(a.at);
      return at != 0 ? at : b.id.compareTo(a.id);
    });
    return out;
  }

  NoteHead _headOf(
    String id,
    String scope,
    String text,
    int at,
    NoteDraft? d,
  ) => NoteHead(
    id: id,
    scope: scope,
    said: _saidOf(id, text),
    at: d != null && d.at > at ? d.at : at,
    waits: d != null,
    refused: d?.refused != null,
  );

  /// The scope a new note of [to] gets: a manager's chat has the manager's.
  String scopeOf(String to) =>
      to.startsWith('chat:') ? _whose[to.substring(5)]?.scope ?? to : to;

  /// The notes chat [sid] shows.
  NoteShelf ofChat(String sid) {
    final w = _whose[sid] ?? _Whose('chat:$sid', const {}, null);
    final own = <NoteHead>[], theirs = <NoteHead>[];
    for (final h in _all) {
      if (h.scope == w.scope || w.also.contains(h.scope)) {
        own.add(h);
      } else if (h.scope == w.manager) {
        theirs.add(h);
      }
    }
    return NoteShelf(own, manager: w.manager, theirs: theirs);
  }

  /// Whether a note of [scope] is chat [sid]'s own.
  bool isOwn(String sid, String scope) {
    final w = _whose[sid];
    return scope == 'chat:$sid' ||
        scope == w?.scope ||
        (w?.also.contains(scope) ?? false);
  }

  /// All notes, or those with all the words of [search].
  List<NoteHead> all([String search = '']) {
    final words = NoteWords(search);
    if (words.isEmpty) return _all;
    return [
      for (final h in _all)
        if (words.findIn(textOf(h.id)!) case final line?)
          NoteHead(
            id: h.id,
            scope: h.scope,
            said: (
              title: h.said.title,
              snippet: line,
              done: h.said.done,
              total: h.said.total,
            ),
            at: h.at,
            waits: h.waits,
            refused: h.refused,
          ),
    ];
  }

  /// What a scope is called, and whose it is.
  NoteScope scope(String key) =>
      _scopes[key] ??
      NoteScope(
        key.startsWith('chat:')
            ? 'a chat'
            : key.substring(key.indexOf(':') + 1),
        manager: !key.startsWith('chat:'),
      );

  // ---- writing ----

  /// The id of a new note. There is none until something is typed into it.
  static String newId() => Ulid.next();

  /// Note [id] reads [text] now, typed over [base]. Kept on the phone when this returns, a word
  /// that is still being composed too. [over] is what one edit put this text in place of.
  void typed(
    String id, {
    required String to,
    NoteBase? base,
    required String text,
    bool isComposing = false,
    String? over,
  }) {
    // emptied before, in whatever way: what is typed now is typed over all it had
    final old = _out.cleared(id) ?? over;
    final had = _out.awayOf(id);
    final wasBack = had == null ? null : _out[had]?.isBack;
    final at = _now().millisecondsSinceEpoch;
    _out.write(id, to: to, box: _here, base: base, text: text, at: at);
    if (old != null && text.trim().isNotEmpty) {
      _out.typedOver(
        id,
        old,
        away: newId(),
        to: to,
        box: _here,
        text: text,
        at: at,
      );
    }
    // the old text is in its file before the new one is in this
    final away = _out.awayOf(id);
    if (away != null && (away != had || _out[away]!.isBack != wasBack)) {
      _keep(away);
      if (had != null && had != away) _keep(had);
    }
    _keep(id);
    _waiting?.cancel();
    _waiting = Timer(isComposing ? _pauseComposing : _pause, flush);
    notifyListeners();
  }

  /// Note [id] is on show no more: a text that was typed over whole in it goes to the deleted ones.
  void left(String id) {
    final away = _out.left(id);
    if (away == null) return;
    final (of, goes) = away;
    if (goes) {
      gone ??= (id: of, title: saidOf(_out[of]!.text).title, how: Went.over);
    }
    _keep(of);
    if (goes) flush();
    notifyListeners();
  }

  void _keep(String id, {bool sync = false}) {
    if (_dir == null) {
      _out[id] == null
          ? _notKept.remove(id)
          : _notKept[id] = 'it gives the app no place';
      return;
    }
    try {
      _out.keep(id, sync: sync);
      _notKept.remove(id);
    } on FileSystemException catch (e) {
      _notKept[id] = e.osError?.message ?? e.message;
      debugPrint('femme notes: a letter is not on the phone: ${e.message}');
    }
  }

  Timer? _waiting, _retry;
  Duration _wait = _again;

  /// Sends what waits.
  void flush() {
    _waiting?.cancel();
    _waiting = null;
    for (final id in _out.ids) {
      _post(id);
    }
  }

  Future<void> _post(String id) async {
    final d = _out[id];
    if (_disposed || d == null || !_isHere(d)) return;
    if (!_link.isOnline) {
      if (d.isSending) return;
      _unsaved[id] ??= 'not connected';
      // it goes when the link says that it is back
      notifyListeners();
      return;
    }
    final call = _out.next(id);
    if (call == null) return;
    // before it leaves: an app that is ended now looks first when it is back
    _keep(id);
    // what is known as the call leaves: a change that comes in while it is away makes its answer
    // no older
    final seen = _notes[id]?.rev ?? 0;
    Came came;
    try {
      final note = await askNote(_link, call);
      if (_disposed) return;
      _put(note);
      came = _out.answered(id, note, seen: seen);
    } on NoteTrouble catch (e) {
      if (_disposed) return;
      came = _out.failed(id, e);
    }
    _keep(id);
    switch (came) {
      case CameSaved(:final note):
        _sent(id);
        _settled(id, note);
      case CameBin(:final note) when _out.isPutAway(id):
        unawaited(_deletePutAway(id, note.rev));
      case CameBin(:final note):
        _sent(id);
        unawaited(_delete(id, note.rev));
      case CameKept(:final note):
        _sent(id);
        gone = null;
        notice = _changedElsewhere;
        _settled(id, note);
      case CameMore():
        _sent(id);
        unawaited(_post(id));
      case CameNot(:final why, again: false) when _out.isPutAway(id):
        // not even as a deleted one: then it stands among the others, and says why
        _out.spare(id);
        _keep(id);
        if (gone?.id == id) gone = null;
        _unsaved[id] = why;
      case CameNot(again: false) when _giveUp(id):
        break;
      case CameNot(:final why, :final again):
        _unsaved[id] = why;
        if (again) _tryAgain();
    }
    _save();
    notifyListeners();
  }

  void _sent(String id) {
    _unsaved.remove(id);
    _wait = _again;
  }

  void _tryAgain() {
    _retry?.cancel();
    _retry = Timer(_wait, flush);
    _wait = _wait * 2 > _againMost ? _againMost : _wait * 2;
  }

  /// Told when the box has all that was typed into a note, or somebody else changed it.
  final _open = <String, void Function(Note)>{};

  /// The page hears the newest there is, not an answer that something overtook.
  void _settled(String id, Note note) => _open[id]?.call(_notes[id] ?? note);

  /// A page has [id] on show: [on] is told each time the box has it anew. Null: no more.
  void show(String id, void Function(Note)? on) {
    if (on == null) {
      _open.remove(id);
    } else {
      _open[id] = on;
    }
  }

  // ---- deleting ----

  /// Deletes [id]: at once, or when what was typed last is there, so that it can be brought back.
  /// [to] is where it stands.
  void bin(String id, {NoteBase? base, String? to}) {
    // one that was emptied goes with the words it had
    final said = saidOf(_out[id]?.words ?? textOf(id) ?? '');
    notice = null;
    if (_out.drop(id)) {
      gone = null;
      _keep(id);
    } else if (_out.bin(id)) {
      gone = (id: id, title: said.title, how: Went.here);
      _keep(id);
      if (!_giveUp(id)) flush();
    } else if (base != null && base.rev == 0) {
      _out.binAnew(id, base, to: to ?? _notes[id]?.scope ?? '', box: _here);
      gone = (id: id, title: said.title, how: Went.here);
      _keep(id);
      flush();
    } else if (base != null) {
      gone = (id: id, title: said.title, how: Went.here);
      unawaited(_delete(id, base.rev));
    }
    notifyListeners();
  }

  /// Whether [id] is deleted with words the box does not take. Then it goes without them.
  bool _giveUp(String id) {
    if (!_out.isGivenUp(id)) return false;
    _unsaved.remove(id);
    final rev = _out[id]?.base?.rev;
    if (rev != null) unawaited(_delete(id, rev));
    _keep(id);
    return true;
  }

  Future<void> _delete(String id, int rev) async {
    final had = _notes[id];
    // gone from the lists at once
    if (had != null) {
      _notes[id] = _marked(had, _now().millisecondsSinceEpoch);
    }
    notifyListeners();
    try {
      _put(await askNote(_link, deleteNote(id, rev)));
    } on NoteTrouble catch (e) {
      if (_disposed) return;
      // it stays: changed on another device since, or no answer
      if (had != null && _notes[id]?.rev == had.rev) _notes[id] = had;
      if (gone?.id == id) gone = null;
      _out.spare(id);
      _keep(id);
      notice = e is NoteRefused && e.status == 409
          ? _changedElsewhere
          : 'not deleted: ${e.why}';
      notifyListeners();
      try {
        await _catchUp();
        // it had gone all the same: only the answer was lost
        if (_notes[id]?.isDeleted ?? false) notice = null;
      } on NoteTrouble {
        // the next connection says how it stands
      }
    }
    if (_disposed) return;
    _save();
    notifyListeners();
  }

  /// An older box made a usual note of a text that was typed over: that is deleted, and tried until
  /// it is.
  Future<void> _deletePutAway(String id, int rev) async {
    try {
      _put(await askNote(_link, deleteNote(id, rev)));
    } on NoteRefused catch (e) {
      if (e.status >= 500) return _disposed ? null : _tryAgain();
    } on NoteTrouble {
      return _disposed ? null : _tryAgain();
    }
    if (_disposed) return;
    _out.forget(id);
    _sent(id);
    _keep(id);
    _save();
    notifyListeners();
  }

  static Note _marked(Note n, int? deleted) => Note(
    id: n.id,
    scope: n.scope,
    body: n.body,
    rev: n.rev,
    updated: n.updated,
    deleted: deleted,
  );

  /// Brings the note back that was just deleted. True when it is there again.
  Future<bool> undoBin() async {
    final g = gone;
    if (g == null) return false;
    gone = null;
    final d = _out[g.id];
    if (d != null && _out.isPutAway(g.id) && d.tried.isNotEmpty) {
      // the box may have it as a deleted one by now: it is made anew beside that
      final id = newId();
      final at = _now().millisecondsSinceEpoch;
      _out.write(id, to: d.to, box: d.box, text: d.text, at: at);
      _keep(id);
      flush();
      notifyListeners();
      return true;
    }
    if (d != null) {
      // not gone yet: then it need not go at all
      final went =
          (_out.isGivenUp(g.id) && d.base != null) ||
          (_notes[g.id]?.isDeleted ?? false);
      _out.spare(g.id);
      _keep(g.id);
      notifyListeners();
      // but where the box refused its last words it went without them, and another device may
      // have deleted it too
      return !went || await bringBack(g.id);
    }
    if (await bringBack(g.id)) return true;
    gone = g;
    notifyListeners();
    return false;
  }

  /// Takes the mark off a deleted note.
  Future<bool> bringBack(String id) async {
    notice = null;
    try {
      _put(await askNote(_link, restoreNote(id)));
      // the words the box did not take are still here
      if (_out.isGivenUp(id)) {
        _out.spare(id);
        _keep(id);
      }
      return true;
    } on NoteTrouble catch (e) {
      notice = 'not brought back: ${e.why}';
      return false;
    } finally {
      if (!_disposed) {
        _save();
        notifyListeners();
      }
    }
  }

  /// Those deleted in the last 30 days, the last one first; without those that say nothing. The
  /// box keeps the older ones too, but lists them no more.
  List<NoteHead> get deleted {
    final old = _now().millisecondsSinceEpoch - _listed.inMilliseconds;
    return [
      for (final n in _notes.values)
        if ((n.deleted ?? 0) > old &&
            (_out[n.id] == null || _out.isGivenUp(n.id)))
          if (_saidOf(n.id, n.body) case final said when said.title.isNotEmpty)
            NoteHead(id: n.id, scope: n.scope, said: said, at: n.deleted!),
    ]..sort((a, b) => b.at.compareTo(a.at));
  }

  /// The note on show was deleted on another device.
  void deletedElsewhere(Note n) {
    gone = (id: n.id, title: saidOf(n.body).title, how: Went.elsewhere);
    notifyListeners();
  }

  // ---- the box's notes ----

  void _put(Note n) {
    final had = _notes[n.id];
    if (had != null && had.rev > n.rev) return;
    _notes[n.id] = n;
    if (!_scopes.containsKey(n.scope)) _namesOld = true;
  }

  bool _namesOld = true;
  int _watchers = 0;
  bool _following = false;
  bool _online = false;

  /// Until [unwatch]: every change on another device comes in as it is made.
  void watch() {
    _watchers++;
    unawaited(_follow());
  }

  void unwatch() => _watchers--;

  void _onLink() {
    final online = _link.isOnline;
    if (online == _online) return;
    _online = online;
    if (!online) return;
    _wait = _again;
    _meet();
    flush();
    unawaited(_follow());
  }

  /// The box that answers now: another one's notes are not this one's.
  void _meet() {
    final now = NoteBox(host: _host(), epoch: _epoch());
    if (now.epoch != null && _box.epoch != null && _box.epoch != now.epoch) {
      _dropCopy();
    }
    _box = NoteBox(host: now.host, epoch: now.epoch ?? _box.epoch);
    _out.newDatabase(_box);
  }

  /// The phone is not paired any more, or with another box: the notes of this one go from it. What the box never had stays,
  /// and is sent when the phone is paired with it again.
  void forget() {
    _dropCopy();
    notifyListeners();
  }

  /// Goes up when the revs start anew: the box has another database, or it is another box.
  int era = 0;

  void _dropCopy() {
    era++;
    _forgetCopy();
    _saving?.cancel();
    _saving = null;
    try {
      final file = _file;
      if (file != null && file.existsSync()) file.deleteSync();
    } on FileSystemException catch (e) {
      debugPrint('femme notes: the copy is not deleted: ${e.message}');
    }
  }

  void _forgetCopy() {
    _notes.clear();
    _said.clear();
    _scopes.clear();
    _whose.clear();
    _rev = 0;
    _known = false;
    _namesOld = true;
  }

  /// Asks for what is new, and as long as a page is watching, again each time there is more.
  Future<void> _follow() async {
    if (_following || _disposed) return;
    _following = true;
    var wait = _again;
    try {
      while (!_disposed && _link.isOnline) {
        try {
          await _catchUp(wait: _watchers > 0 && _known);
          wait = _again;
        } on NotesUnknown {
          if (_known) {
            _known = false;
            notifyListeners();
          }
          return;
        } on NoteTrouble {
          if (!_link.isOnline || _watchers <= 0) return;
          await Future<void>.delayed(wait);
          wait = wait * 2 > _againMost ? _againMost : wait * 2;
          continue;
        }
        if (_watchers <= 0) return;
      }
    } finally {
      _following = false;
    }
  }

  Future<void> _catchUp({bool wait = false}) async {
    var more = true;
    while (more && !_disposed) {
      final said = await askNotes(_link, notesSince(_rev, wait: wait));
      if (_disposed) return;
      final rev = said['rev'];
      if (rev is! int) throw const NoteLost('notes that do not read');
      final fresh = !_known;
      _known = true;
      final changed = <Note>[];
      for (final j in said['notes'] as List? ?? const []) {
        final n = Note.fromJson(j);
        if (n == null) continue;
        _put(n);
        changed.add(n);
      }
      more = said['more'] == true && rev > _rev;
      _rev = rev;
      for (final n in changed) {
        // what is typed here is sent, and merged there
        if (_out[n.id] == null) _settled(n.id, n);
      }
      if (fresh || changed.isNotEmpty) {
        _save();
        notifyListeners();
      }
    }
    if (_namesOld) await _name();
  }

  /// Asks what the scopes are called.
  Future<void> _name() async {
    _namesOld = false;
    try {
      _readScopes(await askNotes(_link, allNotes));
      notifyListeners();
    } on NoteTrouble {
      _namesOld = true;
    }
  }

  void _readScopes(Map<String, dynamic> said) {
    final scopes = said['scopes'];
    if (scopes is! Map) return;
    for (final e in scopes.entries) {
      final s = NoteScope.fromJson(e.value);
      if (s != null) _scopes['${e.key}'] = s;
    }
  }

  /// Asks whose notes chat [sid] shows.
  Future<void> look(String sid) async {
    try {
      final said = await askNotes(_link, notesOfChat(sid));
      if (_disposed) return;
      final scope = said['scope'];
      if (scope is! String) return;
      final manager = said['manager'];
      _whose[sid] = _Whose(scope, {
        for (final n in said['notes'] as List? ?? const [])
          if (n is Map && n['scope'] is String) n['scope'] as String,
      }, manager is Map ? manager['scope'] as String? : null);
      _readScopes(said);
      _save();
      notifyListeners();
    } on NoteTrouble {
      // what is known of it stays
    }
  }

  /// The note as the box has it now: for one whose text is not on the phone yet.
  Future<Note> fetch(String id) async {
    final note = await askNote(_link, readNote(id));
    if (!_disposed) {
      _put(note);
      notifyListeners();
    }
    return note;
  }

  // ---- the copy on the phone ----

  File? get _file =>
      _copyDir == null ? null : File('${_copyDir.path}/copy.json');
  Timer? _saving;

  void _load() {
    try {
      final file = _file;
      if (file == null || !file.existsSync()) return;
      final j = jsonDecode(file.readAsStringSync()) as Map<String, dynamic>;
      _box = NoteBox(host: j['host'] as String?, epoch: j['epoch'] as int?);
      final host = _host();
      if (host != null && _box.host != host) {
        _box = const NoteBox();
        return _dropCopy();
      }
      for (final n in j['notes'] as List) {
        final note = Note.fromJson(n);
        if (note != null) _notes[note.id] = note;
      }
      _readScopes(j);
      for (final e in (j['whose'] as Map).entries) {
        final w = e.value as Map;
        _whose[e.key as String] = _Whose(
          w['scope'] as String,
          (w['also'] as List).cast<String>().toSet(),
          w['manager'] as String?,
        );
      }
      _rev = j['rev'] as int;
      _known = true;
    } catch (e) {
      // it is only a copy: the box is asked for all of it again
      // and what the error says may quote a note
      debugPrint('femme notes: the copy does not read: ${e.runtimeType}');
      _forgetCopy();
    }
  }

  /// Writes the copy, a moment later: it can be asked for again, so no letter waits for it.
  void _save() {
    if (_file == null) return;
    _saving ??= Timer(const Duration(seconds: 1), _saveNow);
  }

  void _saveNow() {
    _saving?.cancel();
    _saving = null;
    final file = _file;
    if (file == null || !_known) return;
    final old = _now().millisecondsSinceEpoch - _listed.inMilliseconds;
    try {
      file.parent.createSync(recursive: true);
      File('${file.path}.tmp')
        ..writeAsStringSync(
          jsonEncode({
            'host': _box.host,
            'epoch': _box.epoch,
            'rev': _rev,
            'notes': [
              for (final n in _notes.values)
                if (n.deleted == null || n.deleted! > old) n.toJson(),
            ],
            'scopes': {
              for (final e in _scopes.entries) e.key: e.value.toJson(),
            },
            'whose': {
              for (final e in _whose.entries)
                e.key: {
                  'scope': e.value.scope,
                  'also': e.value.also.toList(),
                  'manager': e.value.manager,
                },
            },
          }),
        )
        ..renameSync(file.path);
    } on FileSystemException catch (e) {
      debugPrint('femme notes: the copy is not saved: ${e.message}');
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) return;
    // from here on the phone may end the app without a word
    for (final id in _out.ids) {
      _keep(id, sync: true);
    }
    flush();
    if (_saving != null) _saveNow();
  }

  @override
  void dispose() {
    _disposed = true;
    WidgetsBinding.instance.removeObserver(this);
    _linkState?.removeListener(_onLink);
    _waiting?.cancel();
    _retry?.cancel();
    if (_saving != null) _saveNow();
    super.dispose();
  }
}
