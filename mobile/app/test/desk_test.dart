// The pink desk and what lies on it, on a light phone and on a dark one: quiet words drawn on
// the desk itself take the desk's own colour (the ordinary quiet grey cannot be read on pink),
// what is read in a chat lies on the sheet of paper, and words that say something failed are
// the palette's red for that mode. theme_test.dart measures the pairs; this checks that the
// screens use them.

import 'package:femme_mobile/state/chat.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/ui/app.dart';
import 'package:femme_mobile/ui/chat/composer.dart';
import 'package:femme_mobile/ui/chat/strips.dart';
import 'package:femme_mobile/ui/chat/transcript.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/theme.dart';
import 'package:femme_mobile/ui/widgets.dart';
import 'package:femme_mobile/ui/desk.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter/rendering.dart';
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
    testWidgets('what is off looks off and can still be read (${b.name})', (
      t,
    ) async {
      Future<void> put(bool on) => t.pumpWidget(
        CupertinoApp(
          theme: femmeTheme(b),
          home: Builder(
            builder: (c) => Column(
              children: [
                FillButton(
                  onPressed: on ? () {} : null,
                  child: const Text('Send'),
                ),
                CupertinoTextField(
                  enabled: on,
                  decoration: fieldBox(c, on: on),
                  placeholder: 'the code',
                  placeholderStyle: fieldHint(c),
                ),
              ],
            ),
          ),
        ),
      );
      int? words(String s) => t
          .renderObject<RenderParagraph>(find.text(s))
          .text
          .style
          ?.color
          ?.toARGB32();
      Set<int> fills(Type of) => {
        for (final d in t.widgetList<DecoratedBox>(
          find.descendant(
            of: find.byType(of),
            matching: find.byType(DecoratedBox),
          ),
        ))
          if (d.decoration case BoxDecoration(:final color?)) color.toARGB32(),
        for (final d in t.widgetList<DecoratedBox>(
          find.descendant(
            of: find.byType(of),
            matching: find.byType(DecoratedBox),
          ),
        ))
          if (d.decoration case ShapeDecoration(:final color?))
            color.toARGB32(),
      };

      await put(false);
      await t.pumpAndSettle();
      expect(words('Send'), at(FemmeColors.mutedC, b));
      expect(fills(FillButton), contains(at(FemmeColors.panelC, b)));
      expect(words('the code'), at(FemmeColors.mutedC, b));
      expect(fills(CupertinoTextField), contains(at(FemmeColors.washC, b)));

      await put(true);
      await t.pumpAndSettle();
      expect(words('Send'), at(FemmeColors.paperC, b));
      expect(fills(FillButton), contains(at(FemmeColors.inkC, b)));
      expect(fills(CupertinoTextField), contains(at(FemmeColors.paperC, b)));
    });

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

    testWidgets('the other places are paper on the desk too (${b.name})', (
      t,
    ) async {
      await show(t, made(others: 3), b);
      for (final place in ['Chats', 'Box', 'Me']) {
        await t.tap(find.byKey(ValueKey('place-$place')));
        await t.pump(const Duration(milliseconds: 300));
        await t.pump(const Duration(milliseconds: 300));
        final page = find.byType(TabPage);
        expect(page, findsOneWidget, reason: place);
        int shown(Color c) =>
            CupertinoDynamicColor.resolve(c, t.element(page)).toARGB32();
        final ground = t.widget<CupertinoPageScaffold>(
          find
              .descendant(
                of: page,
                matching: find.byType(CupertinoPageScaffold),
              )
              .first,
        );
        expect(shown(ground.backgroundColor!), at(FemmeColors.deskC, b));
        final sheet = t.widget<DecoratedSliver>(
          find.descendant(of: page, matching: find.byType(DecoratedSliver)),
        );
        expect(
          shown((sheet.decoration as BoxDecoration).color!),
          at(FemmeColors.paperC, b),
          reason: place,
        );
        // the line that says how the link does is read on the paper, not on the pink
        expect(
          find.descendant(
            of: find.byType(SliverPaper),
            matching: find.byKey(const ValueKey('link-line')),
          ),
          findsOneWidget,
          reason: place,
        );
      }
    });

    testWidgets('a menu and a question that come up are paper (${b.name})', (
      t,
    ) async {
      final done = <String>[];
      await t.pumpWidget(
        CupertinoApp(
          theme: femmeTheme(b),
          home: Builder(
            builder: (context) => Column(
              children: [
                CupertinoButton(
                  onPressed: () => showCupertinoModalPopup<void>(
                    context: context,
                    builder: (c) => MenuSheet(
                      title: const Text('Which one'),
                      actions: [
                        MenuAction(
                          isDestructiveAction: true,
                          onPressed: () {
                            done.add('gone');
                            Navigator.pop(c);
                          },
                          child: const Text('Remove'),
                        ),
                      ],
                      cancelButton: MenuAction(
                        onPressed: () => Navigator.pop(c),
                        child: const Text('Cancel'),
                      ),
                    ),
                  ),
                  child: const Text('menu'),
                ),
                CupertinoButton(
                  onPressed: () => showCupertinoDialog<void>(
                    context: context,
                    builder: (c) => AskDialog(
                      title: const Text('Sure?'),
                      actions: [
                        const AskAction(child: Text('Not now')),
                        AskAction(
                          onPressed: () {
                            done.add('yes');
                            Navigator.pop(c);
                          },
                          child: const Text('Yes'),
                        ),
                      ],
                    ),
                  ),
                  child: const Text('ask'),
                ),
              ],
            ),
          ),
        ),
      );
      Color ground(Finder of) => t
          .widget<ColoredBox>(
            find.descendant(of: of, matching: find.byType(ColoredBox)).first,
          )
          .color;
      Color ink(String label) => t
          .widget<DefaultTextStyle>(
            find
                .ancestor(
                  of: find.text(label),
                  matching: find.byType(DefaultTextStyle),
                )
                .first,
          )
          .style
          .color!;

      await t.tap(find.text('menu'));
      await t.pumpAndSettle();
      expect(
        ground(find.byType(MenuSheet)).toARGB32(),
        at(FemmeColors.paperC, b),
      );
      expect(ink('Remove').toARGB32(), at(FemmeColors.badC, b));
      expect(ink('Which one').toARGB32(), at(FemmeColors.mutedC, b));
      await t.tap(find.text('Remove'));
      await t.pumpAndSettle();
      expect(find.byType(MenuSheet), findsNothing);

      await t.tap(find.text('ask'));
      await t.pumpAndSettle();
      expect(
        ground(find.byType(AskDialog)).toARGB32(),
        at(FemmeColors.paperC, b),
      );
      // an answer that cannot be given is quiet and does nothing
      expect(ink('Not now').toARGB32(), at(FemmeColors.mutedC, b));
      await t.tap(find.text('Not now'));
      await t.pumpAndSettle();
      expect(find.byType(AskDialog), findsOneWidget);
      await t.tap(find.text('Yes'));
      await t.pumpAndSettle();
      expect(done, ['gone', 'yes']);
    });
  }

  testWidgets('a long value of a row is read whole, beside its name', (
    t,
  ) async {
    const value = 'instance 4155369126089535';
    t.view
      ..devicePixelRatio = 3
      ..physicalSize = const Size(393, 852) * 3;
    addTearDown(t.view.reset);
    await t.pumpWidget(
      CupertinoApp(
        theme: femmeTheme(Brightness.light),
        home: const Align(
          alignment: Alignment.topLeft,
          child: SizedBox(
            width: 393,
            child: ListRow(
              title: Text('This device'),
              additionalInfo: Text(value),
            ),
          ),
        ),
      ),
    );
    final p = t.renderObject<RenderParagraph>(find.text(value));
    expect(p.didExceedMaxLines, isFalse);
    expect(p.maxLines, 3);
    expect(t.takeException(), isNull);
  });
}
