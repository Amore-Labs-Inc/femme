// The time under the end of an answer: once per turn, when it was finished, and nothing where the box
// does not know it.
import 'dart:convert';

import 'package:femme_mobile/net/models.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/ui/chat/hold.dart';
import 'package:femme_mobile/ui/chat/strips.dart';
import 'package:femme_mobile/ui/chat/turns.dart';
import 'package:femme_mobile/ui/chat/when.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import 'chat_items.dart';
import 'fixtures.dart' show changes, itemJson, sessionJson;
import 'table_live_test.dart' show Open, open;

List<Entry> lay(List<Item> items) => layout(items, body: (i) => i.bodyJson);

List<String> kinds(List<Item> items) => [
  for (final e in lay(items))
    switch (e) {
      AnswerTimeEntry(:final end) => 'time ${end.ts}',
      ItemEntry(:final item) => item.itemId,
      _ => '$e'.split("'")[1].replaceAll('Entry', ''),
    },
];

Item user(int ts, [String id = 'u']) =>
    it(id, ItemKind.userMessage, body: {'text': 'go'}, ts: ts);
Item said(int ts, [String id = 'a']) =>
    it(id, ItemKind.assistantMessage, body: {'text': 'so'}, ts: ts);
Item over(int ts, {Object stop = 'EndTurn', int? took, String id = 'e'}) =>
    it(id, ItemKind.turnEnd, body: {'stop': stop, 'duration_ms': took}, ts: ts);

