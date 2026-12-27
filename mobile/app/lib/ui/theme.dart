import 'package:flutter/cupertino.dart';

/// The desktop's faces, bundled (pubspec `fonts`). Body text is the platform's own font, as the
/// HIG asks; these are for code, terminals, counters and the wordmark.
const monoFamily = 'JetBrains Mono NL';
const monoFallback = ['Menlo', 'Roboto Mono', 'monospace'];
const pixelFamily = 'VT323';

/// The one serif line of a screen (bundled, OFL). Everything else is the platform's own font.
const serifFamily = 'Instrument Serif';
const scriptFamily = 'Kaushan Script';

/// The desktop's tokens (`mobile/DESIGN.md`, visual language).
abstract final class FemmeColors {
  static const paper = Color(0xFFFFFFFF);
  static const ink = Color(0xFF1A1A1A);
  static const darkPaper = Color(0xFF1A1A1A);
  static const darkInk = Color(0xFFECECEC);
  static const panel = Color(0xFFF3F3F1);
  static const darkPanel = Color(0xFF2A2A2A);
  static const muted = Color(0xFF666663);
  static const darkMuted = Color(0xFFA3A3A0);

  /// The one quiet colour for links, the cursor and what runs.
  static const accent = Color(0xFF3B6EA8);
  static const neon = accent;

  static const work = Color(0xFF03AA5C);
  static const pause = Color(0xFFF2B33D);
  static const queue = Color(0xFFDEDEDE);
  static const done = Color(0xFF858585);
  static const bad = Color(0xFFD93036);
  static const pr = Color(0xFF09AEA1);

  static const inkC = CupertinoDynamicColor.withBrightness(
    color: ink,
    darkColor: darkInk,
  );
  static const paperC = CupertinoDynamicColor.withBrightness(
    color: paper,
    darkColor: darkPaper,
  );
  static const panelC = CupertinoDynamicColor.withBrightness(
    color: panel,
    darkColor: darkPanel,
  );
  static const mutedC = CupertinoDynamicColor.withBrightness(
    color: muted,
    darkColor: darkMuted,
  );

  /// The hair line round a soft shape, and between parts.
  static const lineC = CupertinoDynamicColor.withBrightness(
    color: Color(0xFFE4E4E2),
    darkColor: Color(0xFF3A3A3A),
  );

  /// A warning said in words on paper (the desktop's `warn_text`): `pause` is a fill.
  static const warnTextC = CupertinoDynamicColor.withBrightness(
    color: Color(0xFF8A5200),
    darkColor: Color(0xFFF2B544),
  );
}

CupertinoThemeData femmeTheme(Brightness? brightness) => CupertinoThemeData(
  brightness: brightness,
  // Controls are ink on paper: no colour asks for attention by itself.
  primaryColor: FemmeColors.inkC,
  primaryContrastingColor: FemmeColors.paperC,
  scaffoldBackgroundColor: FemmeColors.paperC,
  barBackgroundColor: FemmeColors.paperC,
  textTheme: const CupertinoTextThemeData(primaryColor: FemmeColors.inkC),
);
