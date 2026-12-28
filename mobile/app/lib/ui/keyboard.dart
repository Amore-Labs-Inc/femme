/// A field that keeps the keyboard over a dialog of the phone's own.
library;

import 'package:flutter/cupertino.dart';

/// iOS takes the keyboard from a field while it shows a dialog of its own (a shake asks whether
/// to undo), and brings it back with no field behind it: what is typed then goes nowhere. So when
/// it comes up again, [focus] gets it back.
class KeepsKeyboard extends StatefulWidget {
  const KeepsKeyboard({super.key, required this.focus, required this.child});
  final FocusNode focus;
  final Widget child;

  /// A page of the phone's own lies over the app (the file picker), and a keyboard that comes up
  /// is for the search there.
  static final isCovered = ValueNotifier(false);

  @override
  State<KeepsKeyboard> createState() => _KeepsKeyboardState();
}

class _KeepsKeyboardState extends State<KeepsKeyboard>
    with WidgetsBindingObserver {
  double _height = 0;

  /// The field lost the keyboard while its page was on top, and no other has been since: a page
  /// or sheet over it may bring up a keyboard for a field of its own, or of a file picker.
  bool _lost = false;

  @override
  void initState() {
    super.initState();
    widget.focus.addListener(_onFocus);
    KeepsKeyboard.isCovered.addListener(_onCover);
    WidgetsBinding.instance.addObserver(this);
  }

  @override
  void didUpdateWidget(KeepsKeyboard old) {
    super.didUpdateWidget(old);
    if (old.focus == widget.focus) return;
    old.focus.removeListener(_onFocus);
    widget.focus.addListener(_onFocus);
    _lost = false;
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (!_isOnTop) _lost = false;
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    KeepsKeyboard.isCovered.removeListener(_onCover);
    widget.focus.removeListener(_onFocus);
    super.dispose();
  }

  bool get _isOnTop => ModalRoute.isCurrentOf(context) ?? true;

  void _onFocus() => _lost = !widget.focus.hasFocus && _isOnTop;

  @override
  void didChangeMetrics() {
    final was = _height;
    _height = View.of(context).viewInsets.bottom;
    if (_height > was) _take();
  }

  void _onCover() {
    if (_height > 0) _take();
  }

  void _take() {
    if (_lost && !KeepsKeyboard.isCovered.value) widget.focus.requestFocus();
  }

  @override
  Widget build(BuildContext context) => widget.child;
}
