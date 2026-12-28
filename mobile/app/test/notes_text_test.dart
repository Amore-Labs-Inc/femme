import 'package:femme_mobile/state/notes/text.dart';
import 'package:flutter_test/flutter_test.dart';

/// The runs as `words/` with b, i, c, l for the styles, marks in brackets: as the desktop's test.
String told(String text) {
  final out = StringBuffer();
  var at = 0;
  for (final r in runsOf(text, 0, text.length).$1) {
    expect(r.start, at, reason: 'no gap in $text');
    at = r.end;
    final words = text.substring(r.start, r.end);
    if (r.markOf != null) {
      out.write('($words)');
      continue;
    }
    final s = r.style;
    out.write(
      '$words/${s.bold ? 'b' : ''}${s.italic ? 'i' : ''}${s.code ? 'c' : ''}'
      '${s.link ? 'l' : ''} ',
    );
  }
  expect(at, text.length, reason: 'all of $text');
  return out.toString().trimRight();
}

void main() {
  test('a line is what its mark says', () {
    const text =
        '\nLaunch\n## Before\n- [ ] ask Dora\n  - [x] price\n* a dot\n12. twelfth'
        '\nplain\n- [ ]\n-not\n#not\n1.not';
    final said = [
      for (final l in linesOf(text))
        (l.kind, l.depth, text.substring(l.words, l.end), l.done, l.level),
    ];
    expect(said, [
      (LineKind.plain, 0, '', false, 0),
      (LineKind.title, 0, 'Launch', false, 0),
      (LineKind.heading, 0, 'Before', false, 2),
      (LineKind.check, 0, 'ask Dora', false, 0),
      (LineKind.check, 1, 'price', true, 0),
      (LineKind.bullet, 0, 'a dot', false, 0),
      (LineKind.number, 0, 'twelfth', false, 12),
      (LineKind.plain, 0, 'plain', false, 0),
      (LineKind.check, 0, '', false, 0),
      (LineKind.plain, 0, '-not', false, 0),
      (LineKind.plain, 0, '#not', false, 0),
      (LineKind.plain, 0, '1.not', false, 0),
    ]);
    expect(linesOf('').length, 1);
    expect(linesOf('- [ ] milk').first.kind, LineKind.check);
  });

  test('a place is in its line', () {
    final l = linesOf('ab\n\ncd');
    expect(
      [
        for (final i in [0, 2, 3, 4, 6]) lineAt(l, i),
      ],
      [0, 0, 1, 2, 2],
    );
  });

  test('styles are read and nest', () {
    expect(told('a **b** c'), 'a / (**)b/b (**) c/');
    expect(told('*i* _j_'), '(*)i/i (*) / (_)j/i (_)');
    expect(told('**a *b* c**'), '(**)a /b (*)b/bi (*) c/b (**)');
    expect(told('***both***'), '(**)(*)both/bi (*)(**)');
    expect(told('`**x**`'), '(`)**x**/c (`)');
    expect(told('değişti **ğ**'), 'değişti / (**)ğ/b (**)');
  });

  test('what is no style stays as written', () {
    for (final text in [
      '2 * 3 * 4',
      'snake_case_name',
      'a ** b **',
      '**',
      '****',
      '`',
      '[a](b)',
      '[x] y',
      'http://',
      '*open',
    ]) {
      expect(told(text), '$text/');
    }
  });

  test('links open what they say, and nothing else', () {
    List<(String, String)> of(String text) => [
      for (final l in runsOf(text, 0, text.length).$2)
        (text.substring(l.start, l.end), l.url),
    ];
    expect(
      of(
        'see [the page](https://a.example/x_(y)) and https://b.example/q?a=1.',
      ),
      [
        ('the page', 'https://a.example/x_(y)'),
        ('https://b.example/q?a=1', 'https://b.example/q?a=1'),
      ],
    );
    expect(of('(https://a.example)').single.$2, 'https://a.example');
    expect(of('[x](javascript:alert)'), isEmpty);
    expect(of('[x](file:///etc)'), isEmpty);
  });

  test('what a list says of a note', () {
    final s = saidOf(
      '\n# Launch\n\n- [x] ask **Dora**\n  - [ ] price\nx - [ ] no',
    );
    expect(s, (title: 'Launch', snippet: 'ask Dora', done: 1, total: 2));
    expect(saidOf(' \n'), (title: '', snippet: '', done: 0, total: 0));
  });

  test('a very long line without an end is read at once', () {
    final long = 'höchstens h ' * 20000;
    final watch = Stopwatch()..start();
    runsOf(long, 0, long.length);
    expect(watch.elapsed, lessThan(const Duration(seconds: 1)));
  });
}
