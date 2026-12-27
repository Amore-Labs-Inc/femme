import 'dart:convert';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/org.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/store.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/home/menu.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'demo_fake.dart' show QuietLink;
import 'fixtures.dart';

S2C msg(Object json) => S2C.fromJson(jsonDecode(jsonEncode(json)) as Object);

const finished = '01JD3Q8Z9X4K2M7N5P6R8S0T7A';
const busy = '01JD3Q8Z9X4K2M7N5P6R8S0T7B';

/// Desk's own chat ([sid]) in state [desk], one finished chat of nobody and one at work.
Store chats({String desk = 'Done'}) => Store()
  ..apply(
    msg(
      changes('Global', 20, [
        {
          'Session': sessionJson(
            rev: 11,
            status: 'Idle',
            attention: desk,
            label: 'desk chat',
          ),
        },
        {
          'Session': sessionJson(
            id: finished,
            rev: 12,
            status: 'Idle',
            attention: 'Done',
            label: 'poster quotes',
          ),
        },
        {
          'Session': sessionJson(
            id: busy,
            rev: 13,
            status: 'Working',
            label: 'stall plan',
          ),
        },
      ]),
    ),
  );

OrgWatch deskOrg(Link link) => OrgWatch(link)
  ..org = parseOrg(
    jsonEncode({
      'rev': 1,
      'people': [
        {
          'id': 'desk',
          'title': 'Desk',
          'area': 'made up',
          'top': true,
          'seats': [
            {
              'key': 'opus',
              'name': 'Opus',
              'look': 'desk-opus',
              'color': '#d97757',
              'sid': sid,
              'state': 'idle',
              'since': null,
              'line': '',
            },
          ],
        },
      ],
      'filed': <String, String>{},
    }),
  );

Future<void> show(WidgetTester t, Store store) async {
  SharedPreferences.setMockInitialValues({});
  final prefs = await Prefs.load();
  final link = QuietLink();
  final org = deskOrg(link);
  addTearDown(org.dispose);
  // the store sends through the link, as in the app; this one never answers
  store.attachRequester(link);
  await t.pumpWidget(
    Femme(
      store: store,
      link: link,
      prefs: prefs,
      org: org,
      child: const CupertinoApp(home: MenuPanel()),
    ),
  );
  await t.pump();
}

/// Holds a finger on [f] as long as the long-press menu of a chat takes to open.
Future<void> hold(WidgetTester t, Finder f) async {
  final g = await t.startGesture(t.getCenter(f));
  for (var i = 0; i < 10; i++) {
    await t.pump(const Duration(milliseconds: 100));
  }
  await g.up();
  await settle(t);
}

Future<void> settle(WidgetTester t) async {
  for (var i = 0; i < 12; i++) {
    await t.pump(const Duration(milliseconds: 100));
  }
}

