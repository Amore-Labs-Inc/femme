/// The search over the notes, as the box does it (`crates/femmed/src/notes/list.rs`): in any case,
/// and with or without the dots and accents, so `degisiklik` finds `Değişiklik`. The phone has
/// all notes, so it finds them without a connection.
library;

import 'text.dart';

const _plain = {
  'a': 'àáâãäåāăą',
  'c': 'çćč',
  'd': 'ďđ',
  'e': 'èéêëēėęě',
  'g': 'ğģ',
  'i': 'ìíîïīįı',
  'l': 'łľ',
  'n': 'ñńň',
  'o': 'òóôõöøōő',
  'r': 'ř',
  's': 'śşšș',
  't': 'ťţț',
  'u': 'ùúûüūůűų',
  'y': 'ýÿ',
  'z': 'źżž',
};
final _letters = {
  for (final e in _plain.entries)
    for (final c in e.value.split('')) c: e.key,
};
final _marks = RegExp('[\u0300-\u036f]');
final _accented = RegExp('[${_plain.values.join()}]');

/// [s] in small letters without dots and accents: `I`, `İ` and `ı` are one letter.
String folded(String s) => s
    .toLowerCase()
    .replaceAll(_marks, '')
    .replaceAllMapped(_accented, (m) => _letters[m[0]]!);

/// The words of a search.
class NoteWords {
  NoteWords(String search)
    : _words = folded(search)
          .split(RegExp(r'\s+'))
          .where((w) => w.isNotEmpty)
          .toList();
  final List<String> _words;
  bool get isEmpty => _words.isEmpty;

  bool _allIn(String s) => _words.every(s.contains);

  /// Null when [text] has not all the words; else the line that is shown for it: the one with all
  /// of them, one with some, or the first after the title.
  String? findIn(String text) {
    if (!_allIn(folded(text))) return null;
    final lines = [for (final l in linesOf(text)) plainWords(text, l)]
        .where((l) => l.isNotEmpty)
        .toList();
    if (lines.isEmpty) return '';
    final rest = lines.skip(1);
    if (_allIn(folded(lines.first))) return rest.firstOrNull ?? '';
    String? some;
    for (final line in rest) {
      final f = folded(line);
      if (_allIn(f)) return _around(line, f);
      if (some == null && _words.any(f.contains)) some = _around(line, f);
    }
    return some ?? rest.firstOrNull ?? '';
  }

  /// [line] from a little before the first word that was found, when that is far in.
  String _around(String line, String f) {
    var at = line.length;
    for (final w in _words) {
      final i = f.indexOf(w);
      if (i >= 0 && i < at) at = i;
    }
    if (at <= 24) return line;
    // from the start of a word: a cut in the middle may go through an emoji
    final space = line.lastIndexOf(' ', at - 1);
    final from = line.indexOf(' ', at - 12);
    return '…${line.substring(space < at - 12 ? at : from + 1)}';
  }
}
