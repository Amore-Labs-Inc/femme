import 'package:flutter/cupertino.dart';
import 'package:flutter/foundation.dart';

import '../theme.dart';

/// One of the app's four places.
@immutable
class Place {
  const Place(this.label, this.icon, this.chosenIcon);

  /// Spoken, never drawn: the row is icons only.
  final String label;
  final IconData icon;
  final IconData chosenIcon;
}

const places = [
  Place('Home', CupertinoIcons.house, CupertinoIcons.house_fill),
  Place(
    'Chats',
    CupertinoIcons.bubble_left_bubble_right,
    CupertinoIcons.bubble_left_bubble_right_fill,
  ),
  Place('Box', CupertinoIcons.cube_box, CupertinoIcons.cube_box_fill),
  Place(
    'Me',
    CupertinoIcons.person_crop_circle,
    CupertinoIcons.person_crop_circle_fill,
  ),
];

/// The row of the four places under everything: quiet icons, the chosen one on a soft pill. Home
/// carries the count of what waits, Box a red dot while an account's sign-in is red.
///
/// It is a [CupertinoTabBar] only so that [CupertinoTabScaffold] takes it; it draws itself.
class PlacesBar extends CupertinoTabBar {
  PlacesBar({
    super.key,
    super.currentIndex,
    super.onTap,
    this.waiting = 0,
    this.attention,
    Color? paper,
  }) : _paper = paper,
       super(
         height: 56,
         backgroundColor: paper,
         border: null,
         items: [
           for (final p in places)
             BottomNavigationBarItem(icon: Icon(p.icon), label: p.label),
         ],
       );

  final int waiting;
  final ValueListenable<bool>? attention;
  final Color? _paper;

  @override
  PlacesBar copyWith({
    Key? key,
    List<BottomNavigationBarItem>? items,
    Color? backgroundColor,
    Color? activeColor,
    Color? inactiveColor,
    double? iconSize,
    double? height,
    Border? border,
    int? currentIndex,
    ValueChanged<int>? onTap,
  }) => PlacesBar(
    key: key ?? this.key,
    currentIndex: currentIndex ?? this.currentIndex,
    onTap: onTap ?? this.onTap,
    waiting: waiting,
    attention: attention,
    paper: _paper,
  );

  @override
  bool opaque(BuildContext context) => true;

  @override
  Widget build(BuildContext context) {
    final ink = FemmeColors.inkC.resolveFrom(context);
    // the row lies on the desk: quiet marks in the desk's own quiet colour, the place one is at
    // a lit shape
    final muted = FemmeColors.onDeskC.resolveFrom(context);
    final soft = FemmeColors.placeC.resolveFrom(context);
    final bottom = MediaQuery.viewPaddingOf(context).bottom;
    return ColoredBox(
      color: FemmeColors.deskC.resolveFrom(context),
      child: Padding(
        padding: EdgeInsets.only(bottom: bottom),
        child: SizedBox(
          height: 56,
          child: Row(
            mainAxisAlignment: MainAxisAlignment.spaceEvenly,
            children: [
              for (final (i, p) in places.indexed)
                Semantics(
                  button: true,
                  selected: i == currentIndex,
                  label: i == 0 && waiting > 0
                      ? '${p.label}, $waiting waiting'
                      : p.label,
                  excludeSemantics: true,
                  onTap: () => onTap?.call(i),
                  child: GestureDetector(
                    key: ValueKey('place-${p.label}'),
                    behavior: HitTestBehavior.opaque,
                    onTap: () => onTap?.call(i),
                    child: Container(
                      width: 72,
                      height: 46,
                      decoration: BoxDecoration(
                        color: i == currentIndex ? soft : null,
                        borderRadius: BorderRadius.circular(23),
                      ),
                      child: Center(
                        child: _Marked(
                          count: i == 0 ? waiting : 0,
                          dot: i == 2 ? attention : null,
                          child: Icon(
                            i == currentIndex ? p.chosenIcon : p.icon,
                            size: 24,
                            color: i == currentIndex ? ink : muted,
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
            ],
          ),
        ),
      ),
    );
  }
}

/// An icon with a count, or a plain red dot, at its top right.
class _Marked extends StatelessWidget {
  const _Marked({required this.child, this.count = 0, this.dot});
  final Widget child;
  final int count;
  final ValueListenable<bool>? dot;

  @override
  Widget build(BuildContext context) => Stack(
    clipBehavior: Clip.none,
    children: [
      child,
      if (count > 0)
        Positioned(
          right: -11,
          top: -5,
          child: Container(
            constraints: const BoxConstraints(minWidth: 18),
            padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 1),
            decoration: BoxDecoration(
              color: FemmeColors.deepC.resolveFrom(context),
              borderRadius: BorderRadius.circular(9),
            ),
            child: Text(
              count > 99 ? '99+' : '$count',
              textAlign: TextAlign.center,
              style: TextStyle(
                color: FemmeColors.onDeepC.resolveFrom(context),
                fontSize: 12,
                fontWeight: FontWeight.w600,
              ),
            ),
          ),
        ),
      if (dot != null)
        ValueListenableBuilder(
          valueListenable: dot!,
          builder: (context, red, _) => red
              ? Positioned(
                  right: -3,
                  top: -1,
                  child: Container(
                    key: const ValueKey('box-attention'),
                    width: 8,
                    height: 8,
                    // on the desk a red dot is lost in the pink: the desk's own mark colour
                    decoration: BoxDecoration(
                      color: FemmeColors.onDeskC.resolveFrom(context),
                      shape: BoxShape.circle,
                    ),
                  ),
                )
              : const SizedBox.shrink(),
        ),
    ],
  );
}
