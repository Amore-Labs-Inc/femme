import 'package:femme_mobile/state/box.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  final now = DateTime.utc(2026, 12, 17, 12);
  final unix = now.millisecondsSinceEpoch ~/ 1000;

  test('no codex key: no card, bad JSON too', () {
    expect(CodexState.fromBody('{"cswap":null,"aws":null}'), isNull);
    expect(CodexState.fromBody('not json'), isNull);
    // the desktop fixture nests the body under `accounts`
    expect(
      CodexState.fromBody('{"accounts":{"codex":{"accounts":[]}}}'),
      isNotNull,
    );
  });

  test('a full codex body: rows, windows, caps, login', () {
    final s = CodexState.fromBody('''
{"codex":{"active":1,"rotate":true,
 "accounts":[
  {"number":1,"email":"a@b.c","plan":"plus","active":true,"disabled":false,
   "signed_in":true,"problem":null,
   "usage":{"windows":[{"label":"5h","used_percent":12.4,"resets_at":${unix + 3600}},
                       {"label":"7d","used_percent":140,"resets_at":${unix + 86400}}]},
   "usage_at":${unix - 60},
   "caps":{"five_hour":95,"weekly":80},"cap_set":{"five_hour":null,"weekly":80},"limited":false},
  {"number":2,"email":null,"plan":null,"active":false,"disabled":true,
   "signed_in":false,"problem":"sign in again","usage":null,"usage_at":null,
   "caps":{"five_hour":95,"weekly":95},"cap_set":{"five_hour":60,"weekly":null},"limited":true}
 ],
 "login":{"url":"https://auth.openai.com/codex/device","code":"ABCD-12345","state":"waiting","message":""}
}}''')!;
    expect(s.active, 1);
    expect(s.rotate, isTrue);
    final a = s.accounts[0];
    expect(a.title, 'a@b.c');
    expect(a.plan, 'plus');
    expect(a.fiveHour!.pct, 12.4);
    expect(
      a.fiveHour!.resetsAt,
      DateTime.fromMillisecondsSinceEpoch((unix + 3600) * 1000),
    );
    expect(a.sevenDay!.pct, 100, reason: 'a bar never passes 100 %');
    expect(a.caps, (95, 80));
    expect(a.capSet, (null, 80));
    expect(a.note, isNull);
    expect(a.usageNote(now), isNull);

    final b = s.accounts[1];
    expect(b.title, 'account 2');
    expect(b.fiveHour, isNull);
    expect(b.capSet, (60, null));
    expect(b.disabled, isTrue);
    expect(b.limited, isTrue);
    expect(b.note, ('sign in again', Level.bad));
    expect(b.usageNote(now), 'usage unknown');

    expect(s.login!.state, CodexLoginState.waiting);
    expect(s.login!.code, 'ABCD-12345');
  });

  test(
    'missing caps fall back to the default; out-of-range caps are dropped',
    () {
      final a = CodexAccount.fromJson({
        'number': 3,
        'caps': {'five_hour': 10, 'weekly': 120},
        'cap_set': {'five_hour': 10, 'weekly': 120},
      })!;
      expect(a.caps, (codexCapDefault, codexCapDefault));
      expect(a.capSet, (null, null));
      expect(
        CodexAccount.fromJson({'number': 4})!.signedIn,
        isFalse,
        reason: 'fail closed: a missing signed_in is not signed in',
      );
      expect(CodexAccount.fromJson({'email': 'x'}), isNull);
    },
  );

  test('a problem with the account still signed in is a warning', () {
    final a = CodexAccount.fromJson({
      'number': 1,
      'signed_in': true,
      'problem': 'past every cap',
    })!;
    expect(a.note, ('past every cap', Level.warn));
  });

  test('stale usage says how old it is', () {
    final a = CodexAccount.fromJson({
      'number': 1,
      'signed_in': true,
      'usage': {
        'windows': [
          {'label': '5h', 'used_percent': 3},
        ],
      },
      'usage_at': unix - 20 * 60,
    })!;
    expect(a.usageNote(now), 'usage read 20m ago');
  });

  test('cap range, percent clamp, window labels, login states', () {
    expect(validCodexCap(null), isTrue);
    expect(validCodexCap(49), isFalse);
    expect(validCodexCap(50), isTrue);
    expect(validCodexCap(99), isTrue);
    expect(validCodexCap(100), isFalse);
    expect(validCodexCaps((50, null)), isTrue);
    expect(validCodexCaps((50, 100)), isFalse);

    expect(clampPercent(150), 100);
    expect(clampPercent(-3), 0);
    expect(clampPercent(double.nan), 0);
    expect(clampPercent(42.5), 42.5);

    expect(codexWindowLabel('5h'), '5 h');
    expect(codexWindowLabel('7d'), '7 d');
    expect(codexWindowLabel('other'), 'other');

    expect(codexLoginState('done'), CodexLoginState.done);
    expect(codexLoginState('failed'), CodexLoginState.failed);
    expect(codexLoginState('waiting'), CodexLoginState.waiting);
    expect(codexLoginState('something new'), CodexLoginState.waiting);
    expect(codexLoginState(null), CodexLoginState.waiting);
  });
}
