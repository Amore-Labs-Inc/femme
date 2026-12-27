// The chat screen's look: a soft grey bubble without border or shadow, one round message box
// with a hair line, rounded code blocks, a soft toast, labelled icon buttons, state and model
// behind the `…`, and the session info as an iOS sheet.
import 'dart:async';
import 'dart:convert';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/chat.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/store.dart';
import 'package:femme_mobile/ui/chat.dart';
import 'package:femme_mobile/ui/chat/look.dart';
import 'package:femme_mobile/ui/chat/strips.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/theme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'fixtures.dart';

S2C msg(Object json) => S2C.fromJson(jsonDecode(jsonEncode(json)) as Object);

BoxDecoration decorationOf(WidgetTester t, Finder f) =>
    t.widget<Container>(f).decoration! as BoxDecoration;

/// The nearest Container above [f] that has a decoration.
Finder decorated(Finder f) => find
    .ancestor(
      of: f,
      matching: find.byWidgetPredicate(
        (w) => w is Container && w.decoration is BoxDecoration,
      ),
    )
    .first;

/// A link that is not connected and keeps what was asked of it.
class _Rec extends Link {
  _Rec() : super(clientInstance: 1);
  final asked = <Object>[];
  bool online = false;

  @override
  bool get isOnline => online;

  @override
  Future<Resp> req(
    Object req, {
    String? op,
    Duration? timeout,
    bool resend = true,
    bool track = true,
  }) {
    asked.add(req);
    // connected, in a test: there is no box behind it, the request just waits
    if (online) return Completer<Resp>().future;
    return super.req(
      req,
      op: op,
      timeout: timeout,
      resend: resend,
      track: track,
    );
  }
}

