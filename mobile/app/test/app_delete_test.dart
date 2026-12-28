import 'package:femme_mobile/state/apps.dart';
import 'package:femme_mobile/ui/box/app_delete.dart';
import 'package:femme_mobile/ui/desk.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';

import 'apps_fake.dart';
import 'apps_fixture.dart';

const _sentence = 'delete shop and its domains for good';
const _field = ValueKey('delete-sentence');
const _go = ValueKey('delete-go');

bool _enabled(WidgetTester t) =>
    t.widget<FillButton>(find.byKey(_go)).onPressed != null;

void main() {
  testWidgets(
    'what goes is listed; Delete stays off until the sentence is typed',
    (t) async {
      final box = FakeBox();
      await pumpBox(t, box, AppDeleteSheet(app: parseApp(appBody)));
      for (final w in [
        'the service shop-web-1a2b',
        'its 2 domains',
        'its Dokploy record',
      ]) {
        expect(find.text(w), findsOneWidget);
      }
      expect(find.text('Also delete its data'), findsOneWidget);
      expect(find.text(_sentence), findsOneWidget);

      // nothing is filled in, and the field offers no paste
      final field = t.widget<CupertinoTextField>(find.byKey(_field));
      expect(field.controller!.text, isEmpty);
      expect(field.enableInteractiveSelection, isFalse);
      expect(field.autocorrect, isFalse);
      // the sentence itself cannot be selected and copied
      expect(find.byType(SelectableRegion), findsNothing);
      expect(_enabled(t), isFalse);

      await t.enterText(find.byKey(_field), 'delete shop');
      await t.pump();
      expect(_enabled(t), isFalse);
      await t.enterText(find.byKey(_field), _sentence.toUpperCase());
      await t.pump();
      expect(_enabled(t), isFalse);
      await t.tap(find.byKey(_go), warnIfMissed: false);
      await settle(t);
      expect(box.calls, isEmpty);

      await t.enterText(find.byKey(_field), _sentence);
      await t.pump();
      expect(_enabled(t), isTrue);
      expect(box.calls, isEmpty);
      await closeBox(t);
    },
  );

  testWidgets('Delete sends the typed sentence; the data stays unless ticked', (
    t,
  ) async {
    final box = FakeBox()
      ..answers['POST /api/apps/shop/delete'] = (
        200,
        '{"done":"deleted shop"}',
      );
    bool? gone;
    await pumpBox(
      t,
      box,
      Builder(
        builder: (c) => CupertinoPageScaffold(
          child: Center(
            child: CupertinoButton(
              onPressed: () async =>
                  gone = await showAppDelete(c, parseApp(appBody)),
              child: const Text('open'),
            ),
          ),
        ),
      ),
    );
    await t.tap(find.text('open'));
    await settle(t);
    await t.enterText(find.byKey(_field), _sentence);
    await t.pump();
    await t.ensureVisible(find.byKey(_go));
    await t.tap(find.byKey(_go));
    await settle(t);
    expect(box.calls, ['POST /api/apps/shop/delete']);
    expect(box.sent['POST /api/apps/shop/delete'], {
      'confirm': _sentence,
      'volumes': false,
    });
    expect(gone, isTrue);
    expect(find.byType(AppDeleteSheet), findsNothing);
    await closeBox(t);
  });

  testWidgets('ticking the data sends volumes; a refusal stays on the sheet', (
    t,
  ) async {
    final box = FakeBox()
      ..answers['POST /api/apps/shop/delete'] = (
        403,
        '{"error":"only an enrolled device deletes an app"}',
      );
    await pumpBox(t, box, AppDeleteSheet(app: parseApp(appBody)));
    await t.tap(find.byKey(const ValueKey('delete-volumes')));
    await t.pump();
    await t.enterText(find.byKey(_field), _sentence);
    await t.pump();
    await t.ensureVisible(find.byKey(_go));
    await t.tap(find.byKey(_go));
    await settle(t);
    expect(box.sent['POST /api/apps/shop/delete'], {
      'confirm': _sentence,
      'volumes': true,
    });
    expect(find.text('only an enrolled device deletes an app'), findsOneWidget);
    expect(find.byType(AppDeleteSheet), findsOneWidget);
    await closeBox(t);
  });

  testWidgets('an app without data has no switch, and Cancel sends nothing', (
    t,
  ) async {
    final box = FakeBox();
    final app = parseApp(
      '{"id":"shop","delete":{"sentence":"delete shop for good","what":["x"],"volumes":false}}',
    );
    await pumpBox(t, box, AppDeleteSheet(app: app));
    expect(find.text('Also delete its data'), findsNothing);
    await t.tap(find.text('Cancel'));
    await settle(t);
    expect(box.calls, isEmpty);
    await closeBox(t);
  });
}
