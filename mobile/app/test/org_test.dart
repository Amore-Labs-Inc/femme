import 'dart:async';
import 'dart:convert';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/models.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/org.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'fixtures.dart';

/// A box that holds the org question until something changes, as the daemon does.
class _Box extends Link {
  _Box() : super(clientInstance: 1);

  int rev = 1;
  Object? people = const <Object?>[];
  int status = 200;

  /// A box from before the managers: its daemon refuses the path itself.
  bool refuses = false;
  List<String> archive = [];
  bool online = true;
  final asked = <String>[];
  final _held = <Completer<Resp>>[];

  @override
  bool get isOnline => online;

  Resp _resp(int status, String body) =>
      Resp('BoardApi', <String, dynamic>{'status': status, 'body': body});

  Resp _now() => status == 200
      ? _resp(
          200,
          jsonEncode({
            'rev': rev,
            'people': people,
            'filed': {},
            'archive': archive,
          }),
        )
      : _resp(status, '{"error":"not an org route"}');

  void set(Object? all) {
    rev++;
    people = all;
    for (final h in _held) {
      h.complete(_now());
    }
    _held.clear();
  }

  /// The link's state moved (the watch listens to it).
  void moved() =>
      state.value = LinkState(state.value.phase, reason: '${_moves++}');
  int _moves = 0;

  @override
  Future<Resp> req(
    Object req, {
    String? op,
    Duration? timeout,
    bool resend = true,
    bool track = true,
  }) async {
    final path = ((req as Map)['BoardApi'] as Map)['path'] as String;
    asked.add(path);
    if (refuses) {
      // the frame such a daemon answers with, as it comes off the wire
      throw FemmeError.fromJson(const {
        'code': 'Bad',
        'msg': 'path must be under /api/accounts, /api/keys, /api/meta or /api/subscriptions',
      });
    }
    if (!path.contains('since=$rev&')) return _now();
    final held = Completer<Resp>();
    _held.add(held);
    return held.future;
  }
}

Map<String, Object?> _seatJson(
  String key, {
  String state = 'idle',
  String? sid,
  int? since,
  String line = '',
}) => {
  'key': key,
  'name': key,
  'look': 'desk-$key',
  'color': '#d97757',
  'sid': sid,
  'state': state,
  'since': since,
  'line': line,
};

Map<String, Object?> _personJson(String id, List<Object?> seats) => {
  'id': id,
  'title': id.toUpperCase(),
  'area': 'made up',
  'top': false,
  'seats': seats,
};

Session _chat(String id, {String attention = 'None', String status = 'Idle'}) =>
    Session.fromJson(sessionJson(id: id, attention: attention, status: status));

/// A box that is asked to open a manager's chats, and says [answer].
class _Opener extends Link {
  _Opener(this.status, this.answer) : super(clientInstance: 1);
  final int status;
  final String answer;
  final asked = <Object?>[];

  @override
  Future<Resp> req(
    Object req, {
    String? op,
    Duration? timeout,
    bool resend = true,
    bool track = true,
  }) async {
    asked.add((req as Map)['BoardApi']);
    return Resp('BoardApi', <String, dynamic>{
      'status': status,
      'body': answer,
    });
  }
}

Manager _manager(List<Object?> seats, {String? to}) => parseOrg(
  jsonEncode({
    'rev': 1,
    'people': [
      {..._personJson('desk', seats), 'to': ?to},
    ],
    'filed': <String, String>{},
  }),
)!.people.single;

