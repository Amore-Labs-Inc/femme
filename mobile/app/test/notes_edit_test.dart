import 'dart:math';

import 'package:femme_mobile/state/notes/edit.dart';
import 'package:femme_mobile/state/notes/text.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

/// A value from words with `|` where the cursor is, or `<` and `>` around what is marked.
TextEditingValue v(String s) {
  final from = s.indexOf('<'), to = s.indexOf('>');
  if (from >= 0) {
    return TextEditingValue(
      text: s.replaceAll(RegExp('[<>]'), ''),
      selection: TextSelection(baseOffset: from, extentOffset: to - 1),
    );
  }
  return TextEditingValue(
    text: s.replaceFirst('|', ''),
    selection: TextSelection.collapsed(offset: s.indexOf('|')),
  );
}

String say(TextEditingValue v) {
  final s = v.selection;
  return s.isCollapsed
      ? v.text.replaceRange(s.start, s.start, '|')
      : v.text
            .replaceRange(s.end, s.end, '>')
            .replaceRange(s.start, s.start, '<');
}

/// The keyboard puts [words] at the cursor.
TextEditingValue key(TextEditingValue was, String words) {
  final s = was.selection;
  return typed(
    was,
    TextEditingValue(
      text: was.text.replaceRange(s.start, s.end, words),
      selection: TextSelection.collapsed(offset: s.start + words.length),
    ),
  );
}

TextEditingValue back(TextEditingValue was) {
  final s = was.selection;
  if (!s.isCollapsed) return key(was, '');
  if (s.start == 0) return was;
  final to = edge(was.text, s.start - 1);
  return typed(
    was,
    TextEditingValue(
      text: was.text.replaceRange(to, s.start, ''),
      selection: TextSelection.collapsed(offset: to),
    ),
  );
}

/// [at], or the start of the letter it is in the middle of.
int edge(String text, int at) =>
    at > 0 && at < text.length && text.codeUnitAt(at) & 0xFC00 == 0xDC00
    ? at - 1
    : at;

