import 'package:flutter/cupertino.dart';

import '../../state/apps.dart';
import '../theme.dart';

Color appLevelColor(AppLevel l) => switch (l) {
  AppLevel.ok => FemmeColors.work,
  AppLevel.bad => FemmeColors.bad,
  AppLevel.idle => FemmeColors.done,
  AppLevel.busy => FemmeColors.pause,
  AppLevel.unknown => FemmeColors.done,
};

/// An app's 8 pt dot: filled when it runs, fails or deploys; a ring when it is stopped or the
/// box does not know. Always next to the status in words, so it says nothing to VoiceOver.
class AppDot extends StatelessWidget {
  const AppDot(this.level, {super.key});
  final AppLevel level;

  @override
  Widget build(BuildContext context) {
    final c = appLevelColor(level);
    final ring = level == AppLevel.idle || level == AppLevel.unknown;
    return ExcludeSemantics(
      child: Container(
        width: 8,
        height: 8,
        decoration: BoxDecoration(
          color: ring ? null : c,
          shape: BoxShape.circle,
          border: Border.all(
            color: ring ? c : Color.lerp(c, const Color(0xFF000000), .25)!,
            width: ring ? 1.5 : .5,
          ),
        ),
      ),
    );
  }
}
