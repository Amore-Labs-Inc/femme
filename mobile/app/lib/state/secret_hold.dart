import 'dart:async';

import 'package:flutter/foundation.dart';

/// One revealed secret, kept in memory only and only for [ttl] (30 seconds): then it is dropped,
/// as it is when another one is shown, when [drop] is called (the page closed, the app left the
/// foreground) and on [dispose]. Nothing here writes the value anywhere, and [toString] leaves
/// it out.
class SecretHold extends ChangeNotifier {
  SecretHold({this.ttl = const Duration(seconds: 30)});

  final Duration ttl;

  String? _name;
  String? _value;
  int _left = 0;
  Timer? _tick;

  /// Whose value is held; null when none is.
  String? get name => _name;

  /// The value of [name] while it is held, else null.
  String? valueOf(String name) => name == _name ? _value : null;

  /// Seconds until the value is dropped; 0 when none is held.
  int get secondsLeft => _left;

  bool get holding => _value != null;

  /// Holds [value] as [name]'s for [ttl], in place of whatever was held.
  void show(String name, String value) {
    _tick?.cancel();
    _name = name;
    _value = value;
    _left = ttl.inSeconds;
    _tick = Timer.periodic(const Duration(seconds: 1), (_) {
      _left--;
      if (_left <= 0) {
        drop();
      } else {
        notifyListeners();
      }
    });
    notifyListeners();
  }

  /// Forgets the value now.
  void drop() {
    _tick?.cancel();
    _tick = null;
    if (_value == null) return;
    _name = null;
    _value = null;
    _left = 0;
    notifyListeners();
  }

  @override
  void dispose() {
    _tick?.cancel();
    _tick = null;
    _name = null;
    _value = null;
    super.dispose();
  }

  @override
  String toString() => 'SecretHold(${holding ? 'holding' : 'empty'})';
}
