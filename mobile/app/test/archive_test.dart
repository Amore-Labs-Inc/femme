import 'dart:convert';

import 'package:femme_mobile/net/models.dart';
import 'package:femme_mobile/state/archive.dart';
import 'package:femme_mobile/state/org.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/share_in.dart';
import 'package:femme_mobile/ui/chats.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/home/menu.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'demo_fake.dart';
import 'fixtures.dart';
import 'menu_test.dart' show msg;

const row = ValueKey(archiveFold);
const deskRow = ValueKey('archive/desk');

Iterable<Session> away(Made m) =>
    m.store.live.where((s) => m.org.org!.archive.contains(s.id));

Future<Prefs> show(
  WidgetTester t,
  Made m,
  Widget page, {
  Map<String, Object> kept = const {},
}) async {
  t.view.physicalSize = const Size(402 * 3, 3000 * 3);
  t.view.devicePixelRatio = 3;
  addTearDown(t.view.reset);
  SharedPreferences.setMockInitialValues(kept);
  final prefs = await Prefs.load();
  addTearDown(() => t.pumpWidget(const SizedBox()));
  await t.pumpWidget(
    Femme(
      store: m.store,
      link: m.link,
      prefs: prefs,
      org: m.org,
      child: CupertinoApp(home: page),
    ),
  );
  await t.pump();
  return prefs;
}

double y(WidgetTester t, String text) => t.getTopLeft(find.text(text)).dy;

