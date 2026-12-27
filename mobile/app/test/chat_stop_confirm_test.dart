import 'dart:convert';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/chat.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/store.dart';
import 'package:femme_mobile/ui/chat.dart';
import 'package:femme_mobile/ui/chat/composer.dart' show stopsToo;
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

  /// Whether the box can be reached.
  bool online = true;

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

Future<RecordingLink> pumpWorking(
  WidgetTester tester, {
  List<Object> bg = const [],
}) async {
  SharedPreferences.setMockInitialValues({});
  ChatController.resetCaches();
  final prefs = await Prefs.load();
  store = Store();
  final link = RecordingLink();
  store.apply(
    msg(
      changes('Global', 10, [
        {
          'Session': {...sessionJson(status: 'Working'), 'bg_tasks': bg},
        },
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

  testWidgets('the confirm counts the background agents that stop', (
    tester,
  ) async {
    Object task(String id, String type) => {
      'task_id': id,
      'task_type': type,
      'description': 'long job',
      'since': 0,
    };
    final link = await pumpWorking(
      tester,
      bg: [task('a1', 'local_agent'), task('a2', 'local_agent')],
    );
    await tester.tap(find.bySemanticsLabel('interrupt'));
    await tester.pumpAndSettle();
    expect(find.text(question), findsOneWidget);
    expect(find.text('2 background agents stop too.'), findsOneWidget);
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(link.sent, isEmpty);
    await done(tester, link);
  });

  testWidgets('with no connection Stop says so at once and sends nothing', (
    tester,
  ) async {
    final link = await pumpWorking(tester);
    link.online = false;
    await tester.tap(find.bySemanticsLabel('interrupt'));
    await tester.pump();
    expect(find.text('not stopped: not connected'), findsOneWidget);
    expect(find.text(question), findsNothing, reason: 'nothing to confirm');
    expect(link.sent, isEmpty);

    // and nothing goes out later, when the link is back
    link.online = true;
    await tester.pump(const Duration(seconds: 40));
    await tester.pumpAndSettle();
    expect(link.sent, isEmpty);
    await done(tester, link);
  });

  test(
    'a Stop or a take-back with no connection is not kept for later',
    () async {
      final link = RecordingLink()..online = false;
      final c = ChatController(sid, link);
      expect(await c.run(Req.interrupt(sid)), 'not connected');
      await expectLater(c.takeBack(), throwsA(isA<LinkLost>()));
      expect(link.sent, isEmpty);

      link.online = true;
      expect(await c.run(Req.interrupt(sid)), isNull);
      expect(link.sent, ['Interrupt']);
      c.dispose();
      link.close();
    },
  );

  test('stopsToo names what stops', () {
    expect(stopsToo([]), 'Background agents stop too.');
    expect(stopsToo(['local_agent']), '1 background agent stops too.');
    expect(
      stopsToo(['local_bash', 'local_bash']),
      '2 background shells stop too.',
    );
    expect(
      stopsToo(['local_agent', 'monitor_mcp', 'local_bash']),
      '3 background tasks stop too.',
    );
  });
}