void main() {
  group('the chat a message to a manager goes to', () {
    test('a seat says its model and effort; none said is none', () {
      final m = _manager([
        {..._seatJson('opus'), 'model': 'opus 5.6', 'effort': 'medium'},
        _seatJson('astra'),
      ]);
      expect((m.seats[0].model, m.seats[0].effort), ('opus 5.6', 'medium'));
      expect((m.seats[1].model, m.seats[1].effort), (null, null));
    });

    test('the seat the box names, else the first; none without seats', () {
      final two = [_seatJson('opus', sid: 'a'), _seatJson('astra', sid: 'b')];
      expect(seatFor(_manager(two, to: 'astra'))!.key, 'astra');
      expect(seatFor(_manager(two))!.key, 'opus');
      expect(seatFor(_manager(two, to: 'gone'))!.key, 'opus');
      expect(seatFor(_manager([])), isNull);
    });

    test('a seat with a chat: that chat, and the box is not asked', () async {
      final box = _Opener(200, '{}');
      final m = _manager([
        _seatJson('opus', sid: 'a'),
        _seatJson('astra', sid: 'b'),
      ], to: 'astra');
      expect(await chatOf(box, m), 'b');
      expect(box.asked, isEmpty);
      expect(await chatOf(box, _manager([])), isNull);
    });

    test(
      'a seat without one: the box opens them, in the seats\' order',
      () async {
        final box = _Opener(
          200,
          jsonEncode({
            'sids': ['x', 'y'],
          }),
        );
        final m = _manager([
          _seatJson('opus'),
          _seatJson('astra'),
        ], to: 'astra');
        expect(await chatOf(box, m), 'y');
        expect(box.asked.single, {
          'method': 'POST',
          'path': '/api/org/open',
          'body': jsonEncode({'person': 'desk'}),
        });
      },
    );

    test(
      'a box that cannot open one says so, and nothing is made up',
      () async {
        final m = _manager([
          _seatJson('opus'),
          _seatJson('astra'),
        ], to: 'astra');
        for (final (status, body) in [
          (200, '{"sids":["only one"]}'),
          (200, '{"sids":["x",7]}'),
          (200, 'not json'),
          (404, '{"error":"not an org route"}'),
        ]) {
          await expectLater(
            chatOf(_Opener(status, body), m),
            throwsA(isA<FemmeError>()),
            reason: '$status $body',
          );
        }
      },
    );
  });

  test('reads the small org, and leaves out what it cannot read', () {
    final org = parseOrg(
      jsonEncode({
        'rev': 7,
        'people': [
          {
            ..._personJson('desk', [
              _seatJson('opus', state: 'working', sid: 'a', since: 1000),
              {'name': 'no key'},
              _seatJson('later', state: 'levitating'),
            ]),
            'to': 'opus',
          },
          {'title': 'no id'},
          _personJson('desk', []),
          {'id': 'bare'},
        ],
        'filed': {'a': 'desk', 'b': 'desk', 'c': 7},
        'offers': 'whatever',
      }),
    )!;
    expect(org.rev, 7);
    expect(org.people.map((p) => p.id), ['desk', 'bare']);
    final desk = org.people.first;
    expect(desk.title, 'DESK');
    expect(desk.to, 'opus');
    expect(desk.seats.map((s) => s.key), ['opus', 'later']);
    expect(desk.seats[0].state, SeatState.working);
    expect(desk.seats[0].color, 0xFFD97757);
    expect(desk.seats[0].since, DateTime.fromMillisecondsSinceEpoch(1000));
    expect(desk.seats[1].state, SeatState.idle, reason: 'an unknown state');
    expect(org.people.last.title, 'bare');
    expect(org.people.last.seats, isEmpty);
    expect(org.filed, {'a': 'desk', 'b': 'desk'});
    for (final body in ['x', '[]', '{"rev":"1"}', '{"rev":1}']) {
      expect(parseOrg(body), isNull, reason: body);
    }
  });

  test('whose a chat is: filed, a seat, or nobody', () {
    final org = parseOrg(
      jsonEncode({
        'rev': 1,
        'people': [
          _personJson('desk', [_seatJson('opus', sid: 'a')]),
          _personJson('stand', [_seatJson('opus', sid: 'c')]),
        ],
        'filed': {'b': 'desk', 'gone': 'nobody-there'},
      }),
    )!;
    final live = [
      _chat('a'),
      _chat('b'),
      _chat('c'),
      _chat('d'),
      _chat('gone'),
    ];
    expect(org.ownerOf('a')?.id, 'desk');
    expect(org.ownerOf('b')?.id, 'desk');
    expect(org.ownerOf('d'), isNull);
    expect(org.linked(org.people[0], live).map((s) => s.id), ['b']);
    expect(org.linked(org.people[1], live), isEmpty);
    expect(org.nobodys(live).map((s) => s.id), ['d', 'gone']);
  });

  group('a floor', () {
    Org orgOf(List<Object?> seats, {Map<String, String> filed = const {}}) =>
        parseOrg(
          jsonEncode({
            'rev': 1,
            'people': [_personJson('desk', seats)],
            'filed': filed,
          }),
        )!;

    test('shows the loudest of two seats', () {
      final org = orgOf([
        _seatJson('opus', state: 'asleep', line: 'zzz'),
        _seatJson('astra', state: 'working', since: 5000, line: 'cargo test'),
      ]);
      final f = floorOf(org.people.single, org, (_) => null);
      expect(f.state, FloorState.working);
      expect(f.seat?.key, 'astra');
      expect(f.line, 'cargo test');
      expect(f.since, DateTime.fromMillisecondsSinceEpoch(5000));
    });

    test('is done when its chat finished and wants a look', () {
      final org = orgOf([_seatJson('opus', sid: 'a')]);
      final chats = {'a': _chat('a', attention: 'Done')};
      expect(
        floorOf(org.people.single, org, (s) => chats[s]).state,
        FloorState.done,
      );
      // Work goes before the mark of the turn before it.
      final busy = orgOf([_seatJson('opus', sid: 'a', state: 'working')]);
      expect(
        floorOf(busy.people.single, busy, (s) => chats[s]).state,
        FloorState.working,
      );
    });

    test('waits when the phone knows its chat needs the user', () {
      final org = orgOf([_seatJson('opus', sid: 'a', state: 'working')]);
      final chats = {'a': _chat('a', attention: 'Blocked')};
      expect(
        floorOf(org.people.single, org, (s) => chats[s]).state,
        FloorState.waiting,
      );
    });

    test('waits when a chat of its own needs the user, and names it', () {
      final org = orgOf(
        [_seatJson('opus', sid: 'a', state: 'working')],
        filed: {'a': 'desk', 'w': 'desk'},
      );
      final live = [_chat('a'), _chat('w', attention: 'Blocked')];
      final f = floorOf(
        org.people.single,
        org,
        (s) => live.where((c) => c.id == s).firstOrNull,
        live: live,
      );
      expect(f.state, FloorState.waiting);
      expect(f.sid, 'w');
      expect(f.seat?.key, 'opus');
    });

    test('has nobody in it yet', () {
      final org = orgOf([]);
      final f = floorOf(org.people.single, org, (_) => null);
      expect(f.state, FloorState.none);
      expect(f.seat, isNull);
    });
  });

  group('the watch', () {
    test('asks only while something shows it, and once per change', () async {
      final box = _Box()..people = [_personJson('desk', [])];
      final watch = OrgWatch(box);
      await pumpEventQueue();
      expect(box.asked, isEmpty, reason: 'nothing shows it');

      final home = Object();
      watch.watch(home, true);
      await pumpEventQueue();
      expect(watch.org?.people.single.id, 'desk');
      expect(box.asked, ['/api/org/small']);

      watch.watch(home, false);
      await Future<void>.delayed(const Duration(milliseconds: 1100));
      expect(box.asked.length, 1, reason: 'nothing shows it any more');
      watch.dispose();
    });

    test('holds one question until the box says something changed', () async {
      final box = _Box()..people = [_personJson('desk', [])];
      final watch = OrgWatch(box)..watch(#home, true);
      var told = 0;
      watch.addListener(() => told++);
      await Future<void>.delayed(const Duration(milliseconds: 1100));
      expect(box.asked, ['/api/org/small', '/api/org/small?since=1&wait=25']);
      expect(told, 1);

      box.set([_personJson('desk', []), _personJson('stand', [])]);
      await pumpEventQueue();
      expect(watch.org?.people.map((p) => p.id), ['desk', 'stand']);
      expect(told, 2);
      watch.dispose();
    });

    test('a box too old for it: no org, and no more questions', () async {
      final box = _Box()..status = 404;
      final watch = OrgWatch(box)..watch(#home, true);
      await Future<void>.delayed(const Duration(milliseconds: 1100));
      expect(watch.unknown, isTrue);
      expect(watch.org, isNull);
      expect(box.asked.length, 1);

      // The link came back: the box may have been updated meanwhile.
      box
        ..online = false
        ..moved();
      box
        ..status = 200
        ..online = true
        ..moved();
      await pumpEventQueue();
      expect(watch.unknown, isFalse);
      expect(watch.org, isNotNull);
      watch.dispose();
    });

    test('a box whose daemon refuses the path: no org either', () async {
      final box = _Box()..refuses = true;
      final watch = OrgWatch(box)..watch(#home, true);
      await Future<void>.delayed(const Duration(milliseconds: 1100));
      expect(watch.unknown, isTrue, reason: 'else the home box stays off');
      expect(watch.org, isNull);
      expect(box.asked.length, 1, reason: 'it does not ask again and again');
      watch.dispose();
    });

    test('asks nothing while the link is down', () async {
      final box = _Box()..online = false;
      final watch = OrgWatch(box)..watch(#home, true);
      await pumpEventQueue();
      expect(box.asked, isEmpty);
      box
        ..online = true
        ..moved();
      await pumpEventQueue();
      expect(box.asked, ['/api/org/small']);
      watch.dispose();
    });

    test('another box: what was known is dropped', () async {
      final box = _Box()..people = [_personJson('desk', [])];
      final watch = OrgWatch(box)..watch(#home, true);
      await pumpEventQueue();
      expect(watch.org, isNotNull);
      box.people = [_personJson('other', [])];
      watch.reset();
      expect(watch.org, isNull);
      await pumpEventQueue();
      expect(watch.org?.people.single.id, 'other');
      watch.dispose();
    });

    test(
      'the lists start with what the box said last, and only they',
      () async {
        final kept = _Kept();
        final box = _Box()
          ..people = [
            _personJson('desk', [_seatJson('opus', sid: 'a')]),
          ]
          ..archive = ['b'];
        var watch = OrgWatch(box, keeper: kept)..watch(#home, true);
        await pumpEventQueue();
        expect(watch.listed, same(watch.org));
        expect(kept.saves, 1);
        // another answer that changes nothing in the lists is not written again
        box.set(box.people);
        await pumpEventQueue();
        expect(kept.saves, 1);
        watch.dispose();

        // the next start, before the first answer
        box.online = false;
        watch = OrgWatch(box, keeper: kept)..watch(#home, true);
        expect(watch.org, isNull);
        expect(watch.listed!.archive, {'b'});
        expect(watch.listed!.people.single.title, 'DESK');
        expect(watch.listed!.people.single.seats, isEmpty);
        // another box: the keeper has let go of it
        kept.orgJson = null;
        watch.reset();
        expect(watch.listed, isNull);
        watch.dispose();
      },
    );

    test('a box that became too old: nothing is kept', () async {
      final kept = _Kept()
        ..orgJson = '{"rev":0,"people":[],"filed":{},"archive":["b"]}';
      final watch = OrgWatch(_Box()..refuses = true, keeper: kept)
        ..watch(#home, true);
      expect(watch.listed!.archive, {'b'});
      await pumpEventQueue();
      expect(watch.listed, isNull);
      expect(kept.orgJson, isNull);
      watch.dispose();
    });

    test('kept for the paired box only', () async {
      SharedPreferences.setMockInitialValues({});
      final prefs = await Prefs.load();
      await prefs.setPairing('wss://one.example', 't');
      prefs.saveOrg('{}');
      await prefs.setPairing('wss://one.example', 'u');
      expect(prefs.orgJson, '{}', reason: 'the same box, paired again');
      await prefs.setPairing('wss://two.example', 'v');
      expect(prefs.orgJson, isNull);
      prefs.saveOrg('{}');
      await prefs.forget();
      expect(prefs.orgJson, isNull);
    });

    test('an answer that comes while it is unpaired is not kept', () async {
      SharedPreferences.setMockInitialValues({});
      final vault = _Slow();
      final prefs = await Prefs.load(vault: vault);
      await prefs.setPairing('wss://one.example', 't');
      vault.meanwhile = () => prefs.saveOrg('{}');
      await prefs.setPairing('wss://two.example', 'u');
      expect(prefs.orgJson, isNull);
      await prefs.forget();
      expect(prefs.orgJson, isNull);
    });
  });
}

/// Something happens while the token is written.
class _Slow implements TokenVault {
  void Function()? meanwhile;
  @override
  Future<String?> read() async => null;
  @override
  Future<void> write(String? token) async {
    await null;
    meanwhile?.call();
  }
}

class _Kept implements OrgKeeper {
  @override
  String? orgJson;
  int saves = 0;
  @override
  void saveOrg(String? json) {
    saves++;
    orgJson = json;
  }
}
