// The palette can be read. The theme itself lists every colour for words with each ground it
// may be drawn on (`FemmeColors.words`); each pair has the contrast WCAG asks of text (4.5 to
// 1) on a light phone and on a dark one, and a mark has 3 to 1. A colour added to the theme
// and left out of that list fails here, and so does a colour written into a screen.

import 'dart:io';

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
  for (final b in Brightness.values) {
    test('words can be read on their ground, ${b.name}', () {
      for (final (what, fg, bg) in FemmeColors.words) {
        expect(
          contrast(at(fg, b), at(bg, b)),
          greaterThanOrEqualTo(4.5),
          reason: '$what: ${hex(at(fg, b))} on ${hex(at(bg, b))}',
        );
      }
    });

    test('marks stand out from the paper, ${b.name}', () {
      for (final (what, fg, bg) in FemmeColors.marks) {
        expect(
          contrast(at(fg, b), at(bg, b)),
          greaterThanOrEqualTo(3.0),
          reason: '$what: ${hex(at(fg, b))} on ${hex(at(bg, b))}',
        );
      }
    });
  }

  test('every colour of the theme that changes with the mode is measured', () {
    final source = File('lib/ui/theme.dart').readAsStringSync();
    final named = RegExp(r'static const (\w+C) =\s*CupertinoDynamicColor')
        .allMatches(source)
        .map((m) => m.group(1)!)
        .toSet();
    expect(named.length, greaterThan(10));
    // the two lists alone: a colour the theme only uses further down is not measured by that
    final list = source.substring(
      source.indexOf('static const words'),
      source.indexOf('CupertinoThemeData femmeTheme('),
    );
    for (final name in named.difference({'lineC'})) {
      expect(
        RegExp('\\b$name\\b').hasMatch(list),
        isTrue,
        reason: '$name is in no pair of FemmeColors.words or marks',
      );
    }
  });

  test('no screen writes a colour of its own', () {
    // black with some alpha is a shadow or a dimmed ground, not a colour of the look
    final shade = RegExp(r'Color\(0x[0-9A-Fa-f]{2}000000\)');
    final loose = RegExp(r'Color\(0x[0-9A-Fa-f]{8}\)|Color\.from(ARGB|RGBO)\(');
    // the system's greys that are opaque: near black on a dark phone, where the paper is plum
    final grey = RegExp(
      r'CupertinoColors\.(systemGroupedBackground|secondarySystemGroupedBackground|'
      r'tertiarySystemGroupedBackground|systemBackground|secondarySystemBackground|'
      r'tertiarySystemBackground|secondaryLabel|tertiaryLabel|systemGrey\d?)\b',
    );
    // files that hold colours which are not the look's: the terminal's sixteen, the colours of
    // code, the drawn head, the page of a PDF, and the one purple that marks plan mode
    const own = {
      'lib/ui/theme.dart',
      'lib/ui/terminal/palette.dart',
      'lib/ui/files/highlight.dart',
      'lib/ui/files/pdf.dart',
      'lib/ui/home/figure.dart',
    };
    final found = <String>[];
    for (final f in Directory('lib').listSync(recursive: true)) {
      if (f is! File || !f.path.endsWith('.dart')) continue;
      final path = f.path.replaceAll(r'\', '/');
      if (own.contains(path)) continue;
      for (final (i, line) in f.readAsLinesSync().indexed) {
        if (line.contains('planPurple = ')) continue;
        final rest = line.replaceAll(shade, '');
        if (loose.hasMatch(rest) || grey.hasMatch(rest)) {
          found.add('$path:${i + 1}: ${line.trim()}');
        }
      }
    }
    expect(found, isEmpty, reason: found.join('\n'));
  });

  test('no screen takes a stock part whose greys no theme reaches', () {
    // desk.dart has the same parts in the palette: ListRow, RowChevron, MenuSheet, MenuAction,
    // AskDialog, AskAction, HoldAction, PaperPanel
    final stock = RegExp(
      r'\bCupertino(ListTile|ListTileChevron|ActionSheet|ActionSheetAction|AlertDialog|'
      r'DialogAction|ContextMenuAction)\b',
    );
    final found = <String>[];
    for (final f in Directory('lib').listSync(recursive: true)) {
      if (f is! File || !f.path.endsWith('.dart')) continue;
      if (f.path.replaceAll(r'\', '/') == 'lib/ui/desk.dart') continue;
      for (final (i, line) in f.readAsLinesSync().indexed) {
        if (stock.hasMatch(line)) {
          found.add('${f.path}:${i + 1}: ${line.trim()}');
        }
      }
    }
    expect(found, isEmpty, reason: found.join('\n'));
  });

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
