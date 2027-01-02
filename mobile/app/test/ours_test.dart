import 'package:femme_mobile/net/models.dart' show ItemKind;
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/ui/chat.dart';
import 'package:femme_mobile/ui/chat/composer.dart';
import 'package:femme_mobile/ui/chat/ours.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'demo_fake.dart';

const watch =
    '(FEMME: from your watch: at 13:08 UTC Print shop (k3x9ab) ended its turn. '
    '`femmed read k3x9ab` shows what was said there.)';
const other =
    '[from FEMME chat k3x9ab "Print "the" shop"; answer with: femmed send '
    'k3x9ab "<text>"]\n400 posters cost 180 euros.';
const task =
    'Ask three printers for a price.\n\nOne page, please.\n\n(FEMME: you were '
    'started by chat k3x9ab. To tell it something, run `femmed send`.)';

Future<void> show(WidgetTester t, Made m) async {
  t.view
    ..devicePixelRatio = 1
    ..physicalSize = const Size(1000, 874);
  addTearDown(t.view.reset);
  SharedPreferences.setMockInitialValues({});
  await t.pumpWidget(
    Femme(
      store: m.store,
      link: m.link,
      prefs: await Prefs.load(),
      org: m.org,
      child: CupertinoApp(home: ChatScreen(sid: chatId(1))),
    ),
  );
  await t.pump(const Duration(milliseconds: 400));
  addTearDown(() async {
    await t.pumpWidget(const SizedBox());
    await t.pump(const Duration(seconds: 5));
  });
}

