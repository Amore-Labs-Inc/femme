// The chat screen's look: a soft grey bubble without border or shadow, one round message box
// with a hair line, rounded code blocks, a soft toast, labelled icon buttons, state and model
// behind the `…`, and the session info as an iOS sheet.
import 'dart:convert';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/chat.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/store.dart';
import 'package:femme_mobile/ui/chat.dart';
import 'package:femme_mobile/ui/chat/look.dart';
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

  @override
  Future<Resp> req(
    Object req, {
    String? op,
    Duration? timeout,
    bool resend = true,
    bool track = true,
  }) {
    asked.add(req);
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
    await tester.tap(find.byIcon(CupertinoIcons.info_circle));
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
