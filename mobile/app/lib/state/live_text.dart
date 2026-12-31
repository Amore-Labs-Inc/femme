/// The text of a message while it is written, put together from pieces that name the byte they
/// start at (`Delta`). As the desktop does it (`transcript/items.rs`, `Stream`).
library;

import 'dart:convert';

class LiveText {
  /// Stands where text is missing: the phone was away, or came when half was written.
  static const gap = '…';

  /// A message longer than this is shown when it is done.
  static const most = 8 * 1024 * 1024;

  /// From byte 0 up to the first gap.
  final _head = <int>[];

  /// What came past a gap, by the byte it starts at, in order; no two touch.
  final _tail = <({int at, List<int> bytes})>[];

  String? _text;

  /// Takes in [text], which starts at byte [offset]. What is held already stays, so a piece that
  /// comes twice changes nothing. Returns whether there is more to show.
  bool add(int offset, String text) {
    final bytes = utf8.encode(text);
    final end = offset + bytes.length;
    if (offset < 0 || bytes.isEmpty || end > most || end <= _head.length) {
      return false;
    }
    if (offset <= _head.length) {
      final from = _head.length - offset;
      // inside a character: not a text that goes on from here
      if (_isInside(bytes, from)) return false;
      _head.addAll(bytes.skip(from));
      _join();
    } else {
      _keep(offset, bytes);
    }
    _text = null;
    return true;
  }

  /// The row of the message says it begins with [text]. Returns false when that is not what is
  /// held: the row has the say, and all of this is void.
  bool beginsWith(String text) {
    final bytes = utf8.encode(text);
    final n = bytes.length < _head.length ? bytes.length : _head.length;
    for (var i = 0; i < n; i++) {
      if (bytes[i] != _head[i]) return false;
    }
    add(0, text);
    return true;
  }

  static bool _isInside(List<int> bytes, int at) =>
      at < bytes.length && bytes[at] & 0xC0 == 0x80;

  /// Moves what now touches the head into it.
  void _join() {
    while (_tail.isNotEmpty && _tail.first.at <= _head.length) {
      final s = _tail.removeAt(0);
      final from = _head.length - s.at;
      if (from < s.bytes.length && !_isInside(s.bytes, from)) {
        _head.addAll(s.bytes.skip(from));
      }
    }
  }

  void _keep(int at, List<int> bytes) {
    // the pieces come in order: nearly always the last one goes on
    if (_tail.isNotEmpty) {
      final last = _tail.last;
      final end = last.at + last.bytes.length;
      if (at == end) {
        last.bytes.addAll(bytes);
        return;
      }
      if (at < end) {
        // a repeat, or one from before: only what follows the end is new
        final from = end - at;
        if (at >= last.at && from < bytes.length && !_isInside(bytes, from)) {
          last.bytes.addAll(bytes.skip(from));
        }
        return;
      }
    }
    _tail.add((at: at, bytes: [...bytes]));
  }

  /// What there is, with [gap] where some is missing.
  String get text => _text ??= () {
    final out = StringBuffer(utf8.decode(_head, allowMalformed: true));
    for (final s in _tail) {
      out
        ..write(gap)
        ..write(utf8.decode(s.bytes, allowMalformed: true));
    }
    return '$out';
  }();
}
