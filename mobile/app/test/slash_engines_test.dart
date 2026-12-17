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
      expect(movePrompt(m('antigravity'), null), '/model antigravity');
      expect(movePrompt(m('subq'), null), '/model subq');
      expect(movePrompt(m('inkling'), null), '/model inkling');
      expect(movePrompt(m('deepseek'), null), '/model deepseek');
      expect(movePrompt(m('opus'), 'high'), '/model opus high');
      expect(movePrompt(m('fable'), null), '/model fable');
      expect(movePrompt(m('codex'), 'high'), '/model codex');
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

  testWidgets(
    'picking codex in a chat that ran sends /model codex; a refusal shows why',
    (tester) async {
      SharedPreferences.setMockInitialValues({});
      ChatController.resetCaches();
      final prefs = await Prefs.load();
      final box = BoxStub();
      final store = Store()..attachRequester(box);
      final link = Link(clientInstance: 1);
      store.apply(
        S2C.fromJson(
          jsonDecode(
            jsonEncode(
              changes('Global', 10, [
                {'Session': sessionJson(status: 'Idle')},
              ]),
            ),
          ) as Object,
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
      final field = find.descendant(
        of: find.byType(Composer),
        matching: find.byType(CupertinoTextField),
      );

      Future<void> pickCodex() async {
        await tester.enterText(field, '/model codex');
        await tester.pump();
        await tester.tap(find.text('model codex'));
        await tester.pump();
        await tester.pump();
      }

      await pickCodex();
      expect(box.prompts, ['/model codex']);
      expect(find.byKey(const ValueKey('toast')), findsNothing);

      box.refuse = const FemmeError(
        'Conflict',
        'a turn is running: wait for it to end or interrupt it',
      );
      await pickCodex();
      expect(box.prompts, ['/model codex', '/model codex']);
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
