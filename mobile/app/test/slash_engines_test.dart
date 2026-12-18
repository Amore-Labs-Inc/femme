import 'dart:convert';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/models.dart';
import 'package:femme_mobile/state/chat.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/store.dart';
import 'package:femme_mobile/ui/chat.dart';
import 'package:femme_mobile/ui/chat/composer.dart';
import 'package:femme_mobile/ui/chat/slash.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/new_chat.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/ui/theme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'fixtures.dart';

ModelChoice m(String name) => models.firstWhere((c) => c.name == name);

/// Takes prompts, or refuses them with [refuse] (the daemon's Conflict during a turn).
class BoxStub implements Requester {
  final prompts = <String>[];
  FemmeError? refuse;

  @override
  bool get isOnline => true;

  @override
  Future<Resp> req(
    Object req, {
    String? op,
    Duration? timeout,
    bool resend = true,
  }) async {
    final p = (req as Map)['Prompt'] as Map?;
    if (p == null) throw StateError('unexpected $req');
    prompts.add(p['text'] as String);
    if (refuse != null) throw refuse!;
    return const Resp('Ok', null);
  }
}

void main() {
  test(
    'another engine, or any model in a non-Claude chat, is more than a switch',
    () {
      expect(needsNewChat(Agent.claude, m('opus')), isFalse);
      expect(needsNewChat(Agent.claude, m('deepseek')), isFalse);
      expect(needsNewChat(Agent.claude, m('codex')), isTrue);
      expect(needsNewChat(Agent.pi, m('sonnet')), isTrue);
    },
  );

  test(
    'a chat that ran moves with one /model prompt, effort only after Claude',
    () {
      expect(movePrompt(m('codex'), null), '/model codex');
      expect(movePrompt(m('orchestrator'), null), '/model orchestrator');
      expect(movePrompt(m('neon'), 'xhigh'), '/model neon xhigh');
      expect(movePrompt(m('subq'), null), '/model subq');
      expect(movePrompt(m('inkling'), null), '/model inkling');
      expect(movePrompt(m('deepseek'), null), '/model deepseek');
      expect(movePrompt(m('opus'), 'high'), '/model opus high');
      expect(movePrompt(m('fable'), null), '/model fable');
      expect(movePrompt(m('codex'), 'high'), '/model codex high');
    },
  );

  test('the new chat runs the picked engine in the old one\'s folder', () {
    Map create(Object r) => (r as Map)['SessionCreate'] as Map;
    final codex = create(freshChat(m('codex'), '/w', null));
    expect((codex['agent'], codex['cwd']), ('Codex', '/w'));
    final subq = create(freshChat(m('subq'), '/w', null));
    expect(
      (subq['agent'], subq['model']),
      ('Opencode', 'subq/subq-savant-1.4'),
    );
    final opus = create(freshChat(m('opus'), '/w', 'high'));
    expect(
      (opus['agent'], opus['model'], opus['effort']),
      ('Claude', 'claude-opus-5-5', 'high'),
    );
    final ds = create(freshChat(m('deepseek'), '/w', null));
    expect(
      (ds['agent'], ds['model']),
      ('Pi', 'opengateway/deepseek/deepseek-v4.1-flash-ultrafast'),
    );
    expect(modelStep('/model co'), isA<PickModel>());
  });

  test('Codex models switch a Codex chat in place and move any other', () {
    final astra = m('astra');
    expect(astra.label, 'gpt astra');
    expect(astra.efforts.last, 'persistent');
    expect(m('opus').efforts.contains('ultra'), isFalse);
    expect(needsNewChat(Agent.codex, astra), isFalse);
    expect(needsNewChat(Agent.claude, astra), isTrue);
    expect(needsNewChat(Agent.pi, astra), isTrue);
    // one prompt in a Codex chat; the same one moves another chat
    expect(modelPrompts(astra, 'ultra'), ['/model astra ultra']);
    expect(movePrompt(astra, 'ultra'), '/model astra ultra');
    // a new Codex chat for a chat that never ran, then told the model
    final fresh =
        (freshChat(astra, '/w', 'high') as Map)['SessionCreate'] as Map;
    expect(fresh['agent'], 'Codex');
    expect(afterFresh(astra, 'high'), '/model astra high');
    expect(afterFresh(m('codex'), null), isNull);
    expect((modelStep('/model sol ') as PickEffort).choices.last, 'ultra');
    expect(currentModel(Agent.codex, 'gpt-6.1-terra')?.name, 'terra');
    expect(currentModel(Agent.codex, null)?.name, 'codex');
    expect(currentModel(Agent.claude, 'claude-opus-5-5')?.name, 'opus');
    expect({for (final c in models) c.group}.toList(), [
      'Claude',
      'Others',
      'Codex',
      'Gemini',
    ]);
  });

  test(
    'Gemini models switch an Antigravity chat in place and move any other',
    () {
      final neon = m('neon');
      expect(neon.label, 'gemini neon');
      expect(neon.efforts, ['low', 'medium', 'high', 'xhigh']);
      expect(m('hydrogen').efforts.last, 'xhigh');
      expect(m('carbon').efforts, ['low', 'medium', 'high']);
      expect(m('orchestrator').takesEffort, isFalse);
      expect(m('orchestrator-neon').label, 'orchestrator (neon)');
      expect(m('orchestrator').label, 'orchestrator (carbon)');
      expect(effortNote(neon, 'high'), '');
      expect(needsNewChat(Agent.antigravity, neon), isFalse);
      expect(needsNewChat(Agent.antigravity, m('orchestrator')), isFalse);
      expect(needsNewChat(Agent.claude, neon), isTrue);
      expect(needsNewChat(Agent.codex, m('orchestrator-neon')), isTrue);
      // one prompt in an Antigravity chat, the same one moves another chat
      expect(modelPrompts(neon, 'high'), ['/model neon high']);
      expect(modelPrompts(m('orchestrator-neon'), null), [
        '/model orchestrator-neon',
      ]);
      // a new Antigravity chat starts on the model itself
      Map create(Object r) => (r as Map)['SessionCreate'] as Map;
      final h = create(freshChat(m('hydrogen'), '/w', 'low'));
      expect(
        (h['agent'], h['model']),
        ('Antigravity', 'gemini-4-hydrogen-low'),
      );
      final o = create(freshChat(m('orchestrator-neon'), '/w', null));
      expect(o['model'], 'gemini-pro-orchestrator-neon');
      expect(afterFresh(neon, 'high'), isNull);
      // the chat's own model, by agy's id
      String? on(String? id) => currentModel(Agent.antigravity, id)?.name;
      expect(on('gemini-4-neon-high'), 'neon');
      expect(on('gemini-4-carbon-low'), 'carbon');
      expect(on('gemini-4-hydrogen-xhigh'), 'hydrogen');
      expect(on('gemini-pro-orchestrator-neon'), 'orchestrator-neon');
      expect(on('gemini-pro-orchestrator'), 'orchestrator');
      expect(on(null), 'neon');
      expect(geminiLevel('gemini-4-neon-xhigh'), 'xhigh');
      expect(geminiLevel('gemini-pro-orchestrator'), isNull);
      expect((modelStep('/model carbon ') as PickEffort).choices.last, 'high');
    },
  );

  test('each Codex model has its levels, each level its description', () {
    expect(m('astra').efforts.last, 'persistent');
    expect(m('terra').efforts.last, 'ultra');
    expect(m('sol').efforts.last, 'ultra');
    expect(m('codex').efforts.last, 'ultra');
    expect(m('luna').efforts.last, 'max');
    expect(m('deepseek').takesEffort, isFalse);
    expect(
      effortNote(m('astra'), 'persistent'),
      'Keep working on long-running tasks',
    );
    expect(
      effortNote(m('opus'), 'low'),
      'Quick, straightforward implementation with minimal overhead',
    );
    // Antigravity says nothing of its levels: Gemini's alone have none
    for (final c in models.where((c) => !c.gemini)) {
      for (final e in c.efforts) {
        expect(effortNote(c, e), isNotEmpty, reason: '${c.name} $e');
      }
    }
    // plain codex: in place in a Codex chat, a level after it
    expect(needsNewChat(Agent.codex, m('codex')), isFalse);
    expect(modelPrompts(m('codex'), 'ultra'), ['/model codex ultra']);
    expect(afterFresh(m('codex'), 'ultra'), '/model codex ultra');
    expect(modelPrompts(m('astra'), 'persistent'), ['/model astra persistent']);
  });

  test(
    'a chat ran unless its transcript surely says not: a swap would close it',
    () {
      var seq = 0;
      Item row(ItemKind kind, {String? parent, int? at}) => Item(
        sid: sid,
        itemId: 'i${++seq}',
        seq: at ?? seq,
        rev: seq,
        kind: kind,
        status: ItemStatus.completed,
        preview: '',
        ts: 0,
        parent: parent,
      );
      // not loaded yet: unknown, so ran
      expect(chatRan(null), isTrue);
      // loaded and empty: never ran
      expect(chatRan(const [], older: true), isFalse);
      expect(chatRan([row(ItemKind.userMessage)]), isTrue);
      expect(chatRan([row(ItemKind.assistantMessage)]), isTrue);
      // a moved chat: no context, but its messages are there
      expect(chatRan([row(ItemKind.event), row(ItemKind.userMessage)]), isTrue);
      // a context alone is enough
      expect(chatRan(const [], context: true), isTrue);
      // a subagent's message is not the chat's own; rows from seq 1 and no message: never ran
      expect(
        chatRan([
          row(ItemKind.event, at: 1),
          row(ItemKind.userMessage, parent: 'toolu_1', at: 2),
        ]),
        isFalse,
      );
      // rows without their start while older history may exist: a message may be older
      expect(chatRan([row(ItemKind.toolCall, at: 40)]), isTrue);
      expect(chatRan([row(ItemKind.toolCall, at: 40)], older: false), isFalse);
    },
  );

  Future<(BoxStub, Link)> openChat(
    WidgetTester tester,
    Map<String, dynamic> session, {
    List<Object> items = const [],
  }) async {
    S2C msg(Object json) =>
        S2C.fromJson(jsonDecode(jsonEncode(json)) as Object);
    SharedPreferences.setMockInitialValues({});
    ChatController.resetCaches();
    final prefs = await Prefs.load();
    final box = BoxStub();
    final store = Store()..attachRequester(box);
    final link = Link(clientInstance: 1);
    store.apply(
      msg(
        changes('Global', 10, [
          {'Session': session},
        ]),
      ),
    );
    if (items.isNotEmpty) {
      store.apply(msg(changes({'Session': sid}, 60, items)));
    }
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
    return (box, link);
  }

  Future<void> pickCodex(WidgetTester tester) async {
    await tester.enterText(
      find.descendant(
        of: find.byType(Composer),
        matching: find.byType(CupertinoTextField),
      ),
      '/model codex',
    );
    await tester.pump();
    await tester.tap(find.text('model codex'));
    await tester.pump();
    await tester.tap(find.text('effort high'));
    await tester.pump();
    await tester.pump();
  }

  testWidgets(
    'picking codex in a chat that ran sends /model codex; a refusal shows why',
    (tester) async {
      final (box, link) = await openChat(tester, sessionJson(status: 'Idle'));

      await pickCodex(tester);
      expect(box.prompts, ['/model codex high']);
      expect(find.byKey(const ValueKey('toast')), findsNothing);

      box.refuse = const FemmeError(
        'Conflict',
        'a turn is running: wait for it to end or interrupt it',
      );
      await pickCodex(tester);
      expect(box.prompts, ['/model codex high', '/model codex high']);
      expect(
        find.text(
          'could not move to codex: a turn is running: wait for it to end or interrupt it',
        ),
        findsOneWidget,
      );

      await tester.pump(const Duration(seconds: 4)); // the toast goes
      await tester.pumpWidget(const SizedBox());
      link.close();
    },
  );

  testWidgets(
    '/model opens the picker; a Codex model in a Codex chat is one prompt',
    (tester) async {
      final session = sessionJson(status: 'Idle')
        ..['agent'] = 'Codex'
        ..['model'] = 'gpt-6.1-terra';
      final (box, link) = await openChat(tester, session);

      await tester.enterText(
        find.descendant(
          of: find.byType(Composer),
          matching: find.byType(CupertinoTextField),
        ),
        '/model',
      );
      await tester.pump();
      await tester.tap(find.byIcon(CupertinoIcons.arrow_up_circle_fill));
      await tester.pumpAndSettle();
      // grouped by engine, the chat's own model ticked
      expect(find.text('Codex'), findsOneWidget);
      expect(find.text('gpt terra  ✓'), findsOneWidget);
      await tester.tap(find.text('gpt astra'));
      await tester.pumpAndSettle();
      expect(find.text('Keep working on long-running tasks'), findsOneWidget);
      await tester.tap(find.text('persistent'));
      await tester.pumpAndSettle();
      expect(box.prompts, ['/model astra persistent']);

      await tester.pumpWidget(const SizedBox());
      link.close();
    },
  );

  testWidgets(
    '/model in an Antigravity chat: Gemini grouped, its tier ticked, one prompt',
    (tester) async {
      final session = sessionJson(status: 'Idle')
        ..['agent'] = 'Antigravity'
        ..['model'] = 'gemini-4-hydrogen-xhigh';
      final (box, link) = await openChat(tester, session);

      await tester.enterText(
        find.descendant(
          of: find.byType(Composer),
          matching: find.byType(CupertinoTextField),
        ),
        '/model',
      );
      await tester.pump();
      await tester.tap(find.byIcon(CupertinoIcons.arrow_up_circle_fill));
      await tester.pumpAndSettle();
      expect(find.text('Gemini'), findsOneWidget);
      expect(find.text('antigravity'), findsNothing);
      await tester.ensureVisible(find.text('gemini hydrogen  ✓'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('gemini hydrogen  ✓'));
      await tester.pumpAndSettle();
      // the chat's level ticked, the levels with no words of their own
      expect(find.text('xhigh  ✓'), findsOneWidget);
      expect(find.text('max'), findsNothing);
      await tester.tap(find.text('low'));
      await tester.pumpAndSettle();
      expect(box.prompts, ['/model hydrogen low']);

      await tester.pumpWidget(const SizedBox());
      link.close();
    },
  );

  testWidgets(
    'a moved chat (no context, a turn in its transcript) moves again, never swapped',
    (tester) async {
      final session = sessionJson(status: 'Idle')
        ..['agent'] = 'Pi'
        ..['model'] = 'opengateway/deepseek/deepseek-v4.1-flash-ultrafast'
        ..['context'] = null;
      final (box, link) = await openChat(
        tester,
        session,
        items: [
          {
            'Item': itemJson(
              id: 'u1',
              seq: 1,
              kind: 'UserMessage',
              body: jsonEncode({'text': 'fold the lessons'}),
            ),
          },
          {'Item': itemJson(id: 'msg_1:0', seq: 2)},
        ],
      );

      await pickCodex(tester);
      // the move went to the store; a swap would have sent SessionCreate on the link instead
      expect(box.prompts, ['/model codex high']);
      expect(find.byKey(const ValueKey('toast')), findsNothing);
      expect(find.byType(ChatScreen), findsOneWidget);

      await tester.pumpWidget(const SizedBox());
      link.close();
    },
  );

  test(
    'a past chat goes on in its folder, a copy only for an open Claude one',
    () {
      Map create(Object r) => (r as Map)['SessionCreate'] as Map;
      final open = create(
        resumeOf(const Conversation('u1', '/a', 't', 0, true), pi: false),
      );
      expect(
        (open['agent'], open['resume'], open['fork']),
        ('Claude', 'u1', true),
      );
      final pi = create(
        resumeOf(const Conversation('p1', '/b', 't', 0, true), pi: true),
      );
      expect(
        (pi['agent'], pi['resume'], pi.containsKey('fork')),
        ('Pi', 'p1', false),
      );
    },
  );
}