void main() {
  test('who wrote a message', () {
    expect(isFemmes(watch), isTrue);
    expect(isFemmes('What is (FEMME: for?'), isFalse);
    expect(fromChat(other), (
      chat: 'k3x9ab',
      name: 'Print "the" shop',
      text: '400 posters cost 180 euros.',
    ));
    expect(
      fromChat(
        '[from FEMME chat k3; answer with: femmed send k3 "<text>"]\nhi',
      ),
      (chat: 'k3', name: 'k3', text: 'hi'),
    );
    expect(fromChat('Look: $other'), isNull);
    expect(fromChat('[from FEMME chat k3] hello'), isNull);
  });

  test(
    'the note under a message is its last paragraph, if that is FEMME\'s',
    () {
      final (:said, :note) = splitNote(task);
      expect(said, 'Ask three printers for a price.\n\nOne page, please.');
      expect(note, startsWith('(FEMME: you were started by chat k3x9ab.'));
      const quoted = 'It said:\n\n(FEMME: hello)\n\nWhat is that?';
      expect(splitNote(quoted), (said: quoted, note: null));
      expect(splitNote(watch), (said: watch, note: null));
    },
  );

  testWidgets('a line of FEMME\'s is one quiet row; a tap shows all', (
    t,
  ) async {
    final m = made(quiet: true);
    final now = DateTime.now();
    tell(m, [
      (
        'UserMessage',
        8,
        {
          'text': watch,
          'short': 'Print shop ended its turn',
          'at': DateTime(
            now.year,
            now.month,
            now.day,
            11,
            30,
          ).millisecondsSinceEpoch,
          'read_at': now.millisecondsSinceEpoch,
        },
      ),
      ('UserMessage', 9, {'text': watch}),
    ]);
    await show(t, m);
    // when it happened, where the box says so
    final short = find.text('▸ Print shop ended its turn, 11:30 AM');
    expect(short, findsOneWidget);
    // an older box: the first words, and when it came
    expect(
      find.textContaining('▸ FEMME · from your watch: at 13:08 UTC Print shop'),
      findsOneWidget,
    );
    expect(find.byKey(const ValueKey('user-bubble')), findsNothing);
    expect(find.textContaining('read '), findsOneWidget, reason: 'the words');
    await t.tap(short);
    await t.pump();
    expect(
      find.textContaining('shows what was said there', findRichText: true),
      findsWidgets,
    );
  });

  testWidgets('pasted by the user: their bubble, and among their prompts', (
    t,
  ) async {
    final m = made(quiet: true);
    tell(m, [
      ('UserMessage', 8, {'text': watch, 'pasted': true}),
    ]);
    await show(t, m);
    expect(find.byKey(const ValueKey('user-bubble')), findsOneWidget);
    expect(find.textContaining('▸'), findsNothing);
    expect(promptHistory(m.store.items(chatId(1))).first, watch);
  });

  testWidgets('a message from another chat is one row, its name in front', (
    t,
  ) async {
    final m = made(quiet: true);
    tell(m, [
      ('UserMessage', 8, {'text': '$other\n\nAttached: /home/u/price.txt'}),
    ]);
    await show(t, m);
    expect(find.byKey(const ValueKey('user-bubble')), findsNothing);
    final row = find.text('▸ Print "the" shop: 400 posters cost 180 euros.');
    expect(row, findsOneWidget);
    expect(find.textContaining('answer with'), findsNothing);
    final name = (t.widget<Text>(row).textSpan! as TextSpan).children!.first;
    expect(name.toPlainText(), 'Print "the" shop');
    expect(name.style?.fontWeight, FontWeight.w700);

    // open: who and when, then all of it with its files
    await t.tap(row);
    await t.pump();
    expect(
      find.textContaining(RegExp(r'^▾ Print "the" shop, \d')),
      findsOneWidget,
    );
    expect(
      find.textContaining('400 posters', findRichText: true),
      findsOneWidget,
    );
    expect(find.textContaining('price.txt'), findsOneWidget);
    expect(find.textContaining('Attached:', findRichText: true), findsNothing);
  });

  testWidgets('a word or none from another chat is a row like any', (t) async {
    final m = made(quiet: true);
    final head = other.split('\n').first;
    tell(m, [
      ('UserMessage', 8, {'text': '$head\nDone.'}),
      ('UserMessage', 9, {'text': '$head\n'}),
    ]);
    await show(t, m);
    expect(t.takeException(), isNull);
    expect(find.text('▸ Print "the" shop: Done.'), findsOneWidget);
    expect(find.text('▸ Print "the" shop: '), findsOneWidget);
  });

  testWidgets('another chat\'s words, pasted by the user: their bubble', (
    t,
  ) async {
    final m = made(quiet: true);
    tell(m, [
      ('UserMessage', 8, {'text': other, 'pasted': true}),
    ]);
    await show(t, m);
    expect(find.byKey(const ValueKey('user-bubble')), findsOneWidget);
  });

  testWidgets('one the agent did not get can be given again', (t) async {
    final m = made(quiet: true);
    tell(m, [
      ('UserMessage', 8, {'text': watch, 'short': 'Print shop ended its turn'}),
    ], status: 'Failed');
    await show(t, m);
    expect(find.textContaining('▸ Print shop ended its turn'), findsOneWidget);
    await t.tap(find.textContaining("didn't get this · resend"));
    await t.pump();
    expect('${m.link.sent.last}', contains('o901'));
  });

  testWidgets('holding a row copies the whole text', (t) async {
    final m = made(quiet: true);
    tell(m, [
      ('UserMessage', 8, {'text': watch, 'short': 'Print shop ended its turn'}),
    ]);
    String? copied;
    t.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.platform,
      (call) async {
        if (call.method == 'Clipboard.setData') {
          copied = (call.arguments as Map)['text'] as String;
        }
        return null;
      },
    );
    await show(t, m);
    await t.longPress(find.textContaining('▸ Print shop ended its turn'));
    await t.pump(const Duration(milliseconds: 500));
    await t.tap(find.text('Copy text'));
    await t.pump(const Duration(milliseconds: 500));
    expect(copied, watch);
  });

  testWidgets('the message over a note stays the user\'s', (t) async {
    final m = made(quiet: true);
    tell(m, [
      ('UserMessage', 8, {'text': task}),
    ]);
    await show(t, m);
    expect(find.byKey(const ValueKey('user-bubble')), findsOneWidget);
    expect(
      find.text('Ask three printers for a price.\n\nOne page, please.'),
      findsOneWidget,
    );
    expect(
      find.textContaining('▸ FEMME · you were started by chat k3x9ab.'),
      findsOneWidget,
    );
  });

  test('among the earlier prompts only what the user wrote', () {
    final m = made(quiet: true);
    tell(m, [
      ('UserMessage', 1, {'text': task}),
      ('UserMessage', 2, {'text': watch}),
      ('UserMessage', 3, {'text': other}),
      ('UserMessage', 4, {'text': 'Yes, order them.'}),
    ]);
    final items = [
      for (final i in m.store.items(chatId(1)))
        if (i.kind == ItemKind.userMessage && i.seq > 900) i,
    ];
    expect(promptHistory(items), [
      'Yes, order them.',
      'Ask three printers for a price.\n\nOne page, please.',
    ]);
  });
}
