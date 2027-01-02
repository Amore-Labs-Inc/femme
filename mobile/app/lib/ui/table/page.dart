/// A table on its own page: both ways to scroll, the head and (where it leaves room) the first
/// column stay, two fingers make it larger, a long press selects. Closed with the X or by
/// pulling it down.
library;

import 'dart:math' as math;

import 'package:flutter/cupertino.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/physics.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';

import '../chat/look.dart';
import '../chat/web_picture.dart';
import '../copied.dart';
import '../theme.dart';
import 'data.dart';
import 'in_chat.dart';

void openTable(
  BuildContext context,
  TableText table,
  TableLook look,
  void Function(String href) onLink,
) {
  Navigator.of(context, rootNavigator: true).push(
    CupertinoPageRoute<void>(
      fullscreenDialog: true,
      builder: (_) => TablePage(table: table, look: look, onLink: onLink),
    ),
  );
}

class TablePage extends StatefulWidget {
  const TablePage({
    super.key,
    required this.table,
    required this.look,
    required this.onLink,
  });
  final TableText table;
  final TableLook look;
  final void Function(String href) onLink;

  @override
  State<TablePage> createState() => _TablePageState();
}

class _TablePageState extends State<TablePage> with TickerProviderStateMixin {
  /// How far it is pulled down, to close it.
  double _pull = 0;
  late final AnimationController _back = AnimationController.unbounded(
    vsync: this,
  )..addListener(() => setState(() => _pull = _back.value));
  bool _isCopied = false;

  @override
  void dispose() {
    _back.dispose();
    super.dispose();
  }

  void _pulled(double by) {
    _back.stop();
    setState(() => _pull = math.max(0, _pull + by));
  }

  void _letGo(double speed) {
    if (_pull > 110 || (_pull > 20 && speed > 700)) {
      Navigator.of(context).pop();
      return;
    }
    _back.value = _pull;
    _back.animateTo(
      0,
      duration: const Duration(milliseconds: 220),
      curve: Curves.easeOut,
    );
  }

  Future<void> _copy() async {
    HapticFeedback.selectionClick();
    await Clipboard.setData(ClipboardData(text: widget.table.source.trim()));
    if (mounted) setState(() => _isCopied = true);
  }

  @override
  Widget build(BuildContext context) => Transform.translate(
    offset: Offset(0, _pull),
    child: CupertinoPageScaffold(
      backgroundColor: FemmeColors.paperC,
      navigationBar: CupertinoNavigationBar(
        automaticallyImplyLeading: false,
        automaticBackgroundVisibility: false,
        backgroundColor: FemmeColors.paperC,
        border: null,
        // the X and "Copy" stand over the edges of the table
        padding: const EdgeInsetsDirectional.symmetric(
          horizontal: cellSide * 2,
        ),
        leading: CupertinoButton(
          key: const ValueKey('table-close'),
          padding: EdgeInsets.zero,
          alignment: Alignment.centerLeft,
          minimumSize: const Size(44, 44),
          onPressed: () => Navigator.of(context).pop(),
          child: const Icon(CupertinoIcons.xmark, semanticLabel: 'Close'),
        ),
        trailing: CupertinoButton(
          key: const ValueKey('table-copy'),
          padding: EdgeInsets.zero,
          alignment: Alignment.centerRight,
          minimumSize: const Size(44, 44),
          onPressed: _copy,
          child: Text(_isCopied ? 'Copied' : 'Copy'),
        ),
      ),
      child: SafeArea(
        bottom: false,
        child: LayoutBuilder(
          builder: (context, room) => TableSheet(
            table: widget.table,
            look: widget.look,
            onLink: widget.onLink,
            room: room.biggest,
            foot: MediaQuery.paddingOf(context).bottom,
            onPull: _pulled,
            onPullEnd: _letGo,
          ),
        ),
      ),
    ),
  );
}

/// The table in [room], of which only the rows in view are built.
class TableSheet extends StatefulWidget {
  const TableSheet({
    super.key,
    required this.table,
    required this.look,
    required this.onLink,
    required this.room,
    this.foot = 0,
    required this.onPull,
    required this.onPullEnd,
  });
  final TableText table;
  final TableLook look;
  final void Function(String href) onLink;
  final Size room;

