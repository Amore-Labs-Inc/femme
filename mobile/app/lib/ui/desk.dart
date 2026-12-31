// What lies on the pink desk, the same on every screen: the sheet of paper that holds what is
// read, a row of a list, and the menus and questions that come up over a screen. The system's
// own rows, menus and dialogs carry fixed greys that no theme reaches (near black on a dark
// phone), so these stand in for them, with the same names for the same parts.

import 'package:flutter/cupertino.dart';

import 'theme.dart';

const _corner = Radius.circular(22);
const _margin = EdgeInsets.fromLTRB(8, 2, 8, 6);

/// What is read lies on one sheet of paper on the desk, with round corners. The header, the row
/// of places and a chat's message box stay on the desk.
class PaperPanel extends StatelessWidget {
  const PaperPanel({super.key, required this.child});
  final Widget child;

  @override
  Widget build(BuildContext context) => Container(
    margin: _margin,
    clipBehavior: Clip.antiAlias,
    decoration: BoxDecoration(
      color: FemmeColors.paperC.resolveFrom(context),
      borderRadius: const BorderRadius.all(_corner),
    ),
    child: child,
  );
}

/// The body of a page under its header: [child] on the sheet, clear of the phone's edges.
class DeskBody extends StatelessWidget {
  const DeskBody({super.key, this.top = true, required this.child});
  final bool top;
  final Widget child;

  @override
  Widget build(BuildContext context) => SafeArea(
    top: top,
    child: PaperPanel(child: child),
  );
}

/// The sheet of paper of a page that scrolls under a large title: it moves with its [slivers].
class SliverPaper extends StatelessWidget {
  const SliverPaper({super.key, required this.slivers});
  final List<Widget> slivers;

  @override
  Widget build(BuildContext context) => SliverPadding(
    padding: _margin,
    sliver: DecoratedSliver(
      decoration: BoxDecoration(
        color: FemmeColors.paperC.resolveFrom(context),
        borderRadius: const BorderRadius.all(_corner),
      ),
      sliver: SliverMainAxisGroup(
        slivers: [
          const SliverPadding(padding: EdgeInsets.only(top: 8)),
          ...slivers,
          const SliverPadding(padding: EdgeInsets.only(bottom: 16)),
        ],
      ),
    ),
  );
}

/// The one thing to do on a page, as a filled button. While it is off the system keeps the light
/// words on a faint grey, where nobody can read them; here it is the chip's pink with quiet words.
class FillButton extends StatelessWidget {
  const FillButton({
    super.key,
    required this.onPressed,
    this.color,
    required this.child,
  });
  final VoidCallback? onPressed;
  final Color? color;
  final Widget child;

  @override
  Widget build(BuildContext context) => CupertinoButton.filled(
    color: color,
    disabledColor: FemmeColors.panelC.resolveFrom(context),
    onPressed: onPressed,
    child: onPressed != null
        ? child
        : DefaultTextStyle.merge(
            style: TextStyle(color: FemmeColors.mutedC.resolveFrom(context)),
            child: child,
          ),
  );
}

/// A row of a list section. The system's row, with quiet words that can be read on the block it
/// lies in, and the chip's pink while it is pressed.
class ListRow extends StatelessWidget {
  const ListRow({
    super.key,
    required this.title,
    this.subtitle,
    this.additionalInfo,
    this.leading,
    this.trailing,
    this.onTap,
    this.leadingSize = 28,
    this.leadingToTitle = 16,
    this.backgroundColor,
    this.padding,
  });
  final Widget title;
  final Widget? subtitle;
  final Widget? additionalInfo;
  final Widget? leading;
  final Widget? trailing;
  final Function()? onTap;
  final double leadingSize;
  final double leadingToTitle;
  final Color? backgroundColor;

  /// Around what is in it; the system's when null.
  final EdgeInsetsGeometry? padding;

  @override
  Widget build(BuildContext context) {
    final muted = FemmeColors.mutedC.resolveFrom(context);
    Widget? quiet(Widget? w) => w == null
        ? null
        : DefaultTextStyle.merge(
            style: TextStyle(color: muted),
            child: w,
          );
    return CupertinoListTile(
      title: title,
      subtitle: quiet(subtitle),
      // the system's row lets a long value push out of the row; here it takes at most half the
      // screen and goes on in the next line
      additionalInfo: additionalInfo == null
          ? null
          : ConstrainedBox(
              constraints: BoxConstraints(
                maxWidth: MediaQuery.sizeOf(context).width * 0.5,
              ),
              // the system's row holds it to one line, which cut the rest off
              child: DefaultTextStyle.merge(
                maxLines: 3,
                overflow: TextOverflow.ellipsis,
                textAlign: TextAlign.end,
                child: quiet(additionalInfo)!,
              ),
            ),
      leading: leading,
      trailing: trailing,
      onTap: onTap,
      leadingSize: leadingSize,
      leadingToTitle: leadingToTitle,
      padding: padding,
      backgroundColor: backgroundColor,
      backgroundColorActivated: FemmeColors.panelC.resolveFrom(context),
    );
  }
}

