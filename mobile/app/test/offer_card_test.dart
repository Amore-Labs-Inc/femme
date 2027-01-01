import 'dart:async';
import 'dart:convert';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/offer.dart';
import 'package:femme_mobile/state/org.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/store.dart';
import 'package:femme_mobile/ui/chat/offer.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// A box as the daemon is: it holds the question for offers until they change, takes one away while it
/// is being answered, and gives it back when that failed.
class _Box extends Link {
  _Box() : super(clientInstance: 1);

  int rev = 1;
  List<Object?> offers = [];
  int status = 200;

  /// A daemon from before the org: it refuses the question itself.
  bool refuses = false;

  /// What it answers the next question with, once.
  FemmeError? passing;

  /// Whether each question was to be told of when it failed.
  final tracked = <bool>[];
  final asked = <String>[];
  final answers = <Object?>[];
  Completer<(int, String)>? answer;
  final _held = <Completer<Resp>>[];

  @override
  bool get isOnline => true;

  Resp _resp(int status, String body) =>
      Resp('BoardApi', <String, dynamic>{'status': status, 'body': body});

  Resp _now() => status == 200
      ? _resp(
          200,
          jsonEncode({'rev': rev, 'people': <Object>[], 'offers': offers}),
        )
      : _resp(status, '{"error":"not an org route"}');

  void set(List<Object?> all) {
    rev++;
    offers = all;
    for (final h in _held) {
      h.complete(_now());
    }
    _held.clear();
  }

  @override
  Future<Resp> req(
    Object req, {
    String? op,
    Duration? timeout,
    bool resend = true,
    bool track = true,
  }) async {
    final b = (req as Map)['BoardApi'] as Map;
    final path = b['path'] as String;
    if (b['method'] == 'POST') {
      final said = jsonDecode(b['body'] as String) as Map;
      answers.add(said);
      final before = offers;
      set([
        for (final o in before)
          if ((o as Map)['id'] != said['id']) o,
      ]);
      final (status, body) = await (answer = Completer()).future;
      // 409: whoever is answering it has it still
      if (!const [200, 404, 409].contains(status)) set(before);
      return _resp(status, body);
    }
    asked.add(path);
    tracked.add(track);
    if (refuses) throw const FemmeError('Bad', 'not a board route');
    if (passing case final e?) {
      passing = null;
      throw e;
    }
    if (!path.contains('since=$rev&')) return _now();
    final held = Completer<Resp>();
    _held.add(held);
    return held.future;
  }
}

Map<String, Object?> _offer(String id, String from) => {
  'id': id,
  'from': from,
  'to': 'stand',
  'title': 'Lemonade stand',
  'why': 'the contract is theirs',
};

