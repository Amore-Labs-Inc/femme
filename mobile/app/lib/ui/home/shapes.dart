import 'dart:math' as math;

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
    // the one thing to do is the deep pink, with its own colour on it
    final deep = FemmeColors.deepC.resolveFrom(context);
    final onDeep = FemmeColors.onDeepC.resolveFrom(context);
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
              ? BoxDecoration(color: on ? deep : soft, shape: BoxShape.circle)
              : plain
              ? BoxDecoration(color: soft, shape: BoxShape.circle)
              : softBox(context, radius: size / 2),
          child: Icon(
            icon,
            size: size * 0.5,
            color: filled ? (on ? onDeep : muted) : (on ? ink : muted),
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
    this.shortNote,
    this.outlined = false,
    this.chevron = false,
  });
  final String label;

  /// Quiet words after [label] (`Opus` then `medium`).
  final String? note;

  /// What stands for [note] where there is no room for all of it (the model without its
  /// effort): shown whole too, or not at all.
  final String? shortNote;
  final Widget? leading;
  final VoidCallback? onPressed;

  /// Paper with a hair line (an answer); else the soft grey (a chip).
  final bool outlined;

  /// A small arrow down: a tap opens a choice.
  final bool chevron;

  @override
  Widget build(BuildContext context) {
    final quiet = note;
    if (quiet == null || quiet.isEmpty) return _pill(context, null);
    // The quiet words (model, effort) are shown whole or not at all: cut to `opu…` they say
    // nothing, and they take the room the name needs. Where all of them do not fit, the
    // shorter ones (the model alone) are tried before none.
    return LayoutBuilder(
      builder: (context, box) {
        final base = DefaultTextStyle.of(context).style;
        final scaler = MediaQuery.textScalerOf(context);
        // the pill's own padding, its picture and its small arrow
        final beside = 28 + (leading == null ? 0 : 30) + (chevron ? 16 : 0);
        bool fits(String words) =>
            (TextPainter(
                  text: TextSpan(
                    text: label,
                    style: base.merge(
                      const TextStyle(
                        fontSize: 15,
                        fontWeight: FontWeight.w500,
                      ),
                    ),
                    children: [
                      TextSpan(
                        text: '  $words',
                        style: const TextStyle(fontSize: 14),
                      ),
                    ],
                  ),
                  textDirection: TextDirection.ltr,
                  textScaler: scaler,
                  maxLines: 1,
                )..layout()).width +
                beside <=
            box.maxWidth;
        final short = shortNote;
        return _pill(
          context,
          fits(quiet)
              ? quiet
              : short != null && short.isNotEmpty && fits(short)
              ? short
              : null,
        );
      },
    );
  }

  Widget _pill(BuildContext context, String? note) {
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
                    if (note != null)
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

/// [child] in at most [maxHeight], scrolling in itself past that; while there is more of it below,
/// its lower edge fades into the page, so that a cut edge is not read as the end.
class MoreBelow extends StatefulWidget {
  const MoreBelow({
    super.key,
    required this.maxHeight,
    required this.child,
    this.padding = EdgeInsets.zero,
  });
  final double maxHeight;
  final EdgeInsets padding;
  final Widget child;

  @override
  State<MoreBelow> createState() => _MoreBelowState();
}

class _MoreBelowState extends State<MoreBelow> {
  /// How high the fade is.
  static const _fade = 28.0;

  bool _more = false;

  /// Keeps where it is scrolled to when the fade comes and goes around it.
  final _kept = GlobalKey();

  bool _see(ScrollMetrics m) {
    final more = m.extentAfter > 2;
    if (more != _more && mounted) setState(() => _more = more);
    return false;
  }

  @override
  Widget build(BuildContext context) {
    // told when it is scrolled, and when what is in it grows or shrinks
    final Widget inner = NotificationListener<ScrollMetricsNotification>(
      key: _kept,
      onNotification: (n) => _see(n.metrics),
      child: NotificationListener<ScrollUpdateNotification>(
        onNotification: (n) => _see(n.metrics),
        child: SingleChildScrollView(
          primary: false,
          padding: widget.padding,
          child: widget.child,
        ),
      ),
    );
    return ConstrainedBox(
      constraints: BoxConstraints(maxHeight: widget.maxHeight),
      child: _more
          // what is in it goes, and nothing is painted over it: beside the card is the desk
          ? ShaderMask(
              key: const ValueKey('more-below'),
              blendMode: BlendMode.dstIn,
              shaderCallback: (r) => LinearGradient(
                begin: Alignment.topCenter,
                end: Alignment.bottomCenter,
                colors: const [FemmeColors.paper, Color(0x00000000)],
                stops: [math.max(0, 1 - _fade / r.height), 1],
              ).createShader(r),
              child: inner,
            )
          : inner,
    );
  }
}

/// In the place of send while the files of the message are still on their way: a tap takes the
/// message back.
class SendingButton extends StatelessWidget {
  const SendingButton({super.key, required this.onPressed});
  final VoidCallback onPressed;

  @override
  Widget build(BuildContext context) => Semantics(
    button: true,
    label: 'Sends when the files are up. Tap to take it back',
    excludeSemantics: true,
    onTap: onPressed,
    child: CupertinoButton(
      key: const ValueKey('sending'),
      padding: EdgeInsets.zero,
      minimumSize: const Size.square(44),
      onPressed: onPressed,
      child: Container(
        width: 40,
        height: 40,
        decoration: BoxDecoration(
          color: FemmeColors.panelC.resolveFrom(context),
          shape: BoxShape.circle,
        ),
        child: const CupertinoActivityIndicator(),
      ),
    ),
  );
}
