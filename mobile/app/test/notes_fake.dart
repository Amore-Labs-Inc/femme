import 'dart:async';
import 'dart:convert';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:flutter/foundation.dart';

/// A box with notes, as `docs/notes.md` has it. Where the real one would merge by lines, this one
/// counts it and keeps both texts whole.
class NotesBox implements Requester {
  NotesBox({this.manager, this.seat, this.names = const {}});

  /// The scope of the manager every chat is filed under.
  final String? manager;

  /// Every chat is this manager's own: its notes are the manager's.
  final String? seat;

  /// What the scopes are called.
  final Map<String, String> names;

  final notes = <String, Map<String, Object?>>{};
  int rev = 0;

  /// Every call, as `GET /api/notes/…`.
  final calls = <String>[];
  int merges = 0;

  /// Whether the link is up; tells who listens when that changes.
  final line = ValueNotifier(true);

  @override
  bool get isOnline => line.value;
  set isOnline(bool v) => line.value = v;

  /// Whether it makes a note that is deleted already when asked to.
  bool putsAway = true;

  /// Which database it has.
  int epoch = 7;

  /// The box is from before notes.
  bool old = false;

  /// The longest text it takes.
  int? most;

  /// What becomes of the next calls: `lost` never gets there, `unheard` is carried out and its
  /// answer lost. Empty: all is well.
  final fate = <String>[];

  /// Set to have a call wait: it is answered when this completes.
  Completer<void>? slow;

  final _held = <Completer<void>>[];

  void put(String id, String scope, String body, {int updated = 0}) {
    notes[id] = {
      'id': id,
      'scope': scope,
      'body': body,
      'rev': ++rev,
      'updated': updated,
      'deleted': null,
    };
    _tell();
  }

  void mark(String id, bool deleted) {
    notes[id] = {
      ...notes[id]!,
      'rev': ++rev,
      'deleted': deleted ? DateTime.now().millisecondsSinceEpoch : null,
    };
    _tell();
  }

  void _tell() {
    for (final h in _held.toList()) {
      h.complete();
    }
    _held.clear();
  }

  String? text(String id) => notes[id]?['body'] as String?;

  /// The texts of the notes that are not deleted.
  List<String> get texts => [
    for (final n in notes.values)
      if (n['deleted'] == null) n['body']! as String,
  ];

  /// What each save said it was typed over.
  final bases = <String>[];

  /// The texts of those that are.
  List<String> get goneTexts => [
    for (final n in notes.values)
      if (n['deleted'] != null) n['body']! as String,
  ];

  @override
  Future<Resp> req(
    Object req, {
    String? op,
    Duration? timeout,
    bool resend = true,
  }) async {
    final call = (req as Map)['BoardApi'] as Map;
    final (method, path) = (call['method'] as String, call['path'] as String);
    calls.add('$method $path');
    if (!isOnline) throw const LinkLost('away');
    final changes = method == 'GET' && path.contains('wait=');
    final said = fate.isEmpty || changes ? '' : fate.removeAt(0);
    if (said == 'lost') throw const LinkLost('lost');
    if (old) {
      throw const FemmeError('Bad', 'path must be under /api/accounts');
    }
    if (changes) {
      final since = Uri.parse(path).queryParameters['since'];
      if (since == '$rev') {
        final h = Completer<void>();
        _held.add(h);
        await h.future;
      }
    }
    final (status, body) = _answer(method, Uri.parse(path), call['body']);
    final wait = slow;
    if (wait != null && !changes) await wait.future;
    if (said == 'unheard') throw const LinkLost('unheard');
    return Resp('BoardApi', {'status': status, 'body': jsonEncode(body)});
  }

  String _scopeOf(String sid) => seat ?? 'chat:$sid';

  List<Map<String, Object?>> _of(String? scope) => [
    for (final n in notes.values)
      if (n['deleted'] == null && (scope == null || n['scope'] == scope)) n,
  ];

  Map<String, Object?> _scopes() => {
    for (final s in {
      for (final n in notes.values) n['scope']! as String,
      ?manager,
      ...names.keys,
    })
      s: {
        'kind': s.startsWith('org:') ? 'manager' : 'chat',
        'title': names[s] ?? s,
        if (s.startsWith('chat:')) 'sid': s.substring(5),
        'open': true,
      },
  };

