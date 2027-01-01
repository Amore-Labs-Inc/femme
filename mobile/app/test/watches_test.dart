import 'dart:async';
import 'dart:convert';

import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/org.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/ui/chat.dart';
import 'package:femme_mobile/ui/chat/composer.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/home/shapes.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'demo_fake.dart';

const row = ValueKey('watch-row');

/// Wide, as the test's font is twice as wide as the phone's; [width] for the phone's own.
Future<void> show(
  WidgetTester t,
  Made m, {
  double text = 1,
  double width = 1000,
}) async {
  t.view
    ..devicePixelRatio = 1
    ..physicalSize = Size(width, 874);
  t.platformDispatcher.textScaleFactorTestValue = text;
  addTearDown(t.view.reset);
  addTearDown(t.platformDispatcher.clearTextScaleFactorTestValue);
  SharedPreferences.setMockInitialValues({});
  await t.pumpWidget(
    Femme(
      store: m.store,
      link: m.link,
      prefs: await Prefs.load(),
      org: m.org,
      child: CupertinoApp(home: ChatScreen(sid: chatId(1))),
    ),
  );
  await t.pump(const Duration(milliseconds: 400));
  addTearDown(() async {
    await t.pumpWidget(const SizedBox());
    await t.pump(const Duration(seconds: 5));
  });
}

List<Map<String, dynamic>> posts(Made m) => [
  for (final r in m.link.sent)
    if (r case {'BoardApi': {'method': 'POST', 'path': '/api/org/unwatch'}})
      jsonDecode(((r as Map)['BoardApi'] as Map)['body'] as String)
          as Map<String, dynamic>,
];

