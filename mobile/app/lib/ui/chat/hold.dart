/// The transcript's list: it holds what is being read where it stands.
///
/// The list counts from its foot, so whatever grows or comes in below (an answer being written, a
/// new message) would push the rows above it up, out from under the reader's eyes. Away from the
/// foot the row at the top of the view keeps its place instead; at the foot the newest words stay
/// in view as before.
library;

import 'dart:math' as math;

import 'package:flutter/foundation.dart' show precisionErrorTolerance;
import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';

/// Up to this far from the foot counts as at the foot: the list goes along with what is written.
const footReach = 40.0;

class HeldList extends ListView {
  HeldList.builder({
    super.key,
    super.controller,
    super.keyboardDismissBehavior,
    super.findChildIndexCallback,
    required super.itemBuilder,
    required int super.itemCount,
  }) : super.builder(reverse: true);

  @override
  Widget buildChildLayout(BuildContext context) =>
      _HeldSliver(delegate: childrenDelegate);
}

class _HeldSliver extends SliverList {
  const _HeldSliver({required super.delegate});

  @override
  RenderSliverList createRenderObject(BuildContext context) =>
      _RenderHeld(childManager: context as SliverMultiBoxAdaptorElement);
}

class _RenderHeld extends RenderSliverList {
  _RenderHeld({required super.childManager});

  /// The rows in view, the highest first, and where the upper edge of each was, measured from the
  /// foot of the list. The first that is still there is held. The upper edge, as a row that is
  /// being written grows downwards. Empty at the foot.
  var _held = <(RenderBox, double)>[];

  @override
  void performLayout() {
    final by = _anchor();
    if (by != 0) {
      // laid out once more in the same frame, with the view moved along
      geometry = SliverGeometry(scrollOffsetCorrection: by);
      _move(by);
      return;
    }
    super.performLayout();
    if (geometry!.scrollOffsetCorrection case final double own) {
      // The list measured rows it had only guessed, and moves them and the view by the same. All
      // the way to the foot is the exception: there it gives up its guesses, and so does this.
      own == -(constraints.scrollOffset + constraints.cacheOrigin)
          ? _held = []
          : _move(own);
      return;
    }
    _note();
  }

  void _move(double by) => _held = [for (final (r, e) in _held) (r, e + by)];

  /// Before the list lays itself out: it does so upwards from its lowest row, so that one is put
  /// where the held row stays in its place. Returns how far the view has to move first.
  double _anchor() {
    // he has come to the foot since: nothing is held there
    if (constraints.scrollOffset <= footReach) _held = [];
    for (final (row, edge) in _held) {
      if (row.parent != this) continue;
      final data = row.parentData! as SliverMultiBoxAdaptorParentData;
      if (data.keptAlive) continue;
      final box = constraints.asBoxConstraints();
      double extent(RenderBox r) {
        r.layout(box, parentUsesSize: true);
        return paintExtentOf(r);
      }

      var first = row;
      var low = edge - extent(row);
      var under = childBefore(row);
      while (under != null && indexOf(under) == indexOf(first) - 1) {
        low -= extent(under);
        first = under;
        under = childBefore(under);
      }
      // so many new ones that there is a hole: those beyond it are built again when needed
      var beyond = 0;
      for (; under != null; under = childBefore(under)) {
        beyond++;
      }
      if (beyond > 0) collectGarbage(beyond, 0);
      final at = first.parentData! as SliverMultiBoxAdaptorParentData;
      if (indexOf(first) > 0 && low >= 0) {
        at.layoutOffset = low;
        return 0;
      }
      // the lowest of all lies at 0; and there is no place under 0 for any other, so that one
      // lies there until those below it are built and measured
      at.layoutOffset = 0;
      final by = math.max(-low, -constraints.scrollOffset);
      return by.abs() > precisionErrorTolerance ? by : 0;
    }
    return 0;
  }

  /// Notes the rows to hold: from the highest whose upper edge is in view, or the one that fills
  /// the view, down.
  void _note() {
    _held = [];
    final offset = constraints.scrollOffset;
    if (offset <= footReach) return;
    final top = offset + constraints.viewportMainAxisExtent;
    // the last one is the "older messages" line: it changes with the loading, not with the text
    final header = childManager.childCount - 1;
    for (var row = lastChild; row != null; row = childBefore(row)) {
      if (indexOf(row) == header || childScrollOffset(row)! >= top) continue;
      final edge = childScrollOffset(row)! + paintExtentOf(row);
      if (edge <= offset) return;
      if (edge <= top && _held.length == 1 && _held.single.$2 > top) {
        _held = [];
      }
      _held.add((row, edge));
    }
  }
}
