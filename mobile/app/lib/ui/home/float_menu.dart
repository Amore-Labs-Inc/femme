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
      return Stack(
        children: [
          Positioned(
            left: left,
            width: width,
            // above the button; under it when there is no room above
            bottom: at.dy > screen.height / 3
                ? screen.height - at.dy + 8
                : null,
            top: at.dy > screen.height / 3 ? null : at.dy + box.size.height + 8,
            child: FloatMenu<T>(items),
          ),
        ],
      );
    },
  );
}

/// The sheet of [showFloatMenu].
class FloatMenu<T> extends StatelessWidget {
  const FloatMenu(this.items, {super.key});
  final List<FloatItem<T>> items;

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
          maxHeight: MediaQuery.sizeOf(context).height * 0.6,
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
