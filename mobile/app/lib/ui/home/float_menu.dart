import 'package:flutter/cupertino.dart';

import '../theme.dart';
import 'shapes.dart';

/// One line of a [showFloatMenu].
@immutable
class FloatItem<T> {
  const FloatItem(
    this.value,
    this.label, {
    this.icon,
    this.leading,
    this.note,
    this.rule = false,
    this.chosen = false,
  });
  final T value;
  final String label;
  final IconData? icon;

  /// In place of [icon] (a manager's head).
  final Widget? leading;

  /// Quiet words at the right.
  final String? note;

  /// A hair line above this one.
  final bool rule;

  /// The one in use now: it carries a check mark.
  final bool chosen;
}

/// A small sheet that floats over the screen above [anchor] (the button that opened it), with
/// one line per choice. A tap beside it closes it. Gives the value picked, or null.
Future<T?> showFloatMenu<T>(
  BuildContext anchor,
  List<FloatItem<T>> items, {
  double width = 248,
}) {
  final box = anchor.findRenderObject()! as RenderBox;
  final overlay =
      Navigator.of(
            anchor,
            rootNavigator: true,
          ).overlay!.context.findRenderObject()!
          as RenderBox;
  final at = box.localToGlobal(Offset.zero, ancestor: overlay);
  final screen = overlay.size;
  final still = MediaQuery.disableAnimationsOf(anchor);
  return showGeneralDialog<T>(
    context: anchor,
    useRootNavigator: true,
    // The message box keeps the focus, so the keyboard stays: it went down when the menu came,
    // started up again when it closed, and the box with it.
    requestFocus: false,
    barrierDismissible: true,
    barrierLabel: 'Close',
    barrierColor: const Color(0x0A000000),
    transitionDuration: still
        ? Duration.zero
        : const Duration(milliseconds: 140),
    transitionBuilder: (context, a, _, child) => FadeTransition(
      opacity: CurvedAnimation(parent: a, curve: Curves.easeOut),
      child: child,
    ),
    pageBuilder: (context, _, _) {
      final left = at.dx.clamp(12.0, screen.width - width - 12);
      // The room it has: from the status bar down to the button, or from the button down to
      // the keyboard or the home bar. It takes the side with more of it, and scrolls inside
      // when even that is too little for all its lines.
      final edge = MediaQuery.of(context);
      final over = at.dy - 8 - edge.padding.top - 8;
      final under =
          screen.height -
          (at.dy + box.size.height + 8) -
          (edge.viewInsets.bottom > 0
              ? edge.viewInsets.bottom
              : edge.padding.bottom) -
          8;
      final above = over >= under;
      return Stack(
        children: [
          Positioned(
            left: left,
            width: width,
            bottom: above ? screen.height - at.dy + 8 : null,
            top: above ? null : at.dy + box.size.height + 8,
            child: FloatMenu<T>(
              items,
              maxHeight: (above ? over : under).clamp(88.0, double.infinity),
            ),
          ),
        ],
      );
    },
  );
}

/// The sheet of [showFloatMenu].
class FloatMenu<T> extends StatelessWidget {
  const FloatMenu(this.items, {super.key, this.maxHeight});
  final List<FloatItem<T>> items;

  /// The room it may take; more lines than fit scroll inside it. Six tenths of the screen when
  /// nobody says.
  final double? maxHeight;

  @override
  Widget build(BuildContext context) {
    final ink = FemmeColors.inkC.resolveFrom(context);
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final line = FemmeColors.lineC.resolveFrom(context);
    return Container(
      decoration: softBox(context, radius: 26),
      clipBehavior: Clip.antiAlias,
      padding: const EdgeInsets.symmetric(vertical: 8),
      child: ConstrainedBox(
        constraints: BoxConstraints(
          // its own padding (8 above, 8 below) and its hair line are part of the room
          maxHeight:
              (maxHeight ?? MediaQuery.sizeOf(context).height * 0.6) - 18,
        ),
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              for (final i in items) ...[
                if (i.rule)
                  Padding(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 20,
                      vertical: 6,
                    ),
                    child: SizedBox(height: 1, child: ColoredBox(color: line)),
                  ),
                CupertinoButton(
                  padding: const EdgeInsets.symmetric(horizontal: 20),
                  minimumSize: const Size(44, 48),
                  onPressed: () => Navigator.of(context).pop(i.value),
                  child: Row(
                    children: [
                      if (i.leading != null)
                        SizedBox(width: 30, child: Center(child: i.leading))
                      else if (i.icon != null)
                        SizedBox(
                          width: 30,
                          child: Icon(i.icon, size: 22, color: ink),
                        ),
                      const SizedBox(width: 12),
                      Expanded(
                        child: Text(
                          i.label,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(fontSize: 17, color: ink),
                        ),
                      ),
                      if (i.note != null)
                        Text(
                          i.note!,
                          style: TextStyle(fontSize: 14, color: muted),
                        ),
                      if (i.chosen)
                        Padding(
                          padding: const EdgeInsets.only(left: 8),
                          child: Icon(
                            CupertinoIcons.checkmark,
                            size: 16,
                            color: ink,
                            semanticLabel: 'chosen',
                          ),
                        ),
                    ],
                  ),
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }
}
