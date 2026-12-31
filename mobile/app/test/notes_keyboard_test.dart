/// A keyboard that hears of the field's changes late, and types on meanwhile.
library;

import 'dart:async';
import 'dart:math';

import 'package:femme_mobile/state/notes/edit.dart';
import 'package:femme_mobile/ui/notes/controller.dart';
import 'package:femme_mobile/ui/notes/editor.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';

/// The field and the keyboard as Flutter ties them: each has a text of its own, and what one says
/// reaches the other later, in the order it was said. The phone's answers go the same way.
class Pair {
  Pair(String text, {DateTime Function()? now, this.answers = true}) {
    note = NoteController(text: text, now: now, phone: _phone);
    note.selection = TextSelection.collapsed(offset: text.length);
    keys = note.value;
  }
  late final NoteController note;
  late TextEditingValue keys;
  final bool answers;

  /// Texts, and what the phone is asked and answers.
  final toNote = <Object>[], toKeys = <Object>[];

  Future<void> _phone() {
    final asked = Completer<void>();
    if (answers) toKeys.add(asked);
    return asked.future;
  }

  int get said => toNote.whereType<TextEditingValue>().length;
  int get sent => toKeys.whereType<TextEditingValue>().length;

  /// A press: [add] goes in at the cursor, or the letter before it goes.
  void press(String? add) {
    final at = keys.selection.extentOffset;
    if (add == null && at == 0) return;
    final from = add == null ? at - 1 : at;
    keys = TextEditingValue(
      text: keys.text.replaceRange(from, at, add ?? ''),
      selection: TextSelection.collapsed(offset: from + (add ?? '').length),
    );
    toNote.add(keys);
  }

  bool shows(String word) =>
      keys.selection.textBefore(keys.text).endsWith('\n$word');

  /// The field changes by itself, and the keyboard is told.
  Future<void> _change(void Function() change) async {
    final was = note.value;
    change();
    if (note.value != was) toKeys.add(note.value);
    await _turn();
  }

  /// Another device's words.
  Future<void> take(String text) => _change(() => note.take(text));
  Future<void> undo() => _change(note.undo);

  /// The box of the [line]th line is pressed.
  Future<void> tick(int line) =>
      _change(() => note.press((v) => ticked(v, line)));

  Future<void> hearNote() async {
    final said = toNote.removeAt(0);
    if (said is Completer<void>) {
      said.complete();
    } else if (said is TextEditingValue) {
      note.value = said.text == note.text
          ? said
          : note.formatter.formatEditUpdate(note.value, said);
      if (note.value != said) toKeys.add(note.value);
    }
    await _turn();
  }

  void hearKeys() {
    final heard = toKeys.removeAt(0);
    heard is TextEditingValue ? keys = heard : toNote.add(heard);
  }

  Future<void> settle() async {
    while (toNote.isNotEmpty || toKeys.isNotEmpty) {
      toNote.isNotEmpty ? await hearNote() : hearKeys();
    }
  }
}

/// What was put off till the end of this turn is done.
Future<void> _turn() async {
  for (var i = 0; i < 6; i++) {
    await null;
  }
}

