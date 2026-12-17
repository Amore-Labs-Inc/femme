import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/apps.dart';
import 'package:femme_mobile/ui/box/keys.dart';
import 'package:femme_mobile/ui/box/reveal.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:local_auth/local_auth.dart';

import 'apps_fake.dart';

const _gate = 'GET /api/apps/events?last=1';
const _reveal = 'POST /api/apps/vault/GROQ_KEY/reveal';

Widget _page(FakeAuth auth) => CupertinoPageScaffold(
  child: ListView(children: [VaultKeysSection(auth: auth)]),
);

void main() {
  test('the vault list is the request the daemon knows as Keys(List)', () {
    expect(Req.vaultKeys, {'Keys': 'List'});
    expect(const Resp('Keys', <Object?>[]).vaultKeys, isEmpty);
  });

  test('the vault rows are read by name', () {
    final k = parseVaultKeys([
      {'name': 'STRIPE_KEY', 'about': 'payments', 'added': 1797000000000},
      {'name': 'GROQ_KEY', 'about': '', 'added': 0},
      {'about': 'no name'},
    ]);
    expect(k.map((x) => x.name), ['GROQ_KEY', 'STRIPE_KEY']);
    expect(k[1].about, 'payments');
    expect(k[0].added, isNull);
    expect(() => parseVaultKeys(null), throwsFormatException);
  });

  test('why the phone did not check, in words; a cancel says nothing', () {
    expect(authProblem(LocalAuthExceptionCode.userCanceled), '');
    expect(authProblem(LocalAuthExceptionCode.systemCanceled), '');
    expect(
      authProblem(LocalAuthExceptionCode.noCredentialsSet),
      contains('passcode'),
    );
    expect(
      authProblem(LocalAuthExceptionCode.biometricLockout),
      contains('Too many tries'),
    );
    expect(authProblem(LocalAuthExceptionCode.deviceError), isNotEmpty);
  });

  testWidgets('the vault lists names; the eye shows a value for 30 seconds', (
    t,
  ) async {
    final box = FakeBox()
      ..answers[_gate] = (200, '{"events":[]}')
      ..answers[_reveal] = (200, '{"value":"gsk-s3cret-A"}')
      ..vault = [
        {'name': 'GROQ_KEY', 'about': 'speech to text', 'added': 1797000000000},
      ];
    final auth = FakeAuth();
    await pumpBox(t, box, _page(auth));
    expect(box.calls, [_gate]);
    expect(box.vaultAsks, 1);
    expect(find.text('GROQ_KEY'), findsOneWidget);
    expect(find.text('speech to text'), findsOneWidget);
    expect(find.text('••••••••'), findsOneWidget);

    await t.tap(find.byType(RevealButton));
    await t.pump();
    await t.pump();
    expect(auth.asked, 1);
    expect(box.writes, [_reveal]);
    expect(find.text('gsk-s3cret-A'), findsOneWidget);

    await t.pump(const Duration(seconds: 30));
    expect(find.text('gsk-s3cret-A'), findsNothing);
    expect(find.text('••••••••'), findsOneWidget);
    // the gate is asked once, the list again every 30 s
    expect(box.calls.where((c) => c == _gate).length, 1);
    await closeBox(t);
  });

  testWidgets('not confirmed: no value is asked for', (t) async {
    final box = FakeBox()
      ..answers[_gate] = (200, '{"events":[]}')
      ..vault = [
        {'name': 'GROQ_KEY', 'about': '', 'added': 0},
      ];
    final auth = FakeAuth('');
    await pumpBox(t, box, _page(auth));
    await t.tap(find.byType(RevealButton));
    await settle(t);
    expect(auth.asked, 1);
    expect(box.writes, isEmpty);
    await closeBox(t);
  });

  testWidgets('a box too old for the routes is never sent the vault request', (
    t,
  ) async {
    // FakeBox throws on a Keys request while `vault` is null
    final box = FakeBox()..answers[_gate] = (404, '');
    await pumpBox(t, box, _page(FakeAuth()));
    expect(box.calls, [_gate]);
    expect(box.vaultAsks, 0);
    expect(find.text('Key vault'), findsNothing);
    await closeBox(t);
  });
}