/// The mark at the end of a row that leads somewhere.
class RowChevron extends StatelessWidget {
  const RowChevron({super.key});

  @override
  Widget build(BuildContext context) => Icon(
    CupertinoIcons.right_chevron,
    size: CupertinoTheme.of(context).textTheme.textStyle.fontSize,
    color: FemmeColors.mutedC.resolveFrom(context),
  );
}

/// A press that shows: [child] on paper, on the chip's pink while the finger is down.
class _Press extends StatefulWidget {
  const _Press({required this.onPressed, required this.child});
  final VoidCallback? onPressed;
  final Widget child;

  @override
  State<_Press> createState() => _PressState();
}

class _PressState extends State<_Press> {
  bool _down = false;

  void _set(bool down) {
    if (widget.onPressed != null && down != _down) setState(() => _down = down);
  }

  @override
  Widget build(BuildContext context) => Semantics(
    button: true,
    enabled: widget.onPressed != null,
    child: GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTapDown: (_) => _set(true),
      onTapUp: (_) => _set(false),
      onTapCancel: () => _set(false),
      onTap: widget.onPressed,
      child: ColoredBox(
        color: (_down ? FemmeColors.panelC : FemmeColors.paperC).resolveFrom(
          context,
        ),
        child: widget.child,
      ),
    ),
  );
}

TextStyle _label(
  BuildContext context, {
  required double size,
  bool strong = false,
  bool destructive = false,
  bool enabled = true,
}) => CupertinoTheme.of(context).textTheme.textStyle.copyWith(
  fontSize: size,
  fontWeight: strong ? FontWeight.w600 : FontWeight.w400,
  color:
      (!enabled
              ? FemmeColors.mutedC
              : destructive
              ? FemmeColors.badC
              : FemmeColors.inkC)
          .resolveFrom(context),
);

class _Line extends StatelessWidget {
  const _Line({this.upright = false});
  final bool upright;

  @override
  Widget build(BuildContext context) => SizedBox(
    width: upright ? 1 : null,
    height: upright ? null : 1,
    child: ColoredBox(color: FemmeColors.lineC.resolveFrom(context)),
  );
}

/// Actions that come up from the foot (`showCupertinoModalPopup`): [actions] on one sheet of
/// paper, [cancelButton] on its own under it.
class MenuSheet extends StatelessWidget {
  const MenuSheet({
    super.key,
    this.title,
    this.message,
    this.actions = const [],
    this.cancelButton,
  });
  final Widget? title;
  final Widget? message;
  final List<Widget> actions;
  final Widget? cancelButton;

  @override
  Widget build(BuildContext context) {
    final muted = FemmeColors.mutedC.resolveFrom(context);
    Widget paper(Widget child) => ClipRRect(
      borderRadius: BorderRadius.circular(16),
      child: ColoredBox(
        color: FemmeColors.paperC.resolveFrom(context),
        child: child,
      ),
    );
    final head = [
      if (title != null)
        DefaultTextStyle(
          style: _label(context, size: 13, strong: true).copyWith(color: muted),
          textAlign: TextAlign.center,
          child: title!,
        ),
      if (title != null && message != null) const SizedBox(height: 6),
      if (message != null)
        DefaultTextStyle(
          style: _label(context, size: 13).copyWith(color: muted),
          textAlign: TextAlign.center,
          child: message!,
        ),
    ];
    return Semantics(
      namesRoute: true,
      scopesRoute: true,
      explicitChildNodes: true,
      label: 'Menu',
      child: SafeArea(
        minimum: const EdgeInsets.only(bottom: 8),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 8),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Flexible(
                child: paper(
                  SingleChildScrollView(
                    primary: false,
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        if (head.isNotEmpty)
                          Padding(
                            padding: const EdgeInsets.fromLTRB(16, 14, 16, 14),
                            child: Column(children: head),
                          ),
                        for (final (i, a) in actions.indexed) ...[
                          if (i > 0 || head.isNotEmpty) const _Line(),
                          a,
                        ],
                      ],
                    ),
                  ),
                ),
              ),
              if (cancelButton != null) ...[
                const SizedBox(height: 8),
                paper(cancelButton!),
              ],
            ],
          ),
        ),
      ),
    );
  }
}

/// One action of a [MenuSheet].
class MenuAction extends StatelessWidget {
  const MenuAction({
    super.key,
    required this.onPressed,
    this.isDefaultAction = false,
    this.isDestructiveAction = false,
    required this.child,
  });
  final VoidCallback onPressed;
  final bool isDefaultAction;
  final bool isDestructiveAction;
  final Widget child;

