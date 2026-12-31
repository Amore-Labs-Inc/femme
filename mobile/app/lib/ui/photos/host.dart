/// The place under a page where the photo tray comes up, as the keyboard does.
library;

import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/cupertino.dart';

import '../chat/attachments.dart';
import 'library.dart';
import 'tray.dart';

/// Tells [child] of the tray as if it were the keyboard, so the page makes room for the one as
/// for the other, and the message box stays over both. The keyboard and the tray change places
/// without a gap: whichever is higher counts.
class PhotoHost extends StatefulWidget {
  const PhotoHost({super.key, required this.child});
  final Widget child;

  static PhotoHostState? maybeOf(BuildContext context) =>
      context.findAncestorStateOfType<PhotoHostState>();

  @override
  State<PhotoHost> createState() => PhotoHostState();
}

class PhotoHostState extends State<PhotoHost> {
  /// How the keyboard moves.
  static const _time = Duration(milliseconds: 280);
  static const _curve = Curves.easeOutCubic;

  /// How high the keyboard was when it was last seen upright: the tray stands as high.
  static double? _keyboard;
  @visibleForTesting
  static void forget() => _keyboard = null;

  DraggableScrollableController? _sheet;
  DraftFiles? _files;
  PhotoShelf? _shelf;
  PhotoAccess _access = PhotoAccess.none;
  int _count = 0;
  double _seen = 0, _whole = 0, _rest = 0;

  /// How high the tray stands. Not a [setState]: the sheet is not built anew while it moves.
  final _tray = ValueNotifier<double>(0);
  final _isTall = ValueNotifier<bool>(false);

  /// The sheet settles anew when it gets another list, so it keeps the same one.
  List<double> _stops = const [];
  double _start = 0;
  bool _isAsking = false;
  Timer? _giveWay;

  bool get isOpen => _sheet != null;

  /// Brings the tray up for [files]. False: this phone has no photos to show here (Android, or
  /// the owner said no), so the system's picker is the way.
  Future<bool> show(DraftFiles files) async {
    final shelf = PhotoShelf.current;
    if (shelf == null) return false;
    if (isOpen) {
      // it may stand behind the keyboard, about to give way to it
      _giveWay?.cancel();
      _giveWay = null;
      FocusManager.instance.primaryFocus?.unfocus();
      _move(_rest);
      return true;
    }
    if (_isAsking) return true;
    _isAsking = true;
    try {
      var access = await shelf.access();
      if (access == PhotoAccess.unasked) {
        // iOS puts the keyboard away for its question, and would bring it back over the tray
        FocusManager.instance.primaryFocus?.unfocus();
        access = await shelf.ask();
      }
      if (access != PhotoAccess.all && access != PhotoAccess.some) return false;
      final count = await shelf.open();
      if (!mounted) return true;
      final isInPlace = _seen > 0;
      final sheet = DraggableScrollableController()..addListener(_moved);
      setState(() {
        _shelf = shelf;
        _files = files;
        _access = access;
        _count = count;
        _sheet = sheet;
        _measure();
        // behind the keyboard it stands at once, and shows as that goes down
        _tray.value = isInPlace ? _rest : 0;
        _start = isInPlace ? _rest / _whole : 0;
      });
      FocusManager.instance.primaryFocus?.unfocus();
      if (!isInPlace) {
        WidgetsBinding.instance.addPostFrameCallback((_) => _move(_rest));
      }
      return true;
    } finally {
      _isAsking = false;
    }
  }

  void close() => _move(0);

  void _move(double height) {
    final sheet = _sheet;
    if (sheet == null || !sheet.isAttached || !mounted) return;
    final to = height / _whole;
    if (MediaQuery.disableAnimationsOf(context)) {
      sheet.jumpTo(to);
    } else {
      sheet.animateTo(to, duration: _time, curve: _curve).ignore();
    }
  }