void main() {
  late _Rec link;

  Future<void> pumpChat(WidgetTester tester) async {
    SharedPreferences.setMockInitialValues({});
    ChatController.resetCaches();
    final prefs = await Prefs.load();
    final store = Store();
    link = _Rec();
    store.apply(
      msg(
        changes('Global', 10, [
          {'Session': sessionJson(status: 'Idle')},
        ]),
      ),
    );
    store.apply(
      msg(
        changes(
          {'Session': sid},
          60,
          [
            {
              'Item': itemJson(
                id: 'u1',
                seq: 1,
                kind: 'UserMessage',
                body: jsonEncode({'text': 'hello there'}),
              ),
            },
            {
              'Item': itemJson(
                id: 'msg_1:0',
                seq: 2,
                body: jsonEncode({
                  'text': 'Sure.\n\n```rust\nfn main() {}\n```',
                }),
              ),
            },
          ],
        ),
      ),
    );
    await tester.pumpWidget(
      Femme(
        store: store,
        link: link,
        prefs: prefs,
        child: CupertinoApp(
          theme: femmeTheme(Brightness.light),
          home: const ChatScreen(sid: sid),
        ),
      ),
    );
    await tester.pumpAndSettle();
  }

  Future<void> done(WidgetTester tester) async {
    await tester.pumpWidget(const SizedBox());
    link.close();
  }

  testWidgets('your bubble is rounded, with no border and no shadow', (
    tester,
  ) async {
    await pumpChat(tester);
    final d = decorationOf(tester, find.byKey(const ValueKey('user-bubble')));
    expect(d.border, isNull);
    expect(d.boxShadow, isNull);
    expect(
      d.color,
      FemmeColors.panelC.resolveFrom(
        tester.element(find.byKey(const ValueKey('user-bubble'))),
      ),
    );
    final r = d.borderRadius! as BorderRadius;
    expect(r.topLeft, const Radius.circular(bubbleRadius));
    await done(tester);
  });

  testWidgets('no chips under the header; the message box is one round shape', (
    tester,
  ) async {
    await pumpChat(tester);
    for (final label in ['accept edits', 'opus 5.5 · high']) {
      expect(find.text(label), findsNothing, reason: label);
    }
    final field = find.byType(CupertinoTextField);
    expect(tester.widget<CupertinoTextField>(field).decoration, isNull);
    final d = decorationOf(tester, decorated(field));
    expect(d.borderRadius, BorderRadius.circular(composerRadius));
    expect(d.border!.top.width, lessThan(1.2));
    await done(tester);
  });

  testWidgets('the … says state and model, and moves the permission mode', (
    tester,
  ) async {
    await pumpChat(tester);
    await tester.tap(find.byIcon(CupertinoIcons.ellipsis_circle));
    await tester.pumpAndSettle();
    expect(find.text('offline · opus 5.5 · high'), findsOneWidget);
    for (final l in ['Terminal', 'Files', 'Session info', 'Close chat']) {
      expect(find.text(l), findsOneWidget, reason: l);
    }
    await tester.tap(find.text('Permissions: accept edits'));
    await tester.pump();
    expect(link.asked.last, Req.cyclePermission(sid));
    await tester.pumpAndSettle();
    await done(tester);
  });

  testWidgets(
    'the box says whose chat it is; with the focus it shows the model',
    (tester) async {
      await pumpChat(tester);
      final chip = find.byKey(const ValueKey('composer-model'));
      expect(find.text('not connected'), findsOneWidget);
      expect(chip, findsNothing);

      link.state.value = const LinkState(
        LinkPhase.online,
        serverVersion: '0.9.0',
      );
      link.online = true;
      await tester.pump();
      expect(find.text('Message'), findsOneWidget, reason: "nobody's chat");
      expect(find.textContaining('opus 5.5'), findsNothing);

      await tester.enterText(find.byType(CupertinoTextField), 'a draft');
      await tester.tap(find.byType(CupertinoTextField));
      await tester.pump();
      expect(chip, findsOneWidget);
      expect(find.text('opus 5.5 · high'), findsOneWidget);

      // the chip opens the model picker, and the words typed so far stay
      await tester.tap(chip);
      await tester.pumpAndSettle();
      expect(find.byType(CupertinoActionSheet), findsOneWidget);
      expect(
        tester
            .widget<CupertinoTextField>(find.byType(CupertinoTextField))
            .controller!
            .text,
        'a draft',
      );
      await done(tester);
    },
  );

  testWidgets('the context bar is behind the name, not on the page', (
    tester,
  ) async {
    await pumpChat(tester);
    expect(find.byType(XpBar), findsNothing);
    expect(find.byKey(const ValueKey('context-line')), findsNothing);
    await tester.tap(
      find.descendant(
        of: find.byType(CupertinoNavigationBar),
        matching: find.text(sessionJson()['label'] as String),
      ),
    );
    await tester.pumpAndSettle();
    await tester.scrollUntilVisible(
      find.byType(XpBar),
      200,
      scrollable: find.byType(Scrollable).last,
    );
    expect(find.byType(XpBar), findsOneWidget);
    await done(tester);
  });

  testWidgets('code blocks are rounded, borderless', (tester) async {
    await pumpChat(tester);
    final d = decorationOf(tester, decorated(find.text('fn main() {}')));
    expect(d.border, isNull);
    expect(d.borderRadius, BorderRadius.circular(codeRadius));
    await done(tester);
  });

  testWidgets('icon buttons carry labels', (tester) async {
    final semantics = tester.ensureSemantics();
    await pumpChat(tester);
    // earlier prompts are in the + menu now, when the chat has some
    for (final l in ['more actions', 'attach', 'send']) {
      expect(find.bySemanticsLabel(l), findsOneWidget, reason: l);
    }
    semantics.dispose();
    await done(tester);
  });

  testWidgets('the session info opens as an iOS sheet', (tester) async {
    await pumpChat(tester);
    // the name in the header is the way in
    expect(find.byIcon(CupertinoIcons.info_circle), findsNothing);
    await tester.tap(
      find.descendant(
        of: find.byType(CupertinoNavigationBar),
        matching: find.text(sessionJson()['label'] as String),
      ),
    );
    await tester.pumpAndSettle();
    final title = find.text('Session');
    expect(title, findsOneWidget);
    expect(
      ModalRoute.of(tester.element(title)),
      isA<CupertinoSheetRoute<void>>(),
    );
    expect(find.byType(CupertinoListSection), findsWidgets);
    await tester.tap(find.text('Done'));
    await tester.pumpAndSettle();
    expect(find.text('Session'), findsNothing);
    await done(tester);
  });

  testWidgets('the toast is a rounded pill with a soft shadow', (tester) async {
    await pumpChat(tester);
    toast(tester.element(find.byType(ChatScreen)), 'copied');
    await tester.pump();
    final d = decorationOf(tester, find.byKey(const ValueKey('toast')));
    expect(d.borderRadius, BorderRadius.circular(cardRadius));
    expect(d.boxShadow!.every((s) => s.blurRadius > 0), isTrue);
    await tester.pump(const Duration(seconds: 4));
    await done(tester);
  });
}
