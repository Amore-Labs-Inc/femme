import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/models.dart' hide Row;
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/store.dart';
import 'package:femme_mobile/ui/chat/strips.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/session_info.dart';
import 'package:femme_mobile/ui/theme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'fixtures.dart';

/// The checker's words when only the goal's own limit ended it (Claude Code 2.1.354).
const said = 'The 2-turn limit was reached, so the goal stops.';

/// What the goal's strip and the session sheet say for each state the daemon sends.
const cases = [
  ('Active', null, '◎ goal · tests pass · working', 'working'),
  ('NotMet', '2 failing', '◎ goal · tests pass · not met yet', 'not met yet'),
  ('Met', 'all green', '✓ tests pass · achieved', 'achieved'),
  (
    'Met',
    '${Goal.stopped}$said',
    '◎ goal · tests pass · stopped at its limit, not met',
    'stopped at its limit, not met',
  ),
];

void main() {
  for (final (state, reason, strip, words) in cases) {
    final goal = {'condition': 'tests pass', 'state': state, 'reason': reason};

    testWidgets('goal strip: $words', (tester) async {
      await tester.pumpWidget(
        CupertinoApp(
          theme: femmeTheme(Brightness.light),
          home: GoalStrip(Goal.fromJson(goal)),
        ),
      );
      expect(find.text(strip), findsOneWidget);
    });

    testWidgets('session sheet: $words', (tester) async {
      SharedPreferences.setMockInitialValues({});
      final prefs = await Prefs.load();
      final store = Store();
      final link = Link(clientInstance: 1);
      store.sessions[sid] = Session.fromJson({...sessionJson(), 'goal': goal});
      await tester.pumpWidget(
        Femme(
          store: store,
          link: link,
          prefs: prefs,
          child: CupertinoApp(
            theme: femmeTheme(Brightness.light),
            home: Builder(
              builder: (c) => CupertinoButton(
                onPressed: () => showSessionInfo(c, sid),
                child: const Text('open'),
              ),
            ),
          ),
        ),
      );
      await tester.tap(find.text('open'));
      await tester.pumpAndSettle();
      await tester.scrollUntilVisible(find.text(words), 200);
      expect(find.text(words), findsOneWidget);
      if (reason != null) {
        // the reason as the checker gave it: the state row already says it stopped
        final shown = reason.startsWith(Goal.stopped) ? said : reason;
        expect(find.text(shown), findsOneWidget);
      }
      link.close();
    });
  }
}
