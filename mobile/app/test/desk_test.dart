// The pink desk and what lies on it, on a light phone and on a dark one: quiet words drawn on
// the desk itself take the desk's own colour (the ordinary quiet grey cannot be read on pink),
// what is read in a chat lies on the sheet of paper, and words that say something failed are
// the palette's red for that mode. theme_test.dart measures the pairs; this checks that the
// screens use them.

import 'package:femme_mobile/state/chat.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/ui/app.dart';
import 'package:femme_mobile/ui/chat/composer.dart';
import 'package:femme_mobile/ui/chat/look.dart';
import 'package:femme_mobile/ui/chat/strips.dart';
import 'package:femme_mobile/ui/chat/transcript.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/theme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'demo_fake.dart';

int at(CupertinoDynamicColor c, Brightness b) =>
    (b == Brightness.dark ? c.darkColor : c.color).toARGB32();

Future<void> show(WidgetTester t, Made m, Brightness b) async {
  t.view
    ..devicePixelRatio = 3
    ..physicalSize = const Size(393, 852) * 3;
  t.platformDispatcher.platformBrightnessTestValue = b;
  addTearDown(t.view.reset);
  addTearDown(t.platformDispatcher.clearAllTestValues);
  SharedPreferences.setMockInitialValues({});
  ChatController.resetCaches();
  final prefs = await Prefs.load();
  await t.pumpWidget(
    Femme(
      store: m.store,
      link: m.link,
      prefs: prefs,
      org: m.org,
      child: CupertinoApp(theme: femmeTheme(b), home: const Shell()),
    ),
  );
  addTearDown(() {
    m.org.dispose();
    m.store.dispose();
  });
  await t.pump(const Duration(milliseconds: 300));
}

Future<void> openDesk(WidgetTester t) async {
  await t.tap(find.byKey(const ValueKey('home-menu')));
  await t.pump();
  await t.pump(const Duration(milliseconds: 500));
  await t.tap(find.byKey(const ValueKey('menu-desk')));
  for (var i = 0; i < 6; i++) {
    await t.pump(const Duration(milliseconds: 300));
  }
}

void main() {
  for (final b in Brightness.values) {
    testWidgets('the row of places is drawn for the desk (${b.name})', (
      t,
    ) async {
      await show(t, made(quiet: true), b);
      Icon icon(String place) => t.widget<Icon>(
        find.descendant(
          of: find.byKey(ValueKey('place-$place')),
          matching: find.byType(Icon),
        ),
      );
      // where one is: ink on a lit shape; elsewhere: the desk's quiet colour
      expect(icon('Home').color!.toARGB32(), at(FemmeColors.inkC, b));
      expect(icon('Chats').color!.toARGB32(), at(FemmeColors.onDeskC, b));
      final lit = t.widget<Container>(
        find.descendant(
          of: find.byKey(const ValueKey('place-Home')),
          matching: find.byType(Container),
        ),
      );
      expect(
        (lit.decoration! as BoxDecoration).color!.toARGB32(),
        at(FemmeColors.placeC, b),
      );
    });

    testWidgets(
      'the menu is the desk, its quiet words the desk\'s (${b.name})',
      (t) async {
        await show(t, made(others: 3), b);
        await t.tap(find.byKey(const ValueKey('home-menu')));
        await t.pump();
        await t.pump(const Duration(milliseconds: 500));
        final ground = t.widget<ColoredBox>(
          find
              .descendant(
                of: find.byKey(const ValueKey('menu-panel')),
                matching: find.byType(ColoredBox),
              )
              .first,
        );
        expect(ground.color.toARGB32(), at(FemmeColors.deskC, b));
        final word = t.widget<Text>(find.text('working').first);
        expect(word.style!.color!.toARGB32(), at(FemmeColors.onDeskC, b));
        final head = t.widget<Text>(find.text('Managers'));
        expect(head.style!.color!.toARGB32(), at(FemmeColors.onDeskC, b));
      },
    );

    testWidgets('a chat is paper on the desk (${b.name})', (t) async {
      await show(t, made(quiet: true, talk: true), b);
      await openDesk(t);
      final page = t.widget<CupertinoPageScaffold>(
        find.ancestor(
          of: find.byType(TranscriptView),
          matching: find.byType(CupertinoPageScaffold),
        ),
      );
      expect(
        CupertinoDynamicColor.resolve(
          page.backgroundColor!,
          t.element(find.byType(TranscriptView)),
        ).toARGB32(),
        at(FemmeColors.deskC, b),
      );
      // what is read, and the lines that belong to it, lie on the sheet; the box on the desk
      final sheet = find.byType(PaperPanel);
      expect(sheet, findsOneWidget);
      for (final inside in [TranscriptView, XpBar]) {
        expect(
          find.descendant(of: sheet, matching: find.byType(inside)),
          findsOneWidget,
          reason: '$inside',
        );
      }
      expect(
        find.descendant(of: sheet, matching: find.byType(Composer)),
        findsNothing,
      );
      final paper =
          t
                  .widget<Container>(
                    find
                        .descendant(of: sheet, matching: find.byType(Container))
                        .first,
                  )
                  .decoration!
              as BoxDecoration;
      expect(paper.color!.toARGB32(), at(FemmeColors.paperC, b));
    });

    testWidgets('an answer that was not sent says so in the red for words '
        '(${b.name})', (t) async {
      await show(t, made(permission: false, online: false), b);
      await openDesk(t);
      await t.tap(find.text('Tuesday 14:00').last);
      await t.pump(const Duration(milliseconds: 300));
      final note = t.widget<Text>(find.textContaining('not sent').last);
      expect(note.style!.color!.toARGB32(), at(FemmeColors.badC, b));
      // and the first answer is the deep fill with its own colour on it
      final first = t.widget<Text>(find.text('Monday 10:00').last);
      expect(first.style!.color!.toARGB32(), at(FemmeColors.onDeepC, b));
    });
  }
}
