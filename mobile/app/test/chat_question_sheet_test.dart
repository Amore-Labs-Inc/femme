import 'dart:async';
import 'dart:convert';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/models.dart' show Answer;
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

/// A box whose link can drop and come back; an answer waits until the test settles it.
class _Box extends Link {
  _Box() : super(clientInstance: 1) {
    up();
  }
  void up() =>
      state.value = const LinkState(LinkPhase.online, serverVersion: '0.9.0');
  void down() =>
      state.value = const LinkState(LinkPhase.offline, reason: 'lost');

  @override
  bool get isOnline => state.value.online;

  final answers = <(Object, Completer<Resp>)>[];

  @override
  Future<Resp> req(
    Object req, {
    String? op,
    Duration? timeout,
    bool resend = true,
    bool track = true,
  }) {
    final done = Completer<Resp>();
    if (req is Map && req.containsKey('AnswerQuestion')) {
      answers.add((req, done));
    }
    return done.future;
  }
}

Object asked({Object? answered}) => {
  'Item': itemJson(
    id: 'toolu_01ABC',
    seq: 3,
    kind: 'Question',
    status: answered == null ? 'Pending' : 'Done',
    body: answered == null
        ? questionBody
        : jsonEncode({
            ...jsonDecode(questionBody) as Map<String, dynamic>,
            'answered': answered,
          }),
  ),
};

/// The chat on a question that waits; its sheet comes up by itself.
Future<(Store, _Box)> open(WidgetTester t) async {
  SharedPreferences.setMockInitialValues({});
  ChatController.resetCaches();
  final prefs = await Prefs.load();
  final box = _Box();
  final store = Store()
    ..apply(
      msg(
        changes('Global', 10, [
          {'Session': sessionJson(status: 'Blocked', attention: 'Blocked')},
        ]),
      ),
    )
    ..apply(msg(changes({'Session': sid}, 60, [asked()])));
  await t.pumpWidget(
    Femme(
      store: store,
      link: box,
      prefs: prefs,
      child: CupertinoApp(
        theme: femmeTheme(Brightness.light),
        home: const ChatScreen(sid: sid),
      ),
    ),
  );
  await t.pumpAndSettle();
  return (store, box);
}

final sheet = find.textContaining('needs you');

/// The answer, in the chat and (last) in the sheet over it.
final yes = find.text('yes, fold it');

