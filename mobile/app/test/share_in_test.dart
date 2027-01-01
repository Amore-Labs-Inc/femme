// The app's half of sharing to FEMME: whom the sheet offers, and the list of what was shared.
import 'dart:convert';
import 'dart:io';

import 'package:femme_mobile/state/org.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/share_in.dart';
import 'package:femme_mobile/ui/app.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/me/shared.dart';
import 'package:femme_mobile/ui/theme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'demo_fake.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  const channel = MethodChannel('femme/share');
  final calls = <(String, Object?)>[];
  var again = true;
  late Directory dir;
  String? folder;

  setUp(() {
    calls.clear();
    again = true;
    dir = Directory.systemTemp.createTempSync('share_in');
    folder = dir.path;
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, (call) async {
          calls.add((call.method, call.arguments));
          return switch (call.method) {
            'folder' => folder,
            'retry' => again,
            _ => null,
          };
        });
  });
  tearDown(() {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, null);
    dir.deleteSync(recursive: true);
  });

  void put(String id, Map<String, Object?> more) {
    final d = Directory('${dir.path}/out/$id')..createSync(recursive: true);
    File('${d.path}/status.json').writeAsStringSync(
      jsonEncode({
        'v': 1,
        'id': id,
        'created': 1767182400,
        'sid': chatId(1),
        'target': 'Desk',
        'files': 1,
        'pieces': 4,
        'have': 0,
        'state': 'sending',
        'error': null,
        ...more,
      }),
    );
  }

  Map<String, dynamic> targets() =>
      jsonDecode(File('${dir.path}/targets.json').readAsStringSync())
          as Map<String, dynamic>;

  test('the managers first, then the chats worked on last, each once', () {
    final m = made(others: 20, quiet: true);
    final got = shareTargets(m.org.org, m.store.live, chats: 5);
    final managers = got.where((t) => t['kind'] == 'manager').toList();
    expect(managers.first['name'], 'Desk');
    expect(got.take(managers.length), managers);
    expect(got.where((t) => t['more'] != true).length, managers.length + 5);
    expect(got.map((t) => t['sid']).toSet(), hasLength(got.length));
    for (final t in got) {
      expect(t.keys, [
        'sid',
        'name',
        'kind',
        if (t['more'] == true) 'more',
      ], reason: 'no words, no key');
    }
    m.org.dispose();
    m.store.dispose();
  });

  test('written whole, and only when it changed', () async {
    final share = ShareIn();
    final desk = [
      {'sid': 'a', 'name': 'Desk', 'kind': 'manager'},
    ];
    await share.offer(shareBase('wss://box.example'), desk);
    expect(targets()['base'], 'https://box.example');
    expect(targets()['v'], 1);
    expect(targets()['targets'], desk);
    expect(File('${dir.path}/targets.json.tmp').existsSync(), isFalse);
    File('${dir.path}/targets.json').deleteSync();
    await share.offer(shareBase('wss://box.example'), desk);
    expect(File('${dir.path}/targets.json').existsSync(), isFalse);
    // after a reset it is written anew
    await share.reset();
    await share.offer(shareBase('wss://box.example'), desk);
    expect(File('${dir.path}/targets.json').existsSync(), isTrue);
    expect(calls.map((c) => c.$1), ['folder', 'reset']);
    share.dispose();
  });

  test('without the App Group nothing is written, asked or shown', () async {
    folder = null;
    final share = ShareIn();
    await share.offer('https://box.example', [
      {'sid': 'a', 'name': 'Desk', 'kind': 'manager'},
    ]);
    await share.look();
    await share.reset();
    expect(share.here, isFalse);
    expect(share.rows, isEmpty);
    expect(dir.listSync(), isEmpty);
    expect(calls.map((c) => c.$1), ['folder']);
    share.dispose();
  });

  test('nor in a build without the channel', () async {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, null);
    final share = ShareIn();
    await share.look();
    expect(share.here, isFalse);
    share.dispose();
  });

  test('what it cannot read is left out', () async {
    put('01A', {'created': 1767182400});
    put('01B', {'created': 1767182500, 'state': 'sent', 'have': 4});
    put('01C', {'v': 2});
    put('01D', {'state': 'dreaming'});
    Directory('${dir.path}/out/01E').createSync();
    Directory('${dir.path}/out/.stage-01F').createSync();
    Directory('${dir.path}/out/01G').createSync();
    File('${dir.path}/out/01G/status.json').writeAsStringSync('{"v":1,"id');
    final share = ShareIn();
    await share.look();
    expect(share.rows.map((s) => s.id), ['01B', '01A']);
    expect(share.rows.first.part, 1);
    share.dispose();
  });

  test('every state has its words', () {
    Shared s(ShareState state, {int have = 0, String? error}) => Shared(
      id: 'x',
      sid: 'y',
      target: 'Desk',
      created: DateTime(2026),
      state: state,
      pieces: 3,
      have: have,
      error: error,
    );
    expect(sharedLine(s(ShareState.sending)), 'sending');
    expect(sharedLine(s(ShareState.sending, have: 2)), 'sending 66 %');
    expect(sharedLine(s(ShareState.sent)), 'sent');
    expect(
      sharedLine(s(ShareState.failed, error: 'no connection')),
      'not sent: no connection',
    );
    expect(
      sharedLine(s(ShareState.refused, error: 'a word of tomorrow')),
      'not sent: it did not get through',
    );
    expect(
      sharedLine(s(ShareState.refused, error: 'expired')),
      'not sent: too old, share it again',
    );
    expect(
      sharedLine(s(ShareState.failed, error: 'box busy')),
      'not sent: the box was busy',
    );
  });

  testWidgets('the page is left: what is on its way is still asked after', (
    t,
  ) async {
    Future<void> read() async {
      for (var i = 0; i < 12; i++) {
        await t.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 5)),
        );
        await t.pump();
      }
    }

    put('01A', {'state': 'sending', 'have': 1});
    final share = ShareIn();
    addTearDown(share.dispose);
    share.watch(true);
    await read();
    share.watch(false);
    await read();
    put('01A', {'state': 'sent', 'have': 4});
    await t.pump(const Duration(seconds: 5));
    await read();
    expect(share.rows.single.state, ShareState.sent);
  });

  testWidgets('the list: again, off the list', (t) async {
    final m = made(quiet: true);
    final share = ShareIn();
    addTearDown(() {
      share.dispose();
      m.org.dispose();
      m.store.dispose();
    });
    put('01A', {'state': 'failed', 'error': 'no connection', 'have': 1});
    put('01B', {'state': 'refused', 'error': 'chat closed'});
    put('01C', {'state': 'sent', 'have': 4, 'created': 1767182900});
    SharedPreferences.setMockInitialValues({});
    final prefs = await Prefs.load();
    await t.runAsync(share.look);
    await t.pumpWidget(
      Femme(
        store: m.store,
        link: m.link,
        prefs: prefs,
        org: m.org,
        share: share,
        child: CupertinoApp(
          theme: femmeTheme(Brightness.light),
          home: CupertinoPageScaffold(
            child: ListView(children: [SharedSection(share: share)]),
          ),
        ),
      ),
    );
    expect(find.text('2 not sent'), findsOne);
    await t.tap(find.byKey(const ValueKey('me-shared')));
    await t.pumpAndSettle();
    expect(find.textContaining('not sent: no connection'), findsOne);
    expect(find.textContaining('not sent: the chat is closed'), findsOne);
    // only one of them can go again
    expect(find.text('Try again'), findsOne);
    await t.runAsync(() async {
      await t.tap(find.byKey(const ValueKey('again-01A')));
      await Future<void>.delayed(const Duration(milliseconds: 50));
    });
    await t.pump();
    expect(calls.singleWhere((c) => c.$1 == 'retry').$2, {'id': '01A'});
    // the phone has nothing left of it: it says so instead of doing nothing
    expect(find.textContaining('share it once more'), findsNothing);
    again = false;
    await t.runAsync(() async {
      await t.tap(find.byKey(const ValueKey('again-01A')));
      await Future<void>.delayed(const Duration(milliseconds: 50));
    });
    await t.pump();
    expect(find.textContaining('share it once more'), findsOne);
    await t.pump(const Duration(seconds: 5));
    await t.pumpAndSettle();
    // one that did not arrive asks first
    await t.tap(find.byKey(const ValueKey('off-01B')));
    await t.pumpAndSettle();
    expect(calls.where((c) => c.$1 == 'forget'), isEmpty);
    await t.runAsync(() async {
      await t.tap(find.text('Take off'));
      await Future<void>.delayed(const Duration(milliseconds: 50));
    });
    await t.pumpAndSettle();
    expect(calls.where((c) => c.$1 == 'forget'), hasLength(1));
    await t.pumpWidget(const SizedBox());
  });

  testWidgets('the home says it while something did not arrive, no longer', (
    t,
  ) async {
    final m = made(quiet: true);
    final share = ShareIn();
    addTearDown(() {
      share.dispose();
      m.org.dispose();
      m.store.dispose();
    });
    put('01A', {'state': 'sending', 'have': 1});
    put('01B', {'state': 'sent', 'have': 4});
    t.view
      ..devicePixelRatio = 1
      ..physicalSize = const Size(393, 852);
    addTearDown(t.view.reset);
    SharedPreferences.setMockInitialValues({});
    final prefs = await Prefs.load();
    // the files are read for real, the clock is the test's
    Future<void> read() async {
      for (var i = 0; i < 40; i++) {
        await t.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 5)),
        );
        await t.pump();
      }
    }

    share.look().ignore();
    await read();
    await t.pumpWidget(
      Femme(
        store: m.store,
        link: m.link,
        prefs: prefs,
        org: m.org,
        share: share,
        child: CupertinoApp(
          theme: femmeTheme(Brightness.light),
          home: const Shell(),
        ),
      ),
    );
    await t.pump(const Duration(milliseconds: 400));
    final line = find.byKey(const ValueKey('home-not-sent'));
    expect(line, findsNothing);
    // it fails while the home shows: nobody opens the app anew for it
    put('01A', {'state': 'failed', 'error': 'no connection', 'have': 1});
    await t.pump(const Duration(seconds: 5));
    await read();
    expect(find.text('1 shared item was not sent'), findsOne);
    expect(t.getSize(line).height, greaterThanOrEqualTo(44));
    await t.tap(line);
    await t.pumpAndSettle();
    expect(find.textContaining('not sent: no connection'), findsOne);
    Navigator.of(t.element(find.byType(SharedPage))).pop();
    await t.pumpAndSettle();
    // the box's yes was late: the line goes by itself
    put('01A', {'state': 'sent', 'have': 4});
    await t.pump(const Duration(seconds: 30));
    await read();
    expect(line, findsNothing);
    await t.pumpWidget(const SizedBox());
    await t.pump(const Duration(seconds: 3));
  });

  test('the sheet sends to the box, whatever way its address was given', () {
    expect(shareBase('wss://box.example'), 'https://box.example');
    expect(shareBase('ws://10.0.0.5:7788'), 'http://10.0.0.5:7788');
    expect(shareBase(' box.example '), 'https://box.example');
    expect(shareBase('wss://box.example/femme/ws'), 'https://box.example');
    expect(shareBase('https://box.example/'), 'https://box.example');
  });

  test('a manager without a chat yet is not offered', () {
    const org = Org(
      rev: 1,
      people: [
        Manager(
          id: 'desk',
          title: 'Desk',
          seats: [Seat(key: 'a', name: 'Desk')],
        ),
      ],
    );
    expect(shareTargets(org, const []), isEmpty);
  });
}
