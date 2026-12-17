import 'package:femme_mobile/ui/box/app_env.dart';
import 'package:femme_mobile/ui/box/reveal.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import 'apps_fake.dart';

const _reveal = 'POST /api/apps/shop/env/DATABASE_URL/reveal';
const _secret = 'postgres://shop:s3cret-A@db/shop';

Finder _eye(String name) => find.descendant(
  of: find.byKey(ValueKey('env-$name')),
  matching: find.byType(RevealButton),
);

Finder _more(String name) => find.descendant(
  of: find.byKey(ValueKey('env-$name')),
  matching: find.byIcon(CupertinoIcons.ellipsis_circle),
);

/// Every piece of text on screen, to check a value is in none of it.
String _allText(WidgetTester t) => [
  for (final w in t.widgetList<Text>(find.byType(Text)))
    w.data ?? w.textSpan?.toPlainText() ?? '',
].join('\n');

void main() {
  testWidgets('names, plain values in full, secrets masked, states in words', (
    t,
  ) async {
    final box = FakeBox();
    await pumpBox(t, box, AppEnvScreen(appId: 'shop', auth: FakeAuth()));
    expect(box.calls, ['GET /api/apps/shop/env']);
    expect(find.text('3 variables · conflict: 1 · to push: 1'), findsOneWidget);
    for (final n in ['DATABASE_URL', 'NODE_ENV', 'PORT']) {
      expect(find.text(n), findsOneWidget);
    }
    expect(find.text('production'), findsOneWidget);
    expect(find.text('3000'), findsOneWidget);
    expect(find.text('•••••••• · secret, 96 chars'), findsOneWidget);
    expect(find.text('conflict'), findsOneWidget);
    expect(find.text('to push'), findsOneWidget);
    // only the secret has an eye
    expect(_eye('DATABASE_URL'), findsOneWidget);
    expect(_eye('NODE_ENV'), findsNothing);
    await closeBox(t);
  });

  testWidgets('the eye: the phone checks, the box answers, the value shows '
      'for 30 seconds and is gone', (t) async {
    final box = FakeBox()..answers[_reveal] = (200, '{"value":"$_secret"}');
    final auth = FakeAuth();
    await pumpBox(t, box, AppEnvScreen(appId: 'shop', auth: auth));

    // a tap on the row's text is not a tap on the eye
    await t.tap(find.text('DATABASE_URL'));
    await t.pump();
    expect(auth.asked, 0);
    expect(box.writes, isEmpty);

    await t.tap(_eye('DATABASE_URL'));
    await t.pump();
    await t.pump();
    expect(auth.asked, 1);
    expect(box.writes, [_reveal]);
    expect(find.text(_secret), findsOneWidget);
    expect(find.text('hidden again in 30 s'), findsOneWidget);
    expect(find.text('Copy'), findsOneWidget);

    await t.pump(const Duration(seconds: 29));
    expect(find.text(_secret), findsOneWidget);
    expect(find.text('hidden again in 1 s'), findsOneWidget);

    await t.pump(const Duration(seconds: 1));
    expect(find.text(_secret), findsNothing);
    expect(_allText(t), isNot(contains('s3cret-A')));
    expect(find.text('•••••••• · secret, 96 chars'), findsOneWidget);
    await closeBox(t);
  });

  testWidgets('Copy puts the value on the clipboard; Hide drops it at once', (
    t,
  ) async {
    final copied = <String>[];
    t.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.platform,
      (call) async {
        if (call.method == 'Clipboard.setData') {
          copied.add((call.arguments as Map)['text'] as String);
        }
        return null;
      },
    );
    addTearDown(
      () => t.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        SystemChannels.platform,
        null,
      ),
    );
    final box = FakeBox()..answers[_reveal] = (200, '{"value":"$_secret"}');
    await pumpBox(t, box, AppEnvScreen(appId: 'shop', auth: FakeAuth()));
    await t.tap(_eye('DATABASE_URL'));
    await t.pump();
    await t.pump();
    await t.tap(find.text('Copy'));
    await t.pump();
    expect(copied, [_secret]);
    await t.tap(find.text('Hide'));
    await t.pump();
    expect(_allText(t), isNot(contains('s3cret-A')));
    await closeBox(t);
  });

  testWidgets('a phone that does not confirm: the box is not asked', (t) async {
    final box = FakeBox()..answers[_reveal] = (200, '{"value":"$_secret"}');
    final auth = FakeAuth('');
    await pumpBox(t, box, AppEnvScreen(appId: 'shop', auth: auth));
    await t.tap(_eye('DATABASE_URL'));
    await settle(t);
    expect(auth.asked, 1);
    expect(box.writes, isEmpty);
    expect(find.byType(CupertinoAlertDialog), findsNothing);

    // no passcode on the phone: said in words, still nothing asked
    auth.answer = 'Set a passcode on this phone first.';
    await t.tap(_eye('DATABASE_URL'));
    await settle(t);
    expect(find.text('Set a passcode on this phone first.'), findsOneWidget);
    expect(box.writes, isEmpty);
    await closeBox(t);
  });

  testWidgets('the value is dropped when the app leaves the foreground', (
    t,
  ) async {
    final box = FakeBox()..answers[_reveal] = (200, '{"value":"$_secret"}');
    await pumpBox(t, box, AppEnvScreen(appId: 'shop', auth: FakeAuth()));
    await t.tap(_eye('DATABASE_URL'));
    await t.pump();
    await t.pump();
    expect(find.text(_secret), findsOneWidget);

    t.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    await t.pump();
    expect(_allText(t), isNot(contains('s3cret-A')));
    t.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await t.pump();
    expect(_allText(t), isNot(contains('s3cret-A')));
    await closeBox(t);
  });

  testWidgets('a refusal or a bad answer is said without the answer in it', (
    t,
  ) async {
    final box = FakeBox()
      ..answers[_reveal] = (403, '{"error":"only an enrolled device"}');
    await pumpBox(t, box, AppEnvScreen(appId: 'shop', auth: FakeAuth()));
    await t.tap(_eye('DATABASE_URL'));
    await settle(t);
    expect(find.text('Not shown'), findsOneWidget);
    expect(find.text('only an enrolled device'), findsOneWidget);
    await t.tap(find.widgetWithText(CupertinoDialogAction, 'OK'));
    await settle(t);

    // a 200 that is not the shape: its text (the secret, say) is not quoted
    box.answers[_reveal] = (200, '{"valeu":"$_secret"}');
    await t.tap(_eye('DATABASE_URL'));
    await settle(t);
    expect(find.text('Not shown'), findsOneWidget);
    expect(_allText(t), isNot(contains('s3cret-A')));
    await closeBox(t);
  });

  testWidgets('adding a variable: a sheet with Cancel and Done, then a PUT', (
    t,
  ) async {
    final box = FakeBox()
      ..answers['PUT /api/apps/shop/env'] = (
        200,
        '{"written":["API_URL"],"pulled":[],"applied":"restart"}',
      );
    await pumpBox(t, box, AppEnvScreen(appId: 'shop', auth: FakeAuth()));
    await t.tap(find.byKey(const ValueKey('env-add')));
    await settle(t);
    expect(find.text('New variable'), findsOneWidget);
    expect(find.text('Cancel'), findsOneWidget);

    // Done is off until there is a name that can be one, and a value
    await t.enterText(find.byKey(const ValueKey('env-name')), '1BAD');
    await t.enterText(find.byKey(const ValueKey('env-value')), 'https://x');
    await t.pump();
    await t.tap(find.text('Done'));
    await settle(t);
    expect(box.writes, isEmpty);

    await t.enterText(find.byKey(const ValueKey('env-name')), 'API_URL');
    await t.pump();
    await t.tap(find.byKey(const ValueKey('env-secret')));
    await t.pump();
    await t.tap(find.text('Done'));
    await settle(t);
    expect(box.sent['PUT /api/apps/shop/env'], {
      'name': 'API_URL',
      'value': 'https://x',
      'secret': false,
      'deploy': true,
    });
    expect(find.text('Saved: the app restarted with it.'), findsOneWidget);
    await closeBox(t);
  });

  testWidgets('editing: a plain value is filled in, a secret never; Cancel '
      'sends nothing', (t) async {
    final box = FakeBox()
      ..answers['PUT /api/apps/shop/env'] = (
        200,
        '{"written":["PORT"],"applied":null}',
      );
    await pumpBox(t, box, AppEnvScreen(appId: 'shop', auth: FakeAuth()));

    await t.tap(_more('DATABASE_URL'));
    await settle(t);
    await t.tap(find.text('Set a new value'));
    await settle(t);
    final secret = t.widget<CupertinoTextField>(
      find.byKey(const ValueKey('env-value')),
    );
    expect(secret.controller!.text, isEmpty);
    expect(secret.obscureText, isTrue);
    await t.tap(find.text('Cancel'));
    await settle(t);
    expect(box.writes, isEmpty);

    await t.tap(_more('PORT'));
    await settle(t);
    await t.tap(find.text('Edit'));
    await settle(t);
    final plain = t.widget<CupertinoTextField>(
      find.byKey(const ValueKey('env-value')),
    );
    expect(plain.controller!.text, '3000');
    await t.enterText(find.byKey(const ValueKey('env-value')), '8080');
    await t.pump();
    await t.tap(find.byKey(const ValueKey('env-deploy')));
    await t.pump();
    await t.tap(find.text('Done'));
    await settle(t);
    // the secret flag is left alone when the user did not touch it
    expect(box.sent['PUT /api/apps/shop/env'], {
      'name': 'PORT',
      'value': '8080',
      'deploy': false,
    });
    await closeBox(t);
  });

  testWidgets('removing asks first', (t) async {
    final box = FakeBox()
      ..answers['DELETE /api/apps/shop/env/PORT'] = (200, '{"removed":"PORT"}');
    await pumpBox(t, box, AppEnvScreen(appId: 'shop', auth: FakeAuth()));
    await t.tap(_more('PORT'));
    await settle(t);
    await t.tap(find.text('Remove'));
    await settle(t);
    expect(find.text('Remove PORT?'), findsOneWidget);
    expect(box.writes, isEmpty);
    await t.tap(find.widgetWithText(CupertinoDialogAction, 'Remove'));
    await settle(t);
    expect(box.writes, ['DELETE /api/apps/shop/env/PORT']);
    await closeBox(t);
  });

  testWidgets('a conflict is settled by taking one side, after a question', (
    t,
  ) async {
    final box = FakeBox()
      ..answers['POST /api/apps/shop/env/sync'] = (200, '{"done":"ok"}');
    await pumpBox(t, box, AppEnvScreen(appId: 'shop', auth: FakeAuth()));
    expect(find.text('conflict: 1'), findsOneWidget);
    await t.tap(find.text("Take Dokploy's values"));
    await settle(t);
    expect(find.text("Take Dokploy's values?"), findsOneWidget);
    expect(box.writes, isEmpty);
    await t.tap(find.widgetWithText(CupertinoDialogAction, 'Take them'));
    await settle(t);
    expect(box.sent['POST /api/apps/shop/env/sync'], {'side': 'pull'});

    await t.tap(find.text("Write the vault's values"));
    await settle(t);
    await t.tap(find.widgetWithText(CupertinoDialogAction, 'Write them'));
    await settle(t);
    expect(box.sent['POST /api/apps/shop/env/sync'], {'side': 'push'});
    await closeBox(t);
  });

  testWidgets('not imported yet, and an app without an environment', (t) async {
    final box = FakeBox()
      ..answers['GET /api/apps/shop/env'] = (
        200,
        '{"imported":false,"vars":[]}',
      )
      ..answers['GET /api/apps/metrics/env'] = (
        400,
        '{"error":"metrics is not a Dokploy app"}',
      );
    await pumpBox(t, box, AppEnvScreen(appId: 'shop', auth: FakeAuth()));
    expect(find.textContaining('Not in the vault yet'), findsOneWidget);
    await closeBox(t);
    await pumpBox(t, box, AppEnvScreen(appId: 'metrics', auth: FakeAuth()));
    expect(find.text('metrics is not a Dokploy app'), findsOneWidget);
    await closeBox(t);
  });
}
