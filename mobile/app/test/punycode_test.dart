import 'package:femme_mobile/state/punycode.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('a host in foreign letters as the network has it', () {
    const known = {
      'example.org': 'example.org',
      'EXAMPLE.org': 'example.org',
      'münchen.de': 'xn--mnchen-3ya.de',
      'bücher.example': 'xn--bcher-kva.example',
      '\u0430pple.com': 'xn--pple-43d.com',
      'президент.рф': 'xn--d1abbgf6aiiy.xn--p1ai',
      '例え.jp': 'xn--r8jz45g.jp',
      '例え\u3002jp': 'xn--r8jz45g.jp',
      '\u{1F4A9}.la': 'xn--ls8h.la',
      'xn--pple-43d.com': 'xn--pple-43d.com',
    };
    for (final MapEntry(key: from, value: to) in known.entries) {
      expect(asciiHost(from), to, reason: from);
    }
  });

  test('what is no host', () {
    for (final s in ['', 'a/b', 'a@b', 'a b', 'a:1', 'a?b', 'a#b', 'a%b']) {
      expect(asciiHost(s), isNull, reason: s);
    }
  });
}