  /// What the phone's own bar covers at the bottom.
  final double foot;
  final void Function(double by) onPull;
  final void Function(double speed) onPullEnd;

  @override
  State<TableSheet> createState() => TableSheetState();
}

class TableSheetState extends State<TableSheet> with TickerProviderStateMixin {
  final _links = <GestureRecognizer>[];
  final _focus = FocusNode();
  final _copied = CopiedText();
  late List<TextSpan> _head;
  late List<List<TextSpan>> _rows;
  late List<CellWidth> _need;

  /// Each column's room with its sides, and where each row starts under the head.
  late List<double> _widths, _tops;
  late double _headHeight, _width;

  /// Where the table's corner is on the page, and how large it is drawn.
  Offset at = Offset.zero;
  double scale = 1;
  static const _largest = 4.0;

  late final Ticker _fling = createTicker(_flung);
  Simulation? _x, _y;

  @override
  void initState() {
    super.initState();
    _read();
    _measure();
  }

  @override
  void didUpdateWidget(TableSheet oldWidget) {
    super.didUpdateWidget(oldWidget);
    final old = oldWidget;
    if (old.table != widget.table || old.look != widget.look) _read();
    if (old.table != widget.table ||
        old.look != widget.look ||
        old.room != widget.room) {
      _fling.stop();
      _measure();
      _put(at, scale);
    }
  }

  @override
  void dispose() {
    _letGo();
    _focus.dispose();
    _copied.dispose();
    _fling.dispose();
    super.dispose();
  }

  void _letGo() {
    for (final l in _links) {
      l.dispose();
    }
    _links.clear();
  }

  void _read() {
    _letGo();
    final look = widget.look, t = widget.table;
    TextSpan cell(cells, {bool isHead = false}) => look.span(
      cells,
      isHead: isHead,
      onLink: widget.onLink,
      onHold: (to) => showAddress(context, to),
      links: _links,
    );
    _head = [for (final c in t.head) cell(c, isHead: true)];
    _rows = [
      for (final row in t.rows) [for (final c in row) cell(c)],
    ];
    final most = mostOf(look);
    _need = [
      for (var i = 0; i < t.columns; i++)
        [_head, ..._rows]
            .map((r) => cellWidth(r[i], look.scaler, most))
            .reduce(
              (a, b) => (
                natural: math.max(a.natural, b.natural),
                least: math.max(a.least, b.least),
              ),
            ),
    ];
  }

  void _measure() {
    final n = widget.table.columns;
    final words = columnWidths(
      _need,
      widget.room.width - cellSide * 2 * (n + 1),
      easy: easyOf(widget.look),
      most: mostOf(widget.look) * 1.2,
    ).widths;
    _widths = [for (final (i, w) in words.indexed) w + _left(i) + _right(i)];
    _width = _widths.fold(0, (a, b) => a + b);
    final p = TextPainter(
      textDirection: TextDirection.ltr,
      textScaler: widget.look.scaler,
      strutStyle: widget.look.strut,
    );
    double height(List<TextSpan> row) {
      var most = 0.0;
      for (final (i, cell) in row.indexed) {
        p
          ..text = cell
          ..layout(maxWidth: words[i]);
        most = math.max(most, p.height);
      }
      return (most + cellTop * 2).ceilToDouble();
    }

    _headHeight = height(_head);
    _tops = [0];
    for (final row in _rows) {
      _tops.add(_tops.last + height(row));
    }
    p.dispose();
  }

  // the first and the last column keep the page's margin
  double _left(int i) => i == 0 ? cellSide * 2 : cellSide;
  double _right(int i) =>
      i == widget.table.columns - 1 ? cellSide * 2 : cellSide;

  double get _height => _headHeight + _tops.last;

  /// So small that all columns are seen, but still to be read.
  double get _smallest => (widget.room.width / _width).clamp(0.5, 1.0);

  /// Puts the corner to [to] at [size], as far as there is table.
  void _put(Offset to, double size) {
    final s = size.clamp(_smallest, _largest);
    final room = widget.room;
    double within(double v, double table, double room) =>
        v.clamp(math.min(0.0, room - table), 0.0);
    setState(() {
      scale = s;
      at = Offset(
        within(to.dx, _width * s, room.width),
        within(to.dy, _height * s + widget.foot, room.height),
      );
    });
  }

