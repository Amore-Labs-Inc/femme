import 'dart:typed_data';

import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/chat.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/ui/app.dart';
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
    expect(find.textContaining('only the photos you chose'), findsOne);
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
