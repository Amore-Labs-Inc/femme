// A table in a chat as it comes from the box: word by word, then the finished row, then a piece
// of text that was late.
import 'dart:convert';

import 'package:femme_mobile/net/models.dart';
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

typedef Open = ({
  Made m,
  String chat,
  void Function(int rev, String status, String? text) row,
  Future<void> Function() settle,
});

/// The app with the first manager's chat open.
Future<Open> open(WidgetTester t) async {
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
  return (m: m, chat: chat, row: row, settle: settle);
}

void main() {
  testWidgets('written word by word, finished, opened, closed', (t) async {
    final (:m, :chat, :row, :settle) = await open(t);
    // the first piece is here before the row that opens the message
    final words = RegExp(r'\S+\s*').allMatches(wideTable).toList();
    m.store.apply(Delta(chat, 'said', 0, words.first[0]!));
    row(900, 'InProgress', null);
    await t.pump();
    expect(find.textContaining('Here', findRichText: true), findsOne);
    var at = utf8.encode(words.first[0]!).length;
    late (int, String) last;
    for (final w in words.skip(1)) {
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

  // Words that never came: the link was away, or he opened the chat when it was half written.
  for (final (name, missed) in [
    ('at the front', [(0, 30)]),
    ('in the head of the table', [(22, 27)]),
    ('in its rows', [(40, 52)]),
    ('twice', [(5, 12), (44, 60)]),
  ]) {
    testWidgets('a gap $name: it goes on, and is whole when it is done', (
      t,
    ) async {
      final (:m, :chat, :row, :settle) = await open(t);
      row(900, 'InProgress', null);
      var at = 0;
      for (final (i, w) in RegExp(r'\S+\s*').allMatches(wideTable).indexed) {
        if (!missed.any((g) => i >= g.$1 && i < g.$2)) {
          m.store.apply(Delta(chat, 'said', at, w[0]!));
          await t.pump(const Duration(milliseconds: 30));
          expect(t.takeException(), isNull, reason: 'at $at: ${w[0]}');
        }
        at += utf8.encode(w[0]!).length;
      }
      Item said() => m.store.items(chat).firstWhere((i) => i.itemId == 'said');
      expect('…'.allMatches(m.store.textOf(said())), hasLength(missed.length));
      expect(
        find.textContaining('free of', findRichText: true),
        findsOne,
        reason: 'the last words are there',
      );
      row(901, 'Completed', wideTable);
      await settle();
      expect(t.takeException(), isNull);
      expect(m.store.textOf(said()), wideTable);
      expect(
        find.textContaining('Station names', findRichText: true),
        findsOne,
      );
      expect(find.byType(Cursor), findsNothing);
      await t.pumpWidget(const SizedBox());
      await t.pump(const Duration(seconds: 3));
    });
  }

  testWidgets('a gap at the front, then the whole of it: nothing jumps at the '
      'foot', (t) async {
    final (:m, :chat, :row, :settle) = await open(t);
    row(900, 'InProgress', null);
    const end = 'I would start with the library: it is small';
    final at = utf8.encode(wideTable.split(end).first).length;
    m.store.apply(Delta(chat, 'said', at, end));
    await settle();
    final words = find.textContaining('it is small', findRichText: true);
    double low() => 852 - t.getRect(words).bottom;
    final before = low();
    m.store.apply(Delta(chat, 'said', at + utf8.encode(end).length, ' and'));
    await t.pump();
    row(901, 'Completed', wideTable);
    await t.pump();
    expect(t.takeException(), isNull);
    // the mark of the writing goes from under them, no more
    expect(low(), closeTo(before, 24), reason: 'in the very next frame');
    await settle();
    expect(low(), closeTo(before, 24), reason: 'and after it');
    expect(m.store.textOf(m.store.items(chat).last), wideTable);
    await t.pumpWidget(const SizedBox());
    await t.pump(const Duration(seconds: 3));
  });
}
