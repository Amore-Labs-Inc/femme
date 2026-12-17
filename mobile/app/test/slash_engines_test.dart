import 'package:femme_mobile/net/models.dart';
import 'package:femme_mobile/ui/chat/slash.dart';
import 'package:femme_mobile/ui/new_chat.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:flutter_test/flutter_test.dart';

ModelChoice m(String name) => models.firstWhere((c) => c.name == name);

void main() {
  test('another engine, or any model in a non-Claude chat, needs a chat of its own', () {
    expect(needsNewChat(Agent.claude, m('opus')), isFalse);
    expect(needsNewChat(Agent.claude, m('deepseek')), isFalse);
    expect(needsNewChat(Agent.claude, m('codex')), isTrue);
    expect(needsNewChat(Agent.pi, m('sonnet')), isTrue);
  });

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
