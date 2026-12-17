import 'package:femme_mobile/ui/box/app_detail.dart';
import 'package:femme_mobile/ui/box/app_dot.dart';
import 'package:femme_mobile/ui/box/apps.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';

import 'apps_fake.dart';

void main() {
  testWidgets(
    'the Box row counts the apps in use and the ones with a problem',
    (t) async {
      final box = FakeBox();
      await pumpBox(
        t,
        box,
        const CupertinoPageScaffold(child: Center(child: AppsSection())),
      );
      expect(find.text('Apps'), findsOneWidget);
      expect(find.text('4 · 1▲'), findsOneWidget);
      expect(box.calls, ['GET /api/apps']);

      await t.tap(find.text('Apps'));
      await settle(t);
      expect(find.byType(AppsScreen), findsOneWidget);
      await closeBox(t);
    },
  );

  testWidgets('an old box: the row says to update it', (t) async {
    final box = FakeBox()..answers['GET /api/apps'] = (404, '');
    await pumpBox(
      t,
      box,
      const CupertinoPageScaffold(child: Center(child: AppsSection())),
    );
    expect(find.text('the box is too old for apps: update it'), findsOneWidget);
    await closeBox(t);
  });

  testWidgets(
    'the list: sections, a status word on every row, problems below',
    (t) async {
      final box = FakeBox();
      await pumpBox(t, box, const AppsScreen());
      for (final header in ['Acme', 'hosta · Dokploy', 'boxa · services']) {
        expect(find.text(header), findsOneWidget);
      }
      // the word, not only the dot
      expect(find.text('up'), findsNWidgets(3));
      expect(find.text('error'), findsOneWidget);
      expect(find.text('stopped'), findsOneWidget);
      expect(find.byType(AppDot), findsWidgets);
      expect(find.text('Shop: the public site'), findsOneWidget);
      await t.scrollUntilVisible(find.textContaining('hostb'), 200);
      expect(find.text('▲ hostb: could not be reached'), findsOneWidget);
      expect(box.writes, isEmpty);
      await closeBox(t);
    },
  );

  testWidgets('All asks the box for the apps not in use too', (t) async {
    final box = FakeBox();
    await pumpBox(t, box, const AppsScreen());
    expect(box.calls, ['GET /api/apps']);
    await t.tap(find.text('All'));
    await settle(t);
    expect(box.calls.last, 'GET /api/apps?all=1');
    expect(find.text('not in use'), findsWidgets);
    await t.tap(find.text('In use'));
    await settle(t);
    expect(box.calls.last, 'GET /api/apps');
    await closeBox(t);
  });

  testWidgets('pulling down makes the box look again now', (t) async {
    final box = FakeBox()
      ..answers['GET /api/apps?fresh=1'] = (200, '{"apps":[],"problems":[]}');
    await pumpBox(t, box, const AppsScreen());
    await t.drag(find.text('Acme'), const Offset(0, 300));
    await settle(t);
    await t.pump(const Duration(seconds: 1));
    expect(box.calls, contains('GET /api/apps?fresh=1'));
    expect(find.text('no apps in use'), findsOneWidget);
    await closeBox(t);
  });

  testWidgets('a row opens the app; tapping elsewhere does not', (t) async {
    final box = FakeBox();
    await pumpBox(t, box, const AppsScreen());
    await t.tap(find.text('Acme'));
    await settle(t);
    expect(find.byType(AppDetailScreen), findsNothing);
    await t.tap(find.text('shop'));
    await settle(t);
    expect(find.byType(AppDetailScreen), findsOneWidget);
    expect(box.calls, contains('GET /api/apps/shop'));
    expect(box.writes, isEmpty);
    await closeBox(t);
  });
}
