/// The notes as the box gives them (`docs/notes.md`, "API"), and the calls for them. Pure.
library;

import 'dart:async';
import 'dart:convert';

import '../../net/link.dart';
import '../../net/rpc.dart';

const _path = '/api/notes';

/// The longest the box holds a call with nothing new to say.
const notesHold = Duration(seconds: 25);

/// A whole note, as the box has it.
class Note {
  const Note({
    required this.id,
    required this.scope,
    required this.body,
    required this.rev,
    this.updated = 0,
    this.deleted,
  });
  final String id;

  /// Whose it is: `chat:<sid>` or `org:<person>`.
  final String scope;
  final String body;
  final int rev;

  /// Unix ms.
  final int updated;

  /// When it was deleted, Unix ms; null for one that is there.
  final int? deleted;

  bool get isDeleted => deleted != null;

  /// Null for anything that is not a whole note.
  static Note? fromJson(Object? j) {
    if (j is! Map) return null;
    final (id, body, rev) = (j['id'], j['body'], j['rev']);
    if (id is! String || id.isEmpty || body is! String || rev is! int) {
      return null;
    }
    final (scope, updated, deleted) = (j['scope'], j['updated'], j['deleted']);
    return Note(
      id: id,
      scope: scope is String ? scope : '',
      body: body,
      rev: rev,
      updated: updated is int ? updated : 0,
      deleted: deleted is int ? deleted : null,
    );
  }

  Map<String, Object?> toJson() => {
    'id': id,
    'scope': scope,
    'body': body,
    'rev': rev,
    'updated': updated,
    'deleted': deleted,
  };
}

/// Whose notes a scope's are, in words.
class NoteScope {
  const NoteScope(this.title, {this.manager = false, this.sid});
  final String title;
  final bool manager;

  /// The chat to go to, while it is open.
  final String? sid;

  static NoteScope? fromJson(Object? j) {
    if (j is! Map) return null;
    final (title, sid) = (j['title'], j['sid']);
    return NoteScope(
      title is String ? title : '',
      manager: j['kind'] == 'manager',
      sid: sid is String && j['open'] == true ? sid : null,
    );
  }

  Map<String, Object?> toJson() => {
    'title': title,
    'kind': manager ? 'manager' : 'chat',
    'sid': sid,
    'open': sid != null,
  };
}

/// Why a call came to nothing.
sealed class NoteTrouble implements Exception {
  const NoteTrouble(this.why);
  final String why;
}

/// The box said no.
class NoteRefused extends NoteTrouble {
  const NoteRefused(this.status, super.why);
  final int status;
}

/// There was no answer: the call may have been carried out all the same.
class NoteLost extends NoteTrouble {
  const NoteLost(super.why);
}

/// The box is older than notes.
class NotesUnknown extends NoteTrouble {
  const NotesUnknown() : super('the box is older than notes');
}

/// One call: what goes to the box.
typedef NoteCall = ({String method, String path, Object? body});

NoteCall readNote(String id) => (method: 'GET', path: '$_path/$id', body: null);

/// Makes note [id] where [to] says: `chat:<sid>` for whatever scope that chat's notes have.
NoteCall makeNote(String id, String to, String body) => (
  method: 'POST',
  path: _path,
  body: {
    'id': id,
    if (to.startsWith('chat:')) 'chat': to.substring(5) else 'scope': to,
    'body': body,
  },
);

/// Makes a note that is deleted already. An older daemon makes a usual one.
NoteCall putNoteAway(String id, String to, String body) {
  final c = makeNote(id, to, body);
  return (
    method: c.method,
    path: c.path,
    body: {...c.body! as Map<String, Object?>, 'deleted': true},
  );
}

NoteCall saveNote(String id, String body, String base, int baseRev) => (
  method: 'PATCH',
  path: '$_path/$id',
  body: {'body': body, 'base': base, 'base_rev': baseRev},
);
NoteCall deleteNote(String id, int baseRev) =>
    (method: 'DELETE', path: '$_path/$id?base_rev=$baseRev', body: null);
NoteCall restoreNote(String id) => (
  method: 'POST',
  path: '$_path/$id/restore',
  body: const <String, Object?>{},
);
NoteCall notesSince(int rev, {bool wait = false}) => (
  method: 'GET',
  path:
      '$_path/changes?since=$rev${wait ? '&wait=${notesHold.inSeconds}' : ''}',
  body: null,
);
NoteCall notesOfChat(String sid) =>
    (method: 'GET', path: '$_path?chat=$sid', body: null);
const NoteCall allNotes = (method: 'GET', path: '$_path?all=1', body: null);

/// Puts [call] to the box. The answer's JSON, or throws a [NoteTrouble]. Never sent twice by the
/// link: after a lost answer the outbox looks at what the box has first.
Future<Map<String, dynamic>> askNotes(Requester link, NoteCall call) async {
  if (!link.isOnline) throw const NoteLost('not connected');
  final req = Req.boardApi(
    call.method,
    call.path,
    body: call.body == null ? '' : jsonEncode(call.body),
  );
  const timeout = Duration(seconds: 40);
  final ({int status, String body}) said;
  try {
    // `track: false`: an older box's refusal must not show as the link's last failed request
    final answer = await (link is Link
        ? link.req(req, resend: false, track: false, timeout: timeout)
        : link.req(req, resend: false, timeout: timeout));
    final b = answer.boardApi;
    said = (status: b.status, body: b.body);
  } on FemmeError catch (e) {
    if (isOlderBox(e)) throw const NotesUnknown();
    throw NoteLost(e.msg.isEmpty ? e.code : e.msg);
  } on LinkLost {
    throw const NoteLost('not connected');
  } on TimeoutException {
    throw const NoteLost('no answer');
  }
  Object? v;
  try {
    v = jsonDecode(said.body);
  } on FormatException {
    v = null;
  }
  if (said.status >= 200 && said.status < 300) {
    if (v is Map<String, dynamic>) return v;
    throw const NoteLost('an answer that does not read');
  }
  final why = v is Map && v['error'] is String ? v['error'] as String : '';
  // a box from before notes has no such route
  if (said.status == 404 && (why.isEmpty || why.contains('route'))) {
    throw const NotesUnknown();
  }
  throw NoteRefused(said.status, why.isEmpty ? 'HTTP ${said.status}' : why);
}

/// Whether the refusal of a call is a box from before notes: it lets no such path or method
/// through. Any other refusal says nothing about that, and must not hide the notes.
bool isOlderBox(FemmeError e) =>
    e.code == 'Unsupported' ||
    (e.code == 'Bad' &&
        (e.msg.startsWith('path must be under') ||
            e.msg.startsWith('method must be')));

/// The note a call about one note answers with.
Future<Note> askNote(Requester link, NoteCall call) async {
  final note = Note.fromJson((await askNotes(link, call))['note']);
  if (note == null) throw const NoteLost('an answer without a note');
  return note;
}
