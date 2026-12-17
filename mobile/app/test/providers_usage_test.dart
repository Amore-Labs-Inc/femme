import 'dart:convert';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/providers.dart';
import 'package:femme_mobile/state/store.dart';
import 'package:femme_mobile/ui/box/accounts.dart';
import 'package:femme_mobile/ui/box/providers.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

final _resets5h = DateTime.now().add(const Duration(hours: 2, minutes: 30));

String _body() => jsonEncode({
  'providers': [
    {
      'id': 'codex',
      'name': 'OpenAI (ChatGPT)',
      'used_for': 'codex chats',
      'how': 'browser',
      'signed_in': true,
      'who': 'me@example.com',
      'login': null,
      'usage': {
        'plan': 'plus',
        'windows': [
          {
            'label': '5h',
            'used_percent': 2,
            'window_minutes': 300,
            'resets_at': _resets5h.millisecondsSinceEpoch ~/ 1000,
          },
          {
            'label': '7d',
            'used_percent': 8,
            'window_minutes': 10080,
            'resets_at': null,
          },
        ],
      },
    },
    {
      'id': 'deepseek',
      'name': 'DeepSeek',
      'used_for': 'opencode',
      'how': 'key',
      'signed_in': true,
      'usage': null,
    },
  ],
});

class _BoxLink extends Link {
  _BoxLink() : super(clientInstance: 1);

  @override
  bool get isOnline => true;

  @override
  Future<Resp> req(
    Object req, {
    String? op,
    Duration? timeout,
    bool resend = true,
    bool track = true,
  }) async {
    if (req == Req.caps) return const Resp('Caps', []);
    if (req is Map && req.containsKey('BoardApi')) {
      return Resp('BoardApi', {'status': 200, 'body': _body()});
    }
    throw StateError('unexpected $req');
  }
}

void main() {
  test('the usage windows are read', () {
    final l = parseProviders(_body());
    final u = l[0].usage!;
    expect(u.plan, 'plus');
    expect(u.windows.map((w) => w.$1), ['5 h', '7 d']);
    expect(u.windows[0].$2.pct, 2);
    expect(
      u.windows[0].$2.resetsAt!.millisecondsSinceEpoch ~/ 1000,
      _resets5h.millisecondsSinceEpoch ~/ 1000,
    );
    expect(u.windows[1].$2.resetsAt, isNull);
    expect(l[1].usage, isNull);
  });

  test('odd usage never throws; bad windows are dropped', () {
    expect(parseProviderUsage(null), isNull);
    expect(parseProviderUsage('x'), isNull);
    expect(parseProviderUsage([1]), isNull);
    final u = parseProviderUsage({
      'plan': 3,
      'windows': [
        'x',
        {'label': '5h'},
        {'used_percent': 5},
        {'label': '', 'used_percent': 5},
        {'label': '3h', 'used_percent': '5'},
        {'label': '90m', 'used_percent': 140.5, 'resets_at': 'soon'},
        {'label': '2d', 'used_percent': 1, 'resets_at': 1e30},
        {'label': 'weekly', 'used_percent': 1},
      ],
    })!;
    expect(u.plan, isNull);
    expect(u.windows.map((w) => w.$1), ['90 m', '2 d', 'weekly']);
    expect(u.windows[0].$2.fill, 1.0);
    expect(u.windows[0].$2.resetsAt, isNull);
    expect(u.windows[1].$2.resetsAt, isNull);
    expect(parseProviderUsage({'windows': 'no'})!.windows, isEmpty);
  });

  test('labels are spaced like Claude\'s', () {
    expect(usageLabel('5h'), '5 h');
    expect(usageLabel('7d'), '7 d');
    expect(usageLabel('90m'), '90 m');
    expect(usageLabel('5 h'), '5 h');
    expect(usageLabel('weekly'), 'weekly');
  });

  testWidgets('Codex shows its bars under the status line', (t) async {
    SharedPreferences.setMockInitialValues({});
    final prefs = await Prefs.load();
    await t.pumpWidget(
      Femme(
        store: Store(),
        link: _BoxLink(),
        prefs: prefs,
        child: const CupertinoApp(
          home: CupertinoPageScaffold(
            child: SingleChildScrollView(child: ProvidersSection()),
          ),
        ),
      ),
    );
    await t.pump();
    await t.pump();
    expect(find.text('OpenAI (ChatGPT)'), findsOneWidget);
    expect(find.byType(UsageBar), findsNWidgets(2));
    expect(find.byType(UsageTrack), findsNWidgets(2));
    expect(find.text('5 h'), findsOneWidget);
    expect(find.text('7 d'), findsOneWidget);
    expect(find.textContaining(RegExp(r'^2% · 2h (29|30)m$')), findsOneWidget);
    expect(find.text('8%'), findsOneWidget);
    expect(
      find.textContaining(
        'signed in as me@example.com · plus plan',
        findRichText: true,
      ),
      findsOneWidget,
    );
    await t.pumpWidget(const SizedBox());
  });
}
