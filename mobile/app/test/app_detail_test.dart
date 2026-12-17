import 'package:femme_mobile/state/apps.dart';
import 'package:femme_mobile/ui/box/app_delete.dart';
import 'package:femme_mobile/ui/box/app_detail.dart';
import 'package:femme_mobile/ui/box/app_env.dart';
import 'package:femme_mobile/ui/box/app_pages.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';

import 'apps_fake.dart';
import 'apps_fixture.dart';

const _fromList = AppInfo(
  id: 'shop',
  source: 'dokploy',
  where: 'hosta',
  status: 'up',
  inUse: true,
);

void main() {
  testWidgets('status, deploy, the actions the box names, no admin CLI', (
    t,
  ) async {
    final box = FakeBox();
    await pumpBox(t, box, const AppDetailScreen(app: _fromList));
    expect(box.calls, ['GET /api/apps/shop']);
    expect(find.text('up · hosta'), findsOneWidget);
    expect(find.textContaining('deployed '), findsOneWidget);
    for (final a in ['Deploy', 'Restart', 'Stop']) {
      expect(find.widgetWithText(CupertinoButton, a), findsOneWidget);
    }
    expect(find.text('Start'), findsNothing);
    expect(find.text('Redeploy'), findsNothing);
    expect(find.text('No admin CLI'), findsOneWidget);
    expect(find.text('Environment'), findsOneWidget);
    expect(find.text('3'), findsOneWidget);
    expect(find.text('2'), findsOneWidget);
    for (final row in ['Domains', 'Notes', 'Events', 'Logs', 'Delete…']) {
      expect(find.text(row), findsOneWidget);
    }
    await closeBox(t);
  });

  testWidgets('an app with an admin command shows it; one that cannot be '
      'deleted or has no environment has no such row', (t) async {
    final box = FakeBox()
      ..answers['GET /api/apps/mail'] = (
        200,
        '{"id":"mail","source":"systemd","where":"boxa","status":"stopped",'
            '"in_use":false,"admin_cli":true,"admin":{"cli":"mail-cli"},'
            '"actions":["start"],"delete":null}',
      );
    await pumpBox(t, box, const AppDetailScreen(app: AppInfo(id: 'mail')));
    expect(find.text('stopped · boxa · not in use'), findsOneWidget);
    expect(find.textContaining('mail-cli', findRichText: true), findsOneWidget);
    expect(find.text('No admin CLI'), findsNothing);
    expect(find.widgetWithText(CupertinoButton, 'Start'), findsOneWidget);
    expect(find.text('Stop'), findsNothing);
    expect(find.text('Environment'), findsNothing);
    expect(find.text('Delete…'), findsNothing);
    await closeBox(t);
  });

  testWidgets('Stop asks first; nothing is sent on Cancel', (t) async {
    final box = FakeBox()
      ..answers['POST /api/apps/shop/action'] = (
        200,
        '{"done":"stopped shop"}',
      );
    await pumpBox(t, box, const AppDetailScreen(app: _fromList));
    await t.tap(find.widgetWithText(CupertinoButton, 'Stop'));
    await settle(t);
    expect(find.text('Stop shop?'), findsOneWidget);
    expect(box.writes, isEmpty);
    await t.tap(find.widgetWithText(CupertinoDialogAction, 'Cancel'));
    await settle(t);
    expect(box.writes, isEmpty);

    await t.tap(find.widgetWithText(CupertinoButton, 'Stop'));
    await settle(t);
    await t.tap(find.widgetWithText(CupertinoDialogAction, 'Stop'));
    await settle(t);
    expect(box.writes, ['POST /api/apps/shop/action']);
    expect(box.sent['POST /api/apps/shop/action'], {'action': 'stop'});
    expect(find.text('stopped shop'), findsOneWidget);
    await closeBox(t);
  });

  testWidgets('Deploy asks first too; Restart runs at once', (t) async {
    final box = FakeBox()
      ..answers['POST /api/apps/shop/action'] = (200, '{"done":"ok"}');
    await pumpBox(t, box, const AppDetailScreen(app: _fromList));
    await t.tap(find.widgetWithText(CupertinoButton, 'Deploy'));
    await settle(t);
    expect(find.text('Deploy shop?'), findsOneWidget);
    expect(box.writes, isEmpty);
    await t.tap(find.widgetWithText(CupertinoDialogAction, 'Cancel'));
    await settle(t);

    await t.tap(find.widgetWithText(CupertinoButton, 'Restart'));
    await settle(t);
    expect(box.sent['POST /api/apps/shop/action'], {'action': 'restart'});
    await closeBox(t);
  });

  testWidgets('a refused action shows the box\'s words', (t) async {
    final box = FakeBox()
      ..answers['POST /api/apps/shop/action'] = (
        400,
        '{"error":"hosta carries other apps"}',
      );
    await pumpBox(t, box, const AppDetailScreen(app: _fromList));
    await t.tap(find.widgetWithText(CupertinoButton, 'Restart'));
    await settle(t);
    expect(find.text('Restart failed'), findsOneWidget);
    expect(find.text('hosta carries other apps'), findsOneWidget);
    await t.tap(find.widgetWithText(CupertinoDialogAction, 'OK'));
    await settle(t);
    await closeBox(t);
  });

  testWidgets(
    'the rows open the environment, events, logs and the delete sheet',
    (t) async {
      final box = FakeBox()
        ..answers['GET /api/apps/shop/logs?tail=200'] = (
          200,
          '{"lines":"listening on 3000\\nGET / 200 [DATABASE_URL]"}',
        );
      await pumpBox(t, box, const AppDetailScreen(app: _fromList));

      await t.tap(find.text('Environment'));
      await settle(t);
      expect(find.byType(AppEnvScreen), findsOneWidget);
      await t.pageBack();
      await settle(t);

      await t.tap(find.text('Events'));
      await settle(t);
      expect(find.byType(AppEventsScreen), findsOneWidget);
      expect(find.text('deploy failed'), findsOneWidget);
      expect(find.text('build exited 1'), findsOneWidget);
      await t.pageBack();
      await settle(t);

      await t.tap(find.text('Logs'));
      await settle(t);
      expect(box.calls, contains('GET /api/apps/shop/logs?tail=200'));
      final logs = t.widget<Text>(
        find.descendant(
          of: find.byKey(const ValueKey('app-logs')),
          matching: find.byType(Text),
        ),
      );
      expect(logs.data, contains('GET / 200 [DATABASE_URL]'));
      expect(logs.style!.fontFamily, 'JetBrains Mono NL');
      expect(
        find.ancestor(
          of: find.byWidget(logs),
          matching: find.byType(SelectableRegion),
        ),
        findsOneWidget,
      );
      await t.pageBack();
      await settle(t);

      await t.scrollUntilVisible(find.text('Delete…'), 200);
      await t.tap(find.text('Delete…'));
      await settle(t);
      expect(find.byType(AppDeleteSheet), findsOneWidget);
      expect(box.writes, isEmpty);
      await closeBox(t);
    },
  );

  testWidgets('notes are selectable text; Edit saves them with a PATCH', (
    t,
  ) async {
    final box = FakeBox()
      ..answers['PATCH /api/apps/shop'] = (
        200,
        appBody.replaceFirst('Ask before a deploy on Fridays.', 'New note.'),
      );
    await pumpBox(t, box, AppNotesScreen(app: parseApp(appBody)));
    expect(find.text('Ask before a deploy on Fridays.'), findsOneWidget);
    expect(find.byType(SelectableRegion), findsOneWidget);

    // a tap on the text does nothing
    await t.tap(find.text('Ask before a deploy on Fridays.'));
    await settle(t);
    expect(find.byKey(const ValueKey('notes-field')), findsNothing);

    await t.tap(find.text('Edit'));
    await settle(t);
    expect(find.text('Cancel'), findsOneWidget);
    await t.enterText(find.byKey(const ValueKey('notes-field')), 'New note.');
    await t.tap(find.text('Done'));
    await settle(t);
    expect(box.sent['PATCH /api/apps/shop'], {'notes': 'New note.'});
    expect(find.text('New note.'), findsOneWidget);
    await closeBox(t);
  });

  testWidgets('Cancel in the notes sheet sends nothing', (t) async {
    final box = FakeBox();
    await pumpBox(t, box, AppNotesScreen(app: parseApp(appBody)));
    await t.tap(find.text('Edit'));
    await settle(t);
    await t.enterText(find.byKey(const ValueKey('notes-field')), 'x');
    await t.tap(find.text('Cancel'));
    await settle(t);
    expect(box.calls, isEmpty);
    await closeBox(t);
  });
}
