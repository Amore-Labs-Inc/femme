import 'package:femme_mobile/ui/box/prs.dart';
import 'package:femme_mobile/ui/theme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  testWidgets('status tags are capsules without a border: a green tint for '
      'in use, the grey fill for disabled', (t) async {
    await t.pumpWidget(
      const CupertinoApp(
        home: Column(
          children: [
            StatusChip('in use', FemmeColors.work),
            StatusChip('disabled', FemmeColors.done, faint: true),
          ],
        ),
      ),
    );
    BoxDecoration deco(String label) =>
        t
                .widget<Container>(
                  find.ancestor(
                    of: find.text(label),
                    matching: find.byType(Container),
                  ),
                )
                .decoration!
            as BoxDecoration;

    for (final label in ['in use', 'disabled']) {
      final d = deco(label);
      expect(d.border, isNull);
      expect(d.borderRadius, const BorderRadius.all(Radius.circular(999)));
      expect(t.widget<Text>(find.text(label)).style!.fontSize, 13);
    }
    expect(deco('in use').color, FemmeColors.work.withValues(alpha: 0.16));
    expect(
      deco('disabled').color,
      CupertinoColors.tertiarySystemFill.resolveFrom(
        t.element(find.text('disabled')),
      ),
    );
  });

  // a tint is a ground of its own: the mark's colour over the block a row lies in
  for (final b in Brightness.values) {
    testWidgets('the words of a tinted tag can be read (${b.name})', (t) async {
      const marks = {
        'in use': FemmeColors.work,
        'merging': FemmeColors.accent,
        'needs you': FemmeColors.pause,
        'conflicts': FemmeColors.bad,
        'open': FemmeColors.pr,
      };
      await t.pumpWidget(
        CupertinoApp(
          theme: femmeTheme(b),
          home: Column(
            children: [
              for (final m in marks.entries) StatusChip(m.key, m.value),
            ],
          ),
        ),
      );
      Color at(CupertinoDynamicColor c) =>
          b == Brightness.dark ? c.darkColor : c.color;
      for (final m in marks.entries) {
        final word = t.widget<Text>(find.text(m.key)).style!.color!;
        for (final ground in [FemmeColors.washC, FemmeColors.paperC]) {
          final tint = Color.alphaBlend(
            m.value.withValues(alpha: 0.16),
            at(ground),
          );
          final x = Color(word.toARGB32()).computeLuminance();
          final y = tint.computeLuminance();
          final ratio = x > y ? (x + .05) / (y + .05) : (y + .05) / (x + .05);
          expect(ratio, greaterThanOrEqualTo(4.5), reason: m.key);
        }
      }
    });
  }
}
