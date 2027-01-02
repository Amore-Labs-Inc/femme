/// What the clipboard gets of selected text.
library;

import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';

/// Copies each paragraph to a line of its own: left to itself Flutter runs the texts of a page
/// together without a space.
class CopiedText extends StaticSelectionContainerDelegate {
  @override
  SelectedContent? getSelectedContent() {
    final text = StringBuffer();
    double? bottom;
    for (final s in selectables) {
      final part = s.getSelectedContent()?.plainText ?? '';
      if (part.isEmpty || s.boundingBoxes.isEmpty) continue;
      final box = MatrixUtils.transformRect(
        s.getTransformTo(null),
        s.boundingBoxes.reduce((a, b) => a.expandToInclude(b)),
      );
      // a bullet and its words stand on one line
      if (bottom != null) text.write(box.top < bottom - 1 ? ' ' : '\n');
      text.write(part);
      bottom = box.bottom;
    }
    if (text.isEmpty) return null;
    // the two that keep a host from being drawn backwards (`pictureWords`) are for the eye only
    final words = '$text'.replaceAll(RegExp('[\u2066\u2069]'), '');
    return SelectedContent(plainText: words);
  }
}