void main() {
  group('where it stands', () {
    test('once, at the end, with the time the turn ended', () {
      expect(
        kinds([
          user(1000),
          said(3000, 'a1'),
          call('t', 'Bash', {'command': 'ls'}),
          said(6000, 'a2'),
          over(9000, took: 8000),
        ]),
        ['u', 'a1', 'Fold', 'a2', 'time 9000'],
      );
    });

    test('nothing while it is being written', () {
      expect(kinds([user(1000), said(3000)]), ['u', 'a']);
    });

    test('stopped and failed turns have it, below the word for it', () {
      for (final stop in [
        'Interrupted',
        {'Error': 'boom'},
      ]) {
        expect(kinds([user(1000), said(3000), over(9000, stop: stop)]), [
          'u',
          'a',
          'TurnEnd',
          'time 9000',
        ]);
        // not one word came
        expect(kinds([user(1000), over(9000, stop: stop)]), [
          'u',
          'TurnEnd',
          'time 9000',
        ]);
      }
    });

    test('a turn without an answer has none', () {
      expect(kinds([user(1000), over(9000)]), ['u']);
    });

    test('a message he sent meanwhile stays below it', () {
      expect(
        kinds([
          user(1000),
          said(3000),
          user(7000, 'u2'),
          over(9000),
          said(12000, 'a2'),
          over(15000, id: 'e2'),
        ]),
        ['u', 'a', 'time 9000', 'u2', 'a2', 'time 15000'],
      );
    });
  });

  group('a turn read in later was not finished then', () {
    test('all of it in one moment, though the agent worked for 40 s', () {
      expect(kinds([user(9000), said(9001), over(9004, took: 40000)]), [
        'u',
        'a',
      ]);
    });

    test('stopped, and nobody measured it', () {
      expect(kinds([user(9000), said(9001), over(9003, stop: 'Interrupted')]), [
        'u',
        'a',
        'TurnEnd',
      ]);
    });

    test('a quick answer that was seen has its time', () {
      expect(
        kinds([user(9000), said(9900), over(10000, took: 950)]).last,
        'time 10000',
      );
    });

    test('a message read while it worked, then a short answer: seen live', () {
      expect(
        kinds([
          it(
            'r',
            ItemKind.event,
            body: {'read': 'u', 'text': 'read'},
            ts: 9000,
          ),
          said(9300),
          over(9426, took: 2773),
        ]).last,
        'time 9426',
      );
    });

    test('each turn is judged by itself', () {
      expect(
        kinds([
          user(9000),
          said(9001),
          over(9002, took: 40000),
          user(60000, 'u2'),
          said(62000, 'a2'),
          over(70000, took: 9000, id: 'e2'),
        ]),
        ['u', 'a', 'u2', 'a2', 'time 70000'],
      );
    });

    test('of a long turn only the last part is here', () {
      expect(
        kinds([said(500000), over(507000, took: 600000)]).last,
        'time 507000',
      );
    });
  });

  test('the words: today, yesterday, a date, another year', () {
    final now = DateTime(2027, 1, 2, 9, 30);
    String at(DateTime t, {bool h24 = true}) => answeredAt(t, now, h24: h24);
    expect(at(DateTime(2027, 1, 2, 7, 5)), '07:05');
    expect(at(DateTime(2027, 1, 2)), '00:00');
    expect(at(DateTime(2027, 1, 1, 18, 53)), 'yesterday 18:53');
    expect(at(DateTime(2026, 12, 29, 18, 53)), '29 Dec 2026 18:53');
    expect(
      answeredAt(
        DateTime(2026, 12, 29, 18, 53),
        DateTime(2026, 12, 31, 20),
        h24: true,
      ),
      '29 Dec 18:53',
    );
    expect(at(DateTime(2027, 1, 2, 7, 5), h24: false), '7:05 AM');
    expect(at(DateTime(2027, 1, 1, 18, 53), h24: false), 'yesterday 6:53 PM');
  });

  group('in the chat', () {
    var rev = 700;
    void put(Open o, Object scope, List<Object> rows) => o.m.store.apply(
      S2C.fromJson(
        jsonDecode(jsonEncode(changes(scope, ++rev, rows))) as Object,
      ),
    );
    void status(Open o, String s) => put(o, 'Global', [
      {
        'Session': {
          ...sessionJson(id: o.chat, rev: rev + 1, status: s, label: 'Desk'),
          'goal': null,
        },
      },
    ]);
    void item(Open o, String id, int seq, int ts, String kind, Object body) =>
        put(
          o,
          {'Session': o.chat},
          [
            {
              'Item': {
                ...itemJson(
                  sidV: o.chat,
                  id: id,
                  seq: seq,
                  rev: rev + 1,
                  kind: kind,
                  body: jsonEncode(body),
                ),
                'ts': ts,
              },
            },
          ],
        );
    const words = 'the beans want sun in the morning and water at night. ';
    final now = DateTime.now().millisecondsSinceEpoch;

    /// A long answer is there, its turn not over yet.
    Future<Open> writing(WidgetTester t) async {
      final o = await open(t);
      status(o, 'Working');
      item(o, 'ask', 800, now - 9000, 'UserMessage', {
        'text': 'and the beans?',
      });
      item(o, 'last', 801, now - 5000, 'AssistantMessage', {
        'text': words * 40,
      });
      await o.settle();
      return o;
    }

    void ends(Open o) => item(o, 'end', 802, now, 'TurnEnd', {
      'stop': 'EndTurn',
      'duration_ms': 9000,
    });
    final answer = find.textContaining(
      'the beans want sun',
      findRichText: true,
    );
    final time = find.descendant(
      of: find.byType(AnswerTime),
      matching: find.byType(Text),
    );

    testWidgets(
      'at the foot: it takes the working line\'s place, the answer is '
      'never pushed up',
      (t) async {
        final o = await writing(t);
        expect(find.byType(WorkingLine), findsOneWidget);
        final before = find.byType(AnswerTime).evaluate().length;
        final y = t.getRect(answer.last).bottom;
        ends(o);
        await t.pump();
        expect(find.byType(AnswerTime).evaluate().length, before);
        expect(t.getRect(answer.last).bottom, closeTo(y, .5));
        status(o, 'Done');
        await t.pump();
        expect(find.byType(WorkingLine), findsNothing);
        expect(time.last, findsOneWidget);
        expect(
          t.widget<Text>(time.last).data,
          matches(RegExp(r'^\d+:\d\d [AP]M$')),
        );
        expect(t.getRect(answer.last).bottom, greaterThanOrEqualTo(y - .5));
        // on the answer's side, right below it
        expect(t.getRect(time.last).left, t.getRect(answer.last).left);
        expect(
          t.getRect(time.last).top - t.getRect(answer.last).bottom,
          inInclusiveRange(0, 14),
        );
        expect(find.text('↓ new'), findsNothing);
        await t.pumpWidget(const SizedBox());
        await t.pump(const Duration(seconds: 3));
      },
    );

    testWidgets('scrolled up: nothing he reads moves, and it is no news', (
      t,
    ) async {
      final o = await writing(t);
      t
          .state<ScrollableState>(
            find
                .descendant(
                  of: find.byType(HeldList),
                  matching: find.byType(Scrollable),
                )
                .first,
          )
          .position
          .jumpTo(200);
      await o.settle();
      final y = t.getRect(answer.last).top;
      ends(o);
      status(o, 'Done');
      await t.pump();
      expect(t.getRect(answer.last).top, closeTo(y, .5));
      await o.settle();
      expect(t.getRect(answer.last).top, closeTo(y, .5));
      expect(find.text('↓ new'), findsNothing);
      await t.pumpWidget(const SizedBox());
      await t.pump(const Duration(seconds: 3));
    });

    testWidgets('a phone set to 24 hours; a copy takes the words alone', (
      t,
    ) async {
      t.platformDispatcher.alwaysUse24HourFormatTestValue = true;
      addTearDown(t.platformDispatcher.clearAlwaysUse24HourTestValue);
      String? copied;
      t.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        SystemChannels.platform,
        (c) async {
          if (c.method == 'Clipboard.setData') {
            copied = (c.arguments as Map)['text'] as String;
          }
          return null;
        },
      );
      final o = await writing(t);
      ends(o);
      status(o, 'Done');
      await o.settle();
      expect(t.widget<Text>(time.last).data, matches(RegExp(r'^\d\d:\d\d$')));
      await t.longPressAt(
        t.getRect(answer.last).bottomCenter - const Offset(0, 40),
      );
      await o.settle();
      await t.tap(
        find.textContaining(RegExp('^copy', caseSensitive: false)).last,
      );
      await o.settle();
      expect(copied, (words * 40).trim());
      await t.pumpWidget(const SizedBox());
      await t.pump(const Duration(seconds: 3));
    });
  });
}
