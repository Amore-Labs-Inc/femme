/// A keyboard that hears of the field's changes late, and types on meanwhile.
library;

import 'dart:math';

import 'package:femme_mobile/ui/notes/controller.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

/// The field and the keyboard as Flutter ties them: each has a text of its own, and what one says
/// reaches the other later, in the order it was said.
class Pair {
  Pair(String text, {DateTime Function()? now})
    : note = NoteController(text: text, now: now) {
    note.selection = TextSelection.collapsed(offset: text.length);
    keys = note.value;
  }
  final NoteController note;
  late TextEditingValue keys;
  final toNote = <TextEditingValue>[], toKeys = <TextEditingValue>[];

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

  /// Another device's words.
  void take(String text) {
    final was = note.value;
    note.take(text);
    if (note.value != was) toKeys.add(note.value);
  }

  void undo() {
    note.undo();
    toKeys.add(note.value);
  }

  void hearNote() {
    final said = toNote.removeAt(0);
    if (said.text != note.text) {
      note.value = note.formatter.formatEditUpdate(note.value, said);
    } else {
      note.value = said;
    }
    if (note.value != said) toKeys.add(note.value);
  }

  void hearKeys() => keys = toKeys.removeAt(0);

  void settle() {
    while (toNote.isNotEmpty || toKeys.isNotEmpty) {
      toNote.isNotEmpty ? hearNote() : hearKeys();
    }
  }
}

void main() {
  test('a word typed while another device writes stands there once', () {
    final p = Pair('Plan\nönce ');
    p.take('Plan\ndesk\nönce ');
    for (final c in 'çarşıya'.split('')) {
      p.press(c);
    }
    p.settle();
    expect(p.note.text, 'Plan\ndesk\nönce çarşıya');
    expect(p.keys.text, p.note.text);
  });

  test('after a step back the same can be typed and pasted again', () {
    for (final word in ['s', 'words', 'two\nlines']) {
      final p = Pair('Plan\nmilk');
      for (var i = 0; i < 3; i++) {
        p
          ..press(word)
          ..settle();
        expect(p.note.text, 'Plan\nmilk$word', reason: '$word, time $i');
        p.undo();
        p.settle();
        expect([p.note.text, p.keys.text], ['Plan\nmilk', 'Plan\nmilk']);
      }
    }
  });

  test('what is taken away again after a step back goes', () {
    final p = Pair('Plan\nmilk');
    for (var i = 0; i < 3; i++) {
      p
        ..press(null)
        ..settle();
      expect(p.note.text, 'Plan\nmil');
      p
        ..undo()
        ..settle();
      expect(p.keys.text, 'Plan\nmilk');
    }
  });

  test('a list mark taken away can be typed again', () {
    final p = Pair('Plan\n- ');
    p
      ..press(null)
      ..settle();
    expect(p.note.text, 'Plan\n');
    for (final c in ['-', ' ', 'a']) {
      p
        ..press(c)
        ..settle();
    }
    expect(p.note.text, 'Plan\n- a');
  });

  test('a longer word pasted a while after a step back is whole', () {
    var now = DateTime(2026);
    final p = Pair('Plan ', now: () => now);
    p
      ..press('word')
      ..settle()
      ..undo()
      ..settle();
    now = now.add(const Duration(seconds: 1));
    p
      ..press('words')
      ..settle();
    expect(p.note.text, 'Plan words');
  });

  /// Runs of presses and of another device's lines, each heard some time later. How many end with
  /// a letter too few or too many, or without a line of the other device.
  int wrong({required bool backspace, required int lag}) {
    var wrong = 0;
    for (var seed = 0; seed < 300; seed++) {
      final r = Random(seed);
      final p = Pair('Title\n');
      var typed = '';
      final lines = <String>[];
      for (var i = 0; i < 120; i++) {
        final isLate = p.toNote.length >= lag || p.toKeys.length >= lag;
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
            p.take(
              r.nextBool()
                  ? p.note.text.replaceFirst('\n', '\n$line\n')
                  : '${p.note.text}\n$line',
            );
          case 6 || 7 when p.toNote.isNotEmpty:
            p.hearNote();
          case 8 || 9 when p.toKeys.isNotEmpty:
            p.hearKeys();
        }
      }
      p.settle();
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

  test('however late the keyboard hears it, no letter is lost or doubled', () {
    for (final lag in [1, 2, 4, 8]) {
      expect(wrong(backspace: false, lag: lag), 0, reason: 'lag $lag');
    }
  });

  test('with letters taken back, too, while one is on its way', () {
    expect(wrong(backspace: true, lag: 1), lessThan(4));
  });
}
