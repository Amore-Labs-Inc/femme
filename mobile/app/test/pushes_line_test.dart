import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/store.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/pushes_line.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'apps_fake.dart';

void main() {
  final again = DateTime(2026, 12, 26, 22, 19, 54);
  final now = DateTime(2026, 12, 26, 12);

  test('says that the phone hears nothing, and until when', () {
    expect(
      pushesLine((left: 0, low: true, again: again), now),
      'Phone notifications are used up until about 22:20. '
      'Look here for chats that wait.',
    );
    expect(
      pushesLine((left: 7, low: true, again: null), now),
      'Phone notifications are nearly used up. Look here for chats that wait.',
    );
    expect(pushesLine((left: 40, low: false, again: again), now), null);
    expect(pushesLine((left: 0, low: true, again: again), again), null);
    expect(pushesLine(noPushDay, now), null);
  });

  test('reads the answer of the box, and nothing out of a strange one', () {
    final secs = again.millisecondsSinceEpoch ~/ 1000;
    expect(parsePushDay('{"left":0,"low":true,"again":$secs}'), (
      left: 0,
      low: true,
      again: again,
    ));
    for (final body in ['{"left":null,"low":null,"again":null}', '[]', 'x']) {
      expect(parsePushDay(body), noPushDay, reason: body);
    }
  });

  Future<FakeBox> show(WidgetTester t, (int, String) answer) async {
    SharedPreferences.setMockInitialValues({});
    final box = FakeBox()..answers['GET /api/push'] = answer;
    await t.pumpWidget(
      Femme(
        store: Store(),
        link: box,
        prefs: await Prefs.load(),
        child: const CupertinoApp(home: PushesLine()),
      ),
    );
    await t.pump();
    return box;
  }

  testWidgets('asks the box, and again two minutes later', (t) async {
    final box = await show(t, (200, '{"left":0,"low":true,"again":null}'));
    expect(find.textContaining('are used up'), findsOneWidget);
    box.answers['GET /api/push'] = (200, '{"left":250,"low":false}');
    await t.pump(const Duration(minutes: 2));
    await t.pump();
    expect(find.textContaining('used up'), findsNothing);
    expect(box.calls, ['GET /api/push', 'GET /api/push']);
  });

  testWidgets('a box too old to know shows nothing', (t) async {
    await show(t, (404, 'not found'));
    expect(find.byType(Text), findsNothing);
  });
}
