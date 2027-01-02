/// A table in a message: as wide as its words, scrolling sideways by itself when that is wider
/// than the page. A tap opens it full screen.
library;

import 'dart:math' as math;

import 'package:flutter/cupertino.dart';
import 'package:flutter/gestures.dart';

import '../chat/look.dart';
import '../chat/web_picture.dart';
import '../theme.dart';
import 'data.dart';
import 'page.dart';

/// How many rows stand in a message; the rest is on the table's own page.
const rowsInChat = 30;

class ChatTable extends StatefulWidget {
  const ChatTable(
    this.source, {
    super.key,
    required this.look,
    required this.onLink,
    this.isLive = false,
  });
  final String source;
  final TableLook look;
  final void Function(String href) onLink;

  /// The message is still being written.
  final bool isLive;

  @override
  State<ChatTable> createState() => _ChatTableState();
}

class _ChatTableState extends State<ChatTable> {
  final _scroll = ScrollController();
  final _links = <GestureRecognizer>[];
  TableText? _table;
  List<TextSpan> _head = const [];
  List<List<TextSpan>> _rows = const [];

  /// What each column needed when last looked at, and whether the table scrolled then.
  List<CellWidth> _need = const [];
  bool _scrolls = false;

  @override
  void initState() {
    super.initState();
    _read(isNew: true);
  }

  @override
  void didUpdateWidget(ChatTable old) {
    super.didUpdateWidget(old);
    final isLook = old.look != widget.look;
    if (old.source == widget.source && !isLook && old.isLive == widget.isLive) {
      return;
    }
    _read(isNew: isLook || !widget.isLive);
  }

  /// [isNew]: the widths are found anew. While a message is written they only grow, and only by
  /// rows that are whole: else every word would move the table about.
  void _read({required bool isNew}) {
    _letGo();
    final t = _table = TableText.of(widget.source);
    if (t == null) return;
    final look = widget.look;
    TextSpan cell(cells, {bool isHead = false}) => look.span(
      cells,
      isHead: isHead,
      onLink: widget.onLink,
      onHold: (to) => showAddress(context, to),
      links: _links,
    );
    _head = [for (final c in t.head) cell(c, isHead: true)];
    _rows = [
      for (final row in t.rows.take(rowsInChat)) [for (final c in row) cell(c)],
    ];
    final most = mostOf(look);
    final before = isNew || _need.length != t.columns ? null : _need;
    if (isNew) _scrolls = false;
    _need = [
      for (var i = 0; i < t.columns; i++)
        _widest([
          ?before?[i],
          cellWidth(_head[i], look.scaler, most),
          for (final (n, row) in _rows.indexed)
            if (widget.isLive && t.isRowOpen && n == t.rows.length - 1)
              // of a row being written only what must fit
              _least(cellWidth(row[i], look.scaler, most))
            else
              cellWidth(row[i], look.scaler, most),
        ]),
    ];
  }

  static CellWidth _least(CellWidth c) => (natural: c.least, least: c.least);
  static CellWidth _widest(List<CellWidth> all) => (
    natural: all.fold(0, (w, c) => math.max(w, c.natural)),
    least: all.fold(0, (w, c) => math.max(w, c.least)),
  );

  void _letGo() {
    for (final l in _links) {
      l.dispose();
    }
    _links.clear();
  }

