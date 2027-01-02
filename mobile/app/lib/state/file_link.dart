/// What a link in an answer or in a document points at: a file on the box, or something for the
/// browser. The desktop reads links by the same rules. Plain data, no widgets.
library;

import 'dart:convert';

/// A file a link points at, as it is written there.
class FileLink {
  const FileLink(this.path, {this.heading, this.line});

  /// Absolute, under `~/`, or relative to where the link stands. Empty for a bare `#heading`: a
  /// place in the document that is open.
  final String path;

  /// The name of a heading, as GitHub writes it ([slugOf]).
  final String? heading;

  /// A line, counted from 1.
  final int? line;
}

// No dot, and not digits alone after it: `report.md:12` and `Makefile:12` are a file and a line.
// A number to call is no line.
final _scheme = RegExp(
  r'^(tel|sms|[A-Za-z][A-Za-z0-9+-]*(?=:(?!\d+(?:[:-]\d+)*(?:#|$)))):',
);
final _line = RegExp(r':(\d+)(?:[:-]\d+)*$');
final _lineMark = RegExp(r'^L(\d+)');
final _escapes = RegExp('(?:%[0-9A-Fa-f]{2})+');

/// `%20` and the like as the characters they stand for; what is no such thing stays.
String _decode(String s) => s.replaceAllMapped(_escapes, (m) {
  final hex = m[0]!.split('%').skip(1);
  try {
    return utf8.decode([for (final h in hex) int.parse(h, radix: 16)]);
  } on FormatException {
    return m[0]!;
  }
});

/// The file [href] points at, or null when it is not a link to a file.
FileLink? fileLink(String href) {
  var s = href.trim();
  if (s.isEmpty || s.startsWith('//')) return null;
  final scheme = _scheme.firstMatch(s)?[1];
  if (scheme?.toLowerCase() == 'file') {
    s = s.substring('file:'.length);
    if (s.startsWith('//')) s = s.substring(2);
    if (s.startsWith('localhost/')) s = s.substring('localhost'.length);
    if (s.startsWith('/~/')) s = s.substring(1);
  } else if (scheme != null) {
    return null;
  }
  String? heading;
  int? line;
  final hash = s.indexOf('#');
  if (hash >= 0) {
    final mark = _decode(s.substring(hash + 1));
    line = int.tryParse(_lineMark.firstMatch(mark)?[1] ?? '');
    if (line == null && mark.isNotEmpty) heading = mark;
    s = s.substring(0, hash);
  }
  final at = _line.firstMatch(s);
  if (at != null) {
    line = int.tryParse(at[1]!);
    s = s.substring(0, at.start);
  }
  if (s.isEmpty && heading == null) return null;
  return FileLink(_decode(s), heading: heading, line: line);
}

final _home = RegExp(r'^(?:/home/[^/]+|/Users/[^/]+|/root)(?=/|$)');

/// [path] as the box is asked for it: `.` and `..` worked out by name (the box refuses them),
/// relative to the chat's folder [cwd] when it lies in there, else absolute. A relative [path]
/// is taken from the folder [from].
String boxPath(String path, {required String from, required String cwd}) {
  final home = _home.stringMatch(cwd);
  final full = path.startsWith('/')
      ? path
      : home != null && (path == '~' || path.startsWith('~/'))
      ? '$home${path.substring(1)}'
      : '$from/$path';
  final parts = <String>[];
  for (final p in full.split('/')) {
    if (p == '..') {
      if (parts.isNotEmpty) parts.removeLast();
    } else if (p.isNotEmpty && p != '.') {
      parts.add(p);
    }
  }
  final clean = '/${parts.join('/')}';
  // a chat whose folder is not known: the box takes what is relative from there itself
  if (cwd.isEmpty) return path.startsWith('/') ? clean : clean.substring(1);
  final root = cwd.endsWith('/') ? cwd : '$cwd/';
  return clean.startsWith(root) ? clean.substring(root.length) : clean;
}

final _dropped = RegExp(r'[^\p{L}\p{M}\p{N}_\- ]', unicode: true);

/// A heading's name in a link, by GitHub's rule.
String slugOf(String heading) =>
    heading.trim().toLowerCase().replaceAll(_dropped, '').replaceAll(' ', '-');

/// Which of [headings] the name [slug] means (the second of the same name is `name-1`), or null.
int? headingNamed(List<String> headings, String slug) {
  final want = slug.toLowerCase();
  final seen = <String, int>{};
  for (final (i, h) in headings.indexed) {
    final name = slugOf(h);
    final n = seen[name] ?? 0;
    seen[name] = n + 1;
    if (want == (n == 0 ? name : '$name-$n')) return i;
  }
  return null;
}

final _fence = RegExp(r'^ {0,3}(`{3,}|~{3,})');
final _hashes = RegExp(r'^ {0,3}#{1,6}(?:\s|$)');
final _underline = RegExp(r'^ {0,3}(?:=+|-+)\s*$');

/// Which heading of the document [text] line [line] stands under, or null above the first.
int? headingOver(String text, int line) {
  String? fence;
  var n = 0;
  var said =
      false; // the line before is text that `===` or `---` turns into a heading
  final lines = text.split('\n');
  for (var i = 0; i < lines.length; i++) {
    final l = lines[i];
    final mark = _fence.firstMatch(l)?[1];
    if (fence != null) {
      if (mark != null && mark.startsWith(fence)) fence = null;
      continue;
    }
    if (mark != null) {
      fence = mark;
      said = false;
    } else if (_hashes.hasMatch(l)) {
      if (i < line) n++;
      said = false;
    } else if (said && _underline.hasMatch(l)) {
      // the heading is the line above this one
      if (i <= line) n++;
      said = false;
    } else {
      said = l.trim().isNotEmpty;
    }
    if (i > line) break;
  }
  return n == 0 ? null : n - 1;
}
