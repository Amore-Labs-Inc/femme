import 'package:femme_mobile/net/models.dart';
import 'package:femme_mobile/ui/chat/header.dart';
import 'package:flutter_test/flutter_test.dart';

import 'fixtures.dart';

Session chat({
  String agent = 'Codex',
  String mode = 'Headless',
  String? agentSid = 'thr-1',
}) {
  final j = sessionJson(cwd: '/work/app');
  j['agent'] = agent;
  j['mode'] = mode;
  j['agent_sid'] = agentSid;
  return Session.fromJson(j);
}

void main() {
  test('every engine forks its own conversation, as a headless chat', () {
    for (final agent in [
      'Claude',
      'Codex',
      'Pi',
      'Antigravity',
      'Opencode',
    ]) {
      final req = forkOf(chat(agent: agent));
      expect(req, isNotNull, reason: agent);
      final body = (req! as Map)['SessionCreate'] as Map;
      expect(body['fork'], true, reason: agent);
      expect(body['resume'], 'thr-1', reason: agent);
      expect(body['cwd'], '/work/app', reason: agent);
      expect(body['mode'], 'Headless', reason: agent);
    }
  });

  test('a shell, a terminal chat, and a chat with no engine id cannot fork', () {
    expect(forkOf(chat(agent: 'Shell')), isNull);
    expect(forkOf(chat(mode: 'Tui')), isNull);
    expect(forkOf(chat(mode: 'Tui', agent: 'Opencode')), isNull);
    expect(forkOf(chat(agentSid: null)), isNull);
    expect(forkOf(chat(agentSid: '')), isNull);
  });
}
