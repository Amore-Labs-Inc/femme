import 'dart:convert';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/chat.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/store.dart';
import 'package:femme_mobile/ui/chat.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/theme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'fixtures.dart';

S2C msg(Object json) => S2C.fromJson(jsonDecode(jsonEncode(json)) as Object);

const question = 'Stop this turn?';

/// A link that answers every request `Ok` at once and keeps the ones that stop a turn.
class RecordingLink extends Link {
  RecordingLink() : super(clientInstance: 1);
  final sent = <String>[];

  @override
  Future<Resp> req(
    Object req, {
    String? op,
    Duration? timeout,
    bool resend = true,
    bool track = true,
  }) {
    if (req is Map) {
      for (final k in ['Interrupt', 'TakeBack']) {
        if (req.containsKey(k)) sent.add(k);
      }
    }
    return Future.value(const Resp('Ok', 'Ok'));
  }
}

/// A chat whose session is working, as the composer shows it: Stop beside steer.
late Store store;

/// What the composer sent, as `<how>: <text>`.
List<String> prompts() => [
  for (final o in store.outbox) '${o.how.name}: ${o.text}',
];

Future<RecordingLink> pumpWorking(WidgetTester tester) async {
  SharedPreferences.setMockInitialValues({});
  ChatController.resetCaches();
  final prefs = await Prefs.load();
  store = Store();
  final link = RecordingLink();
  store.apply(
    msg(
      changes('Global', 10, [
        {'Session': sessionJson(status: 'Working')},
      ]),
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
  return link;
}

Future<void> done(WidgetTester tester, RecordingLink link) async {
  await tester.pumpWidget(const SizedBox());
  link.close();
}

String composerText(WidgetTester tester) => tester
    .widgetList<CupertinoTextField>(find.byType(CupertinoTextField))
    .last
    .controller!
    .text;

void main() {
  testWidgets('Stop asks first; Cancel stops nothing', (tester) async {
    final link = await pumpWorking(tester);
    final stop = find.bySemanticsLabel('interrupt');
    expect(stop, findsOneWidget);

    await tester.tap(stop);
    await tester.pumpAndSettle();
    expect(find.text(question), findsOneWidget);
    expect(find.text('Background agents stop too.'), findsOneWidget);

    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(find.text(question), findsNothing);
    expect(link.sent, isEmpty);

    // confirmed, the interrupt goes out
    await tester.tap(stop);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Stop'));
    await tester.pumpAndSettle();
    expect(find.text(question), findsNothing);
    expect(link.sent, ['Interrupt']);

    await done(tester, link);
  });

  testWidgets('long-press interrupt-and-send asks first; steer does not', (
    tester,
  ) async {
    final link = await pumpWorking(tester);
    await tester.enterText(find.byType(CupertinoTextField).last, 'do this');
    await tester.pump();
    final steer = find.bySemanticsLabel('steer');
    expect(steer, findsOneWidget);

    await tester.longPress(steer);
    await tester.pumpAndSettle();
    expect(find.text(question), findsOneWidget);
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    // nothing went: the draft is still there
    expect(composerText(tester), 'do this');
    expect(link.sent, isEmpty);
    expect(prompts(), isEmpty);

    await tester.longPress(steer);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Stop'));
    await tester.pumpAndSettle();
    expect(composerText(tester), isEmpty);
    expect(prompts(), ['interruptThenSend: do this']);

    // a plain tap steers at once, no sheet
    await tester.enterText(find.byType(CupertinoTextField).last, 'and this');
    await tester.pump();
    await tester.tap(steer);
    await tester.pump();
    expect(find.text(question), findsNothing);
    expect(composerText(tester), isEmpty);
    await tester.pumpAndSettle();
    expect(prompts().last, 'steer: and this');

    await done(tester, link);
  });
}
