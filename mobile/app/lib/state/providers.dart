import 'dart:convert';

import '../net/rpc.dart';
import 'box.dart';

/// A browser sign-in started from the Box tab (`login` in `GET /api/providers`).
class ProviderLogin {
  const ProviderLogin({
    required this.url,
    this.code,
    required this.state,
    this.message = '',
  });

  final String url;

  /// The code to enter on the page (Codex); null when the page gives one back (Antigravity).
  final String? code;

  /// `waiting`, `done` or `failed`.
  final String state;
  final String message;

  bool get waiting => state == 'waiting';
  bool get failed => state == 'failed';
}

/// One model provider the box's chats run on, as `GET /api/providers` lists it
/// (`crates/femmed/src/providers.rs`).
class Provider {
  const Provider({
    required this.id,
    required this.name,
    this.usedFor = '',
    required this.browser,
    required this.signedIn,
    this.who,
    this.login,
    this.usage,
  });

  final String id;
  final String name;
  final String usedFor;

  /// Signs in in the browser (else with a pasted API key).
  final bool browser;
  final bool signedIn;
  final String? who;
  final ProviderLogin? login;

  /// The plan's usage windows (Codex); null when signed out or the read failed.
  final ProviderUsage? usage;
}

/// A provider's usage (`usage` in `GET /api/providers`): its plan and the rate-limit windows,
/// each drawn as a Claude account's bar is.
class ProviderUsage {
  const ProviderUsage({this.plan, this.windows = const []});

  /// `plus`, `pro`…; null when the daemon does not know it.
  final String? plan;

  /// The label as the phone shows it (`5 h`) and the window's use.
  final List<(String, Usage)> windows;
}

/// `5h` → `5 h`, `90m` → `90 m`, as the Claude bars are labelled; anything else as it is.
String usageLabel(String raw) {
  final m = RegExp(r'^(\d+)\s*([a-z]+)$').firstMatch(raw.trim());
  return m == null ? raw.trim() : '${m[1]} ${m[2]}';
}

/// The `usage` object, or null when it is absent or not an object. A window missing its label
/// or its percentage is dropped; never throws.
ProviderUsage? parseProviderUsage(Object? u) {
  if (u is! Map) return null;
  final windows = <(String, Usage)>[];
  final list = u['windows'];
  if (list is List) {
    for (final w in list.whereType<Map>()) {
      final label = w['label'];
      final pct = w['used_percent'];
      if (label is! String || label.trim().isEmpty || pct is! num) continue;
      final at = w['resets_at'];
      final resets = at is num && at.isFinite && at.abs() < 8.64e12
          ? DateTime.fromMillisecondsSinceEpoch((at * 1000).round())
          : null;
      windows.add((usageLabel(label), Usage(pct.toDouble(), resets, null)));
    }
  }
  final plan = u['plan'];
  return ProviderUsage(
    plan: plan is String && plan.trim().isNotEmpty ? plan.trim() : null,
    windows: windows,
  );
}

/// The daemon's `GET /api/providers` answer. Throws [FormatException] on anything else.
List<Provider> parseProviders(String body) {
  final v = jsonDecode(body);
  final list = v is Map ? v['providers'] : null;
  if (list is! List) throw const FormatException('no providers in the answer');
  String s(Object? x) => x is String ? x : '';
  return [
    for (final p in list.whereType<Map>())
      Provider(
        id: s(p['id']),
        name: s(p['name']),
        usedFor: s(p['used_for']),
        browser: p['how'] == 'browser',
        signedIn: p['signed_in'] == true,
        who: p['who'] is String ? p['who'] as String : null,
        login: p['login'] is Map
            ? ProviderLogin(
                url: s(p['login']['url']),
                code: p['login']['code'] is String
                    ? p['login']['code'] as String
                    : null,
                state: s(p['login']['state']),
                message: s(p['login']['message']),
              )
            : null,
        usage: parseProviderUsage(p['usage']),
      ),
  ];
}

/// What a provider's status line says.
String providerStatus(Provider p) => switch ((p.signedIn, p.who, p.browser)) {
  (true, final String w, _) => 'signed in as $w',
  (true, null, true) => 'signed in',
  (true, null, false) => 'key set',
  (false, _, true) => 'not signed in',
  (false, _, false) => 'no key',
};

/// Whether a sign-in is waiting, so the list is read every 3 s.
bool providersWaiting(List<Provider> list) =>
    list.any((p) => p.login?.waiting ?? false);

/// A providers error in words; a daemon without the routes answers 404.
String describeProvidersError(Object e) {
  if (e is FemmeError && (e.code == 'Http404' || e.code == 'Unsupported')) {
    return 'the box is too old for model providers';
  }
  if (e is FormatException) return 'bad providers list: ${e.message}';
  return describeError(e);
}