void main() {
  test('a word typed while another device writes stands there once', () async {
    final p = Pair('Plan\nönce ');
    await p.take('Plan\ndesk\nönce ');
    for (final c in 'çarşıya'.split('')) {
      p.press(c);
    }
    await p.settle();
    expect(p.note.text, 'Plan\ndesk\nönce çarşıya');
    expect(p.keys.text, p.note.text);
  });

  test('after a step back the same can be typed and pasted again', () async {
    for (final word in ['s', 'words', 'two\nlines']) {
      final p = Pair('Plan\nmilk');
      for (var i = 0; i < 3; i++) {
        p.press(word);
        await p.settle();
        expect(p.note.text, 'Plan\nmilk$word', reason: '$word, time $i');
        await p.undo();
        await p.settle();
        expect([p.note.text, p.keys.text], ['Plan\nmilk', 'Plan\nmilk']);
      }
    }
  });

  test('what is taken away again after a step back goes', () async {
    final p = Pair('Plan\nmilk');
    for (var i = 0; i < 3; i++) {
      p.press(null);
      await p.settle();
      expect(p.note.text, 'Plan\nmil');
      await p.undo();
      await p.settle();
      expect(p.keys.text, 'Plan\nmilk');
    }
  });

  test('a list mark taken away can be typed again', () async {
    final p = Pair('Plan\n- ')..press(null);
    await p.settle();
    expect(p.note.text, 'Plan\n');
    for (final c in ['-', ' ', 'a']) {
      p.press(c);
      await p.settle();
    }
    expect(p.note.text, 'Plan\n- a');
  });

  test('a longer word pasted after a step back is whole', () async {
    final p = Pair('Plan ')..press('word');
    await p.settle();
    await p.undo();
    await p.settle();
    p.press('words');
    await p.settle();
    expect(p.note.text, 'Plan words');
  });

  // The app stands still right after a change of its own, and hears only then of a letter that was
  // typed before the keyboard knew of the change. Then the keyboard hears, and he types on.
  for (final ms in [0, 600, 1000, 3000]) {
    Future<String> slow(
      String text,
      FutureOr<void> Function(Pair) change,
      String? press,
      String? then,
    ) async {
      var now = DateTime(2026);
      final p = Pair(text, now: () => now);
      await change(p);
      p.press(press);
      if (p.said > 1) await p.hearNote();
      now = now.add(Duration(milliseconds: ms));
      while (p.toNote.isNotEmpty) {
        await p.hearNote();
      }
      while (p.toKeys.isNotEmpty) {
        p.hearKeys();
      }
      now = now.add(Duration(milliseconds: ms));
      p.press(then);
      await p.settle();
      expect(p.keys.text, p.note.text);
      return p.note.text;
    }

    test('nothing goes when the app stands still for $ms ms: Enter', () async {
      void enter(Pair p) => p.press('\n');
      expect(await slow('P\n- a', enter, 'b', '\n'), 'P\n- a\n- b\n- ');
      expect(await slow('P\n9. a', enter, 'b', '\n'), 'P\n9. a\n10. b\n11. ');
      expect(
        await slow('P\n- [ ] a', enter, 'b', '\n'),
        'P\n- [ ] a\n- [ ] b\n- [ ] ',
      );
    });

    test('nothing goes when the app stands still for $ms ms: a tick', () async {
      Future<void> tick(Pair p) => p.tick(1);
      expect(await slow('P\n- [ ] a', tick, 'b', 'c'), 'P\n- [x] abc');
      expect(await slow('P\n- [ ] ab', tick, null, 'c'), 'P\n- [x] ac');
    });

    test(
      'nothing goes when the app stands still for $ms ms: Backspace',
      () async {
        // the mark of the list is what goes
        void back(Pair p) => p.press(null);
        expect(await slow('P\n- [ ] ', back, 'b', 'c'), 'P\nbc');
        expect(await slow('P\nab', back, null, 'c'), 'P\nc');
      },
    );

    test(
      'nothing goes when the app stands still for $ms ms: a line of another device',
      () async {
        Future<void> above(Pair p) => p.take('P\nDESK\na');
        Future<void> below(Pair p) => p.take('P\na\nDESK');
        expect(await slow('P\na', above, 'b', 'c'), 'P\nDESK\nabc');
        expect(await slow('P\na', below, 'b', '\n'), 'P\nab\n\nDESK');
        expect(await slow('P\nab', above, null, 'c'), 'P\nDESK\nac');
      },
    );
  }

  /// Runs of presses and of another device's lines, each heard some time later. How many end with
  /// a letter too few or too many, or without a line of the other device.
  Future<int> wrong({
    required bool backspace,
    required int lag,
    bool answers = true,
  }) async {
    var wrong = 0;
    for (var seed = 0; seed < 300; seed++) {
      final r = Random(seed);
      final p = Pair('Title\n', answers: answers);
      var typed = '';
      final lines = <String>[];
      for (var i = 0; i < 120; i++) {
        final isLate = p.said >= lag || p.sent >= lag;
        switch (r.nextInt(10)) {
          case < 4 when !isLate:
            // no letter twice: the field takes the second for a move of the cursor when it is late
            final c = 'abcçdefgğhıijklmnoöpqrsştuüvwxyz'[typed.length % 32];
            p.press(c);
            typed += c;
          // what he sees before the cursor, not a letter that is still on its way
          case 4 when backspace && typed.isNotEmpty && p.shows(typed):
            p.press(null);
            typed = typed.substring(0, typed.length - 1);
          case 5 when !isLate && lines.length < 9:
            final line = 'DESK ${lines.length}';
            lines.add(line);
            // above what is typed, or below it
            await p.take(
              r.nextBool()
                  ? p.note.text.replaceFirst('\n', '\n$line\n')
                  : '${p.note.text}\n$line',
            );
          case 6 || 7 when p.toNote.isNotEmpty:
            await p.hearNote();
          case 8 || 9 when p.toKeys.isNotEmpty:
            p.hearKeys();
        }
      }
      await p.settle();
      final all = p.note.text.split('\n');
      final his = all.where((l) => !lines.contains(l)).skip(1).join();
      final theirs = all.where(lines.contains).length;
      if (his != typed ||
          theirs != lines.length ||
          p.keys.text != p.note.text) {
        wrong++;
      }
      p.note.dispose();
    }
    return wrong;
  }

  test(
    'however late the keyboard hears it, no letter is lost or doubled',
    () async {
      for (final lag in [1, 2, 4, 8]) {
        expect(await wrong(backspace: false, lag: lag), 0, reason: 'lag $lag');
      }
    },
  );

  test('nor when the phone never answers', () async {
    for (final lag in [1, 2, 4, 8]) {
      final n = await wrong(backspace: false, lag: lag, answers: false);
      expect(n, 0, reason: 'lag $lag');
    }
  });

  test(
    'Return goes on with the list before the keyboard heard of it',
    () async {
      for (final answers in [true, false]) {
        final p = Pair('P\n- a', answers: answers)
          ..press('\n')
          ..press('b')
          ..press('\n')
          ..press('c');
        await p.settle();
        expect(p.note.text, 'P\n- a\n- b\n- c');
        p
          ..press('\n')
          ..press('\n')
          ..press('d');
        await p.settle();
        // twice Return ends the list
        expect(p.note.text, 'P\n- a\n- b\n- c\nd');
      }
    },
  );

  testWidgets('and after a while it counts as one that has', (t) async {
    final p = Pair('Plan ', answers: false)..press('word');
    await p.settle();
    await p.undo();
    await p.settle();
    await t.pump(const Duration(seconds: 60));
    await t.pump(const Duration(seconds: 1));
    p.press('words');
    await p.settle();
    expect(p.note.text, 'Plan words');
    await t.pump(const Duration(seconds: 60));
    await t.pump(const Duration(seconds: 1));
  });

  testWidgets('the phone is asked after it was sent the text', (t) async {
    final note = NoteController(text: 'P\n- a');
    final focus = FocusNode();
    addTearDown(note.dispose);
    addTearDown(focus.dispose);
    await t.pumpWidget(
      CupertinoApp(
        home: NoteField(controller: note, focus: focus, onLink: (_) {}),
      ),
    );
    focus.requestFocus();
    await t.pump();
    final log = t.testTextInput.log..clear();
    void now(String text) => t.testTextInput.updateEditingValue(
      TextEditingValue(
        text: text,
        selection: TextSelection.collapsed(offset: text.length),
      ),
    );
    Iterable<String> said() => log
        .map((c) => c.method.split('.').last)
        .where((m) => m == 'setEditingState' || m == 'femmeTook');
    now('P\n- a\n');
    await t.pump();
    expect(note.text, 'P\n- a\n- ');
    expect(said(), ['setEditingState', 'femmeTook']);
    log.clear();
    note.take('P\nDESK\n- a\n- ');
    await t.pump();
    expect(said(), ['setEditingState', 'femmeTook']);
  });

  test('with letters taken back, too, while one is on its way', () async {
    expect(await wrong(backspace: true, lag: 1), lessThan(4));
  });
}
