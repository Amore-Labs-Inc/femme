import 'package:flutter/cupertino.dart';

/// The bundled faces (pubspec `fonts`). Body text is the platform's own font, as the HIG asks;
/// the mono is for code and terminals.
const monoFamily = 'JetBrains Mono NL';
const monoFallback = ['Menlo', 'Roboto Mono', 'monospace'];

/// The desktop's Pink Panther tokens (`mobile/DESIGN.md`, visual language; the desktop's
/// `theme.rs`). Words are drawn in the `…C` colours only, each on the ground its comment names:
/// `test/theme_test.dart` measures every such pair at 4.5 to 1 in both modes. The plain colours
/// below them are marks and fills (a dot, a bar, a border), never words.
abstract final class FemmeColors {
  static const paper = Color(0xFFFEFEFE);
  static const ink = Color(0xFF1E1E1E);
  static const darkPaper = Color(0xFF4A2640);
  static const darkInk = Color(0xFFECECEC);
  static const panel = Color(0xFFF6CDE6);
  static const darkPanel = Color(0xFF5C3351);
  static const muted = Color(0xFF625A60);
  static const darkMuted = Color(0xFFCDBDC8);

  /// Behind a picture or a film, in both modes.
  static const night = Color(0xFF1A1A1A);

  /// A mark for what is chosen or runs: the pink of the desktop's accent. Not for words.
  static const accent = Color(0xFFD45BB6);
  static const neon = Color(0xFFFF4FB4);

  static const work = Color(0xFF03AA5C);
  static const pause = Color(0xFFF2B33D);
  static const queue = Color(0xFFDEDEDE);
  static const done = Color(0xFF858585);

  /// The mark for what failed (a dot, a border). Words that say so are [badC].
  static const bad = Color(0xFFE5484D);
  static const pr = Color(0xFF09AEA1);

  /// The mark of plan mode: the desktop's purple (`permission.rs`), lighter by a step so that it
  /// stands out from the dark paper too.
  static const plan = Color(0xFF9468DC);

  static const inkC = CupertinoDynamicColor.withBrightness(
    color: ink,
    darkColor: darkInk,
  );

  /// What is read lies on paper: a card, a sheet, a list, the panel of a chat.
  static const paperC = CupertinoDynamicColor.withBrightness(
    color: paper,
    darkColor: darkPaper,
  );

  /// A chip, the bubble of what the user said: one step off the paper.
  static const panelC = CupertinoDynamicColor.withBrightness(
    color: panel,
    darkColor: darkPanel,
  );
  static const mutedC = CupertinoDynamicColor.withBrightness(
    color: muted,
    darkColor: darkMuted,
  );

  /// The desk: the pink that frames the home, the menu and a chat. Paper lies on it.
  static const deskC = CupertinoDynamicColor.withBrightness(
    color: Color(0xFFF386A1),
    darkColor: Color(0xFF3B1A34),
  );

  /// A wash of the desk's pink: a block set into the paper (the rows of a list section, code, a
  /// card in the talk).
  static const washC = CupertinoDynamicColor.withBrightness(
    color: Color(0xFFFAEEF4),
    darkColor: Color(0xFF3B1A34),
  );

  /// Quiet words and marks drawn on the desk itself, where [mutedC] is too faint.
  static const onDeskC = CupertinoDynamicColor.withBrightness(
    color: Color(0xFF4A0E33),
    darkColor: Color(0xFFD8C3D0),
  );

  /// A lit shape on the desk, [inkC] on it: the place one is at, in the row at the foot, and a
  /// file over a chat's message box.
  static const placeC = CupertinoDynamicColor.withBrightness(
    color: paper,
    darkColor: darkPanel,
  );

  /// Words that lead somewhere or stand for what runs, and the cursor.
  static const linkC = CupertinoDynamicColor.withBrightness(
    color: Color(0xFFB53094),
    darkColor: Color(0xFFFF8FCF),
  );