  // ---- fingers ----

  double _scaleAt = 1;
  Offset _heldAt = Offset.zero;

  /// One finger went down first with the top in view: it pulls the page, not the table.
  bool _isPull = false, _isDecided = false;
  Axis? _along;

  void _start(ScaleStartDetails d) {
    _fling.stop();
    _scaleAt = scale;
    _heldAt = (d.localFocalPoint - at) / scale;
    _isPull = false;
    _isDecided = d.pointerCount > 1;
    _along = null;
  }

  void _update(ScaleUpdateDetails d) {
    final by = d.focalPointDelta;
    if (!_isDecided && by != Offset.zero) {
      _isDecided = true;
      if (by.dx.abs() > by.dy.abs() * 2) _along = Axis.horizontal;
      if (by.dy.abs() > by.dx.abs() * 2) _along = Axis.vertical;
      _isPull = at.dy >= 0 && by.dy > 0 && by.dy > by.dx.abs();
    }
    if (_isPull) return widget.onPull(by.dy);
    if (d.pointerCount > 1) {
      final s = (_scaleAt * d.scale).clamp(_smallest, _largest);
      _along = null;
      return _put(d.localFocalPoint - _heldAt * s, s);
    }
    // a finger that goes down the page does not drift aside
    _put(
      at +
          switch (_along) {
            Axis.horizontal => Offset(by.dx, 0),
            Axis.vertical => Offset(0, by.dy),
            null => by,
          },
      scale,
    );
  }

  void _end(ScaleEndDetails d) {
    final v = d.velocity.pixelsPerSecond;
    if (_isPull) {
      _isPull = false;
      return widget.onPullEnd(v.dy);
    }
    if (d.pointerCount > 0 || v.distance < 80) return;
    _x = FrictionSimulation(0.135, at.dx, _along == Axis.vertical ? 0 : v.dx);
    _y = FrictionSimulation(0.135, at.dy, _along == Axis.horizontal ? 0 : v.dy);
    _fling
      ..stop()
      ..start();
  }

  void _flung(Duration t) {
    final s = t.inMicroseconds / 1e6;
    final (x, y) = (_x!, _y!);
    _put(Offset(x.x(s), y.x(s)), scale);
    if (x.dx(s).abs() < 8 && y.dx(s).abs() < 8) _fling.stop();
  }

  /// For VoiceOver, which has no fingers to pan with.
  void _page(double x, double y) => _put(
    at + Offset(widget.room.width * x, widget.room.height * y) * 0.8,
    scale,
  );

  // ---- drawn ----