void main() {
  testWidgets('the sheet stays while the chat is read again after a break', (
    t,
  ) async {
    final (store, box) = await open(t);
    expect(sheet, findsOneWidget);

    // The link drops and comes back: the box sends the chat anew, and for a moment the phone
    // holds none of its rows.
    box.down();
    await t.pump();
    box.up();
    store.apply(msg(changes({'Session': sid}, 61, [], reset: true)));
    await t.pumpAndSettle();
    expect(sheet, findsOneWidget, reason: 'nothing said the question is over');

    store.apply(msg(changes({'Session': sid}, 62, [asked()])));
    await t.pumpAndSettle();
    expect(sheet, findsOneWidget);
    expect(yes, findsNWidgets(2), reason: 'in the sheet and in the chat');

    // answered for real (here: somewhere else): now it goes
    store.apply(
      msg(
        changes(
          {'Session': sid},
          63,
          [
            asked(answered: {'Option': 0}),
          ],
        ),
      ),
    );
    await t.pumpAndSettle();
    expect(sheet, findsNothing);
    await t.pumpWidget(const SizedBox());
  });

  testWidgets('an answer lost with the link says so and can be tapped again', (
    t,
  ) async {
    final (store, box) = await open(t);
    await t.tap(yes.last);
    await t.pump();
    expect(box.answers, hasLength(1));
    expect(find.text('sending…'), findsWidgets);

    // the socket was dead: the answer never reached the box, and the link starts over
    box.down();
    box.answers.single.$2.completeError(const LinkLost('reconnecting'));
    await t.pump();
    store.apply(msg(changes({'Session': sid}, 61, [], reset: true)));
    box.up();
    store.apply(msg(changes({'Session': sid}, 62, [asked()])));
    await t.pumpAndSettle();

    expect(sheet, findsOneWidget, reason: 'the question still waits');
    expect(find.textContaining('not sent'), findsWidgets);
    expect(find.text('sending…'), findsNothing);

    await t.tap(yes.last);
    await t.pump();
    expect(box.answers, hasLength(2), reason: 'the second tap goes out');
    expect(
      box.answers.last.$1,
      Req.answerQuestion(sid, 'toolu_01ABC', Answer.option(0)),
    );
    box.answers.last.$2.complete(const Resp('Ok', 'Ok'));
    store.apply(
      msg(
        changes(
          {'Session': sid},
          63,
          [
            asked(answered: {'Option': 0}),
          ],
        ),
      ),
    );
    await t.pumpAndSettle();
    expect(sheet, findsNothing);
    await t.pumpWidget(const SizedBox());
  });

  testWidgets(
    'an answer that arrived though its reply was lost is not overturned',
    (t) async {
      final (store, box) = await open(t);
      await t.tap(yes.last);
      await t.pump();
      // the box has the answer; its reply dies with the link
      box.down();
      box.answers.single.$2.completeError(const LinkLost('reconnecting'));
      await t.pump();
      box.up();
      await t.pump();
      expect(
        find.textContaining('not sent'),
        findsWidgets,
        reason: 'as far as the phone can know',
      );

      // he taps the OTHER answer before the rows are back: the box has nothing pending under
      // that request any more and refuses, as the daemon words it
      await t.tap(find.text('no, keep two').last);
      await t.pump();
      expect(box.answers, hasLength(2));
      box.answers.last.$2.completeError(
        const FemmeError(
          'NotFound',
          'no pending request toolu_01ABC (already answered, cancelled by '
              'the agent, or never asked)',
        ),
      );
      await t.pump();

      // the rows come back: the first answer stands, and the phone shows that one
      store.apply(
        msg(
          changes(
            {'Session': sid},
            61,
            [
              asked(answered: {'Option': 0}),
            ],
            reset: true,
          ),
        ),
      );
      await t.pumpAndSettle();
      expect(sheet, findsNothing);
      expect(
        find.textContaining('not sent'),
        findsNothing,
        reason: 'it was sent after all: the note goes',
      );
      expect(find.textContaining('yes, fold it'), findsWidgets);
      expect(box.answers, hasLength(2), reason: 'nothing goes again by itself');
      await t.pumpWidget(const SizedBox());
    },
  );

  testWidgets('with no connection an answer is not kept for later', (t) async {
    final (_, box) = await open(t);
    box.down();
    await t.pump();
    await t.tap(yes.last);
    await t.pump();
    expect(
      box.answers,
      isEmpty,
      reason: 'it would land on whatever is there later',
    );
    expect(find.textContaining('not sent'), findsWidgets);
    expect(sheet, findsOneWidget);

    box.up();
    await t.pump();
    await t.tap(yes.last);
    await t.pump();
    expect(box.answers, hasLength(1));
    await t.pumpWidget(const SizedBox());
  });

  testWidgets('a question that stays away is not held open for ever', (
    t,
  ) async {
    final (store, _) = await open(t);
    store.apply(msg(changes({'Session': sid}, 61, [], reset: true)));
    await t.pump();
    await t.pumpAndSettle();
    expect(sheet, findsOneWidget);
    expect(
      t.binding.hasScheduledFrame,
      isFalse,
      reason: 'the screen is still: nothing redraws by itself',
    );
    await t.pump(const Duration(seconds: 4));
    await t.pumpAndSettle();
    expect(
      sheet,
      findsNothing,
      reason: 'it goes by itself, not at the next redraw',
    );
    await t.pumpWidget(const SizedBox());
  });
}
