// Stills of the app at phone size, from the real app code on a made-up box (demo_fake.dart): no
// real box, no simulator. Not a test of anything: it writes PNGs for people to look at, and only
// when asked:
//
//   STILLS=/some/dir flutter test test/stills_test.dart
//
// STILLS_BODY_FONT=/path/to/a.ttf stands in for the phone's own text font (tests have none).
import 'dart:convert';
import 'dart:io';
import 'dart:ui' as ui;

import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/chat.dart';
import 'package:femme_mobile/state/file_link.dart';
import 'package:femme_mobile/state/files.dart';
import 'package:femme_mobile/state/notes/notes.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/share_in.dart';
import 'package:femme_mobile/ui/app.dart';
import 'package:femme_mobile/ui/chat/markdown.dart';
import 'package:femme_mobile/ui/chat/transcript.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/files/browser.dart';
import 'package:femme_mobile/ui/files/reader.dart';
import 'package:femme_mobile/ui/notes/notes_page.dart';
import 'package:femme_mobile/ui/pair.dart';
import 'package:femme_mobile/ui/photos/host.dart';
import 'package:femme_mobile/ui/photos/library.dart';
import 'package:femme_mobile/ui/table/data.dart';
import 'package:femme_mobile/ui/table/in_chat.dart';
import 'package:femme_mobile/ui/table/page.dart';
import 'package:femme_mobile/ui/theme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'demo_fake.dart';
import 'fixtures.dart' show changes, itemJson;
import 'files_fake.dart';
import 'notes_fake.dart';
import 'photos_fake.dart';

final _dir = Platform.environment['STILLS'];

/// `STILLS_DARK=1`: the same screens as a dark phone shows them (`<name>-dark.png`).
final _dark = Platform.environment['STILLS_DARK'] != null;

/// `STILLS_WIDE=320` and `STILLS_TEXT=2.0`: a narrow phone, and the text size of someone who
/// reads large.
final _wide = double.tryParse(Platform.environment['STILLS_WIDE'] ?? '');
final _text = double.tryParse(Platform.environment['STILLS_TEXT'] ?? '');

Future<void> _fonts() async {
  final manifest = jsonDecode(
    await rootBundle.loadString('FontManifest.json'),
  ) as List<dynamic>;
  for (final f in manifest.cast<Map<String, dynamic>>()) {
    final loader = FontLoader(f['family'] as String);
    for (final font in (f['fonts'] as List).cast<Map<String, dynamic>>()) {
      loader.addFont(rootBundle.load(font['asset'] as String));
    }
    await loader.load();
  }
  final body = Platform.environment['STILLS_BODY_FONT'];
  if (body != null) {
    final bytes = File(body).readAsBytesSync();
    for (final family in const [
      'CupertinoSystemText',
      'CupertinoSystemDisplay',
      '.SF Pro Text',
      '.SF Pro Display',
      '.SF UI Text',
      '.SF UI Display',
      // text set without a family (the phone then takes its own font; a test has none)
      'FlutterTest',
      'Ahem',
      'Roboto',
    ]) {
      await (FontLoader(
        family,
      )..addFont(Future.value(ByteData.sublistView(bytes)))).load();
    }
  }
}

/// Brings the archive into sight as [how] says it.
Future<void> _archive(WidgetTester t, String how) async {
  // a press fades out, a list comes to rest
  Future<void> rest() async {
    for (var i = 0; i < 4; i++) {
      await t.pump(const Duration(milliseconds: 300));
    }
  }

  final field = find.byType(CupertinoSearchTextField);
  if (how == 'found') {
    await t.enterText(field, 'pri');
    FocusManager.instance.primaryFocus?.unfocus();
    return rest();
  }
  // held itself: the field and the list around it are built anew while it scrolls
  final at = t
      .stateList<ScrollableState>(
        find.ancestor(of: field, matching: find.byType(Scrollable)),
      )
      .last
      .position;
  Future<void> foot() async {
    at.jumpTo(at.maxScrollExtent);
    await rest();
    at.jumpTo(at.maxScrollExtent);
    await rest();
  }

  await foot();
  if (how == 'shut') return;
  await t.tap(find.byKey(const ValueKey('archive')));
  await rest();
  await foot();
  if (how == 'names') return;
  await t.tap(find.byKey(const ValueKey('archive/femme')));
  await rest();
  await foot();
}

