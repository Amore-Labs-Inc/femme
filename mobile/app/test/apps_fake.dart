import 'dart:convert';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/store.dart';
import 'package:femme_mobile/ui/box/reveal.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'apps_fixture.dart';

/// A box that answers the apps routes from [answers] (`'GET /api/apps'` → status and body) and
/// writes down every call. No real box is asked anything.
class FakeBox extends Link {
  FakeBox() : super(clientInstance: 1);

  final Map<String, (int, String)> answers = {
    'GET /api/apps': (200, appsBody),
    'GET /api/apps?all=1': (200, appsBody),
    'GET /api/apps/shop': (200, appBody),
    'GET /api/apps/shop/env': (200, envBody),
    'GET /api/apps/events?app=shop&last=30': (200, eventsBody),
  };

  /// `METHOD path`, in order.
  final List<String> calls = [];

  /// The body sent with each call, by `METHOD path`.
  final Map<String, Object?> sent = {};

  /// The vault's rows; null: the request is not expected.
  List<Object?>? vault;
  int vaultAsks = 0;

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
    if (req is Map && req['BoardApi'] is Map) {
      final b = req['BoardApi'] as Map;
      final key = '${b['method']} ${b['path']}';
      calls.add(key);
      final body = b['body'] as String;
      sent[key] = body.isEmpty ? null : jsonDecode(body);
      final a = answers[key] ?? (400, '{"error":"the fake has no $key"}');
      return Resp('BoardApi', <String, dynamic>{'status': a.$1, 'body': a.$2});
    }
    if (req is Map && req['Keys'] == 'List' && vault != null) {
      vaultAsks++;
      return Resp('Keys', vault);
    }
    throw StateError('unexpected $req');
  }

  /// The calls that change something.
  List<String> get writes => [
    for (final c in calls)
      if (!c.startsWith('GET ')) c,
  ];
}

/// The phone's check, answered by the test.
class FakeAuth extends DeviceAuth {
  FakeAuth([this.answer]);

  /// Null: it is the owner. See [DeviceAuth.confirm].
  String? answer;
  int asked = 0;

  @override
  Future<String?> confirm(String reason) async {
    asked++;
    return answer;
  }
}

Future<void> pumpBox(WidgetTester t, FakeBox link, Widget home) async {
  SharedPreferences.setMockInitialValues({});
  final prefs = await Prefs.load();
  await t.pumpWidget(
    Femme(
      store: Store(),
      link: link,
      prefs: prefs,
      child: CupertinoApp(home: home),
    ),
  );
  await t.pump();
  await t.pump();
}

/// Lets a route finish its push or pop.
Future<void> settle(WidgetTester t) async {
  await t.pump();
  await t.pump(const Duration(milliseconds: 600));
  await t.pump();
}

/// Takes the page down, so its timers stop.
Future<void> closeBox(WidgetTester t) => t.pumpWidget(const SizedBox());
