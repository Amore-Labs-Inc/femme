// The palette can be read: every pair of a colour for words and the ground it is drawn on has
// the contrast WCAG asks of text (4.5 to 1), on a light phone and on a dark one; a mark has 3
// to 1. A new colour for words belongs in this list with its ground.

import 'package:femme_mobile/ui/theme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';

double contrast(Color a, Color b) {
  final la = a.computeLuminance(), lb = b.computeLuminance();
  final hi = la > lb ? la : lb, lo = la > lb ? lb : la;
  return (hi + 0.05) / (lo + 0.05);
}

Color at(Color c, Brightness b) => c is CupertinoDynamicColor
    ? (b == Brightness.dark ? c.darkColor : c.color)
    : c;

String hex(Color c) =>
    '#${c.toARGB32().toRadixString(16).substring(2).toUpperCase()}';

void main() {
  const c = FemmeColors.inkC; // only to keep the names short below
  const words = <(String, Color, Color)>[
    ('words on paper', c, FemmeColors.paperC),
    ('words on a chip or the bubble', c, FemmeColors.panelC),
    ('words on a block set into the paper', c, FemmeColors.washC),
    ('the greeting and a title on the desk', c, FemmeColors.deskC),
    ('the place one is at', c, FemmeColors.placeC),
    ('quiet words on paper', FemmeColors.mutedC, FemmeColors.paperC),
    ('quiet words on a chip', FemmeColors.mutedC, FemmeColors.panelC),
    ('quiet words on a page of lists', FemmeColors.mutedC, FemmeColors.washC),
    ('quiet words on the desk', FemmeColors.onDeskC, FemmeColors.deskC),
    ('a link on paper', FemmeColors.linkC, FemmeColors.paperC),
    ('a link on a block', FemmeColors.linkC, FemmeColors.washC),
    ('the arrow on send', FemmeColors.onDeepC, FemmeColors.deepC),
    ('what failed, on paper', FemmeColors.badC, FemmeColors.paperC),
    ('what failed, on a chip', FemmeColors.badC, FemmeColors.panelC),
    ('what failed, on a block', FemmeColors.badC, FemmeColors.washC),
    ('a warning on paper', FemmeColors.warnTextC, FemmeColors.paperC),
  ];
  const marks = <(String, Color, Color)>[
    ('what runs or is chosen', FemmeColors.accent, FemmeColors.paperC),
    ('what failed', FemmeColors.bad, FemmeColors.paperC),
    ('the send button on its box', FemmeColors.deepC, FemmeColors.paperC),
  ];

  for (final b in Brightness.values) {
    test('words can be read on their ground, ${b.name}', () {
      for (final (what, fg, bg) in words) {
        final r = contrast(at(fg, b), at(bg, b));
        expect(
          r,
          greaterThanOrEqualTo(4.5),
          reason: '$what: ${hex(at(fg, b))} on ${hex(at(bg, b))}',
        );
      }
    });

    test('marks stand out from the paper, ${b.name}', () {
      for (final (what, fg, bg) in marks) {
        final r = contrast(at(fg, b), at(bg, b));
        expect(
          r,
          greaterThanOrEqualTo(3.0),
          reason: '$what: ${hex(at(fg, b))} on ${hex(at(bg, b))}',
        );
      }
    });
  }

  test('the red for what failed is no pink', () {
    // its hue stays within the reds, apart from the pinks (about 320 to 345 degrees)
    for (final b in Brightness.values) {
      for (final red in [at(FemmeColors.badC, b), FemmeColors.bad]) {
        final hue = HSVColor.fromColor(red).hue;
        expect(hue < 15 || hue > 350, isTrue, reason: '${hex(red)} hue $hue');
      }
    }
  });

  test('no blue is left in the palette', () {
    for (final x in [
      FemmeColors.accent,
      FemmeColors.neon,
      at(FemmeColors.linkC, Brightness.light),
      at(FemmeColors.linkC, Brightness.dark),
      at(FemmeColors.deepC, Brightness.light),
      at(FemmeColors.deepC, Brightness.dark),
    ]) {
      final hue = HSVColor.fromColor(x).hue;
      expect(hue, inInclusiveRange(290, 345), reason: '${hex(x)} hue $hue');
    }
  });
}
