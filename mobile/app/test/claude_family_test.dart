// The phone names a Claude model by its family (`opus`): the daemon picks the family's newest
// model, and its list (`GET /api/models`) says which that is, for the labels.
import 'dart:convert';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/chat.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/store.dart';
import 'package:femme_mobile/ui/chat.dart';
import 'package:femme_mobile/ui/chat/composer.dart';
import 'package:femme_mobile/ui/chats.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/desk.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:package_info_plus/package_info_plus.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'fixtures.dart';

/// An online box that keeps the chats it was asked to create and the prompts it was sent, and
/// answers `/api/models` with [list] (null: an older box, 404).
class FamilyBox extends Link {
  FamilyBox({this.list}) : super(clientInstance: 1);
  final String? list;
  final created = <Map>[];
  final prompts = <String>[];

  @override
  bool get isOnline => true;

  @override
  Future<Resp> req(
    Object req, {
    String? op,
    Duration? timeout,
    bool resend = true,
    bool track = true,
  }) async {
    final r = req as Map;
    if (r['SessionCreate'] case final Map c) {
      created.add(c);
      return const Resp('Session', sid);
    }
    if (r['Prompt'] case final Map p) {
      prompts.add(p['text'] as String);
      return const Resp('Ok', null);
    }
    if (r.containsKey('Folders')) {
      return const Resp('Folders', {'path': '/home/cem', 'names': <String>[]});
    }
    if (r['BoardApi'] case final Map b when b['path'] == '/api/models') {
      return Resp('BoardApi', {
        'status': list == null ? 404 : 200,
        'body': list ?? 'not found',
      });
    }
    // nothing else of the board is on this box (the managers and offers, for one)
    if (r.containsKey('BoardApi')) {
      return const Resp('BoardApi', {'status': 404, 'body': 'not found'});
    }
    throw const FemmeError('BadRequest', 'not in this test');
  }
}

String listOf(String opus) => jsonEncode({
  'claude': {
    'opus': opus,
    'sonnet': 'claude-sonnet-5-6',
    'haiku': 'claude-haiku-5-5',
    'fable': 'claude-fable-5-2',
  },
});

/// [home] over a store holding one idle Claude chat, connected to [box].
Future<void> open(WidgetTester t, FamilyBox box, Widget home) async {
  SharedPreferences.setMockInitialValues({});
  PackageInfo.setMockInitialValues(
    appName: 'FEMME',
    packageName: 'x',
    version: '1.0.0',
    buildNumber: '1',
    buildSignature: '',
  );
  ChatController.resetCaches();
  final prefs = await Prefs.load();
  final store = Store()..attachRequester(box);
  store.apply(
    S2C.fromJson(
      jsonDecode(
        jsonEncode(
          changes('Global', 10, [
            {'Session': sessionJson(status: 'Idle')},
          ]),
        ),
      ) as Object,
    ),
  );
  store.onOnline();
  await t.pumpWidget(
    Femme(
      store: store,
      link: box,
      prefs: prefs,
      child: CupertinoApp(home: home),
    ),
  );
  await t.pumpAndSettle();
}

Future<void> close(WidgetTester t, FamilyBox box) async {
  await t.pumpWidget(const SizedBox());
  box.close();
}

Future<void> modelSheet(WidgetTester t) async {
  await t.enterText(
    find.descendant(
      of: find.byType(Composer),
      matching: find.byType(CupertinoTextField),
    ),
    '/model',
  );
  await t.pump();
  await t.tap(find.byIcon(CupertinoIcons.arrow_up));
  await t.pumpAndSettle();
}

void main() {
  test('one built-in table: a family reads as its newest model', () {
    expect(familyLabel('opus'), 'opus 5.6');
    expect(familyLabel('sonnet'), 'sonnet 5.6');
    expect(familyLabel('haiku'), 'haiku 5.5');
    expect(familyLabel('fable'), 'fable 5.2');
    expect(familyLabel('opus', {'opus': 'claude-opus-5-7'}), 'opus 5.7');
    expect(familyLabel('deepseek'), 'deepseek');
  });

  testWidgets('the + sheet creates with the family', (t) async {
    final box = FamilyBox();
    await open(t, box, const ChatsTab());
    await t.tap(find.bySemanticsLabel('New chat'));
    await t.pumpAndSettle();
    await t.tap(find.widgetWithText(MenuAction, 'New chat'));
    await t.pumpAndSettle();
    expect(box.created.single['model'], 'opus');
    await close(t, box);
  });

  testWidgets(
    'the New chat form creates with the family, labelled by the box',
    (t) async {
      final box = FamilyBox(list: listOf('claude-opus-5-7'));
      await open(t, box, const ChatsTab());
      await t.tap(find.bySemanticsLabel('New chat'));
      await t.pumpAndSettle();
      await t.tap(find.text('New chat in a folder…'));
      await t.pumpAndSettle();
      expect(find.text('opus 5.7'), findsOneWidget);
      await t.tap(find.text('Start'));
      await t.pumpAndSettle();
      expect(box.created.single['model'], 'opus');
      await close(t, box);
    },
  );

  testWidgets("a folder header's + creates with the family", (t) async {
    final box = FamilyBox();
    await open(t, box, const ChatsTab());
    await t.tap(find.bySemanticsLabel(RegExp('^New chat in ')));
    await t.pumpAndSettle();
    expect(box.created.single['model'], 'opus');
    await close(t, box);
  });

  testWidgets('/model reads the box\'s list; opus then high sends the family', (
    t,
  ) async {
    final box = FamilyBox(list: listOf('claude-opus-5-7'));
    await open(t, box, const ChatScreen(sid: sid));
    await modelSheet(t);
    expect(find.text('opus 5.7  ✓'), findsOneWidget);
    expect(find.text('sonnet 5.6'), findsOneWidget);
    await t.tap(find.byKey(const ValueKey('model-opus')));
    await t.pumpAndSettle();
    expect(find.text('opus 5.7: how hard it thinks'), findsOneWidget);
    await t.tap(find.byKey(const ValueKey('effort-high')));
    await t.pumpAndSettle();
    expect(box.prompts, ['/model opus', '/effort high']);
    await close(t, box);
  });

  testWidgets('/model with no list reads the built-in table', (t) async {
    final box = FamilyBox();
    await open(t, box, const ChatScreen(sid: sid));
    await modelSheet(t);
    expect(find.text('opus 5.6  ✓'), findsOneWidget);
    await close(t, box);
  });
}