void main() {
  final skip = _dir == null;
  const ratio = 3.0;
  final shot = GlobalKey();

  /// Shows the app on [m] at phone size; [keyboard] leaves that much room at the bottom, as the
  /// keyboard would.
  Future<void> show(
    WidgetTester t,
    Made m, {
    Size? size,
    double? text,
    double keyboard = 0,
    Notes? notes,
    ShareIn? share,
  }) async {
    final brightness = _dark ? Brightness.dark : Brightness.light;
    size ??= Size(_wide ?? 393, 852);
    text ??= _text ?? 1;
    t.view
      ..devicePixelRatio = ratio
      ..physicalSize = size * ratio
      // with the keyboard up the phone gives no room for the home bar: the keyboard covers it
      ..padding = FakeViewPadding(
        top: 59 * ratio,
        bottom: keyboard > 0 ? 0 : 34 * ratio,
      )
      ..viewPadding = const FakeViewPadding(top: 59 * ratio, bottom: 34 * ratio)
      ..viewInsets = FakeViewPadding(bottom: keyboard * ratio);
    t.platformDispatcher.textScaleFactorTestValue = text;
    t.platformDispatcher.platformBrightnessTestValue = brightness;
    addTearDown(t.view.reset);
    addTearDown(t.platformDispatcher.clearAllTestValues);
    SharedPreferences.setMockInitialValues({});
    ChatController.resetCaches();
    final prefs = await Prefs.load();
    await t.runAsync(_fonts);
    // a test draws shadows as hard shapes; a still shows them as the phone does
    debugDisableShadows = false;
    await t.pumpWidget(
      RepaintBoundary(
        key: shot,
        child: Stack(
          textDirection: TextDirection.ltr,
          children: [
            Positioned.fill(
              child: Femme(
                store: m.store,
                link: m.link,
                prefs: prefs,
                org: m.org,
                notes: notes,
                share: share,
                child: CupertinoApp(
                  debugShowCheckedModeBanner: false,
                  theme: femmeTheme(brightness),
                  home: const Shell(),
                ),
              ),
            ),
            // where the keyboard would be: the phone draws it, a still cannot
            if (keyboard > 0)
              Positioned(
                left: 0,
                right: 0,
                bottom: 0,
                height: keyboard,
                child: const ColoredBox(
                  color: Color(0xFFD3D5DB),
                  child: Center(
                    child: Text(
                      'keyboard',
                      textDirection: TextDirection.ltr,
                      style: TextStyle(
                        fontFamily: 'CupertinoSystemText',
                        color: Color(0xFF6B6D72),
                        fontSize: 15,
                      ),
                    ),
                  ),
                ),
              ),
          ],
        ),
      ),
    );
    addTearDown(() {
      m.org.dispose();
      m.store.dispose();
    });
  }

  /// Pictures decode off the test's clock: loads them for real, draws again, writes the still.
  Future<void> save(WidgetTester t, String name) async {
    await t.runAsync(() async {
      final assets = await AssetManifest.loadFromAssetBundle(rootBundle);
      final context = t.element(find.byType(Shell, skipOffstage: false));
      for (final a in assets.listAssets().where((a) => a.endsWith('.png'))) {
        await precacheImage(AssetImage(a), context);
      }
    });
    await t.pump(const Duration(milliseconds: 500));
    final boundary = t.renderObject<RenderRepaintBoundary>(find.byKey(shot));
    final png = await t.runAsync(() async {
      final image = await boundary.toImage(pixelRatio: ratio);
      final data = await image.toByteData(format: ui.ImageByteFormat.png);
      return data!.buffer.asUint8List();
    });
    File('$_dir/$name${_dark ? '-dark' : ''}.png')
      ..createSync(recursive: true)
      ..writeAsBytesSync(png!);
    await t.pumpWidget(const SizedBox());
    debugDisableShadows = true;
  }

  testWidgets('1 home, empty', skip: skip, (t) async {
    await show(t, made(quiet: true));
    await save(t, '1-home-empty');
  });

  testWidgets('2 home, one question waits', skip: skip, (t) async {
    await show(t, made(permission: false));
    // past the moment a new card takes no tap: its answers are drawn live
    await t.pump(const Duration(milliseconds: 800));
    await save(t, '2-home-question');
  });

  testWidgets('2b home, a command asks leave', skip: skip, (t) async {
    await show(t, made());
    // past the moment a new card takes no tap: its answers are drawn live
    await t.pump(const Duration(milliseconds: 800));
    await save(t, '2b-home-permission');
  });

  testWidgets('2c home, answers that say what they mean', skip: skip, (
    t,
  ) async {
    await show(t, made(permission: false, meant: true));
    // past the moment a new card takes no tap: its answers are drawn live
    await t.pump(const Duration(milliseconds: 800));
    await save(t, '2c-home-answers-explained');
  });

  testWidgets('3 the box in focus', skip: skip, (t) async {
    await show(t, made(quiet: true), keyboard: 336);
    await t.tap(find.byKey(const ValueKey('ask-field')));
    await t.pump(const Duration(milliseconds: 400));
    await save(t, '3-box-in-focus');
  });

  testWidgets('4 the + menu', skip: skip, (t) async {
    await show(t, made(quiet: true));
    await t.tap(find.bySemanticsLabel('Add a picture or a file'));
    await t.pump(const Duration(milliseconds: 400));
    await save(t, '4-plus-menu');
  });

  testWidgets('5 the menu', skip: skip, (t) async {
    await show(t, made(others: 3));
    await t.tap(find.byKey(const ValueKey('home-menu')));
    await t.pump();
    await t.pump(const Duration(milliseconds: 500));
    await save(t, '5-menu');
  });

  // the chats the box put away, in both lists: shut, the managers' names, one of them open, and
  // found by a search
  for (final how in const ['shut', 'names', 'open', 'found']) {
    testWidgets('5a the menu, archive $how', skip: skip, (t) async {
      await show(t, made(managers: 4, others: 2, archived: 18));
      await t.tap(find.byKey(const ValueKey('home-menu')));
      await t.pump();
      await t.pump(const Duration(milliseconds: 500));
      await _archive(t, how);
      await save(t, '5a-menu-archive-$how');
    });
    testWidgets('9a the place Chats, archive $how', skip: skip, (t) async {
      await show(t, made(managers: 4, quiet: true, archived: 18));
      await t.tap(find.byKey(const ValueKey('place-Chats')));
      for (var i = 0; i < 4; i++) {
        await t.pump(const Duration(milliseconds: 300));
      }
      await _archive(t, how);
      await save(t, '9a-chats-archive-$how');
    });
  }

  testWidgets('6o what the user did not write', skip: skip, (t) async {
    final m = made(quiet: true);
    final now = DateTime.now();
    final at = DateTime(now.year, now.month, now.day, 13);
    const wrote =
        '[from FEMME chat k3x9ab "Print shop"; answer with: '
        'femmed send k3x9ab "<text>"]\n'
        '400 posters on thick paper cost 180 euros, 500 cost 205. They can '
        'print tonight if we say yes before five. The colours of the second '
        'draft came out too dark, so I had them make a new proof; it lies on '
        'the table at the entrance. One question is left: matt or glossy?';
    const ours_ =
        '(FEMME: from your watch: at 13:08 UTC Print shop (k3x9ab) ended its '
        'turn (you watch it for: The price of the posters.). `femmed read '
        'k3x9ab` shows what was said there.)';
    tell(m, [
      (
        'UserMessage',
        2,
        {
          'text': 'Are the posters for the fair ready?',
          'read_at': at.millisecondsSinceEpoch + 2 * 60000,
        },
      ),
      (
        'AssistantMessage',
        2,
        {
          'text':
              'Almost. I asked Print shop for the last price and keep an eye '
              'on it.',
        },
      ),
      ('TurnEnd', 2, {'stop': 'EndTurn', 'duration_ms': 8000}),
      ('UserMessage', 8, {'text': ours_, 'short': 'Print shop ended its turn'}),
      ('UserMessage', 9, {'text': wrote}),
      (
        'AssistantMessage',
        9,
        {
          'text':
              'Then 500, it is only 25 euros more. Matt reads better under '
              'the lamps. Shall I order?',
        },
      ),
      ('TurnEnd', 9, {'stop': 'EndTurn', 'duration_ms': 8000}),
      (
        'UserMessage',
        15,
        {
          'text': 'Yes, order them.',
          'read_at': at.millisecondsSinceEpoch + 15 * 60000,
        },
      ),
    ]);
    await show(t, m);
    await t.tap(find.byKey(const ValueKey('home-menu')));
    await t.pump();
    await t.pump(const Duration(milliseconds: 500));
    await t.tap(find.byKey(const ValueKey('menu-desk')));
    for (var i = 0; i < 4; i++) {
      await t.pump(const Duration(milliseconds: 300));
    }
    await save(t, '6o-not-the-users');
  });

  // a document a chat links to, one that it links to in turn, one that is gone
  for (final name in const [
    '6q1-link-in-chat',
    '6q2-document',
    '6q3-document-on-top',
    '6q4-not-there',
  ]) {
    testWidgets(name, skip: skip, (t) async {
      final m = made(quiet: true);
      tell(m, [
        ('UserMessage', 2, {'text': 'Which paper should we take?'}),
        (
          'AssistantMessage',
          3,
          {
            'text':
                'The matt one. I compared three and wrote it down with the '
                'prices: [PAPER_REPORT.md](file:///home/u/fair/PAPER_REPORT.md)',
          },
        ),
        ('TurnEnd', 3, {'stop': 'EndTurn', 'duration_ms': 8000}),
      ]);
      final chart = await t.runAsync(() async {
        final to = ui.PictureRecorder();
        final on = Canvas(to)
          ..drawColor(const Color(0xFFF4EFE6), BlendMode.src);
        for (final (i, h) in const [150.0, 260.0, 210.0].indexed) {
          on.drawRect(
            Rect.fromLTWH(90.0 + i * 220, 320 - h, 140, h),
            Paint()
              ..color = const [
                Color(0xFF8FA7BF),
                Color(0xFF5B7F5E),
                Color(0xFFC98F5A),
              ][i],
          );
        }
        final image = await to.endRecording().toImage(720, 340);
        final png = await image.toByteData(format: ui.ImageByteFormat.png);
        return png!.buffer.asUint8List();
      });
      const plan =
          'The order goes out on Monday. Until then the printer holds the price '
          'for us.\n\n';
      final box = FakeBox(
        files: {
          '/home/u/fair/PAPER_REPORT.md': utf8.encode(
            '# Paper for the posters\n\n'
            'Three kinds under the lamps of the hall. What we do with it is in '
            '[the plan](plan.md#what-is-left), the old list in '
            '[offers.md](offers.md).\n\n'
            '![How well it reads](chart.png)\n\n'
            '## Prices\n\n'
            '| Paper | 400 | 500 |\n|---|---|---|\n'
            '| Glossy | 170 € | 195 € |\n| **Matt** | 180 € | 205 € |\n'
            '| Rough | 240 € | 280 € |\n\n'
            '## Why matt\n\n'
            '- It does not mirror the lamps.\n'
            '- It can be written on.\n'
            '- 500 are only 25 € more than 400.\n\n'
            'The printer keeps two sheets of each for us at the entrance.\n',
          ),
          '/home/u/fair/plan.md': utf8.encode(
            '# Plan for the fair\n\n${plan * 6}## What is left\n\n'
            '1. Say yes to the printer before five.\n'
            '2. Fetch the proof at the entrance.\n'
            '3. Hang the posters on Friday.\n\n${plan * 8}',
          ),
          '/home/u/fair/chart.png': chart!,
        },
      );
      await show(t, m);
      await t.tap(find.byKey(const ValueKey('home-menu')));
      await t.pump();
      await t.pump(const Duration(milliseconds: 500));
      await t.tap(find.byKey(const ValueKey('menu-desk')));
      Future<void> settle() async {
        for (var i = 0; i < 6; i++) {
          await t.runAsync(
            () => Future<void>.delayed(const Duration(milliseconds: 40)),
          );
          await t.pump(const Duration(milliseconds: 300));
        }
      }

      await settle();
      if (name.startsWith('6q1')) return save(t, name);
      openFile(
        t.element(find.byType(Md).last),
        tree: FilesTree(requester: box, sid: 's1'),
        cwd: '/home/u/desk',
        from: '/home/u/desk',
        link: const FileLink('/home/u/fair/PAPER_REPORT.md'),
      );
      await settle();
      if (name.startsWith('6q3')) {
        await t.tapOnText(find.textRange.ofSubstring('the plan'));
      } else if (name.startsWith('6q4')) {
        await t.tapOnText(find.textRange.ofSubstring('offers.md'));
      }
      await settle();
      await save(t, name);
    });
  }

  for (final name in const ['6r1-web-pictures', '6r2-web-picture-held']) {
    testWidgets(name, skip: skip, (t) async {
      final m = made(quiet: true);
      tell(m, [
        ('UserMessage', 2, {'text': 'How did the prices move?'}),
        (
          'AssistantMessage',
          3,
          {
            'text':
                'Paper went up twice this year:\n\n'
                '![Paper prices in 2026](https://charts.example.org/paper.png?from=2026-01&to=2026-12)\n\n'
                'The printers I asked:\n\n'
                '| Printer | Sample |\n|---|---|\n'
                '| North | ![matt](https://north.example/matt.jpg) |\n'
                '| Quay | ![gloss](https://quay.example/gloss.jpg) |\n\n'
                'Quay is the cheaper one.',
          },
        ),
        ('TurnEnd', 3, {'stop': 'EndTurn', 'duration_ms': 8000}),
      ]);
      await show(t, m);
      await t.tap(find.byKey(const ValueKey('home-menu')));
      await t.pump();
      await t.pump(const Duration(milliseconds: 500));
      await t.tap(find.byKey(const ValueKey('menu-desk')));
      for (var i = 0; i < 4; i++) {
        await t.pump(const Duration(milliseconds: 300));
      }
      if (name.startsWith('6r2')) {
        await t.longPress(find.textContaining('· charts.example.org'));
        for (var i = 0; i < 4; i++) {
          await t.pump(const Duration(milliseconds: 300));
        }
      }
      await save(t, name);
    });
  }

  testWidgets('6 a chat with a long answer', skip: skip, (t) async {
    await show(t, made(quiet: true, talk: true));
    await t.tap(find.byKey(const ValueKey('home-menu')));
    await t.pump();
    await t.pump(const Duration(milliseconds: 500));
    await t.tap(find.byKey(const ValueKey('menu-desk')));
    for (var i = 0; i < 4; i++) {
      await t.pump(const Duration(milliseconds: 300));
    }
    // up to where the answer begins
    await t.drag(find.byType(TranscriptView), const Offset(0, 330));
    await t.pump(const Duration(milliseconds: 300));
    await save(t, '6-chat');
  });

  testWidgets('6w when each answer was finished', skip: skip, (t) async {
    final m = made(
      quiet: true,
      talk: true,
      say:
          'It took 1,240 in all, a little more than last winter. The candles '
          'went first; the honey is nearly gone.',
    );
    final sid = chatId(1);
    final now = DateTime.now();
    var seq = -20;
    void turn(int days, String ask, String say, Object stop) {
      final end = DateTime(now.year, now.month, now.day - days, 18, 53);
      final ms = end.millisecondsSinceEpoch;
      for (final (kind, back, body) in <(String, int, Map<String, Object?>)>[
        ('UserMessage', 90, {'text': ask, 'read_at': ms - 89000}),
        ('AssistantMessage', 20, {'text': say}),
        ('TurnEnd', 0, {'stop': stop, 'duration_ms': 80000}),
      ]) {
        seq++;
        m.store.apply(
          S2C.fromJson(
            jsonDecode(
              jsonEncode(
                changes(
                  {'Session': sid},
                  540 + seq,
                  [
                    {
                      'Item': {
                        ...itemJson(
                          sidV: sid,
                          id: 'w$seq',
                          seq: seq,
                          rev: 540 + seq,
                          kind: kind,
                          body: jsonEncode(body),
                        ),
                        'preview': '',
                        'ts': ms - back * 1000,
                      },
                    },
                  ],
                ),
              ),
            ) as Object,
          ),
        );
      }
    }

    turn(
      2,
      'Which stall do we get?',
      'Number 14, between the baker and the well. They want the fee by Friday.',
      'EndTurn',
    );
    turn(
      1,
      'Write the sign for it',
      'Winter market, candles and honey from the garden',
      'Interrupted',
    );
    t.platformDispatcher.alwaysUse24HourFormatTestValue = true;
    await show(t, m);
    await t.tap(find.byKey(const ValueKey('home-menu')));
    await t.pump();
    await t.pump(const Duration(milliseconds: 500));
    await t.tap(find.byKey(const ValueKey('menu-desk')));
    for (var i = 0; i < 4; i++) {
      await t.pump(const Duration(milliseconds: 300));
    }
    await save(t, '6w-times');
  });

  for (final (name, say, back, opened) in [
    ('6t1-table-small', answer, 330.0, false),
    ('6t2-table-wide', wideTable, 0.0, false),
    ('6t3-table-many', manyRows(200), 0.0, false),
    ('6t4-table-wide-open', wideTable, 0.0, true),
    ('6t5-table-many-open', manyRows(200), 0.0, true),
  ]) {
    testWidgets(name, skip: skip, (t) async {
      await show(t, made(quiet: true, talk: true, say: say));
      await t.tap(find.byKey(const ValueKey('home-menu')));
      await t.pump();
      await t.pump(const Duration(milliseconds: 500));
      await t.tap(find.byKey(const ValueKey('menu-desk')));
      for (var i = 0; i < 4; i++) {
        await t.pump(const Duration(milliseconds: 300));
      }
      if (back > 0) {
        await t.drag(find.byType(TranscriptView), Offset(0, back));
        await t.pump(const Duration(milliseconds: 300));
      }
      if (opened) {
        final table = t.widget<ChatTable>(find.byType(ChatTable));
        openTable(
          t.element(find.byType(ChatTable)),
          TableText.of(table.source)!,
          table.look,
          (_) {},
        );
        for (var i = 0; i < 4; i++) {
          await t.pump(const Duration(milliseconds: 300));
        }
      }
      await save(t, name);
    });
  }

  for (final (name, picks, tall, some, watches) in [
    ('6p1-photos', <int>[], false, false, 0),
    ('6p2-photos-picked', [1, 3], false, false, 0),
    ('6p3-photos-tall', [1, 3, 11], true, false, 0),
    ('6p4-photos-some', <int>[], false, true, 0),
    ('6p5-photos-watches', [1, 3], false, false, 3),
  ]) {
    testWidgets(name, skip: skip, (t) async {
      PhotoHostState.forget();
      PhotoShelf.forTest = FakeShelf(
        now: some ? PhotoAccess.some : PhotoAccess.all,
        count: some ? 4 : 20000,
      );
      addTearDown(() => PhotoShelf.forTest = null);
      final m = made(quiet: true, talk: true, watches: watches);
      m.link.answers['BlobPut'] = Resp('BlobHash', List.filled(32, 7));
      await show(t, m);
      // the made-up pictures decode off the test's clock
      await t.runAsync(() async {
        for (var i = 0; i < 60; i++) {
          await precacheImage(
            MemoryImage(square(i)),
            t.element(find.byType(Shell)),
          );
        }
      });
      Future<void> settle() async {
        for (var i = 0; i < 6; i++) {
          await t.pump(const Duration(milliseconds: 250));
        }
      }

      await t.tap(find.byKey(const ValueKey('home-menu')));
      await settle();
      await t.tap(find.byKey(const ValueKey('menu-desk')));
      await settle();
      await t.tap(find.byIcon(CupertinoIcons.add).last);
      await settle();
      await t.tap(find.text('Photos'));
      await settle();
      for (final n in picks.take(2)) {
        await t.tap(find.byKey(ValueKey('p$n')));
        await settle();
      }
      if (tall) {
        await t.drag(find.byKey(const ValueKey('p4')), const Offset(0, -420));
        await settle();
        await t.tap(find.byKey(ValueKey('p${picks.last}')));
        await settle();
      }
      await save(t, name);
      await t.pump(const Duration(seconds: 2));
    });
  }

  for (final (name, watches, keyboard) in [
    ('6x1-watches-one', 1, 0.0),
    ('6x2-watches-five', 5, 0.0),
    ('6x3-watches-end', 5, 0.0),
    ('6x4-watches-keyboard', 3, 336.0),
  ]) {
    testWidgets(name, skip: skip, (t) async {
      await show(
        t,
        made(quiet: true, talk: true, watches: watches),
        keyboard: keyboard,
      );
      await t.tap(find.byKey(const ValueKey('home-menu')));
      await t.pump();
      await t.pump(const Duration(milliseconds: 500));
      await t.tap(find.byKey(const ValueKey('menu-desk')));
      for (var i = 0; i < 4; i++) {
        await t.pump(const Duration(milliseconds: 300));
      }
      if (keyboard > 0) {
        await t.tap(find.byType(CupertinoTextField).last);
        await t.pump(const Duration(milliseconds: 400));
      }
      if (name.endsWith('end')) {
        await t.drag(
          find.byKey(const ValueKey('watch-row')),
          const Offset(-2000, 0),
        );
        await t.pump(const Duration(milliseconds: 600));
      }
      await save(t, name);
    });
  }

  testWidgets('6b the chat, its box in focus', skip: skip, (t) async {
    await show(t, made(quiet: true, talk: true), keyboard: 336);
    await t.tap(find.byKey(const ValueKey('home-menu')));
    await t.pump();
    await t.pump(const Duration(milliseconds: 500));
    await t.tap(find.byKey(const ValueKey('menu-desk')));
    for (var i = 0; i < 4; i++) {
      await t.pump(const Duration(milliseconds: 300));
    }
    await t.tap(find.byType(CupertinoTextField).last);
    await t.pump(const Duration(milliseconds: 400));
    await save(t, '6b-chat-box');
  });

  testWidgets('7 a chat, words typed', skip: skip, (t) async {
    await show(t, made(quiet: true, talk: true));
    await t.tap(find.byKey(const ValueKey('home-menu')));
    await t.pump();
    await t.pump(const Duration(milliseconds: 500));
    await t.tap(find.byKey(const ValueKey('menu-desk')));
    for (var i = 0; i < 4; i++) {
      await t.pump(const Duration(milliseconds: 300));
    }
    await t.enterText(
      find.byType(CupertinoTextField).last,
      'Print 400 posters next year',
    );
    await t.pump(const Duration(milliseconds: 400));
    await save(t, '7-chat-typing');
  });

  testWidgets('8 a chat, a question open and its answer not sent', skip: skip, (
    t,
  ) async {
    await show(t, made(permission: false, online: false));
    await t.tap(find.byKey(const ValueKey('home-menu')));
    await t.pump();
    await t.pump(const Duration(milliseconds: 500));
    await t.tap(find.byKey(const ValueKey('menu-desk')));
    for (var i = 0; i < 6; i++) {
      await t.pump(const Duration(milliseconds: 300));
    }
    await t.tap(find.text('Tuesday 14:00').last);
    for (var i = 0; i < 3; i++) {
      await t.pump(const Duration(milliseconds: 300));
    }
    await save(t, '8-chat-question-not-sent');
  });

  // the other places, to see that the palette holds there too
  for (final (n, place) in const [(9, 'Chats'), (10, 'Box'), (11, 'Me')]) {
    testWidgets('$n the place $place', skip: skip, (t) async {
      await show(t, made(others: 3));
      await t.tap(find.byKey(ValueKey('place-$place')));
      for (var i = 0; i < 4; i++) {
        await t.pump(const Duration(milliseconds: 300));
      }
      await save(t, '$n-place-${place.toLowerCase()}');
    });
  }

  // what was sent from other apps' share menus: the row under Me, its page, and
  // the home's line for those that did not arrive
  for (final at in const ['row', 'page', 'home']) {
    testWidgets('11s shared $at', skip: skip, (t) async {
      final dir = Directory.systemTemp.createTempSync('stills_share');
      addTearDown(() => dir.deleteSync(recursive: true));
      const channel = MethodChannel('femme/share');
      final phone = t.binding.defaultBinaryMessenger;
      phone.setMockMethodCallHandler(
        channel,
        (call) async => call.method == 'folder' ? dir.path : null,
      );
      addTearDown(() => phone.setMockMethodCallHandler(channel, null));
      final now = DateTime.now().millisecondsSinceEpoch ~/ 1000;
      for (final (i, (target, files, state, have, error)) in const [
        ('Desk', 3, 'sending', 5, null),
        ('Harbour website', 1, 'failed', 2, 'no connection'),
        ('Desk', 0, 'sent', 0, null),
        ('Print the leaflets', 12, 'refused', 0, 'chat closed'),
        ('Desk', 1, 'sent', 8, null),
      ].indexed) {
        File('${dir.path}/out/s$i/status.json')
          ..createSync(recursive: true)
          ..writeAsStringSync(
            jsonEncode({
              'v': 1,
              'id': 's$i',
              'created': now - 40 - i * i * 2400,
              'sid': chatId(1),
              'target': target,
              'files': files,
              'pieces': 8,
              'have': have,
              'state': state,
              'error': error,
            }),
          );
      }
      final share = ShareIn();
      addTearDown(share.dispose);
      await t.runAsync(share.look);
      await show(t, made(others: 3), share: share);
      Future<void> settle() async {
        for (var i = 0; i < 4; i++) {
          await t.pump(const Duration(milliseconds: 300));
        }
      }

      if (at == 'home') {
        await settle();
        return save(t, '11s3-shared-home');
      }
      await t.tap(find.byKey(const ValueKey('place-Me')));
      await settle();
      final row = find.byKey(const ValueKey('me-shared'));
      await t.ensureVisible(row);
      await settle();
      if (at == 'page') {
        await t.tap(row);
        await settle();
      }
      await save(t, at == 'page' ? '11s2-shared-page' : '11s1-shared-row');
    });
  }

  testWidgets('12 a new chat', skip: skip, (t) async {
    await show(t, made(quiet: true));
    await t.tap(find.byKey(const ValueKey('home-new')));
    for (var i = 0; i < 4; i++) {
      await t.pump(const Duration(milliseconds: 300));
    }
    await save(t, '12-new-chat');
  });

  testWidgets('13 what the box knows about a chat', skip: skip, (t) async {
    await show(t, made(quiet: true, talk: true));
    await t.tap(find.byKey(const ValueKey('home-menu')));
    await t.pump();
    await t.pump(const Duration(milliseconds: 500));
    await t.tap(find.byKey(const ValueKey('menu-desk')));
    for (var i = 0; i < 4; i++) {
      await t.pump(const Duration(milliseconds: 300));
    }
    await t.tap(find.bySemanticsLabel('Desk').last);
    for (var i = 0; i < 4; i++) {
      await t.pump(const Duration(milliseconds: 300));
    }
    await save(t, '13-chat-info');
  });

  testWidgets('14 code, a link and a quote in a chat', skip: skip, (t) async {
    await show(t, made(quiet: true, talk: true, say: codeAnswer));
    await t.tap(find.byKey(const ValueKey('home-menu')));
    await t.pump();
    await t.pump(const Duration(milliseconds: 500));
    await t.tap(find.byKey(const ValueKey('menu-desk')));
    for (var i = 0; i < 4; i++) {
      await t.pump(const Duration(milliseconds: 300));
    }
    await save(t, '14-chat-code');
  });

  testWidgets('15 a question before something is gone', skip: skip, (t) async {
    await show(t, made(quiet: true));
    await t.tap(find.byKey(const ValueKey('place-Me')));
    await t.pump(const Duration(milliseconds: 600));
    await t.tap(find.text('Forget this box'));
    for (var i = 0; i < 3; i++) {
      await t.pump(const Duration(milliseconds: 300));
    }
    await save(t, '15-dialog');
  });

  // a pushed page of lists and one that is read
  for (final (name, open) in const [
    ('16-files', ''),
    ('17-file', 'prices.py'),
  ]) {
    testWidgets('$name on paper', skip: skip, (t) async {
      final box = FakeBox(
        dirs: {
          '': const [
            FsEntry('posters', true, 0),
            FsEntry('stalls', true, 0),
            FsEntry('notes.md', false, 2140),
            FsEntry('prices.py', false, 180),
          ],
        },
        files: {'prices.py': utf8.encode(codeAnswer.split('```')[1])},
      );
      await show(t, made(quiet: true));
      Navigator.of(t.element(find.byType(Shell)), rootNavigator: true).push(
        CupertinoPageRoute<void>(
          builder: (_) => FilesBrowser(
            tree: FilesTree(requester: box, sid: 's1'),
            cwd: '/srv/market',
            rootName: 'market',
          ),
        ),
      );
      for (var i = 0; i < 5; i++) {
        await t.pump(const Duration(milliseconds: 300));
      }
      if (open.isNotEmpty) {
        await t.tap(find.text(open));
        await t.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 200)),
        );
        for (var i = 0; i < 5; i++) {
          await t.pump(const Duration(milliseconds: 300));
        }
      }
      await save(t, name);
    });
  }

  // before there is a box: the page that pairs, and the scanner (no camera here: its words)
  for (final (name, scan) in const [
    ('18-pairing', false),
    ('19-scanner', true),
  ]) {
    testWidgets(name, skip: skip, (t) async {
      await show(t, made(quiet: true));
      final f = Femme.of(t.element(find.byType(Shell)));
      Navigator.of(t.element(find.byType(Shell)), rootNavigator: true).push(
        CupertinoPageRoute<void>(builder: (_) => PairScreen(prefs: f.prefs)),
      );
      for (var i = 0; i < 4; i++) {
        await t.pump(const Duration(milliseconds: 300));
      }
      if (scan) {
        await t.tap(find.textContaining('Scan').first);
        for (var i = 0; i < 4; i++) {
          await t.pump(const Duration(milliseconds: 300));
        }
      }
      await save(t, name);
    });
  }

  // the notes: a worker's with its manager's, all of them, one that is read, one that is written
  for (final (name, press) in const [
    ('20-notes', ''),
    ('21-notes-all', 'all'),
    ('22-note', 'note-n5'),
    ('23-note-typing', 'notes-new'),
  ]) {
    testWidgets(name, skip: skip, (t) async {
      final typing = press == 'notes-new';
      final notes = Notes(
        demoNotes(chatId(9)),
        dir: Directory.systemTemp.createTempSync('femme-notes'),
      );
      await show(
        t,
        made(quiet: true),
        keyboard: typing ? 336 : 0,
        notes: notes,
      );
      Navigator.of(t.element(find.byType(Shell)), rootNavigator: true).push(
        CupertinoPageRoute<void>(
          builder: (_) => NotesPage(notes: notes, sid: chatId(9)),
        ),
      );
      Future<void> settle() async {
        for (var i = 0; i < 5; i++) {
          await t.pump(const Duration(milliseconds: 300));
        }
      }

      await settle();
      if (press.isNotEmpty) {
        await t.tap(
          press == 'all' ? find.text('All notes') : find.byKey(ValueKey(press)),
        );
        await settle();
      }
      if (typing) {
        const words =
            'Monday\n- [x] call the bank\n- [ ] order **paper** for the '
            'printer\n- [ ] ';
        t.testTextInput.updateEditingValue(
          const TextEditingValue(
            text: words,
            selection: TextSelection.collapsed(offset: words.length),
          ),
        );
        await settle();
      }
      await save(t, name);
      await t.pump(const Duration(seconds: 2));
      notes.dispose();
    });
  }
}