  /// The fill of the one thing to do (send, the first answer), with [onDeepC] on it. White on
  /// the lighter pinks is too faint, so the light fill is the deep one.
  static const deepC = CupertinoDynamicColor.withBrightness(
    color: Color(0xFFB53094),
    darkColor: neon,
  );
  static const onDeepC = CupertinoDynamicColor.withBrightness(
    color: Color(0xFFFFFFFF),
    darkColor: Color(0xFF1A0F16),
  );

  /// Words that say something failed. A red of its own, apart from the pinks.
  static const badC = CupertinoDynamicColor.withBrightness(
    color: Color(0xFFB81D2C),
    darkColor: Color(0xFFFF9A9D),
  );

  /// Words that say something is fine or was added (`work` is the mark).
  static const goodC = CupertinoDynamicColor.withBrightness(
    color: Color(0xFF0A7D45),
    darkColor: Color(0xFF5FDCA0),
  );

  /// The hair line round a soft shape, and between parts.
  static const lineC = CupertinoDynamicColor.withBrightness(
    color: Color(0xFFF6CDE6),
    darkColor: Color(0xFF6A3D5E),
  );

  /// A warning said in words on paper (the desktop's `warn_text`): `pause` is a fill.
  static const warnTextC = CupertinoDynamicColor.withBrightness(
    color: Color(0xFF8A5200),
    darkColor: Color(0xFFF2B544),
  );

  /// Every colour for words with each ground it may be drawn on. The test reads this list and
  /// measures each pair at 4.5 to 1 in both modes; it also fails when a colour above is in no
  /// pair. To draw words on a ground that is not here, add the pair first.
  static const words = <(String, CupertinoDynamicColor, CupertinoDynamicColor)>[
    ('words on paper', inkC, paperC),
    ('words on a chip or the bubble', inkC, panelC),
    ('words on a block set into the paper', inkC, washC),
    ('the greeting and a title on the desk', inkC, deskC),
    ('the place one is at', inkC, placeC),
    ('quiet words on a file over the message box', mutedC, placeC),
    ('what failed, on a file over the message box', badC, placeC),
    ('"Close" behind a swiped row', onDeepC, badC),
    ('quiet words on paper', mutedC, paperC),
    ('quiet words on a chip', mutedC, panelC),
    ('quiet words on a block', mutedC, washC),
    ('quiet words on the desk', onDeskC, deskC),
    ('a link on paper', linkC, paperC),
    ('a link on a block', linkC, washC),
    ('the arrow on send', onDeepC, deepC),
    ('what failed, on paper', badC, paperC),
    ('what failed, on a chip', badC, panelC),
    ('what failed, on a block', badC, washC),
    ('what is fine, on paper', goodC, paperC),
    ('a warning on paper', warnTextC, paperC),
    ('what is fine, on a block', goodC, washC),
    ('a warning on a block', warnTextC, washC),
  ];

  /// What must stand out from the paper as a shape (3 to 1): a mark, a fill, the line of a box.
  static const marks = <(String, Color, CupertinoDynamicColor)>[
    ('what runs or is chosen', accent, paperC),
    ('what failed', bad, paperC),
    ('plan mode', plan, paperC),
    ('the send button on its box', deepC, paperC),
  ];
}

CupertinoThemeData femmeTheme(Brightness? brightness) => CupertinoThemeData(
  brightness: brightness,
  // Controls are ink on paper: no colour asks for attention by itself.
  primaryColor: FemmeColors.inkC,
  primaryContrastingColor: FemmeColors.paperC,
  // a page is the desk, its header too; what is read lies on paper on it (desk.dart)
  scaffoldBackgroundColor: FemmeColors.deskC,
  barBackgroundColor: FemmeColors.deskC,
  textTheme: const CupertinoTextThemeData(primaryColor: FemmeColors.inkC),
  selectionHandleColor: FemmeColors.linkC,
);