  @override
  void dispose() {
    _letGo();
    _scroll.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final t = _table;
    if (t == null) return Text(widget.source, style: widget.look.cell);
    return LayoutBuilder(
      builder: (context, room) {
        final sides = cellSide * 2 * t.columns;
        final fit = columnWidths(
          _need,
          // the first and the last column stand at the edges of the text
          room.maxWidth - sides + cellSide * 2,
          easy: easyOf(widget.look),
          most: mostOf(widget.look),
          scrolls: _scrolls,
        );
        if (widget.isLive) _scrolls = fit.scrolls;
        final table = _drawn(context, t, fit.widths, room.maxWidth);
        final isCut = t.rows.length > rowsInChat;
        return GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: () => openTable(context, t, widget.look, widget.onLink),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            mainAxisSize: MainAxisSize.min,
            children: [
              if (fit.scrolls)
                _Faded(
                  controller: _scroll,
                  child: SingleChildScrollView(
                    controller: _scroll,
                    scrollDirection: Axis.horizontal,
                    child: table,
                  ),
                )
              else
                table,
              if (fit.scrolls || isCut) _More(t, isCut: isCut),
            ],
          ),
        );
      },
    );
  }

  Widget _drawn(
    BuildContext context,
    TableText t,
    List<double> widths,
    double room,
  ) {
    final n = t.columns;
    double left(int i) => i == 0 ? 0 : cellSide;
    double right(int i) => i == n - 1 ? 0 : cellSide;
    Widget cell(TextSpan words, int i) => Padding(
      padding: EdgeInsets.fromLTRB(left(i), cellTop, right(i), cellTop),
      child: Text.rich(
        words,
        textAlign: t.aligns[i],
        strutStyle: widget.look.strut,
      ),
    );
    final line = BorderSide(
      color: separator(context),
      width: hairline(context),
    );
    final wide = [for (final (i, w) in widths.indexed) w + left(i) + right(i)];
    final rest = room - wide.fold(0.0, (a, b) => a + b);
    TableRow row(List<TextSpan> cells) => TableRow(
      children: [
        for (var i = 0; i < n; i++) cell(cells[i], i),
        if (rest > 0) const SizedBox.shrink(),
      ],
    );
    return Table(
      defaultVerticalAlignment: TableCellVerticalAlignment.top,
      columnWidths: {
        for (final (i, w) in wide.indexed) i: FixedColumnWidth(w),
        // the lines go across, the columns stay together
        if (rest > 0) n: FixedColumnWidth(rest),
      },
      border: TableBorder(horizontalInside: line),
      children: [row(_head), for (final r in _rows) row(r)],
    );
  }
}

/// The widest a column gets when the table scrolls, and what it keeps before it does.
double mostOf(TableLook look) => look.scaler.scale(200);
double easyOf(TableLook look) => look.scaler.scale(110);

/// Under a table that shows only a part: what there is, and that a tap opens it.
class _More extends StatelessWidget {
  const _More(this.table, {required this.isCut});
  final TableText table;
  final bool isCut;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(top: 6, bottom: 2),
    child: Text.rich(
      TextSpan(
        children: [
          WidgetSpan(
            alignment: PlaceholderAlignment.middle,
            // grows with the words by itself
            child: Icon(
              CupertinoIcons.arrow_up_left_arrow_down_right,
              size: 12,
              color: muted(context),
            ),
          ),
          TextSpan(
            text: isCut
                ? '  All ${table.rows.length} rows'
                : '  ${table.columns} columns',
          ),
        ],
      ),
      style: small(context),
    ),
  );
}

/// [child] fades out at a side where more of it is.
class _Faded extends StatelessWidget {
  const _Faded({required this.controller, required this.child});
  final ScrollController controller;
  final Widget child;
  static const _wide = 28.0;

  @override
  Widget build(BuildContext context) => AnimatedBuilder(
    animation: controller,
    child: child,
    builder: (context, child) => ShaderMask(
      blendMode: BlendMode.dstIn,
      shaderCallback: (r) {
        final p = controller.hasClients ? controller.position : null;
        final isKnown = p != null && p.hasContentDimensions;
        final before = isKnown ? p.pixels.clamp(0.0, _wide) / _wide : 0.0;
        final after = isKnown
            ? (p.maxScrollExtent - p.pixels).clamp(0.0, _wide) / _wide
            : 1.0;
        // only how much of it is seen counts, not the colour
        Color seen(double hidden) =>
            FemmeColors.ink.withValues(alpha: 1 - hidden);
        final at = r.width == 0 ? 0.0 : (_wide / r.width).clamp(0.0, 0.5);
        return LinearGradient(
          colors: [seen(before), seen(0), seen(0), seen(after)],
          stops: [0, at, 1 - at, 1],
        ).createShader(r);
      },
      child: child,
    ),
  );
}
