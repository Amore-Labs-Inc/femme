import 'package:femme_mobile/ui/chat/markdown.dart';
import 'package:femme_mobile/ui/table/data.dart';
import 'package:femme_mobile/ui/table/in_chat.dart';
import 'package:femme_mobile/ui/table/page.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

const small = '| Name | Pages |\n|:--|--:|\n| Atlas | 12 |\n| Birds | 7 |';

/// Four columns with long cells, code and a link: wider than a phone.
const wide =
    '| Dataset | Real device signals | Stimulus / Task | Access & License |\n'
    '|---|---|---|---|\n'
    '| **Opendatabase** (e.g. **LAKES**) | High-density **recordings** (common format) '
    '| Naturalistic multimedia presentation | Instant download (`example.org/some/long/address/of/it`), '
    '**Public Domain** |\n'
    '| Rivers | Simultaneous measurements | Reading | [the page](https://example.org/a) |';

String many(int columns, int rows) => [
  '| ${[for (var c = 0; c < columns; c++) 'Col $c'].join(' | ')} |',
  '|${'---|' * columns}',
  for (var r = 0; r < rows; r++)
    '| ${[for (var c = 0; c < columns; c++) 'r$r c$c'].join(' | ')} |',
].join('\n');

void main() {
  Future<void> show(
    WidgetTester t,
    String text, {
    bool streaming = false,
    double width = 390,
    double large = 1,
  }) async {
    t.view.physicalSize = Size(width, 844);
    t.view.devicePixelRatio = 1;
    addTearDown(t.view.reset);
    await t.pumpWidget(
      CupertinoApp(
        builder: (context, child) => MediaQuery(
          data: MediaQuery.of(context)
              .copyWith(textScaler: TextScaler.linear(large)),
          child: child!,
        ),
        home: CupertinoPageScaffold(
          child: SingleChildScrollView(
            padding: const EdgeInsets.symmetric(horizontal: 24),
            child: Md(text, streaming: streaming),
          ),
        ),
      ),
    );
    await t.pump();
  }

  /// Every word of letters stands on one line of its cell.
  void expectWholeWords(WidgetTester t) {
    for (final p in t.renderObjectList<RenderParagraph>(
      find.byType(RichText),
    )) {
      final text = p.text.toPlainText();
      for (final w in RegExp(r'\p{L}{2,}', unicode: true).allMatches(text)) {
        final word = w[0]!;
        // an address may break
        final around = text.substring(
          text.lastIndexOf(' ', w.start) + 1,
          text.contains(' ', w.end) ? text.indexOf(' ', w.end) : text.length,
        );
        if (around.contains('/')) continue;
        final boxes = p.getBoxesForSelection(
          TextSelection(baseOffset: w.start, extentOffset: w.end),
        );
        expect(
          {for (final b in boxes) b.top.round()}.length,
          1,
          reason: '"$word" is broken in "$text"',
        );
      }
    }
  }

  Finder sideways() => find.descendant(
    of: find.byType(ChatTable),
    matching: find.byWidgetPredicate(
      (w) => w is SingleChildScrollView && w.scrollDirection == Axis.horizontal,
    ),
  );

  testWidgets('an answer with a table draws at every letter of it', (t) async {
    t.view
      ..devicePixelRatio = 1
      ..physicalSize = const Size(393, 1600);
    addTearDown(t.view.reset);
    const text =
        'Two of them:\n\n| A | B |\n| --- | :-: |\n| c | `d` |\n\nThen this.';
    for (var n = 1; n <= text.length; n++) {
      await t.pumpWidget(
        CupertinoApp(
          home: SingleChildScrollView(
            child: Md(text.substring(0, n), streaming: n < text.length),
          ),
        ),
      );
      expect(t.takeException(), isNull, reason: text.substring(0, n));
    }
    expect(find.byType(ChatTable), findsOne);
  });

  testWidgets('code stands on the line of the words beside it', (t) async {
    await t.pumpWidget(
      const CupertinoApp(
        home: Md('| a | b |\n| --- | --- |\n| word | `code` |'),
      ),
    );
    double line(String w) {
      final p = t.renderObject<RenderParagraph>(
        find.text(w, findRichText: true),
      );
      return p.localToGlobal(Offset.zero).dy +
          p.getDryBaseline(p.constraints, TextBaseline.alphabetic)!;
    }

    expect(line('code'), closeTo(line('word'), 0.6));
  });

  testWidgets('a table whose lines do not fit together is plain words', (
    t,
  ) async {
    for (final bad in ['| A | B |\n| --- |', '| A |\n| --- | --- |\n| c |']) {
      await t.pumpWidget(CupertinoApp(home: Md('Look:\n\n$bad\n\nEnd.')));
      expect(t.takeException(), isNull);
      expect(find.byType(ChatTable), findsNothing);
      expect(find.textContaining('| A', findRichText: true), findsOne);
    }
  });

  testWidgets('a small table stands as wide as its words', (t) async {
    await show(t, small);
    expect(sideways(), findsNothing);
    expect(find.textContaining('columns'), findsNothing);
    final name = t.getTopLeft(find.text('Atlas'));
    expect(name.dx, 24);
    expect(t.getTopLeft(find.text('Pages')).dx, lessThan(160));
    // the numbers' column is set right
    expect(
      t.getTopRight(find.text('12')).dx,
      moreOrLessEquals(t.getTopRight(find.text('Pages')).dx, epsilon: 2),
    );
  });

  for (final (width, large) in [(320.0, 1.0), (390.0, 1.0), (320.0, 2.0)]) {
    testWidgets('no word is broken at $width, text x$large', (t) async {
      await show(t, wide, width: width, large: large);
      expectWholeWords(t);
      expect(t.takeException(), isNull);
      await show(t, many(12, 4), width: width, large: large);
      expect(sideways(), findsOneWidget);
      expectWholeWords(t);
    });
  }

  testWidgets('a wide one scrolls by itself, words at the top', (t) async {
    await show(t, many(8, 3));
    final cell = find.text('r0 c0');
    final was = t.getTopLeft(cell).dx;
    await t.drag(sideways(), const Offset(-120, 0));
    await t.pump();
    expect(t.getTopLeft(cell).dx, lessThan(was - 80));
    await show(t, wide);
    final tops = [
      for (final w in ['Rivers', 'Reading']) t.getTopLeft(find.text(w)).dy,
    ];
    expect(tops.first, tops.last);
  });

  testWidgets('long cells wrap before the table scrolls', (t) async {
    await show(
      t,
      '| What | Why |\n|---|---|\n| short | ${'some long words ' * 12} |',
    );
    expect(sideways(), findsNothing);
    expect(
      t.getBottomRight(find.byType(ChatTable)).dx,
      lessThanOrEqualTo(390 - 24),
    );
  });

  testWidgets('while it is written the columns stay where they are', (t) async {
    final table = '$wide\n\nAnd that is all.';
    final start = wide.indexOf('| **Open') + 3;
    double? second;
    var moves = 0;
    var scrolled = false;
    for (var n = start; n <= table.length; n++) {
      await show(t, table.substring(0, n), streaming: true);
      expect(t.takeException(), isNull);
      final x = t.getTopLeft(find.text('Stimulus / Task')).dx;
      if (second != null && (x - second).abs() > 0.5) moves++;
      second = x;
      final scrolls = sideways().evaluate().isNotEmpty;
      expect(scrolled && !scrolls, isFalse, reason: 'it stopped scrolling');
      scrolled = scrolls;
    }
    // two rows, and the head: a word that must fit may move it too
    expect(moves, lessThan(9));
  });

  testWidgets('what was scrolled to stays while more is written', (t) async {
    final text = many(8, 6);
    await show(t, text.substring(0, text.length - 60), streaming: true);
    await t.drag(sideways(), const Offset(-150, 0));
    await t.pumpAndSettle();
    final x = t.getTopLeft(find.text('Col 3')).dx;
    await show(t, text, streaming: true);
    expect(t.getTopLeft(find.text('Col 3')).dx, x);
  });

  testWidgets('of 200 rows thirty stand in the message', (t) async {
    await show(t, many(3, 200));
    expect(find.text('r29 c0'), findsOneWidget);
    expect(find.text('r30 c0'), findsNothing);
    expect(find.textContaining('All 200 rows'), findsOneWidget);
  });

  testWidgets('a link in a cell opens the link, not the table', (t) async {
    final opened = <MethodCall>[];
    t.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      const MethodChannel('plugins.flutter.io/url_launcher'),
      (c) async {
        opened.add(c);
        return true;
      },
    );
    await show(t, '| a |\n|---|\n| [the page](https://example.org/a) |');
    await t.tap(find.text('the page'));
    await t.pumpAndSettle();
    expect(find.byType(TablePage), findsNothing);
  });

  group('its own page', () {
    TableSheetState sheet(WidgetTester t) => t.state(find.byType(TableSheet));

    Future<void> open(WidgetTester t, String text) async {
      await show(t, text);
      await t.tapAt(
        t.getTopLeft(find.byType(ChatTable)) + const Offset(20, 20),
      );
      await t.pumpAndSettle();
      expect(find.byType(TablePage), findsOneWidget);
    }

    testWidgets('head and first column stay, both ways', (t) async {
      await open(t, many(12, 200));
      final page = find.byType(TablePage);
      Finder on(String s) => find.descendant(of: page, matching: find.text(s));
      final (head, first) = (on('Col 0'), on('r5 c0'));
      final (h, f) = (t.getTopLeft(head), t.getTopLeft(first));
      await t.drag(page, const Offset(0, -60));
      await t.pumpAndSettle();
      expect(t.getTopLeft(head), h);
      expect(t.getTopLeft(first).dy, lessThan(f.dy - 30));
      final dy = t.getTopLeft(first).dy;
      await t.drag(page, const Offset(-200, 0));
      await t.pumpAndSettle();
      expect(t.getTopLeft(first), Offset(f.dx, dy));
      expect(t.getTopLeft(on('Col 1')).dx, lessThan(0));
      // only what is seen is built
      expect(on('r150 c0'), findsNothing);
      await t.fling(page, const Offset(0, -600), 9000);
      await t.pumpAndSettle();
      await t.drag(page, const Offset(0, -20000));
      await t.pumpAndSettle();
      expect(on('r199 c0'), findsOneWidget);
      expect(t.getTopLeft(head).dy, h.dy);
      expect(t.takeException(), isNull);
    });

    testWidgets('two fingers make it larger, where they are', (t) async {
      await open(t, many(12, 60));
      final at = t.getCenter(find.byType(TableSheet));
      final before =
          (at - t.getTopLeft(find.byType(TableSheet)) - sheet(t).at) /
          sheet(t).scale;
      final a = await t.startGesture(at - const Offset(40, 0), pointer: 7);
      final b = await t.startGesture(at + const Offset(40, 0), pointer: 8);
      for (var i = 0; i < 8; i++) {
        await a.moveBy(const Offset(-10, 0));
        await b.moveBy(const Offset(10, 0));
        await t.pump();
      }
      await a.up();
      await b.up();
      await t.pumpAndSettle();
      expect(sheet(t).scale, greaterThan(1.8));
      final after =
          (at - t.getTopLeft(find.byType(TableSheet)) - sheet(t).at) /
          sheet(t).scale;
      expect((after - before).distance, lessThan(30));
      expect(t.takeException(), isNull);
    });

    testWidgets('X closes it, and so does pulling it down', (t) async {
      await open(t, many(3, 60));
      await t.tap(find.byKey(const ValueKey('table-close')));
      await t.pumpAndSettle();
      expect(find.byType(TablePage), findsNothing);

      await open(t, many(3, 60));
      await t.timedDrag(
        find.byType(TableSheet),
        const Offset(0, 40),
        const Duration(milliseconds: 600),
      );
      await t.pumpAndSettle();
      expect(find.byType(TablePage), findsOneWidget, reason: 'a little is not');
      await t.drag(find.byType(TableSheet), const Offset(0, 300));
      await t.pumpAndSettle();
      expect(find.byType(TablePage), findsNothing);

      // from further down the same drag only scrolls
      await open(t, many(3, 60));
      await t.drag(find.byType(TableSheet), const Offset(0, -500));
      await t.pumpAndSettle();
      await t.drag(find.byType(TableSheet), const Offset(0, 300));
      await t.pumpAndSettle();
      expect(find.byType(TablePage), findsOneWidget);
    });

    testWidgets('words can be selected and copied, and all of it', (t) async {
      final clip = <String>[];
      t.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        SystemChannels.platform,
        (c) async {
          if (c.method == 'Clipboard.setData') {
            clip.add((c.arguments as Map)['text'] as String);
          }
          return null;
        },
      );
      await open(t, small);
      await t.longPress(
        find.descendant(
          of: find.byType(TablePage),
          matching: find.text('Birds'),
        ),
      );
      await t.pumpAndSettle();
      await t.tap(find.text('Copy').last);
      await t.pumpAndSettle();
      await t.tap(find.byKey(const ValueKey('table-copy')));
      await t.pumpAndSettle();
      expect(clip, ['Birds', small]);
      expect(find.text('Copied'), findsOneWidget);
    });

    testWidgets('turned, it fits itself to the new room', (t) async {
      await open(t, wide);
      t.view.physicalSize = const Size(844, 390);
      await t.pumpAndSettle();
      expect(t.takeException(), isNull);
      expectWholeWords(t);
    });
  });

  test('a column that would take three lines gets more room', () {
    List<double> of(double room) => columnWidths(
      const [(natural: 150, least: 60), (natural: 480, least: 90)],
      room,
      easy: 110,
      most: 200,
      scrolls: true,
    ).widths;
    expect(of(340)[1], closeTo(264, 1));
    // but never more than is seen at once
    expect(of(250)[1], closeTo(230, 1));
  });

  test('the edge of the room cuts into a column of a table that scrolls', () {
    // the second would end 22 points before the edge, or 8 behind it
    for (final first in [90.0, 120.0]) {
      final fit = columnWidths(
        [
          (natural: first, least: 60),
          (natural: 300, least: 120),
          (natural: 90, least: 90),
          (natural: 300, least: 80),
        ],
        328 - cellSide * 2 * 3,
        easy: 110,
        most: 200,
      );
      expect(fit.scrolls, isTrue);
      expect(fit.widths.last, 200);
      final third = fit.widths[0] + fit.widths[1] + cellSide * 2 * 2;
      expect(328 - third, greaterThanOrEqualTo(40));
      expect(fit.widths[0], greaterThanOrEqualTo(60));
      expect(fit.widths[1], greaterThanOrEqualTo(120));
    }
  });

  test('a cell with a line break, a rest without cells', () {
    final t = TableText.of('| a | b |\n|---|---|\n| one<br>two |')!;
    expect([t.rows.single.length, t.rows.single[1]], [2, isEmpty]);
  });
}
