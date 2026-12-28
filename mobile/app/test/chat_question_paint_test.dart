import 'dart:convert';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/chat.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/store.dart';
import 'package:femme_mobile/ui/chat.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/theme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'fixtures.dart';

S2C msg(Object json) => S2C.fromJson(jsonDecode(jsonEncode(json)) as Object);

/// A chat with [items], as its screen shows it.
Future<Link> chat(WidgetTester t, List<Object> items) async {
  SharedPreferences.setMockInitialValues({});
  ChatController.resetCaches();
  final prefs = await Prefs.load();
  final link = Link(clientInstance: 1);
  final store = Store()
    ..apply(
      msg(
        changes('Global', 10, [
          {'Session': sessionJson(status: 'Blocked', attention: 'Blocked')},
        ]),
      ),
    )
    ..apply(msg(changes({'Session': sid}, 60, items)));
  await t.pumpWidget(
    Femme(
      store: store,
      link: link,
      prefs: prefs,
      child: CupertinoApp(
        theme: femmeTheme(Brightness.light),
        home: const ChatScreen(sid: sid),
      ),
    ),
  );
  await t.pumpAndSettle();
  return link;
}

String ask(String prompt, List<String> options) => jsonEncode({
  'prompt': prompt,
  'options': options,
  'multi': false,
  'free_text': true,
  'answered': null,
  'request_id': 'toolu_01ABC',
});

/// Every place the answer [label] is drawn: is it filled with the deep pink of the one thing to
/// do there? (The tests draw a light phone.)
List<bool> painted(WidgetTester t, String label) => [
  for (final e in find.text(label).evaluate())
    t
        .widgetList<Container>(
          find.ancestor(
            of: find.byElementPredicate((x) => x == e),
            matching: find.byType(Container),
          ),
        )
        .any((c) {
          final d = c.decoration;
          return d is BoxDecoration &&
              d.color?.toARGB32() == FemmeColors.deepC.color.toARGB32();
        }),
];

void main() {
  testWidgets('no answer of a plan is painted as the one to take', (t) async {
    // as Claude sends a plan: the plan, then the question with these four answers; the first
    // one also switches every later permission question off
    const answers = [
      'Approve · bypass',
      'Approve · accept edits',
      'Approve · manual',
      'Keep planning',
    ];
    final link = await chat(t, [
      {
        'Item': itemJson(
          id: 'plan_1',
          seq: 1,
          kind: 'Plan',
          body: jsonEncode({
            'text':
                '## Boat club flyer\n1. Make a folder\n2. Write the flyer\n',
          }),
        ),
      },
      {
        'Item': itemJson(
          id: 'plan_1:ask',
          seq: 2,
          kind: 'Question',
          status: 'Pending',
          body: ask('Approve this plan and start coding?', answers),
        ),
      },
    ]);
    for (final a in answers) {
      final drawn = painted(t, a);
      expect(drawn, isNotEmpty, reason: a);
      expect(drawn, everyElement(isFalse), reason: '$a looks like the others');
    }
    await t.pumpWidget(const SizedBox());
    link.close();
  });

  testWidgets(
    'of an ordinary question the first answer stays the painted one',
    (t) async {
      final link = await chat(t, [
        {
          'Item': itemJson(
            id: 'toolu_01ABC',
            seq: 1,
            kind: 'Question',
            status: 'Pending',
            body: ask('Fold it into one lesson?', ['yes, fold it', 'no']),
          ),
        },
      ]);
      expect(painted(t, 'yes, fold it'), everyElement(isTrue));
      expect(painted(t, 'yes, fold it'), isNotEmpty);
      expect(painted(t, 'no'), everyElement(isFalse));
      await t.pumpWidget(const SizedBox());
      link.close();
    },
  );
}
