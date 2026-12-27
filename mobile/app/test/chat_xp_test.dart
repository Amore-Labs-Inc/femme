import 'package:femme_mobile/net/models.dart' hide Row;
import 'package:femme_mobile/ui/chat/strips.dart';
import 'package:femme_mobile/ui/theme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';

Widget _bar(Context c) => CupertinoApp(
  theme: femmeTheme(Brightness.light),
  home: CupertinoPageScaffold(child: Center(child: XpBar(c))),
);

Widget _line(Context? c, {VoidCallback? onTap}) => CupertinoApp(
  theme: femmeTheme(Brightness.light),
  home: CupertinoPageScaffold(
    child: Center(child: ContextLine(c, onTap: onTap ?? () {})),
  ),
);

void main() {
  group('the line over the message box', () {
    final line = find.byKey(const ValueKey('context-line'));

    testWidgets('says nothing while there is room, or nothing is known', (
      t,
    ) async {
      for (final c in [
        null,
        const Context(used: 4300, window: 0),
        const Context(used: 100, window: 1000),
        const Context(used: 790, window: 1000),
      ]) {
        await t.pumpWidget(_line(c));
        expect(line, findsNothing, reason: '${c?.used}/${c?.window}');
      }
    });

    testWidgets('from four fifths: quiet words, red from nine tenths', (
      t,
    ) async {
      var taps = 0;
      await t.pumpWidget(
        _line(const Context(used: 840, window: 1000), onTap: () => taps++),
      );
      final words = find.text('context 84 % full');
      expect(words, findsOneWidget);
      expect(t.widget<Text>(words).style!.color, isNot(FemmeColors.bad));
      expect(t.getSize(line).height, greaterThanOrEqualTo(44));
      await t.tap(line);
      expect(taps, 1);

      // measured against where the agent compacts, once it said
      await t.pumpWidget(
        _line(const Context(used: 46000, window: 200000, compactAt: 50000)),
      );
      final red = find.text('context 92 % full');
      expect(t.widget<Text>(red).style!.color, FemmeColors.bad);
    });
  });

  test("the tap card carries the desktop's numbers", () {
    expect(xpRows(const Context(used: 10328, window: 12900, compactions: 2)), [
      ('current context', '10,328 / 12,900'),
      ('level progress', '80.1%'),
      ('room left', '2,572'),
      ('level', '3 (2 compactions)'),
    ]);
    final unknown = xpRows(const Context(used: 4300, window: 0));
    expect(unknown.map((r) => r.$2), [
      '4,300 / ?',
      '?',
      '?',
      '1 (never compacted)',
    ]);
    expect(
      xpRows(const Context(used: 1, window: 2, compactions: 1))[3].$2,
      '2 (1 compaction)',
    );
    // once the agent says where it compacts, progress and room are measured against that
    expect(
      xpRows(const Context(used: 25000, window: 200000, compactAt: 50000)),
      [
        ('current context', '25,000 / 200,000'),
        ('compacts at', '50,000'),
        ('level progress', '50.0%'),
        ('room left', '25,000'),
        ('level', '1 (never compacted)'),
      ],
    );
  });

  testWidgets('five segments: four notches', (tester) async {
    await tester.pumpWidget(_bar(const Context(used: 50, window: 100)));
    for (var i = 1; i < 5; i++) {
      expect(find.byKey(ValueKey('xp-notch-$i')), findsOneWidget);
    }
    expect(find.byKey(const ValueKey('xp-notch-5')), findsNothing);
  });

  testWidgets(
    'a compaction seen on screen rings once; opening at a level does not',
    (tester) async {
      final ring = find.byKey(const ValueKey('xp-ring'));
      await tester.pumpWidget(
        _bar(const Context(used: 90, window: 100, compactions: 2)),
      );
      expect(ring, findsNothing);
      await tester.pumpWidget(
        _bar(const Context(used: 5, window: 100, compactions: 3)),
      );
      await tester.pump(const Duration(milliseconds: 100));
      expect(ring, findsOneWidget);
      expect(find.text('L4'), findsOneWidget);
      await tester.pump(const Duration(milliseconds: 700));
      expect(ring, findsNothing);
      // more context, same level: no ring
      await tester.pumpWidget(
        _bar(const Context(used: 50, window: 100, compactions: 3)),
      );
      await tester.pump(const Duration(milliseconds: 100));
      expect(ring, findsNothing);
    },
  );
}