void main() {
  test('reads the offers, and nothing out of a strange answer', () {
    final got = parseOrg(
      jsonEncode({
        'rev': 4,
        'people': <Object>[],
        'offers': [
          _offer('o1', 'a'),
          {'id': 'broken'},
        ],
      }),
    );
    expect(got!.rev, 4);
    expect(got.offers.single, (
      id: 'o1',
      from: 'a',
      title: 'Lemonade stand',
      why: 'the contract is theirs',
    ));
    expect(parseOrg('{"rev":4,"people":[],"offers":"x"}')!.offers, isEmpty);
  });

  Future<_Box> show(
    WidgetTester t, {
    int status = 200,
    int rev = 1,
    bool refuses = false,
  }) async {
    SharedPreferences.setMockInitialValues({});
    final box = _Box()
      ..status = status
      ..rev = rev
      ..refuses = refuses;
    final org = OrgWatch(box);
    addTearDown(org.dispose);
    await t.pumpWidget(
      Femme(
        store: Store(),
        link: box,
        prefs: await Prefs.load(),
        org: org,
        child: const CupertinoApp(
          home: Align(
            alignment: Alignment.bottomCenter,
            child: OfferCard(sid: 'a'),
          ),
        ),
      ),
    );
    await t.pump(const Duration(seconds: 1));
    await t.pump();
    return box;
  }

  Future<void> set(WidgetTester t, _Box box, List<Object?> all) async {
    box.set(all);
    await t.pump();
    await t.pump(const Duration(seconds: 1));
    await t.pump();
  }

  /// Takes the card away, and with it what still runs.
  Future<void> end(WidgetTester t) async {
    await t.pumpWidget(const SizedBox());
    await t.pump(const Duration(seconds: 2));
  }

  final go = find.widgetWithText(CupertinoButton, 'Go');
  final stay = find.widgetWithText(CupertinoButton, 'Stay');

  testWidgets('the card says who and why, and can be tapped', (t) async {
    final box = await show(t);
    expect(go, findsNothing);
    await set(t, box, [_offer('o1', 'b')]);
    expect(go, findsNothing, reason: 'an offer in another chat');
    await set(t, box, [_offer('o1', 'b'), _offer('o2', 'a')]);
    expect(
      find.text("This is Lemonade stand's. Move you there?"),
      findsOneWidget,
    );
    expect(find.text('the contract is theirs'), findsOneWidget);
    for (final b in [go, stay]) {
      final size = t.getSize(b);
      expect(size.width >= 44 && size.height >= 44, isTrue, reason: '$size');
    }
    await end(t);
  });

  testWidgets('Stay answers it once, and the card goes', (t) async {
    final box = await show(t);
    await set(t, box, [_offer('o2', 'a')]);
    await t.tap(stay);
    await t.pump();
    await t.tap(go, warnIfMissed: false);
    expect(box.answers, [
      {'id': 'o2', 'go': false},
    ]);
    box.answer!.complete((200, '{}'));
    await t.pump();
    await t.pump();
    expect(stay, findsNothing);
    await end(t);
  });

  testWidgets('one answered elsewhere goes, also under the finger', (t) async {
    final box = await show(t);
    await set(t, box, [_offer('o2', 'a')]);
    await set(t, box, []);
    expect(go, findsNothing);

    await set(t, box, [_offer('o3', 'a')]);
    await t.tap(go);
    await t.pump();
    box.answer!.complete((404, '{"error":"that offer is gone"}'));
    await t.pump();
    await t.pump();
    expect(go, findsNothing);
    await end(t);
  });

  testWidgets('an answer that fails says so and can be given again', (t) async {
    final box = await show(t);
    await set(t, box, [_offer('o2', 'a')]);
    await t.tap(go);
    await t.pump();
    box.answer!.complete((502, '{"error":"their chat does not start"}'));
    await t.pump();
    await t.pump();
    // and it stays, whatever the box says next
    for (var i = 0; i < 3; i++) {
      expect(
        find.text('That did not work: their chat does not start'),
        findsOneWidget,
      );
      await t.pump(const Duration(seconds: 1));
    }
    await t.tap(go);
    await t.pump();
    expect(find.textContaining('did not work'), findsNothing);
    expect(box.answers.length, 2);
    box.answer!.complete((200, '{}'));
    await t.pump();
    await t.pump(const Duration(seconds: 1));
    expect(go, findsNothing);

    // the next offer has no part in it
    await set(t, box, [_offer('o9', 'a')]);
    expect(find.textContaining('did not work'), findsNothing);
    expect(go, findsOneWidget);
    await end(t);
  });

  testWidgets('the card stays while the answer is on its way', (t) async {
    final box = await show(t);
    await set(t, box, [_offer('o2', 'a')]);
    await t.tap(go);
    for (var i = 0; i < 3; i++) {
      await t.pump(const Duration(seconds: 1));
      expect(go, findsOneWidget);
      expect(t.widget<CupertinoButton>(go).enabled, isFalse);
    }
    box.answer!.complete((200, '{}'));
    await t.pump();
    await t.pump();
    expect(go, findsNothing);
    await end(t);
  });

  for (final old in ['no such read', 'no org at all']) {
    testWidgets('a box with $old has no card and is asked once', (t) async {
      final box = await show(t, status: 404, refuses: old == 'no org at all');
      await t.pump(const Duration(minutes: 1));
      expect(go, findsNothing);
      expect(box.asked, ['/api/org/small']);
      expect(box.tracked, [
        false,
      ], reason: 'no "last failed" in the link sheet');
      await end(t);
    });
  }

  testWidgets('a box that is busy for a moment is asked again', (t) async {
    final box = await show(t);
    box.passing = const FemmeError('Busy', 'too many requests');
    await set(t, box, const []);
    expect(box.passing, isNull, reason: 'it was asked and refused');
    await set(t, box, [_offer('o2', 'a')]);
    expect(go, findsNothing, reason: 'it rests');
    await t.pump(const Duration(seconds: 5));
    await t.pump();
    expect(go, findsOneWidget);
    await end(t);
  });

  testWidgets('"answered already" goes with the answer it speaks of', (
    t,
  ) async {
    final box = await show(t);
    await set(t, box, [_offer('o2', 'a')]);
    await t.tap(go);
    await t.pump();
    box.answer!.complete((409, '{"error":"it is being answered already"}'));
    await t.pump();
    await t.pump(const Duration(seconds: 1));
    // that one failed, and the offer is back
    await set(t, box, const []);
    await set(t, box, [_offer('o2', 'a')]);
    expect(go, findsOneWidget);
    expect(find.textContaining('already'), findsNothing);
    await end(t);
  });

  testWidgets('a box whose org never changed is not asked every second', (
    t,
  ) async {
    final box = await show(t, rev: 0);
    for (var i = 0; i < 20; i++) {
      await t.pump(const Duration(seconds: 1));
    }
    expect(box.asked, [
      '/api/org/small',
      '/api/org/small?since=0&wait=${OrgWatch.hold}',
    ]);
    await end(t);
  });

  test('Go tells where the message went', () async {
    final box = _Box()..offers = [_offer('o2', 'a')];
    final org = OrgWatch(box);
    final w = OfferWatch(org, box, 'a')..visible(true);
    await Future<void>.delayed(Duration.zero);
    final to = w.answer(true);
    box.answer!.complete((200, '{"round":"r","sid":"z"}'));
    expect(await to, 'z');
    expect(w.offer, null);
    w.dispose();
    org.dispose();
  });
}