  void _moved() {
    final sheet = _sheet;
    if (sheet == null || !sheet.isAttached) return;
    final height = sheet.pixels;
    final isGone = height < 0.5 && height < _tray.value;
    _tray.value = height;
    _isTall.value = height > _rest + 40;
    if (isGone) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && _tray.value < 0.5) _gone();
      });
    }
  }

  void _gone() {
    final sheet = _sheet;
    if (sheet == null) return;
    setState(() {
      _sheet = null;
      _files = null;
    });
    _tray.value = 0;
    _isTall.value = false;
    _giveWay?.cancel();
    _giveWay = null;
    WidgetsBinding.instance.addPostFrameCallback((_) => sheet.dispose());
  }

  @override
  void dispose() {
    _giveWay?.cancel();
    _sheet?.dispose();
    _tray.dispose();
    _isTall.dispose();
    super.dispose();
  }

  void _measure() {
    final media = MediaQuery.of(context);
    final whole = media.size.height;
    final isUpright = whole > media.size.width;
    // the page's bar, a line of the chat, the picked files and the message box stay over it
    final kept =
        media.viewPadding.top + 44 + 90 + media.textScaler.scale(17) / 17 * 90;
    final rest = math.max(
      150.0,
      math.min(
        whole - kept,
        isUpright ? math.min(_keyboard ?? whole * 0.4, whole * 0.55) : whole,
      ),
    );
    final isTurned = _whole != 0 && _whole != whole;
    if (_rest != rest || _whole != whole || _stops.isEmpty) {
      _whole = whole;
      _rest = rest;
      _stops = [if (rest < _most) rest / whole];
    }
    if (isTurned && isOpen) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        final sheet = _sheet;
        if (sheet != null && sheet.isAttached) sheet.jumpTo(_rest / _whole);
      });
    }
  }

  /// A text field has the focus, so the keyboard is wanted.
  static bool get _isWriting {
    final at = FocusManager.instance.primaryFocus?.context;
    return at != null &&
        (at.widget is EditableText ||
            at.findAncestorWidgetOfExactType<EditableText>() != null);
  }

  /// The highest it goes: the page's bar stays in sight.
  double get _most =>
      math.max(_whole - MediaQuery.viewPaddingOf(context).top - 52, _rest);

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final media = MediaQuery.of(context);
    final now = media.viewInsets.bottom;
    if (now > 120 && media.size.height > media.size.width && now >= _seen) {
      _keyboard = now;
    }
    // the keyboard comes: the tray waits behind it until it is covered
    if (isOpen && now > _seen && _giveWay == null) {
      _giveWay = Timer(const Duration(milliseconds: 400), () {
        _giveWay = null;
        // The menu under the `+` gives the message box its focus back when it goes, and the
        // keyboard starts to come: nobody asked for it, and it is on its way down again.
        if (_isWriting) close();
      });
    }
    _seen = now;
    // an open tray keeps its height, whatever the keyboard does on its way
    if (!isOpen || _whole != media.size.height) _measure();
  }

  @override
  Widget build(BuildContext context) {
    final media = MediaQuery.of(context);
    final sheet = _sheet;
    return Stack(
      fit: StackFit.expand,
      children: [
        ValueListenableBuilder(
          valueListenable: _tray,
          child: widget.child,
          builder: (context, tray, child) {
            final under = math.max(
              media.viewInsets.bottom,
              math.min(tray, _rest),
            );
            final bar = math.max(0.0, media.viewPadding.bottom - under);
            return MediaQuery(
              data: media.copyWith(
                viewInsets: media.viewInsets.copyWith(bottom: under),
                padding: media.padding.copyWith(
                  bottom: math.min(media.padding.bottom, bar),
                ),
              ),
              child: child!,
            );
          },
        ),
        if (sheet != null)
          DraggableScrollableSheet(
            controller: sheet,
            initialChildSize: _start,
            minChildSize: 0,
            maxChildSize: _most / _whole,
            snap: true,
            snapSizes: _stops,
            snapAnimationDuration: _time,
            builder: (context, scroll) => PhotoTray(
              scroll: scroll,
              shelf: _shelf!,
              files: _files!,
              access: _access,
              count: _count,
              rest: _rest,
              isTall: _isTall,
              onClose: close,
              onLower: () => _move(_rest),
            ),
          ),
      ],
    );
  }
}
