// A table in a chat as it comes from the box: word by word, then the finished row, then a piece
// of text that was late.
import 'dart:convert';

import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/chat.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/ui/app.dart';
import 'package:femme_mobile/ui/chat.dart';
import 'package:femme_mobile/ui/chat/rows.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/table/in_chat.dart';
import 'package:femme_mobile/ui/table/page.dart';
import 'package:femme_mobile/ui/theme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'demo_fake.dart';
import 'fixtures.dart';

void main() {
  testWidgets('written word by word, finished, opened, closed', (t) async {
    final m = made(quiet: true, talk: true);
    t.view
      ..devicePixelRatio = 1
      ..physicalSize = const Size(393, 852);
    addTearDown(t.view.reset);
    SharedPreferences.setMockInitialValues({});
    ChatController.resetCaches();
    final prefs = await Prefs.load();
    await t.pumpWidget(
      Femme(
        store: m.store,
        link: m.link,
        prefs: prefs,
        org: m.org,
        child: CupertinoApp(
          theme: femmeTheme(Brightness.light),
          home: const Shell(),
        ),
      ),
    );
    addTearDown(() {
      m.org.dispose();
      m.store.dispose();
    });
    Future<void> settle() async {
      for (var i = 0; i < 8; i++) {
        await t.pump(const Duration(milliseconds: 100));
      }
    }

    await settle();
    await t.tap(find.byKey(const ValueKey('home-menu')));
    await settle();
    await t.tap(find.byKey(const ValueKey('menu-desk')));
    await settle();
    final chat = t.widget<ChatScreen>(find.byType(ChatScreen)).sid;

    void row(int rev, String status, String? text) => m.store.apply(
      S2C.fromJson(
        jsonDecode(
          jsonEncode(
            changes(
              {'Session': chat},
              rev,
              [
                {
                  'Item': itemJson(
                    sidV: chat,
                    id: 'said',
                    seq: 900,
                    rev: rev,
                    status: status,
                    body: text == null ? null : jsonEncode({'text': text}),
                  ),
                },
              ],
            ),
          ),
        ) as Object,
      ),
    );
    row(900, 'InProgress', null);
    var at = 0;
    late (int, String) last;
    for (final w in RegExp(r'\S+\s*').allMatches(wideTable)) {
      last = (at, w[0]!);
      m.store.apply(Delta(chat, 'said', at, w[0]!));
      at += utf8.encode(w[0]!).length;
      await t.pump(const Duration(milliseconds: 30));
      expect(t.takeException(), isNull, reason: 'at $at: ${w[0]}');
    }
    expect(find.byType(Cursor), findsOne);
    final wide = t.getSize(find.byType(ChatTable).last);

    row(901, 'Completed', wideTable);
    m.store.apply(Delta(chat, 'said', last.$1, last.$2));
    await settle();
    expect(find.byType(Cursor), findsNothing);
    expect(
      find.textContaining('comparison of the four', findRichText: true),
      findsOne,
    );
    // done, it stands as it stood while it was written
    expect(t.getSize(find.byType(ChatTable).last), wide);

    await t.tap(find.textContaining('Library', findRichText: true).last);
    await settle();
    expect(t.takeException(), isNull);
    expect(find.byType(TablePage), findsOne);
    await t.tap(find.byKey(const ValueKey('table-close')));
    await settle();
    expect(find.byType(TablePage), findsNothing);
    expect(t.takeException(), isNull);
    await t.pumpWidget(const SizedBox());
    await t.pump(const Duration(seconds: 3));
  });
}
