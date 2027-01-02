/// A host in letters of other scripts, written the way the network has it (`xn--…`, RFC 3492): a
/// Cyrillic `а` cannot be told from a Latin one, its `xn--` form can.
library;

/// [host] with each foreign label in its `xn--` form; null when it is no name of a host.
String? asciiHost(String host) {
  final labels = host
      .toLowerCase()
      // what browsers take for a dot as well
      .split(RegExp('[.\u3002\uFF0E\uFF61]'))
      .map((l) => l.codeUnits.every((c) => c < 0x80) ? l : 'xn--${punycode(l)}')
      .join('.');
  return RegExp(r'^[a-z0-9._-]+$').hasMatch(labels) ? labels : null;
}

/// RFC 3492, section 6.3.
String punycode(String label) {
  final runes = label.runes.toList();
  final basic = runes.where((c) => c < 0x80).toList();
  final out = StringBuffer(String.fromCharCodes(basic));
  if (basic.isNotEmpty) out.write('-');
  var n = 0x80, delta = 0, bias = 72, done = basic.length;
  while (done < runes.length) {
    final next = runes.where((c) => c >= n).reduce((a, b) => a < b ? a : b);
    delta += (next - n) * (done + 1);
    n = next;
    for (final c in runes) {
      if (c < n) delta++;
      if (c != n) continue;
      var q = delta;
      for (var k = 36; ; k += 36) {
        final t = (k - bias).clamp(1, 26);
        if (q < t) break;
        out.write(_digit(t + (q - t) % (36 - t)));
        q = (q - t) ~/ (36 - t);
      }
      out.write(_digit(q));
      bias = _adapt(delta, done + 1, isFirst: done == basic.length);
      delta = 0;
      done++;
    }
    delta++;
    n++;
  }
  return '$out';
}

String _digit(int d) => String.fromCharCode(d < 26 ? 97 + d : 22 + d);

int _adapt(int delta, int points, {required bool isFirst}) {
  var d = isFirst ? delta ~/ 700 : delta ~/ 2;
  d += d ~/ points;
  var k = 0;
  while (d > 35 * 26 ~/ 2) {
    d ~/= 35;
    k += 36;
  }
  return k + 36 * d ~/ (d + 38);
}
