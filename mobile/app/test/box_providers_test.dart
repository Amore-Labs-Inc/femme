import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/providers.dart';
import 'package:flutter_test/flutter_test.dart';

const _body = '''
{"providers":[
  {"id":"codex","name":"OpenAI","used_for":"Codex","how":"browser","signed_in":false,"who":null,
   "login":{"url":"https://auth.openai.com/codex/device","code":"ABCD-1234","state":"waiting","message":""}},
  {"id":"antigravity","name":"Google Antigravity","used_for":"agy","how":"browser","signed_in":true,
   "who":"me@example.com","login":{"url":"https://accounts.google.com/x","code":null,"state":"waiting","message":""}},
  {"id":"subquadratic","name":"Subquadratic","used_for":"opencode","how":"key","signed_in":true,"who":null,"login":null},
  {"id":"deepseek","name":"DeepSeek","used_for":"opencode","how":"key","signed_in":false,"login":null},
  {"id":"openai-done","name":"X","how":"browser","signed_in":true,
   "login":{"url":"","state":"failed","message":"sign-in timed out"}}
]}
''';

void main() {
  test('the providers list is read', () {
    final l = parseProviders(_body);
    expect(l.map((p) => p.id), [
      'codex',
      'antigravity',
      'subquadratic',
      'deepseek',
      'openai-done',
    ]);
    expect(l[0].browser, isTrue);
    expect(l[0].usedFor, 'Codex');
    expect(l[0].login!.code, 'ABCD-1234');
    expect(l[0].login!.waiting, isTrue);
    expect(l[1].login!.code, isNull);
    expect(l[1].who, 'me@example.com');
    expect(l[2].browser, isFalse);
    expect(l[2].login, isNull);
    expect(l[4].usedFor, '');
    expect(l[4].login!.failed, isTrue);
    expect(l[4].login!.message, 'sign-in timed out');
    expect(providersWaiting(l), isTrue);
    expect(providersWaiting(l.sublist(2)), isFalse);
  });

  test('the status words', () {
    final l = parseProviders(_body);
    expect(l.map(providerStatus), [
      'not signed in',
      'signed in as me@example.com',
      'key set',
      'no key',
      'signed in',
    ]);
  });

  test('a bad answer throws', () {
    expect(() => parseProviders('{}'), throwsFormatException);
    expect(() => parseProviders('not json'), throwsFormatException);
  });

  test('a daemon without the routes is too old', () {
    expect(
      describeProvidersError(const FemmeError('Http404', 'not found')),
      'the box is too old for model providers',
    );
    expect(describeProvidersError(const FemmeError('Http500', 'boom')), 'boom');
  });
}
