import 'dart:convert';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/store.dart';
import 'package:femme_mobile/ui/box/codex_accounts.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/desk.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// `GET /api/accounts` with a codex key; [login] is the sign-in in progress, if any.
String _body({
  int? active = 1,
  Map<String, Object?>? login,
  bool codex = true,
}) {
  final unix = DateTime.now().millisecondsSinceEpoch ~/ 1000;
  return jsonEncode({
    'cswap': null,
    if (codex)
      'codex': {
        'active': active,
        'rotate': true,
        'accounts': [
          {
            'number': 1,
            'email': 'first@example.com',
            'plan': 'plus',
            'active': active == 1,
            'disabled': false,
            'signed_in': true,
            'problem': null,
            'usage': {
              'windows': [
                {'label': '5h', 'used_percent': 12, 'resets_at': unix + 3600},
                {'label': '7d', 'used_percent': 40, 'resets_at': unix + 86400},
              ],
            },
            'usage_at': unix,
            'caps': {'five_hour': 95, 'weekly': 95},
            'cap_set': {'five_hour': null, 'weekly': null},
            'limited': false,
          },
          {
            'number': 2,
            'email': 'second@example.com',
            'plan': null,
            'active': active == 2,
            'disabled': false,
            'signed_in': false,
            'problem': 'sign in again',
            'usage': null,
            'usage_at': null,
            'caps': {'five_hour': 80, 'weekly': 95},
            'cap_set': {'five_hour': 80, 'weekly': null},
            'limited': false,
          },
        ],
        'login': login,
      },
  });
}

class _CodexLink extends Link {
  _CodexLink() : super(clientInstance: 1);

  /// What `GET /api/accounts` and every action answer with.
  String body = _body();

  /// Every board call: method, path, body.
  final calls = <(String, String, String)>[];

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
      final m = req['BoardApi'] as Map;
      final path = m['path'] as String;
      calls.add((m['method'] as String, path, m['body'] as String));
      final out = path == '/api/meta' ? '{"cap":80}' : body;
      return Resp('BoardApi', {'status': 200, 'body': out});
    }
    throw StateError('unexpected $req');
  }
}

Future<_CodexLink> _pump(WidgetTester t, {String? body}) async {
  SharedPreferences.setMockInitialValues({});
  final prefs = await Prefs.load();
  final link = _CodexLink();
  if (body != null) link.body = body;
  await t.pumpWidget(
    Femme(
      store: Store(),
      link: link,
      prefs: prefs,
      child: const CupertinoApp(
        home: CupertinoPageScaffold(
          child: SingleChildScrollView(child: CodexAccountsSection()),
        ),
      ),
    ),
  );
  await t.pump();
  await t.pump();
  return link;
}

void main() {
  testWidgets('no codex key: no card', (t) async {
    await _pump(t, body: _body(codex: false));
    expect(find.text('Codex accounts'), findsNothing);
    expect(find.text('Add Codex account'), findsNothing);
  });

  testWidgets('rows: numbered, active, usage bars, a signed-out problem', (
    t,
  ) async {
    await _pump(t);
    expect(find.text('Codex accounts'), findsOneWidget);
    expect(find.text('1. first@example.com'), findsOneWidget);
    expect(find.text('2. second@example.com'), findsOneWidget);
    expect(find.text('in use'), findsOneWidget);
    expect(find.text('sign in again'), findsOneWidget);
    expect(find.text('5 h'), findsOneWidget);
    expect(find.text('7 d'), findsOneWidget);
    expect(find.text('Add Codex account'), findsOneWidget);
    // the active row has no Switch, the other one does
    expect(find.text('Switch'), findsOneWidget);
    expect(find.text('Remove'), findsNWidgets(2));
  });

  testWidgets('switch sends the account and shows its answer', (t) async {
    final link = await _pump(t);
    link.body = _body(active: 2);
    await t.tap(find.text('Switch'));
    await t.pump();
    await t.pump();
    final post = link.calls.where((c) => c.$1 == 'POST').single;
    expect(post.$2, '/api/accounts/codex/switch');
    expect(jsonDecode(post.$3), {'account': 2});
    expect(find.text('in use'), findsOneWidget);
  });

  testWidgets('remove asks first, then deletes by number', (t) async {
    final link = await _pump(t);
    await t.tap(find.text('Remove').last);
    await t.pump();
    await t.tap(find.widgetWithText(AskAction, 'Remove'));
    await t.pump();
    await t.pump();
    final del = link.calls.where((c) => c.$1 == 'DELETE').single;
    expect(del.$2, '/api/accounts/codex/2');
  });

  testWidgets('add shows the link and code, cancel gives it up', (t) async {
    final link = await _pump(t);
    link.body = _body(
      login: {
        'url': 'https://auth.openai.com/codex/device',
        'code': 'WXYZ-98765',
        'state': 'waiting',
        'message': '',
      },
    );
    await t.tap(find.text('Add Codex account'));
    await t.pump();
    await t.pump();
    final post = link.calls.where((c) => c.$1 == 'POST').single;
    expect(post.$2, '/api/accounts/codex/login');
    expect(post.$3, '{}');
    expect(find.text('https://auth.openai.com/codex/device'), findsOneWidget);
    expect(find.text('WXYZ-98765'), findsOneWidget);
    expect(find.text('Open link'), findsOneWidget);
    expect(find.text('Copy code'), findsOneWidget);

    await t.ensureVisible(find.text('Cancel sign-in'));
    await t.tap(find.text('Cancel sign-in'));
    await t.pump();
    await t.pump();
    final del = link.calls.where((c) => c.$1 == 'DELETE').single;
    expect(del.$2, '/api/accounts/codex/login');
    expect(del.$3, isEmpty);
  });

  testWidgets('a failed sign-in shows its message', (t) async {
    await _pump(
      t,
      body: _body(
        login: {
          'url': null,
          'code': null,
          'state': 'failed',
          'message': 'the sign-in timed out',
        },
      ),
    );
    expect(find.text('the sign-in timed out'), findsOneWidget);
    expect(find.text('Cancel sign-in'), findsNothing);
  });
}
