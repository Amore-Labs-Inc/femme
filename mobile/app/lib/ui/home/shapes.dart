import 'package:flutter/cupertino.dart';

import '../theme.dart';

/// The app's soft shape: paper, a hair line round it, hardly a shadow.
BoxDecoration softBox(
  BuildContext context, {
  double radius = 28,
  bool lifted = true,
  Color? fill,
}) => BoxDecoration(
  color: fill ?? FemmeColors.paperC.resolveFrom(context),
  borderRadius: BorderRadius.circular(radius),
  border: Border.all(color: FemmeColors.lineC.resolveFrom(context)),
  boxShadow: lifted
      ? const [
          BoxShadow(
            color: Color(0x0F000000),
            blurRadius: 16,
            offset: Offset(0, 4),
          ),
        ]
      : null,
);

/// A round button with one icon: 44 across at least, and always with a spoken [label].
class RoundButton extends StatelessWidget {
  const RoundButton({
    super.key,
    required this.icon,
    required this.label,
    required this.onPressed,
    this.size = 44,
    this.filled = false,
    this.plain = false,
  });
  final IconData icon;
  final String label;

  /// Null: there is nothing to do with it now (it shows that).
  final VoidCallback? onPressed;
  final double size;

  /// Ink with the icon in paper: the one thing to do.
  final bool filled;

  /// On the soft grey, without line or shadow (inside another shape).
  final bool plain;

  @override
  Widget build(BuildContext context) {
    final ink = FemmeColors.inkC.resolveFrom(context);
    final paper = FemmeColors.paperC.resolveFrom(context);
    final soft = FemmeColors.panelC.resolveFrom(context);
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final on = onPressed != null;
    return Semantics(
      button: true,
      enabled: on,
      label: label,
      excludeSemantics: true,
      onTap: onPressed,
      child: CupertinoButton(
        padding: EdgeInsets.zero,
        minimumSize: Size.square(size < 44 ? 44 : size),
        onPressed: onPressed,
        child: Container(
          width: size,
          height: size,
          decoration: filled
              ? BoxDecoration(color: on ? ink : soft, shape: BoxShape.circle)
              : plain
              ? BoxDecoration(color: soft, shape: BoxShape.circle)
              : softBox(context, radius: size / 2),
          child: Icon(
            icon,
            size: size * 0.5,
            color: filled ? (on ? paper : muted) : (on ? ink : muted),
          ),
        ),
      ),
    );
  }
}

/// A round word button: an answer, or a choice that is shown (who gets it, which model).
class Pill extends StatelessWidget {
  const Pill(
    this.label, {
    super.key,
    required this.onPressed,
    this.leading,
    this.note,
    this.outlined = false,
    this.chevron = false,
  });
  final String label;

  /// Quiet words after [label] (`Opus` then `medium`).
  final String? note;
  final Widget? leading;
  final VoidCallback? onPressed;

  /// Paper with a hair line (an answer); else the soft grey (a chip).
  final bool outlined;

  /// A small arrow down: a tap opens a choice.
  final bool chevron;

  @override
  Widget build(BuildContext context) {
    final ink = FemmeColors.inkC.resolveFrom(context);
    final muted = FemmeColors.mutedC.resolveFrom(context);
    return CupertinoButton(
      padding: EdgeInsets.zero,
      minimumSize: const Size(44, 44),
      onPressed: onPressed,
      child: Container(
        constraints: const BoxConstraints(minHeight: 40),
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 9),
        decoration: outlined
            ? softBox(context, radius: 22, lifted: false)
            : BoxDecoration(
                color: FemmeColors.panelC.resolveFrom(context),
                borderRadius: BorderRadius.circular(22),
              ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (leading != null) ...[leading!, const SizedBox(width: 8)],
            Flexible(
              child: Text.rich(
                TextSpan(
                  text: label,
                  children: [
                    if (note != null && note!.isNotEmpty)
                      TextSpan(
                        text: '  $note',
                        style: TextStyle(fontSize: 14, color: muted),
                      ),
                  ],
                ),
                // a choice (with its quiet note) is one line; an answer may take two
                maxLines: note == null ? 2 : 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(
                  fontSize: 15,
                  fontWeight: FontWeight.w500,
                  color: onPressed == null ? muted : ink,
                ),
              ),
            ),
            if (chevron) ...[
              const SizedBox(width: 4),
              Icon(CupertinoIcons.chevron_down, size: 12, color: muted),
            ],
          ],
        ),
      ),
    );
  }
}