void main() {
  test('reads what the box says, and leaves out what it cannot read', () {
    final org = parseOrg(
      jsonEncode({
        'rev': 1,
        'people': <Object>[],
        'watch': {
          'a': [
            {'id': '1', 'chat': 'b', 'name': 'Astra', 'state': 'out'},
            {'id': '2', 'chat': 'c', 'name': 'k3', 'state': 'dancing'},
            {'id': '3', 'chat': 'd'},
            7,
            {
              'id': '4',
              'chat': 'e',
              'name': 'Neon',
              'state': 'idle',
              'note': ' why ',
              'wait': true,
            },
          ],
          'b': 'x',
        },
      }),
    )!;
    expect(org.watches.keys, ['a']);
    expect(org.watches['a'], [
      (
        id: '1',
        chat: 'b',
        name: 'Astra',
        state: WatchState.out,
        note: '',
        isWait: false,
      ),
      (id: '2', chat: 'c', name: 'k3', state: null, note: '', isWait: false),
      (
        id: '4',
        chat: 'e',
        name: 'Neon',
        state: WatchState.idle,
        note: 'why',
        isWait: true,
      ),
    ]);
    expect(parseOrg('{"rev":1,"people":[]}')!.watches, isEmpty);
    expect(parseOrg('{"rev":1,"people":[],"watch":[]}')!.watches, isEmpty);
  });

  testWidgets('none: nothing there, and no room taken', (t) async {
    await show(t, made(quiet: true));
    expect(find.byKey(row), findsNothing);
    final bare = t.getSize(find.byType(Composer)).height;
    await t.pumpWidget(const SizedBox());
    await show(t, made(quiet: true, watches: 1));
    expect(t.getSize(find.byType(Composer)).height, bare + 44);
  });

  testWidgets('each says whom and how it does; a wait cannot be ended', (
    t,
  ) async {
    await show(t, made(quiet: true, watches: 5));
    for (final said in [
      'watching FEMME · Astra · working',
      'watching Poster quotes from four printers · idle',
      'watching Release notes · asks',
      'watching Lamp test · out of tokens',
      'watching k3x9ab · stopped',
    ]) {
      expect(find.bySemanticsLabel(said), findsOneWidget, reason: said);
    }
    expect(find.byKey(const ValueKey('unwatch-w0')), findsOneWidget);
    expect(find.byKey(const ValueKey('unwatch-w1')), findsNothing);
    // the word once, a long title cut, trouble first
    expect(find.text('watching'), findsOneWidget);
    expect(find.text('Poster quotes from four…'), findsOneWidget);
    final left = [
      for (final id in ['w2', 'w3', 'w4', 'w0', 'w1'])
        t.getTopLeft(find.byKey(ValueKey('watch-$id'))).dx,
    ];
    expect(left, [...left]..sort());
    // one row, whatever their number
    expect(t.getSize(find.byKey(row)).height, 44);
  });

  testWidgets('a new order does not move the row under a finger', (t) async {
    final m = made(quiet: true, watches: 5);
    final answer = m.link.later['/api/org/small'] = Completer<Resp>();
    await show(t, m, width: 402);
    final finger = await t.startGesture(t.getCenter(find.byKey(row)));
    await finger.moveBy(const Offset(-40, 0));
    await finger.moveBy(const Offset(-160, 0));
    await t.pump();
    double at() => t
        .state<ScrollableState>(
          find.descendant(
            of: find.byKey(row),
            matching: find.byType(Scrollable),
          ),
        )
        .position
        .pixels;
    final before = at();
    expect(before, greaterThan(100));
    m.link.later.remove('/api/org/small');
    answer.complete(
      Resp('BoardApi', {
        'status': 200,
        'body': jsonEncode({
          'rev': 4,
          'people': <Object>[],
          'watch': {
            chatId(1): [
              for (final (i, state) in const [
                (0, 'out'),
                (4, 'working'),
                (2, 'idle'),
                (3, 'working'),
              ])
                {
                  'id': 'w$i',
                  'chat': chatId(i + 2),
                  'name': 'Chat number $i',
                  'state': state,
                },
            ],
          },
        }),
      }),
    );
    await t.pump();
    await t.pump();
    expect(find.text('Chat number 0'), findsOneWidget);
    // they stand as the box has them
    final left = [
      for (final id in ['w0', 'w4', 'w2', 'w3'])
        t.getTopLeft(find.byKey(ValueKey('watch-$id'))).dx,
    ];
    expect(left, [...left]..sort());
    expect(at(), before);
    await finger.up();
    await t.pumpWidget(const SizedBox());
    await t.pump(const Duration(seconds: 5));
  });

  testWidgets('the x is a target of its own, away from the chip', (t) async {
    final m = made(quiet: true, watches: 1);
    await show(t, m);
    final x = t.getRect(find.byKey(const ValueKey('unwatch-w0')));
    expect(x.width, greaterThanOrEqualTo(44));
    expect(x.height, greaterThanOrEqualTo(44));
    final body = t.getRect(
      find.bySemanticsLabel('watching FEMME · Astra · working'),
    );
    expect(body.height, greaterThanOrEqualTo(44));
    expect(x.left - body.right, greaterThanOrEqualTo(6));
    // between the two nothing happens
    await t.tapAt(Offset((x.left + body.right) / 2, x.center.dy));
    await t.pump(const Duration(milliseconds: 600));
    expect(posts(m), isEmpty);
    expect(find.byType(ChatScreen), findsOneWidget);
  });

  testWidgets('the x ends it at once, and the box is told which', (t) async {
    final m = made(quiet: true, watches: 2);
    m.link.answers['BoardApi'] = const Resp('BoardApi', {
      'status': 200,
      'body': '{}',
    });
    await show(t, m);
    await t.tap(find.byKey(const ValueKey('unwatch-w0')));
    await t.pump();
    expect(find.byKey(const ValueKey('watch-w0')), findsNothing);
    expect(find.byKey(const ValueKey('watch-w1')), findsOneWidget);
    expect(posts(m), [
      {'id': 'w0'},
    ]);
    // The made box answers the list's question too: let its next wait run out.
    await t.pumpWidget(const SizedBox());
    await t.pump(const Duration(seconds: 5));
  });

  testWidgets('one that could not be ended is back, and says so', (t) async {
    final m = made(quiet: true, watches: 1);
    final answer = m.link.later['/api/org/unwatch'] = Completer<Resp>();
    await show(t, m);
    await t.tap(find.byKey(const ValueKey('unwatch-w0')));
    await t.pump();
    expect(find.byKey(row), findsNothing);
    answer.complete(
      const Resp('BoardApi', {'status': 500, 'body': '{"error":"no"}'}),
    );
    await t.pump();
    await t.pump(const Duration(milliseconds: 400));
    expect(find.byKey(const ValueKey('watch-w0')), findsOneWidget);
    expect(find.text('Still watching FEMME · Astra'), findsOneWidget);
  });

  testWidgets('holding says why, a tap opens the watched chat', (t) async {
    await show(t, made(quiet: true, watches: 1));
    final chip = find.bySemanticsLabel('watching FEMME · Astra · working');
    await t.longPress(chip);
    await t.pump(const Duration(milliseconds: 400));
    expect(
      find.text('Take over when it runs out of tokens on every account.'),
      findsOneWidget,
    );
    await t.tap(find.text('OK'));
    await t.pump();
    await t.pump(const Duration(milliseconds: 600));
    await t.tap(chip);
    await t.pump();
    await t.pump(const Duration(milliseconds: 600));
    expect(t.widget<ChatScreen>(find.byType(ChatScreen).last).sid, chatId(2));
  });

  testWidgets('a chat of the laptop: a word, and no empty page', (t) async {
    final m = made(quiet: true, watches: 1);
    m.org.org = parseOrg(
      jsonEncode({
        'rev': 4,
        'people': <Object>[],
        'watch': {
          chatId(1): [
            {
              'id': 'w',
              'chat': chatId(900),
              'name': 'Lamp test',
              'state': 'working',
              'wait': true,
            },
          ],
        },
      }),
    );
    await show(t, m);
    await t.tap(find.bySemanticsLabel('watching Lamp test · working'));
    await t.pump();
    await t.pump(const Duration(milliseconds: 600));
    expect(find.text('Lamp test is not on this phone'), findsOneWidget);
    expect(find.byType(ChatScreen), findsOneWidget);
  });

  testWidgets('gone while the list of commands is up, back after it', (
    t,
  ) async {
    await show(t, made(quiet: true, watches: 1));
    await t.enterText(find.byType(CupertinoTextField), '/model ');
    await t.pump();
    expect(find.byKey(const ValueKey('slash-popup')), findsOneWidget);
    expect(find.byKey(row), findsNothing);
    await t.enterText(find.byType(CupertinoTextField), 'model');
    await t.pump();
    expect(find.byKey(row), findsOneWidget);
  });

  testWidgets('large text and the keyboard: nothing runs over', (t) async {
    final m = made(quiet: true, watches: 5);
    await show(t, m, text: 2, width: 402);
    t.view.viewInsets = const FakeViewPadding(bottom: 336);
    await t.pump(const Duration(milliseconds: 400));
    await t.tap(find.byType(CupertinoTextField));
    await t.pump(const Duration(milliseconds: 400));
    expect(t.takeException(), isNull);
    final chips = t.getRect(find.byKey(row));
    final send = t.getRect(find.byType(RoundButton).last);
    expect(chips.bottom, lessThanOrEqualTo(send.top));
  });
}