  @override
  Widget build(BuildContext context) {
    final from = -at / scale;
    final size = widget.room / scale;
    // the rows in view, one more at each end
    var first = _tops.length - 1, last = 0;
    for (var i = 0; i < _rows.length; i++) {
      if (_tops[i + 1] + _headHeight < from.dy - 40) continue;
      if (_tops[i] + _headHeight > from.dy + size.height + 40) break;
      first = math.min(first, i);
      last = i + 1;
    }
    final stays =
        widget.table.columns > 1 &&
        _width > size.width + 0.5 &&
        _widths.first <= size.width * 0.4;
    final left = stays ? math.max(0.0, from.dx) : 0.0;
    final beyond = (_width - from.dx) * scale - widget.room.width;
    final paper = FemmeColors.paperC.resolveFrom(context);
    final line = BorderSide(
      color: separator(context),
      width: hairline(context) / scale,
    );
    Widget cell(TextSpan words, int i) => SizedBox(
      width: _widths[i],
      child: Padding(
        padding: EdgeInsets.fromLTRB(_left(i), cellTop, _right(i), cellTop),
        child: Text.rich(
          words,
          textAlign: widget.table.aligns[i],
          strutStyle: widget.look.strut,
          textScaler: widget.look.scaler,
        ),
      ),
    );
    Widget row(List<TextSpan> cells, double height, {required bool isLast}) {
      final box = BoxDecoration(
        color: paper,
        border: isLast ? null : Border(bottom: line),
      );
      return SizedBox(
        width: _width,
        height: height,
        child: Stack(
          clipBehavior: Clip.none,
          children: [
            Positioned.fill(
              child: DecoratedBox(
                decoration: box,
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    stays ? SizedBox(width: _widths[0]) : cell(cells[0], 0),
                    for (var i = 1; i < cells.length; i++) cell(cells[i], i),
                  ],
                ),
              ),
            ),
            if (stays)
              Positioned(
                left: left,
                top: 0,
                bottom: 0,
                width: _widths[0],
                child: DecoratedBox(
                  decoration: box.copyWith(
                    border: Border(
                      bottom: isLast ? BorderSide.none : line,
                      right: left > 0 ? line : BorderSide.none,
                    ),
                  ),
                  child: cell(cells[0], 0),
                ),
              ),
          ],
        ),
      );
    }

    final sheet = SizedBox(
      width: _width,
      height: _height,
      child: Stack(
        clipBehavior: Clip.none,
        children: [
          for (var i = first; i < last; i++)
            Positioned(
              key: ValueKey(i),
              left: 0,
              top: _headHeight + _tops[i],
              child: row(
                _rows[i],
                _tops[i + 1] - _tops[i],
                isLast: i == _rows.length - 1,
              ),
            ),
          Positioned(
            key: const ValueKey('head'),
            left: 0,
            top: math.max(0, from.dy),
            child: row(_head, _headHeight, isLast: false),
          ),
        ],
      ),
    );
    return Semantics(
      onScrollUp: () => _page(0, -1),
      onScrollDown: () => _page(0, 1),
      onScrollLeft: () => _page(-1, 0),
      onScrollRight: () => _page(1, 0),
      child: SelectableRegion(
        focusNode: _focus,
        selectionControls: cupertinoTextSelectionHandleControls,
        contextMenuBuilder: (context, s) =>
            CupertinoAdaptiveTextSelectionToolbar.buttonItems(
              anchors: s.contextMenuAnchors,
              buttonItems: s.contextMenuButtonItems,
            ),
        child: SelectionContainer(
          delegate: _copied,
          child: RawGestureDetector(
            behavior: HitTestBehavior.opaque,
            gestures: {
              _Fingers: GestureRecognizerFactoryWithHandlers<_Fingers>(
                _Fingers.new,
                (g) => g
                  ..onStart = _start
                  ..onUpdate = _update
                  ..onEnd = _end,
              ),
            },
            child: ClipRect(
              child: Stack(
                fit: StackFit.expand,
                children: [
                  OverflowBox(
                    alignment: Alignment.topLeft,
                    minWidth: 0,
                    minHeight: 0,
                    maxWidth: double.infinity,
                    maxHeight: double.infinity,
                    child: Transform(
                      transform: Matrix4.identity()
                        ..translateByDouble(at.dx, at.dy, 0, 1)
                        ..scaleByDouble(scale, scale, 1, 1),
                      child: sheet,
                    ),
                  ),
                  // there is more to the right
                  if (beyond > 0)
                    Positioned(
                      key: const ValueKey('table-more-right'),
                      top: 0,
                      bottom: 0,
                      right: 0,
                      width: math.min(beyond, 28),
                      child: IgnorePointer(
                        child: DecoratedBox(
                          decoration: BoxDecoration(
                            gradient: LinearGradient(
                              colors: [paper.withValues(alpha: 0), paper],
                            ),
                          ),
                        ),
                      ),
                    ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// One finger that moves the table, two that make it larger. The selection around it takes a
/// finger that went 18 points aside: this one is there first, and at once with a second finger.
class _Fingers extends ScaleGestureRecognizer {
  _Fingers() {
    // it waits twice this far
    gestureSettings = const DeviceGestureSettings(touchSlop: 8);
  }
  int _down = 0;

  @override
  void addAllowedPointer(PointerDownEvent event) {
    super.addAllowedPointer(event);
    if (++_down > 1) resolve(GestureDisposition.accepted);
  }

  @override
  void didStopTrackingLastPointer(int pointer) {
    _down = 0;
    super.didStopTrackingLastPointer(pointer);
  }
}