void main() {
  void enter(String was, String then) =>
      expect(say(key(v(was), '\n')), then, reason: was);

  test('Enter goes on with a list and ends it on an empty line', () {
    enter('a|', 'a\n|');
    enter('- [ ] milk|', '- [ ] milk\n- [ ] |');
    enter('- [x] milk|', '- [x] milk\n- [ ] |');
    enter('- mi|lk', '- mi\n- |lk');
    enter('T\n- [ ] |', 'T\n|');
    enter('T\n  - [ ] |', 'T\n- [ ] |');
    enter('  - a|', '  - a\n  - |');
    enter('9. a|\n10. b\n11. c', '9. a\n10. |\n11. b\n12. c');
    enter('1. a|\n007. b', '1. a\n2. |\n007. b');
    enter('- [x] |milk', '- [ ] \n- [x] |milk');
    enter('- [ ] <milk>', '- [ ] \n|');
  });

  test('a word put right with the Enter keeps both', () {
    final was = v('- [ ] teh|');
    final now = typed(was, v('- [ ] the\n|'));
    expect(say(now), '- [ ] the\n- [ ] |');
  });

  test('a paste that ends a line does not go on with the list', () {
    expect(say(key(v('- |'), 'a\nb\n')), '- a\nb\n|');
    expect(
      say(key(v('T\n- [ ] |'), '- [x] a\n- [ ] b')),
      'T\n- [x] a\n- [ ] b|',
    );
    expect(say(key(v('T |'), 'a\r\nb\u0000c')), 'T a\nbc|');
  });

  test('Backspace takes a mark as a whole', () {
    expect(say(back(v('- [ ] |milk'))), '|milk');
    expect(say(back(v('  - |milk'))), '- |milk');
    expect(say(back(v('T\n## |Where'))), 'T\n|Where');
    expect(say(back(v('- a|'))), '- |');
    expect(say(back(v('- a\n|b'))), '- a|b');
  });

  test('a word taken with the key held down leaves no half of a mark', () {
    String gone(String was, String then) => say(typed(v(was), v(then)));
    expect(gone('T\n- [ ] |milk', 'T\n- [|milk'), 'T\n|milk');
    expect(gone('T\n- [ ] mi|lk', 'T\n- |lk'), 'T\n- [ ] |lk');
    expect(gone('T\n- [ ] mi|lk', '|lk'), '|lk');
  });

  test('a selection has a mark in it or not, never a half', () {
    String at(String now) {
      final n = v(now);
      return say(snapped(n, n, linesOf(n.text)));
    }

    expect(at('a\n- [< ] mi>lk'), 'a\n- [ ] <mi>lk');
    expect(at('<a\n- [> ] milk'), '<a\n- [ ] >milk');
    expect(at('a\n<- [ ] mi>lk'), 'a\n<- [ ] mi>lk');
  });

  test('a mark typed by hand', () {
    expect(say(key(v('T\n[]|milk'), ' ')), 'T\n- [ ] |milk');
    expect(say(key(v('- []|'), ' ')), '- [ ] |');
    expect(say(key(v('- [ ]|'), ' ')), '- [ ] |');
    expect(say(key(v('- [ ] -|'), ' ')), '- [ ] |');
    expect(say(key(v('T\n-|'), ' ')), 'T\n- |');
    expect(say(key(v('a []|'), ' ')), 'a [] |');
  });

  test('an address over words is a link', () {
    expect(
      say(key(v('see <the map> now'), 'https://a.example/x')),
      'see [the map](https://a.example/x)| now',
    );
    expect(say(key(v('see <it>'), 'words')), 'see words|');
  });

  test('the cursor is never inside a mark', () {
    String at(String was, String now) {
      final n = v(now);
      return say(snapped(v(was), n, linesOf(n.text)));
    }

    expect(at('a\n- [ ] b|', 'a\n- |[ ] b'), 'a\n- [ ] |b');
    // one step to the left from the words: the end of the line before
    expect(at('a\n- [ ] |b', 'a\n- [ ]| b'), 'a|\n- [ ] b');
    expect(at('- [ ] |b', '- [ ]| b'), '- [ ] |b');
    expect(at('a|', '<- [ ] a>'), '<- [ ] a>');
  });

  test('the buttons turn lines, and back', () {
    String turn(String s, Turn t) => say(turned(v(s), t));
    expect(turn('mi|lk', Turn.check), '- [ ] mi|lk');
    expect(turn('- [x] mi|lk', Turn.check), 'mi|lk');
    expect(turn('- mi|lk', Turn.check), '- [ ] mi|lk');
    expect(turn('  - [ ] mi|lk', Turn.bullet), '  - mi|lk');
    expect(turn('T\n|', Turn.check), 'T\n- [ ] |');
    expect(turn('<a\n\nb>', Turn.check), '- [ ] <a\n\n- [ ] b>');
    expect(turn('T\na|', Turn.heading), 'T\n# a|');
    expect(turn('T\n# a|', Turn.heading), 'T\n## a|');
    expect(turn('T\n## a|', Turn.heading), 'T\na|');
  });

  test('bold: a selection, a word, what comes next, and away again', () {
    String b(String s) => say(bolded(v(s)));
    expect(b('a <word> b'), 'a **<word>** b');
    expect(b('a **<word>** b'), 'a <word> b');
    expect(b('a <**word**> b'), 'a <word> b');
    expect(b('a wo|rd b'), 'a **wo|rd** b');
    expect(b('a **wo|rd** b'), 'a wo|rd b');
    expect(b('değiş|iklik'), '**değiş|iklik**');
    expect(b('a |'), 'a **|**');
    expect(b('a **|**'), 'a |');
    expect(b('a **word|**'), 'a **word**|');
    expect(b('a **word**|'), 'a **word|**');
    expect(b('- [ ] <a\n- [ ] b>'), '- [ ] **<a**\n- [ ] **b>**');
  });

  test('a tick changes one letter and leaves the cursor', () {
    expect(say(ticked(v('T\n- [ ] a|b'), 1)), 'T\n- [x] a|b');
    expect(say(ticked(v('T\n* [X] a|b'), 1)), 'T\n* [ ] a|b');
    expect(say(ticked(v('T|'), 0)), 'T|');
  });

  test('nothing changes under a word the keyboard is composing', () {
    final now = v('- [ ] a\n|')
        .copyWith(composing: const TextRange(start: 6, end: 7));
    expect(typed(v('- [ ] a|'), now), now);
  });

  test('a letter typed before the keyboard heard of a change is not lost', () {
    String late(String before, String after, String now) => say(
      (KeyboardText(
            () async {},
          )..told(v(before), v(after), theirs: true)).heard(v(after), v(now)) ??
          v('none|'),
    );
    // the list went on by itself
    expect(late('- a\n|', '- a\n- |', '- a\nx|'), '- a\n- x|');
    // another device's words came in above, and below
    expect(late('T\nmil|', 'T\nbread\nmil|', 'T\nmilk|'), 'T\nbread\nmilk|');
    expect(late('T\nmil|', 'T\nmil|\nbread', 'T\nmilk|'), 'T\nmilk|\nbread');
    // the keyboard only repeats what it had
    expect(late('T|', 'T\nbread|', 'T|'), 'T\nbread|');
    // it knows of the change: nothing to do
    expect(late('- a\n|', '- a\n- |', '- a\n- x|'), 'none|');
  });

  test('words from elsewhere leave the cursor among the same words', () {
    expect(say(taken(v('T\nmi|lk'), 'T\nbread\nmilk')), 'T\nbread\nmi|lk');
    expect(say(taken(v('T|\nmilk'), 'T\nbread\nmilk')), 'T|\nbread\nmilk');
    // changed above and below it: it stays in its line
    expect(say(taken(v('a\nmi|lk\nb'), 'a!\nmilk\nb!')), 'a!\nmi|lk\nb!');
    expect(
      say(taken(v('a\nx\nx|\nb'), 'new\na\nx\nx\nb!')),
      'new\na\nx\nx|\nb!',
    );
    expect(say(taken(v('a\n|\nb'), 'a!\n\nb!')), 'a!\n|\nb!');
    // and a letter typed before the keyboard heard of it
    for (final now in ['a\nmilks|\nb', 'a\nmil|\nb']) {
      final (had, has) = (v('a\nmilk|\nb'), v('a!\nmilk|\nb!'));
      final then = (KeyboardText(
        () async {},
      )..told(had, has, theirs: true)).heard(has, v(now))!;
      expect(say(then), now.replaceAll('a', 'a!').replaceAll('b', 'b!'));
    }
  });

  test('whatever is pressed, no letter is lost and no mark is broken', () {
    final r = Random(7);
    const keys = [
      'ş',
      'İ',
      'a',
      'k',
      ' ',
      '\n',
      '- ',
      '[] ',
      '**',
      '1. ',
      '😀',
    ];
    for (var round = 0; round < 400; round++) {
      var now = v('|');
      for (var i = 0; i < 60; i++) {
        final n = r.nextInt(20);
        final was = now;
        if (n < 12) {
          final k = keys[r.nextInt(keys.length)];
          now = key(now, k);
          if ('şİak😀'.contains(k)) {
            expect(letters(now.text), letters(was.text) + 1, reason: say(was));
          }
        } else if (n < 14) {
          now = back(now);
        } else if (n < 16) {
          now = turned(now, Turn.values[r.nextInt(3)]);
          expect(letters(now.text), letters(was.text), reason: say(was));
        } else if (n < 17) {
          now = bolded(now);
          expect(letters(now.text), letters(was.text), reason: say(was));
        } else {
          final a = edge(now.text, r.nextInt(now.text.length + 1));
          final b = n == 19
              ? edge(now.text, r.nextInt(now.text.length + 1))
              : a;
          now = now.copyWith(
            selection: TextSelection(
              baseOffset: min(a, b),
              extentOffset: max(a, b),
            ),
          );
          now = snapped(was, now, linesOf(now.text));
          // a letter typed over a selection takes it: only the cursor is tried here
          now = now.copyWith(
            selection: TextSelection.collapsed(
              offset: now.selection.extentOffset,
            ),
          );
        }
        final s = now.selection;
        expect(s.isValid && s.end <= now.text.length, isTrue, reason: say(was));
      }
    }
  });
}

int letters(String s) => RegExp('[şİak]|😀').allMatches(s).length;
