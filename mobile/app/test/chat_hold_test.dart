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
