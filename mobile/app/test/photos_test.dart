import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/chat.dart';
import 'package:femme_mobile/state/org.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/ui/app.dart';
import 'package:femme_mobile/ui/chat.dart';
import 'package:femme_mobile/ui/chat/attachments.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/photos/host.dart';
import 'package:femme_mobile/ui/photos/library.dart';
import 'package:femme_mobile/ui/photos/tray.dart';
import 'package:femme_mobile/ui/theme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'demo_fake.dart';
import 'photos_fake.dart';

void main() {
  late FakeShelf shelf;
  late Made m;

  setUp(() => PhotoHostState.forget());
  tearDown(() => PhotoShelf.forTest = null);

  Future<void> settle(WidgetTester t) async {
    for (var i = 0; i < 8; i++) {
      await t.pump(const Duration(milliseconds: 100));
    }
  }

  /// The app on a phone of [size]; [chat]: the first manager's chat is open.
  Future<void> show(
    WidgetTester t, {
    FakeShelf? from,
    Size size = const Size(393, 852),
    double text = 1,
    bool chat = true,
  }) async {
    shelf = from ?? FakeShelf(now: PhotoAccess.all);
    PhotoShelf.forTest = shelf;
    m = made(quiet: true, talk: true);
    m.link.answers['BlobPut'] = Resp('BlobHash', List.filled(32, 7));
    final edge = size.width > size.height
        ? const FakeViewPadding(left: 59, right: 59, bottom: 21)
        : const FakeViewPadding(top: 59, bottom: 34);
    t.view
      ..devicePixelRatio = 1
      ..physicalSize = size
      ..padding = edge
      ..viewPadding = edge;
    t.platformDispatcher.textScaleFactorTestValue = text;
    addTearDown(t.view.reset);
    addTearDown(t.platformDispatcher.clearAllTestValues);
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
    await settle(t);
    if (chat) {
      await t.tap(find.byKey(const ValueKey('home-menu')));
      await settle(t);
      await t.tap(find.byKey(const ValueKey('menu-desk')));
      await settle(t);
    }
  }

  /// + and then Photos.
  Future<void> photos(WidgetTester t) async {
    await t.tap(find.byIcon(CupertinoIcons.add).last);
    await settle(t);
    await t.tap(find.text('Photos'));
    await settle(t);
  }

  final tray = find.byKey(const ValueKey('photo-tray'));
  Finder photo(int n) => find.byKey(ValueKey('p$n'));
  Rect box(WidgetTester t) => t.getRect(find.byType(CupertinoTextField).last);
  DraftFiles files(WidgetTester t) =>
      t.widget<PhotoTray>(find.byType(PhotoTray)).files;
  int puts() =>
      m.link.sent.where((r) => r is Map && r['BlobPut'] != null).length;

  /// Taken down before the end, so that no upload waits on.
  Future<void> end(WidgetTester t) async {
    await t.pumpWidget(const SizedBox());
    await t.pump(const Duration(seconds: 3));
  }

  testWidgets('the photos come up under the message box, three across', (
    t,
  ) async {
    await show(t);
    final before = box(t);
    await photos(t);
    final at = t.getRect(tray);
    expect(at.left, 8);
    expect(at.right, 393 - 8);
    expect(at.bottom, 852 - 8);
    expect(box(t).bottom, lessThan(at.top));
    expect(box(t).bottom, lessThan(before.bottom));
    expect(at.top - box(t).bottom, lessThan(40));
    // three in a row, the newest first
    expect(t.getRect(photo(0)).left, at.left);
    expect(t.getRect(photo(2)).right, closeTo(at.right, 1));
    expect(t.getRect(photo(3)).left, at.left);
    // nothing was asked: he had said yes before
    expect(shelf.asks, 0);
    expect(t.takeException(), isNull);
    await end(t);
  });

  testWidgets('of 20,000 photos only what is on the screen is read', (t) async {
    await show(t);
    await photos(t);
    expect(shelf.pages, [0]);
    expect(shelf.small_.length, lessThan(40));
    // to the far end
    final scroll = t.widget<PhotoTray>(find.byType(PhotoTray)).scroll;
    scroll.jumpTo(scroll.position.maxScrollExtent);
    await settle(t);
    expect(photo(19999), findsOneWidget);
    expect(shelf.pages.length, lessThan(4));
    expect(shelf.small_.length, lessThan(80));
    await end(t);
  });

  testWidgets('a tap takes a photo, a second gives it back', (t) async {
    await show(t);
    await photos(t);
    await t.tap(photo(1));
    await t.tap(photo(3));
    await t.pump();
    final d = files(t);
    expect(d.placeOf('p1'), 1);
    expect(d.placeOf('p3'), 2);
    expect(find.descendant(of: photo(3), matching: find.text('2')), findsOne);
    expect(find.text('IMG_1.HEIC'), findsOne);
    // out again: the other moves up, and what was taken back never leaves the phone
    await t.tap(photo(1));
    await t.pump();
    expect(d.placeOf('p1'), isNull);
    expect(d.placeOf('p3'), 1);
    expect(puts(), 0);
    await t.pump(const Duration(milliseconds: 1100));
    await t.pump();
    expect(puts(), 1);
    expect(d.ready.single.name, 'IMG_3.HEIC');
    // taken out on its chip it is no longer marked in the tray
    await t.tap(find.bySemanticsLabel('remove').last);
    await t.pump();
    expect(d.placeOf('p3'), isNull);
    expect(
      find.descendant(of: photo(3), matching: find.text('1')),
      findsNothing,
    );
    await end(t);
  });

  testWidgets('iOS is asked at the first tap on Photos and not before', (
    t,
  ) async {
    await show(t, from: FakeShelf());
    expect(shelf.asks, 0);
    await t.tap(find.byIcon(CupertinoIcons.add).last);
    await settle(t);
    expect(shelf.asks, 0);
    await t.tap(find.text('Photos'));
    await settle(t);
    expect(shelf.asks, 1);
    expect(tray, findsOne);
    await t.tap(find.byKey(const ValueKey('photos-close')));
    await settle(t);
    expect(tray, findsNothing);
    await photos(t);
    expect(shelf.asks, 1);
    expect(tray, findsOne);
    await end(t);
  });

  testWidgets('no tray where he said no', (t) async {
    await show(t, from: FakeShelf(answer: PhotoAccess.none));
    final host = t.state<PhotoHostState>(find.byType(PhotoHost).last);
    final d = DraftFiles(m.link);
    final shown = await host.show(d);
    await settle(t);
    // the caller goes on to the system's picker, which needs no leave
    expect(shown, isFalse);
    expect(tray, findsNothing);
    expect(shelf.opens, 0);
    d.dispose();
    await end(t);
  });

  testWidgets('given only some, it says so and can be given more', (t) async {
    await show(t, from: FakeShelf(answer: PhotoAccess.some, count: 2));
    await photos(t);
    // the line and its link stand over the photos, beside the X and clear of the buttons
    final line = t.getRect(find.textContaining('only the photos you chose'));
    final more = t.getRect(find.byKey(const ValueKey('photos-choose')));
    expect(
      line.left,
      greaterThan(t.getRect(find.byKey(const ValueKey('photos-close'))).right),
    );
    expect(more.bottom, lessThan(t.getRect(photo(0)).top + 1));
    expect(photo(4), findsNothing);
    await t.tap(find.byKey(const ValueKey('photos-choose')));
    await settle(t);
    expect(shelf.chooses, 1);
    expect(photo(4), findsOne);
    await end(t);
  });

  testWidgets('a drag up makes it taller, Done puts it back, down closes it', (
    t,
  ) async {
    await show(t);
    await photos(t);
    final rest = t.getRect(tray);
    expect(find.byKey(const ValueKey('photos-done')), findsNothing);
    await t.drag(photo(4), const Offset(0, -330));
    await settle(t);
    final tall = t.getRect(tray);
    expect(tall.top, lessThan(rest.top - 200));
    // the page's own bar stays in sight
    expect(tall.top, greaterThan(59 + 44));
    await t.tap(find.byKey(const ValueKey('photos-done')));
    await settle(t);
    expect(t.getRect(tray).top, closeTo(rest.top, 1));
    await t.drag(photo(1), const Offset(0, 260));
    await settle(t);
    expect(tray, findsNothing);
    expect(box(t).bottom, greaterThan(740));
    expect(t.takeException(), isNull);
    await end(t);
  });

  testWidgets(
    'it takes the keyboard\'s place without a step, and gives it back',
    (t) async {
      await show(t);
      await t.tap(find.byType(CupertinoTextField).last);
      for (final h in [90.0, 210.0, 336.0]) {
        t.view.viewInsets = FakeViewPadding(bottom: h);
        t.view.padding = const FakeViewPadding(top: 59);
        await t.pump(const Duration(milliseconds: 60));
      }
      await settle(t);
      await t.tap(find.byIcon(CupertinoIcons.add).last);
      await settle(t);
      await t.tap(find.text('Photos'));
      await t.pump();
      await t.pump();
      // the keyboard goes down over the tray that already stands
      var low = 0.0;
      double under() =>
          852 - t.getRect(find.byIcon(CupertinoIcons.add).last).bottom;
      for (final h in [336.0, 250.0, 120.0, 0.0]) {
        t.view.viewInsets = FakeViewPadding(bottom: h);
        await t.pump(const Duration(milliseconds: 60));
        if (low == 0) low = under();
        expect(under(), greaterThanOrEqualTo(336));
        expect(t.getRect(tray).top, closeTo(852 - 336, 1));
      }
      await settle(t);
      expect(tray, findsOne);
      // and back: a tap on the words
      await t.tap(find.byType(CupertinoTextField).last);
      for (final h in [90.0, 210.0, 336.0]) {
        t.view.viewInsets = FakeViewPadding(bottom: h);
        await t.pump(const Duration(milliseconds: 60));
        expect(under(), greaterThanOrEqualTo(336));
      }
      await settle(t);
      await settle(t);
      expect(tray, findsNothing);
      expect(under(), greaterThanOrEqualTo(336));
      await end(t);
    },
  );

  testWidgets('the keyboard that starts to come back when the + menu goes does '
      'not take the tray away', (t) async {
    await show(t);
    Future<void> keyboard(List<double> heights) async {
      for (final h in heights) {
        t.view.viewInsets = FakeViewPadding(bottom: h);
        await t.pump(const Duration(milliseconds: 60));
      }
    }

    await t.tap(find.byType(CupertinoTextField).last);
    await keyboard([90, 210, 336]);
    await settle(t);
    await t.tap(find.byIcon(CupertinoIcons.add).last);
    // the menu has the focus: the keyboard goes
    await keyboard([336, 210, 90, 0]);
    await settle(t);
    await t.tap(find.text('Photos'));
    await t.pump();
    await t.pump();
    // the box has it again for a moment: it comes, and goes for good
    await keyboard([40, 120, 200, 120, 40, 0]);
    await settle(t);
    await settle(t);
    expect(t.getRect(tray).top, closeTo(852 - 336, 1));
    await end(t);
  });

  testWidgets(
    'with the keyboard up, + and Photos: the box does not move at all',
    (t) async {
      await show(t);
      final field = find.byType(CupertinoTextField).last;
      bool isWriting() => t
          .state<EditableTextState>(
            find.descendant(of: field, matching: find.byType(EditableText)),
          )
          .widget
          .focusNode
          .hasFocus;
      var high = 0.0;
      final seen = <double>{};
      Future<void> pass(int ms) async {
        for (var i = 0; i < ms; i += 25) {
          high = (high + (isWriting() ? 34 : -34)).clamp(0, 336);
          t.view.viewInsets = FakeViewPadding(bottom: high);
          await t.pump(const Duration(milliseconds: 25));
          // the `+` stands in the lowest row of the box, in focus or not
          final plus = find.byIcon(CupertinoIcons.add).last;
          seen.add(t.getRect(plus).bottom.roundToDouble());
        }
      }

      await t.tap(field);
      await pass(500);
      seen.clear();
      await t.tap(find.byIcon(CupertinoIcons.add).last);
      await pass(400);
      expect(high, 336, reason: 'the keyboard stays under the menu');
      await t.tap(find.text('Photos'));
      await pass(1200);
      expect(high, 0);
      expect(t.getRect(tray).top, closeTo(852 - 336, 1));
      expect(seen, hasLength(1), reason: 'where its lowest row stood: $seen');
      // and a menu closed again leaves him writing
      await t.tap(field);
      await pass(1200);
      await t.tap(find.byIcon(CupertinoIcons.add).last);
      await pass(300);
      await t.tapAt(const Offset(200, 80));
      await pass(300);
      expect(find.text('Photos'), findsNothing);
      expect(isWriting(), isTrue);
      expect(high, 336);
      await end(t);
    },
  );

  for (final wait in [50, 300, 450, 700]) {
    testWidgets('Photos, the box and Photos again, $wait ms apart: the tray is '
        'there, the words and the cursor too', (t) async {
      await show(t);
      final box = find.byType(CupertinoTextField).last;
      TextEditingController words() =>
          t.widget<CupertinoTextField>(box).controller!;
      bool isWriting() => t
          .state<EditableTextState>(
            find.descendant(of: box, matching: find.byType(EditableText)),
          )
          .widget
          .focusNode
          .hasFocus;
      // the phone's keyboard follows the focus, 250 ms up and down
      var high = 0.0;
      Future<void> pass(int ms) async {
        for (var i = 0; i < ms; i += 25) {
          high = (high + (isWriting() ? 34 : -34)).clamp(0, 336);
          t.view.viewInsets = FakeViewPadding(bottom: high);
          await t.pump(const Duration(milliseconds: 25));
        }
      }

      Future<void> again() async {
        await t.tap(find.byIcon(CupertinoIcons.add).last);
        await pass(300);
        await t.tap(find.text('Photos'));
      }

      await t.tap(box);
      await pass(500);
      await t.enterText(box, 'half a message');
      words().selection = const TextSelection.collapsed(offset: 4);
      await again();
      await pass(wait + 200);
      expect(words().selection.baseOffset, 4);
      await t.tap(box, warnIfMissed: false);
      await pass(wait);
      await again();
      await pass(1500);
      expect(high, 0);
      expect(isWriting(), isFalse);
      expect(t.getRect(tray).top, closeTo(852 - 336, 1));
      expect(words().text, 'half a message');
      // and the box again: the tray goes, the words are as they were
      await t.tapAt(t.getRect(box).centerRight - const Offset(8, 0));
      await pass(1500);
      expect(tray, findsNothing);
      expect(high, 336);
      expect(words().text, 'half a message');
      await end(t);
    });
  }

  testWidgets('a new photo comes in front without a blink', (t) async {
    await show(t);
    await photos(t);
    await t.tap(photo(1));
    await t.pump();
    shelf.addOne();
    await t.pump();
    // the old ones stay until the new list is there
    expect(photo(1), findsOne);
    await settle(t);
    expect(find.byKey(const ValueKey('p-1')), findsOne);
    expect(t.getRect(photo(1)).left, greaterThan(200));
    expect(files(t).placeOf('p1'), 1);
    await end(t);
  });

  testWidgets('Send waits for a photo that still comes from iCloud', (t) async {
    await show(t);
    shelf.isHeld = true;
    await photos(t);
    await t.tap(photo(2));
    await t.pump();
    shelf.parts['p2']!(0.4);
    await t.pump();
    expect(find.text('from iCloud 40 %'), findsOne);
    final d = files(t);
    await t.tap(find.bySemanticsLabel('send'));
    await t.pump();
    expect(d.files, hasLength(1));
    shelf.held['p2']!.complete(('IMG_2.MOV', Uint8List.fromList([1])));
    await settle(t);
    // it went by itself, and the tray with it
    expect(d.isEmpty, isTrue);
    expect(tray, findsNothing);
    expect(puts(), 1);
    await end(t);
  });

  /// A photo from iCloud is picked and the message with [words] sent before it is here.
  Future<void> sendHeld(WidgetTester t, String words) async {
    shelf.isHeld = true;
    await photos(t);
    await t.tap(photo(2));
    await t.pump();
    await t.enterText(find.byType(CupertinoTextField).last, words);
    await t.pump();
    await t.tap(find.bySemanticsLabel('send'));
    await t.pump();
    expect(find.byKey(const ValueKey('sending')), findsOne);
  }

  void arrive() =>
      shelf.held['p2']!.complete(('IMG_2.HEIC', Uint8List.fromList([1])));

  /// The messages on their way: chat and words.
  List<(String, String)> out() => [
    for (final o in m.store.outbox) (o.sid, o.text),
  ];

  testWidgets('a second tap on the turning Send takes it back', (t) async {
    await show(t);
    await sendHeld(t, 'look at this');
    await t.tap(find.byKey(const ValueKey('sending')));
    await t.pump();
    expect(find.byKey(const ValueKey('sending')), findsNothing);
    arrive();
    await settle(t);
    await settle(t);
    // up, but not sent: words and photo stay in the box
    expect(out(), isEmpty);
    expect(find.text('look at this'), findsOne);
    expect(find.text('IMG_2.HEIC'), findsOne);
    await t.tap(find.bySemanticsLabel('send'));
    await settle(t);
    expect(out().single.$2, 'look at this');
    await end(t);
  });

  testWidgets('left meanwhile, it still goes into its own chat', (t) async {
    await show(t);
    final sid = t.widget<ChatScreen>(find.byType(ChatScreen)).sid;
    await sendHeld(t, 'look at this');
    Navigator.of(t.element(find.byType(ChatScreen))).pop();
    await settle(t);
    expect(find.byType(ChatScreen), findsNothing);
    expect(out(), isEmpty);
    // another chat is open when the photo arrives
    await t.tap(find.byKey(const ValueKey('home-menu')));
    await settle(t);
    await t.tap(find.byKey(const ValueKey('menu-femme')));
    await settle(t);
    expect(t.widget<ChatScreen>(find.byType(ChatScreen)).sid, isNot(sid));
    arrive();
    await settle(t);
    expect(out(), [(sid, 'look at this')]);
    expect(find.text('look at this'), findsNothing);
    expect(find.text('IMG_2.HEIC'), findsNothing);
    // back in its chat it is sent, and the box is empty
    Navigator.of(t.element(find.byType(ChatScreen))).pop();
    await settle(t);
    await t.tap(find.byKey(const ValueKey('home-menu')));
    await settle(t);
    await t.tap(find.byKey(const ValueKey('menu-desk')));
    await settle(t);
    expect(find.byKey(const ValueKey('sending')), findsNothing);
    expect(
      t
          .widget<CupertinoTextField>(find.byType(CupertinoTextField).last)
          .controller!
          .text,
      isEmpty,
    );
    await end(t);
  });

  testWidgets('left and opened again it still waits, or says what failed', (
    t,
  ) async {
    await show(t);
    Future<void> again() async {
      Navigator.of(t.element(find.byType(ChatScreen))).pop();
      await settle(t);
      await t.tap(find.byKey(const ValueKey('home-menu')));
      await settle(t);
      await t.tap(find.byKey(const ValueKey('menu-desk')));
      await settle(t);
    }

    await sendHeld(t, 'look at this');
    await again();
    expect(find.byKey(const ValueKey('sending')), findsOne);
    expect(find.text('look at this'), findsOne);
    Navigator.of(t.element(find.byType(ChatScreen))).pop();
    await settle(t);
    shelf.held['p2']!.completeError(const FemmeError('Photos', 'no network'));
    await settle(t);
    expect(out(), isEmpty);
    await t.tap(find.text('OK'));
    await settle(t);
    await t.tap(find.byKey(const ValueKey('home-menu')));
    await settle(t);
    await t.tap(find.byKey(const ValueKey('menu-desk')));
    await settle(t);
    expect(find.byKey(const ValueKey('sending')), findsNothing);
    expect(find.text('look at this'), findsOne);
    expect(find.text('no network · retry'), findsOne);
    await end(t);
  });

  /// Its chat is opened once more while the old page still slides out.
  Future<void> openAtOnce(WidgetTester t, String sid) async {
    final nav = Navigator.of(t.element(find.byType(ChatScreen)));
    nav.pop();
    nav.push(CupertinoPageRoute<void>(builder: (_) => ChatScreen(sid: sid)));
    await t.pump();
    await t.pump(const Duration(milliseconds: 50));
    expect(find.byType(ChatScreen, skipOffstage: false), findsNWidgets(2));
  }

  String words(WidgetTester t) => t
      .widget<CupertinoTextField>(find.byType(CupertinoTextField).last)
      .controller!
      .text;

  for (final early in [true, false]) {
    testWidgets('opened again at once it goes one time, the box is empty; '
        'the photo comes ${early ? 'before' : 'after'} the old page is gone', (
      t,
    ) async {
      await show(t);
      final sid = t.widget<ChatScreen>(find.byType(ChatScreen)).sid;
      await sendHeld(t, 'look at this');
      await openAtOnce(t, sid);
      if (early) arrive();
      await settle(t);
      await settle(t);
      expect(find.byType(ChatScreen, skipOffstage: false), findsOne);
      if (!early) {
        expect(find.byKey(const ValueKey('sending')), findsOne);
        arrive();
        await settle(t);
      }
      expect(out(), [(sid, 'look at this')]);
      expect(words(t), isEmpty);
      expect(find.byKey(const ValueKey('sending')), findsNothing);
      expect(await ChatController.loadDraft(sid), isEmpty);
      // and the row of files still lives: a photo added now goes up
      shelf.isHeld = false;
      await photos(t);
      await t.tap(photo(4));
      await t.pump(const Duration(seconds: 2));
      expect(files(t).files.single.state, UploadState.ready);
      await end(t);
    });
  }

  testWidgets('a photo picked while the box starts a chat stays for the next '
      'message', (t) async {
    await show(t, chat: false);
    final open = m.link.later['/api/org/open'] = Completer<Resp>();
    m.org.org = const Org(
      rev: 9,
      people: [
        Manager(
          id: 'desk',
          title: 'Desk',
          seats: [Seat(key: 'a', name: 'Desk')],
        ),
      ],
    );
    await settle(t);
    await photos(t);
    await t.tap(photo(2));
    await t.pump(const Duration(seconds: 2));
    await t.enterText(find.byType(CupertinoTextField).last, 'and this');
    await t.pump();
    final d = files(t);
    await t.tap(find.byKey(const ValueKey('ask-send')));
    await t.pump();
    // the chat is being started: one more photo, that is not up yet
    shelf.isHeld = true;
    await t.tap(photo(3));
    await t.pump();
    expect(d.files, hasLength(2));
    final sid = m.store.sessions.keys.first;
    open.complete(
      Resp('BoardApi', <String, dynamic>{
        'status': 200,
        'body': jsonEncode({
          'sids': [sid],
        }),
      }),
    );
    await settle(t);
    expect(out(), [(sid, 'and this')]);
    expect(m.store.outbox.single.attachments.map((a) => a.name), [
      'IMG_2.HEIC',
    ]);
    expect(d.files.map((f) => f.source?.id), ['p3']);
    await end(t);
  });

  testWidgets('a file that fails while he is elsewhere is told', (t) async {
    await show(t);
    await sendHeld(t, 'look at this');
    Navigator.of(t.element(find.byType(ChatScreen))).pop();
    await settle(t);
    shelf.held['p2']!.completeError(const FemmeError('Photos', 'no network'));
    await settle(t);
    expect(find.text('Not sent'), findsOne);
    expect(out(), isEmpty);
    await t.tap(find.text('OK'));
    await settle(t);
    await end(t);
  });

  testWidgets('a chat closed meanwhile gets nothing, and the words are told', (
    t,
  ) async {
    await show(t);
    final sid = t.widget<ChatScreen>(find.byType(ChatScreen)).sid;
    await sendHeld(t, 'look at this');
    Navigator.of(t.element(find.byType(ChatScreen))).pop();
    await settle(t);
    closeChat(m.store, sid);
    arrive();
    await settle(t);
    expect(out(), isEmpty);
    expect(find.textContaining('look at this'), findsOne);
    expect(find.text('Copy the words'), findsOne);
    await t.tap(find.text('OK'));
    await settle(t);
    await end(t);
  });

  testWidgets('a rough picture is asked for again, a sharp one is not', (
    t,
  ) async {
    await show(t, from: FakeShelf(now: PhotoAccess.all)..isRough = true);
    await photos(t);
    shelf.sharpen(1);
    await settle(t);
    final list = find.descendant(of: tray, matching: find.byType(Scrollable));
    final at = t.state<ScrollableState>(list.first).position;
    at.jumpTo(4000);
    await settle(t);
    // what still waits for its sharp one is given up when it leaves the screen
    expect(shelf.stopped, contains('p0'));
    expect(shelf.stopped, isNot(contains('p1')));
    shelf.small_.clear();
    at.jumpTo(0);
    await settle(t);
    expect(shelf.small_, contains('p0'));
    expect(shelf.small_, isNot(contains('p1')));
    await end(t);
  });

  testWidgets('on the home a waiting message can be taken back too', (t) async {
    await show(t, chat: false);
    shelf.isHeld = true;
    await photos(t);
    await t.tap(photo(2));
    await t.pump();
    await t.enterText(find.byType(CupertinoTextField).last, 'and this');
    await t.pump();
    await t.tap(find.byKey(const ValueKey('ask-send')));
    await t.pump();
    await t.tap(find.byKey(const ValueKey('sending')));
    await settle(t);
    arrive();
    await settle(t);
    expect(out(), isEmpty);
    expect(find.text('and this'), findsOne);
    expect(find.text('IMG_2.HEIC'), findsOne);
    expect(find.byKey(const ValueKey('ask-send')), findsOne);
    await end(t);
  });

  testWidgets('one that does not come says so and can be tried again', (
    t,
  ) async {
    await show(t);
    shelf.isHeld = true;
    await photos(t);
    await t.tap(photo(2));
    await t.pump();
    shelf.held['p2']!.completeError(const FemmeError('Photos', 'no network'));
    await t.pump();
    await t.pump();
    expect(find.text('no network · retry'), findsOne);
    await t.tap(find.text('no network · retry'));
    await t.pump();
    shelf.held['p2']!.complete(('IMG_2.MOV', Uint8List(maxFileBytes + 1)));
    await t.pump();
    await t.pump();
    expect(find.textContaining('too large'), findsOne);
    expect(puts(), 0);
    await end(t);
  });

  testWidgets('leaving stops what still comes', (t) async {
    await show(t);
    shelf.isHeld = true;
    await photos(t);
    await t.tap(photo(2));
    await t.pump();
    await end(t);
    expect(shelf.stoppedWholes, hasLength(1));
    expect(puts(), 0);
  });

  testWidgets('on the home too', (t) async {
    await show(t, chat: false);
    await photos(t);
    expect(tray, findsOne);
    // it covers the places at the foot, as the keyboard does
    expect(t.getRect(tray).bottom, 852 - 8);
    for (final k in ['photos-camera', 'photos-library']) {
      expect(find.byKey(ValueKey(k)).hitTestable(), findsOne);
    }
    await t.tap(photo(1));
    await t.pump();
    expect(find.text('IMG_1.HEIC'), findsOne);
    expect(
      t.getRect(find.text('IMG_1.HEIC')).bottom,
      lessThan(t.getRect(tray).top),
    );
    expect(t.takeException(), isNull);
    await end(t);
  });

  for (final (name, size, text) in [
    ('a narrow phone', const Size(320, 568), 1.0),
    ('large text', const Size(393, 852), 2.0),
    ('large text on a narrow phone', const Size(320, 568), 2.0),
    ('sideways', const Size(852, 393), 1.0),
  ]) {
    testWidgets('it fits: $name', (t) async {
      await show(t, size: size, text: text);
      await photos(t);
      expect(tray, findsOne);
      await t.tap(photo(1));
      await settle(t);
      expect(files(t).files, hasLength(1));
      expect(box(t).bottom, lessThan(t.getRect(tray).top + 1));
      expect(t.takeException(), isNull);
      await end(t);
    });
  }
}