  (int, Object) _answer(String method, Uri u, Object? sent) {
    final body = sent is String && sent.isNotEmpty
        ? jsonDecode(sent) as Map<String, dynamic>
        : const <String, dynamic>{};
    final q = u.queryParameters;
    final parts = u.pathSegments.skip(2).toList();
    final id = parts.firstOrNull ?? '';
    final text = body['body'] as String?;
    if (text != null && most != null && text.length > most!) {
      return (413, {'error': 'a note has at most 256 KiB of text'});
    }
    (int, Object) note(String id) => (200, {'note': notes[id]});
    switch (method) {
      case 'GET' when id.isEmpty:
        final sid = q['chat'];
        if (sid == null) {
          return (200, {'rev': rev, 'notes': _of(null), 'scopes': _scopes()});
        }
        final scope = _scopeOf(sid);
        return (
          200,
          {
            'rev': rev,
            'scope': scope,
            'notes': _of(scope),
            'manager': manager == null || manager == scope
                ? null
                : {'scope': manager, 'notes': _of(manager)},
            'scopes': _scopes(),
          },
        );
      case 'GET' when id == 'changes':
        final since = int.parse(q['since']!);
        final news =
            notes.values.where((n) => (n['rev']! as int) > since).toList()
              ..sort((a, b) => (a['rev']! as int).compareTo(b['rev']! as int));
        return (200, {'rev': rev, 'notes': news, 'more': false});
      case 'POST' when parts.length == 2:
        mark(id, false);
        return note(id);
      case 'POST':
        final made = body['id'] as String;
        if (!notes.containsKey(made)) {
          final sid = body['chat'] as String?;
          put(
            made,
            sid == null ? body['scope'] as String : _scopeOf(sid),
            text!,
          );
          if (body['deleted'] == true && putsAway) mark(made, true);
        }
        return note(made);
    }
    final now = notes[id];
    if (now == null) return (404, {'error': 'no such note'});
    switch (method) {
      case 'PATCH':
        bases.add('${body['base']}');
        final was = now['body']! as String, scope = now['scope']! as String;
        if (was == text || body['base'] == text) return note(id);
        if (body['base_rev'] == now['rev']) {
          put(id, scope, text!);
        } else {
          merges++;
          put(id, scope, '$was\n$text');
        }
        return note(id);
      case 'DELETE':
        if (now['deleted'] == null && q['base_rev'] != '${now['rev']}') {
          return (409, {'error': 'the note has changed since', 'note': now});
        }
        mark(id, true);
        return note(id);
    }
    return note(id);
  }
}

/// A made-up box with notes to look at: those of chat [sid], of its manager and of another chat.
NotesBox demoNotes(String sid) {
  final now = DateTime.now().millisecondsSinceEpoch;
  int ago(int minutes) => now - minutes * 60000;
  return NotesBox(
      manager: 'org:femme',
      names: {
        'org:femme': 'FEMME',
        'chat:$sid': 'Trip planner',
        'chat:c2': 'Checkout flow',
      },
    )
    ..put(
      'n1',
      'org:femme',
      'Release plan\n- [x] the store first\n- [x] both apps',
      updated: ago(3 * 1440),
    )
    ..put(
      'n2',
      'org:femme',
      'Ideas\nNotes per chat, the same on the phone.',
      updated: ago(130),
    )
    ..put(
      'n3',
      'chat:c2',
      'Checkout flow\nAsk about the empty basket page before Friday.\n'
          '- [ ] the words\n- [ ] the picture',
      updated: ago(90),
    )
    ..put(
      'n4',
      'chat:$sid',
      'Questions for the landlord\nIs there a lift? How far is the tram?',
      updated: ago(41),
    )
    ..put('n5', 'chat:$sid', '''
Lisbon in spring
Ask Dora which week works, then **book by Friday**.
- [x] flights from Istanbul
- [ ] a flat near the river, with a kitchen and a door that locks
  - [ ] two bedrooms
- [x] travel card
## Where to eat
- the place on *Rua da Rosa*
- map: https://example.org/lisbon
Wi-Fi code is `azulejo-21`''', updated: ago(4));
}