void main() {
  testWidgets('with large text the state word goes under the name', (t) async {
    const asking = '01JD3Q8Z9X4K2M7N5P6R8S0T7C';
    Store store() => chats()
      ..apply(
        msg(
          changes('Global', 21, [
            {
              'Session': sessionJson(
                id: asking,
                rev: 14,
                status: 'Blocked',
                attention: 'Blocked',
                label: 'winter market stalls',
              ),
            },
          ]),
        ),
      );
    final under = find.byKey(const ValueKey('menu-under-stall plan'));
    addTearDown(t.view.reset);
    addTearDown(t.platformDispatcher.clearAllTestValues);
    t.view
      ..devicePixelRatio = 1
      ..physicalSize = const Size(393, 852);

    await show(t, store());
    // there is room: the word stands beside the name
    expect(under, findsNothing);
    expect(
      t.getCenter(find.text('working')).dy,
      closeTo(t.getCenter(find.text('stall plan')).dy, 2),
    );
    await t.pumpWidget(const SizedBox());

    // as wide as the menu is on a small phone, at the largest text
    t.view.physicalSize = const Size(269, 568);
    t.platformDispatcher.textScaleFactorTestValue = 2.0;
    await show(t, store());
    expect(under, findsOneWidget);
    expect(t.widget<Text>(under).data, 'working', reason: 'still a word');
    expect(
      t.getTopLeft(under).dy,
      greaterThanOrEqualTo(t.getBottomLeft(find.text('stall plan')).dy),
    );
    // the name has the whole line now
    expect(
      t.getSize(find.text('stall plan')).width,
      greaterThan(t.getSize(under).width),
    );
    // and `asks` the same way, under its name
    expect(
      t
          .widget<Text>(
            find.byKey(const ValueKey('menu-under-winter market stalls')),
          )
          .data,
      'asks',
    );
    await t.pumpWidget(const SizedBox());
  });

  testWidgets('the managers, then the chats that are nobody\'s own seat', (
    t,
  ) async {
    await show(t, chats());
    expect(find.byKey(const ValueKey('menu-desk')), findsOneWidget);
    expect(find.byKey(const ValueKey('menu-chat-$finished')), findsOneWidget);
    expect(find.byKey(const ValueKey('menu-chat-$busy')), findsOneWidget);
    expect(
      find.byKey(const ValueKey('menu-chat-$sid')),
      findsNothing,
      reason: "Desk's own chat is Desk's line",
    );
    await t.pumpWidget(const SizedBox());
  });

  testWidgets(
    'a held manager with a finished chat offers OK; it is said once',
    (t) async {
      final store = chats();
      await show(t, store);
      await t.longPress(find.byKey(const ValueKey('menu-desk')));
      await settle(t);
      await t.tap(find.text('OK'));
      await settle(t);
      final out = store.outbox.single;
      expect((out.sid, out.text), (sid, 'ok'));
      expect(find.text('OK'), findsNothing, reason: 'no second tap to make');
      await t.pumpWidget(const SizedBox());
    },
  );

  testWidgets('a manager whose chat is not finished offers nothing on a hold', (
    t,
  ) async {
    final store = chats(desk: 'None');
    await show(t, store);
    await t.longPress(find.byKey(const ValueKey('menu-desk')));
    await settle(t);
    expect(find.text('OK'), findsNothing);
    expect(store.outbox, isEmpty);
    await t.pumpWidget(const SizedBox());
  });

  testWidgets(
    'a long press on a finished chat has OK first; others have none',
    (t) async {
      final store = chats();
      await show(t, store);
      await hold(t, find.byKey(const ValueKey('menu-chat-$busy')));
      expect(find.text('Rename'), findsOneWidget);
      expect(find.text('OK'), findsNothing);
      await t.tapAt(const Offset(5, 5));
      await settle(t);

      await hold(t, find.byKey(const ValueKey('menu-chat-$finished')));
      await t.tap(find.text('OK'));
      await settle(t);
      final out = store.outbox.single;
      expect((out.sid, out.text), (finished, 'ok'));
      await t.pumpWidget(const SizedBox());
    },
  );

  testWidgets('OK looks again at the press, and goes once', (t) async {
    final store = chats();
    await show(t, store);

    // the menu is open on a finished chat; before the tap it starts asking
    await hold(t, find.byKey(const ValueKey('menu-chat-$finished')));
    expect(find.text('OK'), findsOneWidget);
    store.apply(
      msg(
        changes('Global', 30, [
          {
            'Session': sessionJson(
              id: finished,
              rev: 20,
              status: 'Blocked',
              label: 'poster quotes',
            ),
          },
        ]),
      ),
    );
    await t.tap(find.text('OK'));
    await settle(t);
    expect(store.outbox, isEmpty, reason: 'it is asking now: no ok into that');

    // Desk's finished chat: two OKs before the box says anything new are one
    for (var i = 0; i < 2; i++) {
      await t.longPress(find.byKey(const ValueKey('menu-desk')));
      await settle(t);
      await t.tap(find.text('OK'));
      await settle(t);
    }
    final out = store.outbox.single;
    expect((out.sid, out.text), (sid, 'ok'));
    await t.pumpWidget(const SizedBox());
  });

  testWidgets('a swipe to the left closes the menu, and never a chat', (
    t,
  ) async {
    SharedPreferences.setMockInitialValues({});
    final prefs = await Prefs.load();
    final store = chats();
    final link = QuietLink();
    final org = deskOrg(link);
    addTearDown(org.dispose);
    await t.pumpWidget(
      Femme(
        store: store,
        link: link,
        prefs: prefs,
        org: org,
        child: CupertinoApp(
          home: Builder(
            builder: (context) => Center(
              child: CupertinoButton(
                onPressed: () => openMenu(context),
                child: const Text('open'),
              ),
            ),
          ),
        ),
      ),
    );
    await t.tap(find.text('open'));
    await settle(t);
    final row = find.byKey(const ValueKey('menu-chat-$finished'));
    expect(row, findsOneWidget);

    await t.fling(row, const Offset(-220, 0), 900);
    await settle(t);
    expect(find.byType(MenuPanel), findsNothing, reason: 'the menu went');
    expect(
      find.textContaining('Close'),
      findsNothing,
      reason: 'no chat asked to',
    );
    expect(store.sessions[finished], isNotNull);
    await t.pumpWidget(const SizedBox());
  });
}
