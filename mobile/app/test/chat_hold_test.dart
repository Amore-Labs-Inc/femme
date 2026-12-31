// What he reads stays where it is while the chat goes on below; at the foot he sees the newest.
import 'dart:convert';

import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/ui/chat/hold.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';

import 'fixtures.dart';
import 'table_live_test.dart' show Open, open;

const lines =
    'one more line of a message, long enough to fill the width of it. ';
const piece =
    'and so the answer goes on, long enough to fill the width of it. ';

/// [n] messages, each a few lines, before the one being written (seq 900).
void talk(Open o, {int from = 0, int n = 30, int rev = 700}) => o.m.store.apply(
  S2C.fromJson(
    jsonDecode(
      jsonEncode(
        changes(
          {'Session': o.chat},
          rev,
          [
            for (var i = from; i < from + n; i++)
              {
                'Item': itemJson(
                  sidV: o.chat,
                  id: 'm$i',
                  seq: 600 + i,
                  rev: rev,
                  status: 'Completed',
                  body: jsonEncode({
                    'text': 'message $i ${lines * (1 + i % 3)}',
                  }),
                ),
              },
          ],
        ),
      ),
    ) as Object,
  ),
);

ScrollPosition position(WidgetTester t) => t
    .state<ScrollableState>(
      find
          .descendant(
            of: find.byType(HeldList),
            matching: find.byType(Scrollable),
          )
          .first,
    )
    .position;

/// Where a message in the middle of the view stands: its number and its upper edge.
(Finder, double) read(WidgetTester t) {
  final view = t.getRect(find.byType(HeldList));
  for (var i = 0; i < 60; i++) {
    final f = find.textContaining('message $i ', findRichText: true);
    if (f.evaluate().isEmpty) continue;
    final y = t.getRect(f.first).top;
    if (y > view.top + 20 && y < view.center.dy) return (f.first, y);
  }
  throw StateError('no message in view');
}

Future<void> end(WidgetTester t) async {
  await t.pumpWidget(const SizedBox());
  await t.pump(const Duration(seconds: 3));
}