  @override
  Widget build(BuildContext context) => _Press(
    onPressed: onPressed,
    child: ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 57),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 12),
        child: Center(
          heightFactor: 1,
          child: DefaultTextStyle(
            style: _label(
              context,
              size: 20,
              strong: isDefaultAction,
              destructive: isDestructiveAction,
            ),
            textAlign: TextAlign.center,
            child: child,
          ),
        ),
      ),
    ),
  );
}

/// A question or a notice in the middle of the screen (`showCupertinoDialog`).
class AskDialog extends StatelessWidget {
  const AskDialog({
    super.key,
    this.title,
    this.content,
    this.actions = const [],
  });
  final Widget? title;
  final Widget? content;
  final List<Widget> actions;

  @override
  Widget build(BuildContext context) {
    // two short answers stand side by side; more, or large text, one under the other
    final large = MediaQuery.textScalerOf(context).scale(17) > 17 * 1.35;
    final beside = actions.length == 2 && !large;
    return AnimatedPadding(
      // over the keyboard, where a dialog asks for a word
      padding:
          MediaQuery.viewInsetsOf(context) +
          const EdgeInsets.symmetric(horizontal: 24, vertical: 24),
      duration: const Duration(milliseconds: 100),
      curve: Curves.decelerate,
      child: MediaQuery.removeViewInsets(
        context: context,
        removeLeft: true,
        removeTop: true,
        removeRight: true,
        removeBottom: true,
        child: Center(
          child: ConstrainedBox(
            constraints: BoxConstraints(maxWidth: large ? 340 : 290),
            child: Semantics(
              namesRoute: true,
              scopesRoute: true,
              explicitChildNodes: true,
              label: 'Alert',
              child: ClipRRect(
                borderRadius: BorderRadius.circular(18),
                child: ColoredBox(
                  color: FemmeColors.paperC.resolveFrom(context),
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      Flexible(
                        child: SingleChildScrollView(
                          primary: false,
                          padding: const EdgeInsets.fromLTRB(16, 20, 16, 18),
                          child: Column(
                            children: [
                              if (title != null)
                                DefaultTextStyle(
                                  style: _label(
                                    context,
                                    size: 17,
                                    strong: true,
                                  ),
                                  textAlign: TextAlign.center,
                                  child: title!,
                                ),
                              if (title != null && content != null)
                                const SizedBox(height: 4),
                              if (content != null)
                                DefaultTextStyle(
                                  style: _label(context, size: 14),
                                  textAlign: TextAlign.center,
                                  child: content!,
                                ),
                            ],
                          ),
                        ),
                      ),
                      if (beside) ...[
                        const _Line(),
                        IntrinsicHeight(
                          child: Row(
                            crossAxisAlignment: CrossAxisAlignment.stretch,
                            children: [
                              Expanded(child: actions[0]),
                              const _Line(upright: true),
                              Expanded(child: actions[1]),
                            ],
                          ),
                        ),
                      ] else
                        for (final a in actions) ...[const _Line(), a],
                    ],
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// One answer of an [AskDialog].
class AskAction extends StatelessWidget {
  const AskAction({
    super.key,
    this.onPressed,
    this.isDefaultAction = false,
    this.isDestructiveAction = false,
    required this.child,
  });
  final VoidCallback? onPressed;
  final bool isDefaultAction;
  final bool isDestructiveAction;
  final Widget child;

  @override
  Widget build(BuildContext context) => _Press(
    onPressed: onPressed,
    child: ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 45),
      child: Padding(
        padding: const EdgeInsets.all(8),
        child: Center(
          heightFactor: 1,
          child: DefaultTextStyle(
            style: _label(
              context,
              size: 17,
              strong: isDefaultAction,
              destructive: isDestructiveAction,
              enabled: onPressed != null,
            ),
            textAlign: TextAlign.center,
            child: child,
          ),
        ),
      ),
    ),
  );
}

/// One action of the menu a long press opens (`CupertinoContextMenu.actions`).
class HoldAction extends StatelessWidget {
  const HoldAction({
    super.key,
    this.onPressed,
    this.isDestructiveAction = false,
    this.trailingIcon,
    required this.child,
  });
  final VoidCallback? onPressed;
  final bool isDestructiveAction;
  final IconData? trailingIcon;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final style = _label(context, size: 16, destructive: isDestructiveAction);
    return _Press(
      onPressed: onPressed,
      child: ConstrainedBox(
        constraints: const BoxConstraints(minHeight: 44),
        child: Padding(
          padding: const EdgeInsets.fromLTRB(16, 8, 14, 8),
          child: Row(
            children: [
              Expanded(
                child: DefaultTextStyle(style: style, child: child),
              ),
              if (trailingIcon != null)
                Icon(trailingIcon, size: 21, color: style.color),
            ],
          ),
        ),
      ),
    );
  }
}
