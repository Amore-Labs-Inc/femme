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
  });

  final String id;
  final String name;
  final String usedFor;

  /// Signs in in the browser (else with a pasted API key).
  final bool browser;
  final bool signedIn;
  final String? who;
  final ProviderLogin? login;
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