void main() {
  Future<Open> chat(WidgetTester t) async {
    final o = await open(t);
    talk(o);
    o.row(900, 'InProgress', null);
    await o.settle();
    return o;
  }

  void write(Open o, int i) =>
      o.m.store.apply(Delta(o.chat, 'said', i * piece.length, piece));

  for (final up in const [60.0, 260.0, 1500.0]) {
    testWidgets('$up up: nothing moves while an answer is written, done, and '
        'the next comes', (t) async {
      final o = await chat(t);
      position(t).jumpTo(up);
      await o.settle();
      final (words, y) = read(t);
      void still(String when) =>
          expect(t.getRect(words).top, closeTo(y, .5), reason: when);
      for (var i = 0; i < 20; i++) {
        write(o, i);
        await t.pump();
        still('piece $i, in the very next frame');
      }
      o.row(901, 'Completed', piece * 25);
      await t.pump();
      still('done');
      await o.settle();
      still('and after it');
      talk(o, from: 310, n: 3, rev: 902);
      await t.pump();
      still('three more');
      await o.settle();
      still('and after them');
      expect(find.text('↓ new'), findsOneWidget);
      await end(t);
    });
  }

  testWidgets('he reads the answer itself while it is written', (t) async {
    final o = await chat(t);
    for (var i = 0; i < 40; i++) {
      write(o, i);
    }
    await o.settle();
    position(t).jumpTo(120);
    await o.settle();
    final words = find.textContaining('and so the answer', findRichText: true);
    final y = t.getRect(words.last).top;
    for (var i = 40; i < 60; i++) {
      write(o, i);
      await t.pump();
      expect(t.getRect(words.last).top, closeTo(y, .5), reason: 'piece $i');
    }
    expect(find.text('↓'), findsOneWidget);
    await end(t);
  });

  for (final up in const [0.0, 25.0]) {
    testWidgets('$up up counts as the foot: the newest stays in view', (
      t,
    ) async {
      final o = await chat(t);
      write(o, 0);
      await o.settle();
      position(t).jumpTo(up);
      await o.settle();
      final words = find.textContaining(
        'and so the answer',
        findRichText: true,
      );
      final low = t.getRect(words.last).bottom;
      for (var i = 1; i < 12; i++) {
        write(o, i);
        await t.pump();
        expect(t.getRect(words.last).bottom, closeTo(low, .5));
      }
      expect(position(t).pixels, up);
      expect(find.text('↓'), findsNothing);
      await end(t);
    });
  }

  testWidgets('what he sends brings him to the end', (t) async {
    final o = await chat(t);
    position(t).jumpTo(700);
    await o.settle();
    o.m.store.send(o.chat, 'and the last thing').ignore();
    await o.settle();
    expect(position(t).pixels, 0);
    expect(
      find.textContaining('and the last thing', findRichText: true),
      findsWidgets,
    );
    await end(t);
  });

  testWidgets('back after a while: forty new ones below, the place is held', (
    t,
  ) async {
    final o = await chat(t);
    position(t).jumpTo(1500);
    await o.settle();
    final (words, y) = read(t);
    talk(o, from: 310, n: 40, rev: 903);
    await t.pump();
    expect(t.getRect(words).top, closeTo(y, .5));
    await o.settle();
    expect(t.getRect(words).top, closeTo(y, .5));
    // and the way down is whole: every one of them, in order, to the last
    var next = 310;
    for (var i = 0; i < 200 && position(t).pixels > 0; i++) {
      position(t).jumpTo((position(t).pixels - 200).clamp(0, 1e6));
      await t.pump();
      while (next < 350 &&
          find
              .textContaining('message $next ', findRichText: true)
              .evaluate()
              .isNotEmpty) {
        next++;
      }
    }
    expect(next, 350);
    expect(position(t).pixels, 0);
    await end(t);
  });

  testWidgets('older messages above do not move it', (t) async {
    final o = await chat(t);
    position(t).jumpTo(900);
    await o.settle();
    final (words, y) = read(t);
    talk(o, from: -80, n: 40, rev: 903);
    await t.pump();
    expect(t.getRect(words).top, closeTo(y, .5));
    await o.settle();
    expect(t.getRect(words).top, closeTo(y, .5));
    await end(t);
  });

  testWidgets('older messages come above while an answer grows below', (
    t,
  ) async {
    final o = await chat(t);
    position(t).jumpTo(900);
    await o.settle();
    final (words, y) = read(t);
    for (var i = 0; i < 12; i++) {
      write(o, i);
      talk(o, from: -10 - 10 * i, n: 10, rev: 910 + i);
      await t.pump();
      expect(t.getRect(words).top, closeTo(y, .5), reason: 'round $i');
    }
    await end(t);
  });

  testWidgets('the arrow goes to the foot also while the answer grows', (
    t,
  ) async {
    final o = await chat(t);
    position(t).jumpTo(1500);
    await o.settle();
    await t.tap(find.text('↓'));
    for (var i = 0; i < 30; i++) {
      write(o, i);
      await t.pump(const Duration(milliseconds: 16));
    }
    await o.settle();
    expect(position(t).pixels, 0);
    expect(find.text('↓'), findsNothing);
    // and it goes along with the text again
    final words = find.textContaining('and so the answer', findRichText: true);
    final low = t.getRect(words.last).bottom;
    write(o, 30);
    await t.pump();
    expect(t.getRect(words.last).bottom, closeTo(low, .5));
    await end(t);
  });

  testWidgets('a finger stops the way to the foot', (t) async {
    final o = await chat(t);
    position(t).jumpTo(1500);
    await o.settle();
    await t.tap(find.text('↓'));
    await t.pump();
    await t.pump(const Duration(milliseconds: 40));
    final finger = await t.startGesture(t.getCenter(find.byType(HeldList)));
    await t.pump();
    final at = position(t).pixels;
    expect(at, greaterThan(200));
    await t.pump(const Duration(milliseconds: 600));
    await finger.up();
    await o.settle();
    expect(position(t).pixels, closeTo(at, 1));
    await end(t);
  });

  testWidgets('a row over the view changes its height: what he reads stays', (
    t,
  ) async {
    final o = await chat(t);
    position(t).jumpTo(700);
    await o.settle();
    final (words, y) = read(t);
    final first = int.parse(
      RegExp(r'message (\d+) ')
          .firstMatch(t.widget<RichText>(words).text.toPlainText())!
          .group(1)!,
    );
    // the ones over it, one after the other, as a fold or a picture does
    for (var k = 1; k <= 4; k++) {
      talk(o, from: first - k, n: 1, rev: 930 + k);
      o.m.store.apply(
        S2C.fromJson(
          jsonDecode(
            jsonEncode(
              changes(
                {'Session': o.chat},
                940 + k,
                [
                  {
                    'Item': itemJson(
                      sidV: o.chat,
                      id: 'm${first - k}',
                      seq: 600 + first - k,
                      rev: 940 + k,
                      status: 'Completed',
                      body: jsonEncode({'text': 'message longer ${lines * 9}'}),
                    ),
                  },
                ],
              ),
            ),
          ) as Object,
        ),
      );
      write(o, k - 1);
      await t.pump();
      expect(
        t.getRect(words).top,
        closeTo(y, .5),
        reason: 'the ${k}th over it',
      );
    }
    await end(t);
  });

  testWidgets('under the finger the text goes with the finger only', (t) async {
    final o = await chat(t);
    position(t).jumpTo(200);
    await o.settle();
    final (words, _) = read(t);
    final finger = await t.startGesture(t.getCenter(find.byType(HeldList)));
    // past where a drag begins
    for (var i = 0; i < 6; i++) {
      await finger.moveBy(const Offset(0, 10));
      await t.pump();
    }
    var y = t.getRect(words).top;
    for (var i = 0; i < 12; i++) {
      write(o, i);
      await finger.moveBy(const Offset(0, 6));
      await t.pump();
      expect(t.getRect(words).top, closeTo(y + 6, .5), reason: 'piece $i');
      y += 6;
    }
    await finger.up();
    await o.settle();
    await end(t);
  });

  testWidgets('a flick back to the foot arrives there while it is written', (
    t,
  ) async {
    final o = await chat(t);
    position(t).jumpTo(1200);
    await o.settle();
    await t.fling(find.byType(HeldList), const Offset(0, -300), 6000);
    for (var i = 0; i < 60; i++) {
      final at = {
        for (var n = 0; n < 30; n++)
          if (find.textContaining('message $n ', findRichText: true)
              case final f when f.evaluate().isNotEmpty)
            f: t.getRect(f.first).top,
      };
      if (i % 6 == 0) write(o, i ~/ 6);
      await t.pump(const Duration(milliseconds: 16));
      // at the foot the phone's rubber band swings back
      if (position(t).pixels < 0) break;
      // the text only ever goes the way of the flick
      for (final MapEntry(key: f, value: y) in at.entries) {
        if (f.evaluate().isEmpty) continue;
        expect(t.getRect(f.first).top, lessThan(y + .5), reason: 'piece $i');
      }
    }
    await t.pump(const Duration(seconds: 2));
    expect(position(t).pixels, lessThanOrEqualTo(footReach));
    expect(t.takeException(), isNull);
    await end(t);
  });
}
