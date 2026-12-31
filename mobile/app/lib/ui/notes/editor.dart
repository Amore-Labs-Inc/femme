/// A note as it is written in: one text field that holds the note's own Markdown, drawn as what
/// it says. The marks of a list, a heading and the title are never shown; the ticks, dots and
/// numbers stand in a column left of the words. The marks around bold, italic, code and links
/// show only while the cursor is among them.
library;

import 'dart:math' as math;

import 'package:flutter/cupertino.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';

import '../../state/notes/edit.dart';
import '../../state/notes/text.dart';
import '../theme.dart';
import '../widgets.dart';
import 'controller.dart';

/// Between the paper's edge, a tick and the words.
const _edge = 10.0, _gap = 7.0;

/// The column left of the words, where the ticks stand, and a tick's size in it. It is there in a
/// note without a list too, or the words would jump with the first tick: so no wider than it must.
({double tick, double column}) gutterOf(BuildContext context) {
  final scale = MediaQuery.textScalerOf(context).scale(noteSize) / noteSize;
  final tick = 21 * scale.clamp(1.0, 1.5);
  return (tick: tick, column: _edge + tick + _gap);
}

/// The field, with the ticks beside it. A tap on a tick changes it, with the keyboard up or not;
/// a tap on a link opens it while the note is only read ([onLink]), and is the cursor's place
/// while it is written in.
class NoteField extends StatefulWidget {
  const NoteField({
    super.key,
    required this.controller,
    required this.focus,
    this.autofocus = false,
    this.hint = 'New note',
    required this.onLink,
  });
  final NoteController controller;
  final FocusNode focus;
  final bool autofocus;
  final String hint;
  final void Function(String url) onLink;

  @override
  State<NoteField> createState() => _NoteFieldState();
}

class _NoteFieldState extends State<NoteField> with UndoManagerClient {
  final _field = GlobalKey();
  late bool _empty = widget.controller.text.isEmpty;

