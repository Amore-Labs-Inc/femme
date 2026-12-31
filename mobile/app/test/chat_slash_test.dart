import 'package:femme_mobile/net/models.dart' show Session;
import 'package:femme_mobile/state/chat.dart';
import 'package:femme_mobile/ui/chat/slash.dart';
import 'package:flutter_test/flutter_test.dart';

import 'fixtures.dart';

void main() {
  const names = [
    'compact',
    'clear',
    'model',
    'effort',
    'goal',
    'btw',
    'context',
    'cost',
    'mcp',
    'memory',
    'login',
    'logout',
    'color',
  ];

  test('prefix matches alphabetically, then substring matches', () {
    expect(matchSlash('/co', names), ['color', 'compact', 'context', 'cost']);
    expect(matchSlash('/o', names), [
      'color',
      'compact',
      'context',
      'cost',
      'effort',
      'goal',
      'login',
      'logout',
    ]);
    expect(matchSlash('/c', names).take(2), ['clear', 'color']);
  });

  test('at most 8; nothing once a space is typed or without /', () {
    expect(matchSlash('/', names).length, 8);
    expect(matchSlash('/model ', names), isEmpty);
    expect(matchSlash('model', names), isEmpty);
    expect(matchSlash('/', ['/a', 'b']), ['a', 'b']);
  });

  test('/model picker: models, then efforts, then the prompts', () {
    final m = modelStep('/model ');
    expect(m, isA<PickModel>());
    expect((m as PickModel).choices.map((c) => c.name), [
      'opus',
      'sonnet',
      'haiku',
      'fable',
      'deepseek',
      'codex',
      'astra',
      'terra',
      'sol',
      'luna',
      'neon',
      'carbon',
      'hydrogen',
      'orchestrator-neon',
      'orchestrator',
      'qwen',
      'subq',
      'inkling',
    ]);
    final e = modelStep('/model opus ');
    expect((e as PickEffort).choices, [
      'low',
      'medium',
      'high',
      'xhigh',
      'max',
    ]);
    expect((modelStep('/model opus z') as PickEffort?), isNull);
    expect(modelStep('/model deepseek '), isNull);
    expect(modelPrompts(e.model, 'high'), ['/model opus', '/effort high']);
    expect(modelPrompts(models[4], null), [
      '/model deepseek/deepseek-v4.1-flash-ultrafast',
    ]);
  });

  test('model labels', () {
    expect(modelLabel('claude-opus-5-5'), 'opus 5.5');
    expect(modelLabel('claude-opus-5-5[1m]'), 'opus 5.5');
    expect(modelLabel('openrouter/claude-sonnet-5-5'), 'sonnet 5.5');
    expect(modelLabel('claude-haiku-4-5-20251001'), 'haiku 4.5');
    expect(
      modelLabel('deepseek/deepseek-v4.1-flash-ultrafast'),
      'deepseek-v4.1-flash-ultrafast',
    );
    expect(modelLabel(null), '');
  });

  test('a model and its effort: the effort is said once', () {
    expect(modelAndEffort('claude-opus-5-6', 'medium'), 'opus 5.6 · medium');
    expect(modelAndEffort('opus 5.6', 'medium'), 'opus 5.6 · medium');
    // the box names this agent's models with the effort in them
    expect(
      modelAndEffort('gemini-4-neon-xhigh', 'xhigh'),
      'gemini-4-neon · xhigh',
    );
    expect(modelAndEffort('gemini neon high', 'high'), 'gemini neon · high');
    // another effort than the name's: both stand, nothing is guessed
    expect(
      modelAndEffort('gemini-4-neon-high', 'xhigh'),
      'gemini-4-neon-high · xhigh',
    );
    expect(modelAndEffort('deepseek', null), 'deepseek');
    expect(modelAndEffort('deepseek', ''), 'deepseek');
    expect(modelAndEffort('xhigh', 'xhigh'), 'xhigh · xhigh', reason: 'a name');
    expect(modelAndEffort(null, 'high'), 'high');
  });

  test('a chat says its model and effort the same way', () {
    Session of(Map<String, Object?> more) =>
        Session.fromJson({...sessionJson(), ...more});
    expect(modelEffort(of({})), 'opus 5.5 · high');
    // the box starts such a chat with the effort in the model's name and none beside it
    expect(
      modelEffort(of({'model': 'gemini-4-neon-xhigh', 'effort': null})),
      'gemini-4-neon-xhigh',
    );
    // and should it ever say the effort too, it stands once
    expect(
      modelEffort(of({'model': 'gemini-4-neon-xhigh', 'effort': 'xhigh'})),
      'gemini-4-neon · xhigh',
    );
    expect(modelEffort(of({'model': null, 'effort': null})), 'claude');
  });

  test('durations', () {
    expect(duration(5000), '5s');
    expect(duration(180000), '3m');
    expect(duration(192000), '3m 12s');
    expect(duration(3840000), '1h 4m');
  });
}