void main() {
  test('the box says which; an older one says nothing', () {
    String small(Object? archive) => jsonEncode({
      'rev': 1,
      'people': <Object>[],
      'filed': <String, String>{},
      'archive': ?archive,
    });
    expect(parseOrg(small(['a', 7, 'b']))!.archive, {'a', 'b'});
    expect(parseOrg(small(null))!.archive, isEmpty);
    expect(parseOrg(small('a'))!.archive, isEmpty);
  });

  test("under whose they are, in the box's order, nobody's last", () {
    final m = made(quiet: true, archived: 7);
    final got = shelves(away(m), m.org.org);
    expect(got.map(shelfTitle), ['Desk', 'FEMME', 'Inference', 'Other']);
    expect(got.map((s) => s.chats.length), [3, 1, 1, 2]);
    expect(got.map(shelfFold), [
      'archive/desk',
      'archive/femme',
      'archive/inference',
      'archive/',
    ]);
    m.org.dispose();
    m.store.dispose();
  });

  test('a row newer than the list wins: at work, asking, written to', () {
    final m = made(quiet: true, archived: 7);
    final sids = m.org.org!.archive.toList();
    expect(archivedOf(m.store, m.org.org), sids.toSet());
    void say(int i, Map<String, Object> more) => m.store.apply(
      msg(
        changes('Global', 9000 + i, [
          {
            'Session': {
              ...m.store.session(sids[i])!.toJson(),
              'rev': 9000 + i,
              ...more,
            },
          },
        ]),
      ),
    );
    say(0, {'status': 'Working'});
    say(1, {'status': 'Starting'});
    say(2, {'status': 'Blocked'});
    say(3, {'attention': 'Blocked'});
    // finished is no reason to come out
    say(4, {'attention': 'Done'});
    m.store.attachRequester(m.link);
    m.store.send(sids[5], 'And for Sunday?');
    expect(archivedOf(m.store, m.org.org), {sids[4], sids[6]});
    expect(archivedOf(m.store, null), isEmpty);
    m.org.dispose();
    m.store.dispose();
  });

  for (final (name, page) in [
    ('the menu', const MenuPanel()),
    ('Chats', const ChatsTab()),
  ]) {
    group(name, () {
      testWidgets('one shut row, last; in it one for each manager', (t) async {
        final prefs = await show(t, made(quiet: true, archived: 7), page);
        expect(find.byKey(row), findsOneWidget);
        expect(find.text('  7'), findsOneWidget);
        expect(find.text('Tent hire prices'), findsNothing);
        expect(find.byKey(deskRow), findsNothing);
        expect(find.text('Poster quotes'), findsOneWidget);
        expect(y(t, 'Archive'), greaterThan(y(t, 'Poster quotes')));
        expect(t.getSize(find.byKey(row)).height, greaterThanOrEqualTo(44));
        expect(find.bySemanticsLabel('Archive, 7 chats, closed'), findsOne);

        await t.tap(find.byKey(row));
        await t.pump();
        expect(find.bySemanticsLabel('Archive, 7 chats, open'), findsOne);
        expect(find.bySemanticsLabel('Desk, 3 chats, closed'), findsOne);
        expect(find.bySemanticsLabel('FEMME, 1 chat, closed'), findsOne);
        expect(y(t, 'Other'), greaterThan(y(t, 'Archive')));
        expect(t.getSize(find.byKey(deskRow)).height, greaterThanOrEqualTo(44));
        expect(find.text('Tent hire prices'), findsNothing);

        await t.tap(find.byKey(deskRow));
        await t.pump();
        expect(find.text('Tent hire prices'), findsOneWidget);
        expect(find.text('Icon sizes'), findsNothing);
        expect(y(t, 'Other'), greaterThan(y(t, 'Tent hire prices')));
        expect(prefs.archiveOpen, {'archive', 'archive/desk'});

        // shut, it all goes; opened again, Desk's is as it was
        await t.tap(find.byKey(row));
        await t.pump();
        expect(find.text('Tent hire prices'), findsNothing);
        expect(find.byKey(deskRow), findsNothing);
        await t.tap(find.byKey(row));
        await t.pump();
        expect(find.text('Tent hire prices'), findsOneWidget);
      });

      testWidgets('as it was left the last time', (t) async {
        await show(
          t,
          made(quiet: true, archived: 7),
          page,
          kept: {
            'archive.open': ['archive', 'archive/femme'],
          },
        );
        expect(find.text('Icon sizes'), findsOneWidget);
        expect(find.text('Tent hire prices'), findsNothing);
      });

      testWidgets('nothing archived: no row', (t) async {
        await show(t, made(quiet: true, others: 3), page);
        expect(find.byKey(row), findsNothing);
        expect(find.text('Archive'), findsNothing);
      });

      testWidgets('only nobody has some: no fold in the fold', (t) async {
        final m = made(quiet: true, archived: 7);
        final org = m.org.org!;
        m.org.org = Org(
          rev: 4,
          people: org.people,
          filed: {
            for (final e in org.filed.entries)
              if (!org.archive.contains(e.key)) e.key: e.value,
          },
          archive: org.archive,
        );
        await show(t, m, page);
        await t.tap(find.byKey(row));
        await t.pump();
        expect(find.text('Other'), findsNothing);
        expect(find.text('Tent hire prices'), findsOneWidget);
      });

      testWidgets('a search finds them with the archive shut', (t) async {
        final prefs = await show(t, made(quiet: true, archived: 7), page);
        await t.enterText(find.byType(CupertinoSearchTextField), 'tent');
        await t.pump();
        expect(find.text('Tent hire prices'), findsOneWidget);
        expect(find.text('Poster quotes'), findsNothing);
        // headings then: a tap does not shut what was found
        expect(find.bySemanticsLabel('Archive, 1 chat'), findsOne);
        await t.tap(find.byKey(row));
        await t.tap(find.byKey(deskRow));
        await t.pump();
        expect(find.text('Tent hire prices'), findsOneWidget);
        expect(prefs.archiveOpen, isEmpty);
      });

      testWidgets('one the box takes out again is among the others', (t) async {
        final m = made(quiet: true, archived: 1);
        await show(t, m, page);
        expect(find.text('Tent hire prices'), findsNothing);
        m.org
          ..org = Org(
            rev: 4,
            people: m.org.org!.people,
            filed: m.org.org!.filed,
          )
          // ignore: invalid_use_of_protected_member, invalid_use_of_visible_for_testing_member
          ..notifyListeners();
        await t.pump();
        expect(find.text('Tent hire prices'), findsOneWidget);
        expect(find.byKey(row), findsNothing);
      });
    });
  }

  testWidgets('Chats asks the box which are archived while it shows', (
    t,
  ) async {
    final m = made(quiet: true);
    bool asked() => m.link.sent.any(
      (r) =>
          r is Map && '${r['BoardApi']?['path']}'.startsWith('/api/org/small'),
    );
    await show(t, m, const TickerMode(enabled: false, child: ChatsTab()));
    expect(asked(), isFalse);
    await show(t, m, const ChatsTab());
    expect(asked(), isTrue);
    await t.pumpWidget(const SizedBox());
  });

  testWidgets('Chats: a folder with only archived chats has no heading', (
    t,
  ) async {
    await show(t, made(quiet: true, archived: 7), const ChatsTab());
    expect(find.text('tent-hire-prices'), findsNothing);
    expect(find.text('poster-quotes'), findsOneWidget);
  });

  testWidgets('everything archived is not an empty list', (t) async {
    final m = made(managers: 0, archived: 2);
    await show(t, m, const MenuPanel());
    expect(find.byKey(row), findsOneWidget);
    expect(find.text('No chats yet.'), findsNothing);
    expect(find.text('Chats'), findsNothing);
  });

  test('the share sheet lists none of them, and has them to search', () {
    final m = made(quiet: true, others: 6, archived: 7);
    final got = shareTargets(
      m.org.org,
      m.store.live,
      archived: archivedOf(m.store, m.org.org),
      chats: 5,
    );
    final more = got.where((t) => t['more'] == true).toList();
    final listed = got.where((t) => t['more'] != true).toList();
    expect(listed.where((t) => t['kind'] == 'chat'), hasLength(5));
    expect(
      listed.map((t) => t['name']),
      isNot(contains(anyOf('Tent hire prices', 'Old price list'))),
    );
    expect(more.map((t) => t['name']), contains('Tent hire prices'));
    // and the open ones that did not fit, so that a search finds every chat there is
    final own = {
      for (final p in m.org.org!.people)
        for (final s in p.seats) ?s.sid,
    };
    expect(got.where((t) => t['kind'] == 'chat').map((t) => t['sid']).toSet(), {
      for (final s in m.store.live)
        if (!own.contains(s.id)) s.id,
    });
    expect(got.map((t) => t['sid']).toSet(), hasLength(got.length));
    m.org.dispose();
    m.store.dispose();
  });
}