  @override
  void initState() {
    super.initState();
    widget.controller.addListener(_changed);
    // after the field's own listener, which makes itself the one the phone's undo speaks to
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      widget.focus.addListener(_onFocus);
      _onFocus();
    });
  }

  // The phone's own undo (a shake, three fingers, a key) is the note's way back too. The field
  // keeps steps of its own, and those go back over another device's words.
  bool _toldUndo = false;

  void _onFocus() {
    if (widget.focus.hasFocus) {
      UndoManager.client = this;
      _tellUndo();
    } else if (UndoManager.client == this) {
      UndoManager.client = null;
    }
  }

  void _tellUndo() {
    if (UndoManager.client != this) return;
    _toldUndo = canUndo;
    UndoManager.setUndoState(canUndo: canUndo);
  }

  @override
  bool get canUndo => widget.controller.canUndo;
  @override
  bool get canRedo => false;
  @override
  void undo() {
    widget.controller.undo();
    // told anew each time: the phone takes its step for used
    _tellUndo();
  }

  @override
  void redo() {}
  @override
  void handlePlatformUndo(UndoDirection direction) {
    if (direction == UndoDirection.undo) undo();
  }

  @override
  void didUpdateWidget(NoteField old) {
    super.didUpdateWidget(old);
    if (old.controller == widget.controller) return;
    old.controller.removeListener(_changed);
    widget.controller.addListener(_changed);
    _empty = widget.controller.text.isEmpty;
  }

  @override
  void dispose() {
    widget.controller.removeListener(_changed);
    widget.focus.removeListener(_onFocus);
    if (UndoManager.client == this) UndoManager.client = null;
    super.dispose();
  }

  void _changed() {
    final empty = widget.controller.text.isEmpty;
    if (empty != _empty) setState(() => _empty = empty);
    if (canUndo != _toldUndo) _tellUndo();
  }

  void _tick(int line) {
    tapHaptic();
    widget.controller.press((v) => ticked(v, line));
  }

  RenderEditable? _editable() {
    RenderEditable? found;
    void look(Element e) {
      if (found != null) return;
      if (e is StatefulElement && e.state is EditableTextState) {
        found = (e.state as EditableTextState).renderEditable;
        return;
      }
      e.visitChildren(look);
    }

    (_field.currentContext as Element?)?.visitChildren(look);
    return found;
  }

  @override
  Widget build(BuildContext context) {
    final g = gutterOf(context);
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final ticks = _Ticks(
      controller: widget.controller,
      editable: _editable,
      tick: g.tick,
      column: g.column,
      scaler: MediaQuery.textScalerOf(context),
      line: muted,
      fill: FemmeColors.deepC.resolveFrom(context),
      onFill: FemmeColors.onDeepC.resolveFrom(context),
      ink: FemmeColors.inkC.resolveFrom(context),
      onTick: _tick,
      reads: () => !widget.focus.hasFocus,
    );
    return Actions(
      actions: {
        UndoTextIntent: CallbackAction<UndoTextIntent>(onInvoke: (_) => undo()),
        RedoTextIntent: CallbackAction<RedoTextIntent>(onInvoke: (_) => null),
      },
      child: TextFieldTapRegion(
        child: Stack(
          children: [
            CupertinoTextField(
              key: _field,
              controller: widget.controller,
              focusNode: widget.focus,
              autofocus: widget.autofocus,
              inputFormatters: [widget.controller.formatter],
              decoration: null,
              maxLines: null,
              keyboardType: TextInputType.multiline,
              // `--` and "x" stay what they are: notes hold commands too
              smartDashesType: SmartDashesType.disabled,
              smartQuotesType: SmartQuotesType.disabled,
              textCapitalization: TextCapitalization.sentences,
              scrollPhysics: const NeverScrollableScrollPhysics(),
              padding: EdgeInsets.fromLTRB(g.column, 10, 18, 24),
              // the first letter is a title's: the cursor waits for it at that size
              style: _empty
                  ? noteTitle
                  : const TextStyle(fontSize: noteSize, height: noteLine),
              // each line is as high as what stands in it: a title, a tick
              strutStyle: StrutStyle.disabled,
              placeholder: widget.hint,
              placeholderStyle: noteTitle.copyWith(color: muted),
            ),
            Positioned.fill(
              child: GestureDetector(
                // only the ticks take a finger: the rest is the field's
                onTapUp: (d) {
                  final i = ticks.lineOf(d.localPosition);
                  if (i != null) return _tick(i);
                  final url = ticks.linkAt(d.localPosition);
                  if (url != null) widget.onLink(url);
                },
                child: CustomPaint(painter: ticks),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// The ticks, dots and numbers of the lists, each beside its line's first row.
class _Ticks extends CustomPainter {
  _Ticks({
    required this.controller,
    required this.editable,
    required this.tick,
    required this.column,
    required this.scaler,
    required this.line,
    required this.fill,
    required this.onFill,
    required this.ink,
    required this.onTick,
    required this.reads,
  }) : super(repaint: controller);
  final NoteController controller;
  final RenderEditable? Function() editable;
  final double tick, column;
  final TextScaler scaler;
  final Color line, fill, onFill, ink;
  final void Function(int) onTick;

  /// Whether the note is only read just now.
  final bool Function() reads;

  /// The address of the link at [p].
  String? linkAt(Offset p) {
    final e = editable();
    if (e == null || !e.hasSize || !reads()) return null;
    final local = p - e.localToGlobal(Offset.zero, ancestor: _stackOf(e));
    final at = e.getPositionForPoint(e.localToGlobal(local)).offset;
    final l = controller.lines[lineAt(controller.lines, at)];
    for (final link in runsOf(controller.text, l.words, l.end).$2) {
      if (at < link.start || at > link.end) continue;
      final boxes = e.getBoxesForSelection(
        TextSelection(baseOffset: link.start, extentOffset: link.end),
      );
      if (boxes.any((b) => b.toRect().inflate(4).contains(local))) {
        return link.url;
      }
    }
    return null;
  }

  /// The list lines, each with where its mark is drawn.
  Iterable<(int, NoteLine, Rect)> _marks() sync* {
    final e = editable();
    if (e == null || !e.hasSize) return;
    // the field's text starts at its padding
    final origin = e.localToGlobal(Offset.zero, ancestor: _stackOf(e));
    final step = scaler.scale(noteSize) / noteSize * noteStep;
    for (final (i, l) in controller.lines.indexed) {
      if (!l.isList) continue;
      final caret = e.getLocalRectForCaret(TextPosition(offset: l.words));
      final right = column - _gap + l.depth * step;
      final y = origin.dy + caret.center.dy;
      yield (i, l, Rect.fromLTWH(right - tick, y - tick / 2, tick, tick));
    }
  }

  static RenderObject? _stackOf(RenderObject e) {
    RenderObject? up = e.parent;
    while (up != null && up is! RenderStack) {
      up = up.parent;
    }
    return up;
  }

  /// The ticked or open line whose tick is at [p].
  int? lineOf(Offset p) {
    for (final (i, l, r) in _marks()) {
      if (l.kind != LineKind.check) continue;
      final high = math.max(noteRow, tick) / 2;
      if ((p.dy - r.center.dy).abs() <= high && p.dx <= r.right + 8) return i;
    }
    return null;
  }

  @override
  bool? hitTest(Offset position) =>
      lineOf(position) != null || linkAt(position) != null;

  @override
  void paint(Canvas canvas, Size size) {
    for (final (_, l, r) in _marks()) {
      switch (l.kind) {
        case LineKind.check when l.done:
          canvas.drawCircle(r.center, tick / 2, Paint()..color = fill);
          final w = tick;
          canvas.drawPath(
            Path()
              ..moveTo(r.left + w * .28, r.top + w * .52)
              ..lineTo(r.left + w * .44, r.top + w * .68)
              ..lineTo(r.left + w * .73, r.top + w * .35),
            Paint()
              ..color = onFill
              ..style = PaintingStyle.stroke
              ..strokeWidth = w * .1
              ..strokeCap = StrokeCap.round
              ..strokeJoin = StrokeJoin.round,
          );
        case LineKind.check:
          canvas.drawCircle(
            r.center,
            tick / 2 - .75,
            Paint()
              ..color = line
              ..style = PaintingStyle.stroke
              ..strokeWidth = 1.5,
          );
        case LineKind.bullet:
          canvas.drawCircle(r.center, tick * .13, Paint()..color = ink);
        default:
          final p = TextPainter(
            text: TextSpan(
              text: '${l.level}.',
              style: TextStyle(
                fontFamily: 'CupertinoSystemText',
                fontSize: noteSize,
                color: ink,
              ),
            ),
            textScaler: scaler,
            textDirection: TextDirection.ltr,
          )..layout();
          // a long number is drawn smaller: past the edge its first digits would be cut
          final fits = math.min(1.0, (r.right - 3) / p.width);
          canvas
            ..save()
            ..translate(r.right, r.center.dy)
            ..scale(fits);
          p.paint(canvas, Offset(-p.width, -p.height / 2));
          canvas.restore();
          p.dispose();
      }
    }
  }

  @override
  SemanticsBuilderCallback get semanticsBuilder =>
      (_) => [
        for (final (i, l, r) in _marks())
          if (l.kind == LineKind.check)
            CustomPainterSemantics(
              rect: r.inflate(6),
              properties: SemanticsProperties(
                checked: l.done,
                label: plainWords(controller.text, l),
                textDirection: TextDirection.ltr,
                onTap: () => onTick(i),
              ),
            ),
      ];

  @override
  bool shouldRepaint(_Ticks old) => true;
  @override
  bool shouldRebuildSemantics(_Ticks old) => true;
}
