import 'package:femme_mobile/state/live_text.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  late LiveText t;
  setUp(() => t = LiveText());

  test('piece by piece', () {
    expect(t.add(0, 'Grüße '), isTrue);
    expect(t.add(8, 'an alle'), isTrue);
    expect(t.text, 'Grüße an alle');
    expect(t.add(8, 'an alle'), isFalse, reason: 'a repeat');
    expect(t.add(8, 'an alle!'), isTrue);
    expect(t.text, 'Grüße an alle!');
    expect(t.add(20, ''), isFalse);
  });

  test('a gap at the front: he opened the chat half way', () {
    t.add(40, 'the end ');
    t.add(48, 'of it');
    expect(t.text, '…the end of it');
  });

  test('a gap in the middle: the link was away', () {
    t.add(0, 'It begins');
    t.add(30, 'and goes');
    t.add(38, ' on');
    expect(t.text, 'It begins…and goes on');
  });

  test('two gaps, and the row fills the first', () {
    t.add(0, 'One');
    t.add(9, 'three');
    t.add(30, 'five');
    t.add(34, ' six');
    expect(t.text, 'One…three…five six');
    expect(t.beginsWith('One two, three'), isTrue);
    // the row reaches into what came after the gap
    expect(t.text, 'One two, three…five six');
  });

  test('the row says it begins otherwise', () {
    t.add(0, 'Hello');
    expect(t.beginsWith(''), isTrue);
    expect(t.beginsWith('Hel'), isTrue);
    expect(t.beginsWith('Hello, you'), isTrue);
    expect(t.text, 'Hello, you');
    expect(t.beginsWith('Good day'), isFalse);
  });

  test('a piece that begins inside a character is not taken', () {
    t.add(0, 'ab');
    expect(t.add(1, 'éa'), isFalse);
    expect(t.text, 'ab');
  });
}
