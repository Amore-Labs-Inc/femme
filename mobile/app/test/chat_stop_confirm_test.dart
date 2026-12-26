import 'dart:convert';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/models.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/chat.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/store.dart';
import 'package:femme_mobile/ui/chat.dart';
import 'package:femme_mobile/ui/chat/composer.dart' show stopAgentsToo;
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/theme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'fixtures.dart';

S2C msg(Object json) => S2C.fromJson(jsonDecode(jsonEncode(json)) as Object);

const question = 'Stop this turn?';
const keep = 'Background agents keep running.';

Object task(String id, String type) => {
  'task_id': id,
  'task_type': type,
  'description': 'long job',
  'since': 0,
};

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
      final stop = req['TaskStop'];
      if (stop is Map) sent.add('TaskStop ${stop['sid']} ${stop['task_id']}');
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
    // nothing in the background: nothing is said, and the turn is the only thing to stop
    expect(find.text(keep), findsNothing);
    expect(find.textContaining('too'), findsNothing);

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

  testWidgets('two background agents: Stop ends the turn only', (tester) async {
    final link = await pumpWorking(
      tester,
      bg: [task('a1', 'local_agent'), task('a2', 'local_agent')],
    );
    await tester.tap(find.bySemanticsLabel('interrupt'));
    await tester.pumpAndSettle();
    expect(find.text(question), findsOneWidget);
    expect(find.text(keep), findsOneWidget);
    expect(find.text('Stop, and the 2 background agents too'), findsOneWidget);
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(link.sent, isEmpty);

    await tester.tap(find.bySemanticsLabel('interrupt'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Stop'));
    await tester.pumpAndSettle();
    expect(link.sent, ['Interrupt']);
    await done(tester, link);
  });

  testWidgets('the second choice interrupts, then stops each agent', (
    tester,
  ) async {
    final link = await pumpWorking(
      tester,
      bg: [
        task('a1', 'local_agent'),
        task('b1', 'local_bash'),
        task('a2', 'local_agent'),
        task('m1', 'monitor_mcp'),
      ],
    );
    await tester.tap(find.bySemanticsLabel('interrupt'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Stop, and the 2 background agents too'));
    await tester.pumpAndSettle();
    expect(find.text(question), findsNothing);
    // the shell and the Monitor are left alone
    expect(link.sent, ['Interrupt', 'TaskStop $sid a1', 'TaskStop $sid a2']);
    await done(tester, link);
  });

  testWidgets('one background agent is named in the singular', (tester) async {
    final link = await pumpWorking(tester, bg: [task('a1', 'local_agent')]);
    await tester.tap(find.bySemanticsLabel('interrupt'));
    await tester.pumpAndSettle();
    expect(find.text(keep), findsOneWidget);
    await tester.tap(find.text('Stop, and the background agent too'));
    await tester.pumpAndSettle();
    expect(link.sent, ['Interrupt', 'TaskStop $sid a1']);
    await done(tester, link);
  });

  testWidgets('shells and Monitors alone: a plain stop, nothing said', (
    tester,
  ) async {
    final link = await pumpWorking(
      tester,
      bg: [task('b1', 'local_bash'), task('m1', 'monitor_mcp')],
    );
    await tester.tap(find.bySemanticsLabel('interrupt'));
    await tester.pumpAndSettle();
    expect(find.text(question), findsOneWidget);
    expect(find.text(keep), findsNothing);
    expect(find.textContaining('too'), findsNothing);
    await tester.tap(find.text('Stop'));
    await tester.pumpAndSettle();
    expect(link.sent, ['Interrupt']);
    await done(tester, link);
  });

  testWidgets('interrupt-and-send can stop the agents too', (tester) async {
    final link = await pumpWorking(tester, bg: [task('a1', 'local_agent')]);
    await tester.enterText(find.byType(CupertinoTextField).last, 'do this');
    await tester.pump();
    await tester.longPress(find.bySemanticsLabel('steer'));
    await tester.pumpAndSettle();
    expect(find.text(keep), findsOneWidget);
    await tester.tap(find.text('Stop, and the background agent too'));
    await tester.pumpAndSettle();
    expect(prompts(), ['interruptThenSend: do this']);
    expect(link.sent, ['TaskStop $sid a1']);
    await done(tester, link);
  });

  test('stopAgentsToo counts the agents', () {
    expect(stopAgentsToo(1), 'Stop, and the background agent too');
    expect(stopAgentsToo(2), 'Stop, and the 2 background agents too');
    expect(stopAgentsToo(3), 'Stop, and the 3 background agents too');
  });

  test('a session keeps its background tasks\' ids and types', () {
    final s = Session.fromJson({
      ...sessionJson(status: 'Working'),
      'bg_tasks': [
        task('a1', 'local_agent'),
        task('b1', 'local_bash'),
        task('a2', 'local_agent'),
      ],
    });
    expect(
      [for (final t in s.bgTasks) '${t.id} ${t.type}'],
      ['a1 local_agent', 'b1 local_bash', 'a2 local_agent'],
    );
    expect(s.bgAgents, ['a1', 'a2']);
    // and they survive the cache's round trip
    final again = Session.fromJson(s.toJson());
    expect(again.bgAgents, ['a1', 'a2']);
    expect(again.bgTasks.length, 3);
    expect(Session.fromJson(sessionJson()).bgTasks, isEmpty);
  });
}
