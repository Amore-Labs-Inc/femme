/// The Box tab's data, as plain Dart: the board's JSON (`/api/accounts`, `/api/keys`,
/// `/api/meta`) read the way the desktop's `accounts/model.rs` reads it, and the PR row marks of
/// `desktop/src/prs.rs`. Nothing here throws on odd input: a missing field is an absent one.
library;

import 'dart:convert';

import '../net/rpc.dart';

/// The lowest and highest per-account rotation caps, in percent.
const capMin = 50;
const capMax = 99;

/// What a failed request says on a card; `Unsupported` means the daemon predates the request.
String describeError(Object e) {
  if (e is FemmeError) {
    if (e.code == 'Unsupported') return 'box too old for this';
    return e.msg.isEmpty ? e.code : e.msg;
  }
  return '$e';
}

bool isUnsupported(Object e) => e is FemmeError && e.code == 'Unsupported';

String? _text(Object? m, String key) {
  if (m is! Map) return null;
  final v = m[key];
  return v is String && v.isNotEmpty ? v : null;
}

Map? _obj(Object? m, String key) {
  if (m is! Map) return null;
  final v = m[key];
  return v is Map ? v : null;
}

DateTime? _iso(String? s) => s == null ? null : DateTime.tryParse(s);

/// One usage window (5-hour, 7-day, or a model's own weekly one).
class Usage {
  const Usage(this.pct, this.resetsAt, this.countdown, {this.name});
  final double pct;
  final DateTime? resetsAt;
  final String? countdown;

  /// The model's name for a scoped window (`Fable`).
  final String? name;

  static Usage? fromJson(Object? w, {String? name}) {
    if (w is! Map || w['pct'] is! num) return null;
    return Usage(
      (w['pct'] as num).toDouble(),
      _iso(_text(w, 'resetsAt')),
      _text(w, 'countdown'),
      name: name,
    );
  }

  double get fill => (pct / 100).clamp(0.0, 1.0);

  /// `71% · 2d 5h`: the percentage and the time left to the reset, from [now].
  String text(DateTime now) {
    final p = (pct + 0.5).floor();
    final at = resetsAt;
    final left = at != null ? countdownText(at.difference(now)) : countdown;
    return left == null ? '$p%' : '$p% · $left';
  }
}

/// `2d 5h`, `3h 10m`, `12m`; `0m` once past.
String countdownText(Duration d) {
  if (d.isNegative) return '0m';
  if (d.inDays > 0) return '${d.inDays}d ${d.inHours % 24}h';
  if (d.inHours > 0) return '${d.inHours}h ${d.inMinutes % 60}m';
  return '${d.inMinutes}m';
}

/// `20m ago`, `3h ago`, `2d ago`: rounded as the board's JavaScript does (desktop `clock::ago`).
String agoText(Duration age) {
  final minutes = (age.inSeconds / 60 + 0.5).floor();
  if (minutes < 60) return '${minutes}m ago';
  if (minutes < 1440) return '${(minutes / 60 + 0.5).floor()}h ago';
  return '${(minutes / 1440 + 0.5).floor()}d ago';
}

/// Usage older than this gets a note saying how old it is.
const staleAfter = Duration(minutes: 15);

enum Level { warn, bad }

class Account {
  const Account({
    required this.number,
    required this.title,
    this.active = false,
    this.disabled = false,
    this.fiveHour,
    this.sevenDay,
    this.scoped = const [],
    this.reason,
    this.stale = false,
    this.fetchedAt,
    this.loginEnds,
  });
  final int number;
  final String title;
  final bool active;
  final bool disabled;
  final Usage? fiveHour;
  final Usage? sevenDay;
  final List<Usage> scoped;

  /// Why there is no fresh usage, in words.
  final String? reason;

  /// The windows are the last good ones, not the latest reading.
  final bool stale;

  /// When the windows shown were read.
  final DateTime? fetchedAt;
  final DateTime? loginEnds;

  static Account? fromJson(Object? a) {
    if (a is! Map || a['number'] is! int) return null;
    final number = a['number'] as int;
    final fresh = _obj(a, 'usage');
    final usage = fresh ?? _obj(a, 'lastGoodUsage');
    final scoped = usage?['scoped'];
    return Account(
      number: number,
      title: _text(a, 'alias') ?? _text(a, 'email') ?? 'account $number',
      active: a['active'] == true,
      disabled: a['disabled'] == true,
      fiveHour: Usage.fromJson(usage?['fiveHour']),
      sevenDay: Usage.fromJson(usage?['sevenDay']),
      scoped: [
        if (scoped is List)
          for (final s in scoped)
            ?Usage.fromJson(s, name: _text(s, 'name') ?? 'model'),
      ],
      reason: fresh != null
          ? null
          : _reason(_text(a, 'usageStatus'), _text(a, 'usageError')),
      stale: fresh == null && usage != null,
      fetchedAt: _iso(
        _text(a, fresh != null ? 'usageFetchedAt' : 'lastGoodFetchedAt'),
      ),
      loginEnds: _iso(_text(a, 'loginExpiresAt')),
    );
  }

  static String _reason(String? status, String? error) => switch (status) {
    'token_expired' => 'token expired',
    'relogin_required' => 're-login needed',
    'api_key' => 'api key: no usage quota',
    'keychain_unavailable' => 'keychain unavailable',
    'foreign_credential' => 'foreign credential',
    'no_credentials' => 'no credentials',
    _ => error == null ? 'usage unknown' : 'usage unavailable ($error)',
  };

  /// The small line under the bars, when there is something to say: why there is no reading, or
  /// how old the one shown is (`usage read 20m ago` past 15 minutes). Desktop
  /// `accounts/model.rs` `Account::note`, word for word.
  String? note(DateTime now) {
    final age = fetchedAt == null ? null : agoText(now.difference(fetchedAt!));
    if (fiveHour == null && sevenDay == null) return reason ?? 'usage unknown';
    if (stale) {
      final since = age == null ? null : 'last read $age';
      return [?since, ?reason].join(' · ');
    }
    final at = fetchedAt;
    if (at != null && now.difference(at) > staleAfter) return 'usage read $age';
    return null;
  }

  /// The sign-in line and how loud it is: nothing with more than 10 days left.
  (String, Level)? signIn(DateTime now) {
    final end = loginEnds;
    if (end == null) return null;
    final left = end.difference(now);
    if (left > const Duration(days: 10)) return null;
    if (left.isNegative) return ('sign-in ended', Level.bad);
    final level = left < const Duration(days: 2) ? Level.bad : Level.warn;
    final words = left.inDays >= 2 ? '${left.inDays} d' : '${left.inHours} h';
    return ('sign-in ends in $words', level);
  }
}

/// `GET /api/accounts`: the accounts, or the error cswap gave (null list = not read yet).
({List<Account>? accounts, String? error}) parseAccounts(String body) {
  final Object? v;
  try {
    v = jsonDecode(body);
  } on FormatException catch (e) {
    return (accounts: null, error: 'not JSON: ${e.message}');
  }
  // The route answers `{cswap, aws, login}`; the desktop's fixture nests it under `accounts`.
  final root = v is Map && v['cswap'] == null && v['accounts'] is Map
      ? v['accounts']
      : v;
  if (root is! Map) return (accounts: null, error: 'not an object');
  final c = root['cswap'];
  if (c == null) return (accounts: null, error: null);
  if (c is Map && c['error'] != null) {
    final e = c['error'];
    return (
      accounts: null,
      error: e is String ? e : (_text(e, 'message') ?? 'cswap failed'),
    );
  }
  final list = c is Map ? c['accounts'] : null;
  return (
    accounts: [
      if (list is List)
        for (final a in list) ?Account.fromJson(a),
    ],
    error: null,
  );
}

/// Who the box's AWS CLI runs as (desktop `accounts/model.rs` `Aws`).
class AwsIdentity {
  const AwsIdentity(this.line, {this.detail, this.active = false});

  /// `123456789012 · assumed-role/femme-box/i-0example`, or why there is none.
  final String line;

  /// The full ARN, or the CLI's error, for a second line.
  final String? detail;

  /// The CLI has an identity (the green bar).
  final bool active;
}

/// The `aws` part of a `GET /api/accounts` body.
AwsIdentity parseAws(String body) {
  Object? v;
  try {
    v = jsonDecode(body);
  } on FormatException {
    v = null;
  }
  final root = v is Map && v['cswap'] == null && v['accounts'] is Map
      ? v['accounts']
      : v;
  final a = _obj(root, 'aws');
  if (a == null) return const AwsIdentity('checking');
  final arn = _text(a, 'Arn');
  if (arn == null) {
    return AwsIdentity('no AWS access', detail: _text(a, 'error'));
  }
  return AwsIdentity(
    '${_text(a, 'Account') ?? '?'} · ${arn.split(':').last}',
    detail: arn,
    active: true,
  );
}

class ApiKey {
  const ApiKey(this.name, this.hint, this.account, this.created, this.error);
  final String name;
  final String hint;
  final String account;
  final DateTime? created;
  final String? error;

  static ApiKey? fromJson(Object? k) {
    final name = _text(k, 'name');
    if (name == null) return null;
    final c = (k as Map)['created'];
    return ApiKey(
      name,
      _text(k, 'hint') ?? '',
      _text(k, 'account') ?? 'the box',
      c is int ? DateTime.fromMillisecondsSinceEpoch(c * 1000) : null,
      _text(k, 'error'),
    );
  }
}

/// `GET /api/keys` (and the answers of revoke): a list, or an object holding one as `keys`.
List<ApiKey> parseKeys(String body) {
  final Object? v;
  try {
    v = jsonDecode(body);
  } on FormatException {
    return const [];
  }
  final list = v is Map ? v['keys'] : v;
  return [
    if (list is List)
      for (final k in list) ?ApiKey.fromJson(k),
  ];
}

/// `POST /api/keys`: the secret, shown once.
String? parseNewKeySecret(String body) {
  try {
    return _text(jsonDecode(body), 'key');
  } on FormatException {
    return null;
  }
}

/// `GET /api/meta`: the box's default rotation cap.
int? parseMetaCap(String body) {
  try {
    final v = jsonDecode(body);
    final cap = v is Map ? v['cap'] : null;
    return cap is int ? cap : null;
  } on FormatException {
    return null;
  }
}

/// A key name the board accepts.
bool validKeyName(String s) => RegExp(r'^[a-z0-9-]{1,32}$').hasMatch(s);

/// The mark a PR row carries next to its title.
enum PrBadge { merging, fixing, conflicts, checking }

/// The row's mark for [pr]; none when it merges cleanly.
PrBadge? prBadge(Pr pr) {
  if (pr.merging) return PrBadge.merging;
  if (pr.fixing != null) return PrBadge.fixing;
  return switch (pr.mergeable) {
    false => PrBadge.conflicts,
    null => PrBadge.checking,
    true => null,
  };
}

String prBadgeLabel(PrBadge b) => switch (b) {
  PrBadge.merging => 'merging…',
  PrBadge.fixing => 'fixing…',
  PrBadge.conflicts => 'conflicts',
  PrBadge.checking => 'checking',
};

/// Whether the list is worth reading again soon.
bool prsUnsettled(List<Pr> prs) =>
    prs.any((p) => p.merging || p.fixing != null || p.mergeable == null);

/// A board call's answer, or throws a [FemmeError] for a non-2xx status.
Future<String> boardCall(
  Future<Resp> Function(Object req) req,
  String method,
  String path, {
  Object? body,
}) async {
  final r = (await req(
    Req.boardApi(method, path, body: body == null ? '' : jsonEncode(body)),
  )).boardApi;
  if (r.status < 200 || r.status >= 300) {
    String msg = r.body;
    try {
      final v = jsonDecode(r.body);
      msg = _text(v, 'error') ?? _text(v, 'message') ?? r.body;
    } on FormatException {
      // keep the raw body
    }
    throw FemmeError('Http${r.status}', msg.isEmpty ? 'HTTP ${r.status}' : msg);
  }
  return r.body;
}

// ---- Codex accounts ----------------------------------------------------------------------------

/// The per-account cap a daemon that set none falls back to (the board's `CAP_DEFAULT`).
const codexCapDefault = 95;

/// A cap the user may set (50..99) or null for the default; anything else is refused.
bool validCodexCap(int? v) => v == null || (v >= capMin && v <= capMax);

/// Both caps of one account, as the user set them.
bool validCodexCaps((int?, int?) v) =>
    validCodexCap(v.$1) && validCodexCap(v.$2);

/// A percentage kept in 0..100; NaN reads as 0 so a bar never breaks the layout.
double clampPercent(num p) => p.isNaN ? 0 : p.clamp(0, 100).toDouble();

/// The window label as the bars draw it: `5h` → `5 h`, `7d` → `7 d`.
String codexWindowLabel(String label) =>
    label.replaceAllMapped(RegExp(r'^(\d+)([a-z])$'), (m) => '${m[1]} ${m[2]}');

/// Where a Codex sign-in stands: `waiting` until the board says done or failed (an unknown word
/// counts as waiting, so nothing is shown as finished by mistake).
enum CodexLoginState { waiting, done, failed }

CodexLoginState codexLoginState(String? s) => switch (s) {
  'done' => CodexLoginState.done,
  'failed' => CodexLoginState.failed,
  _ => CodexLoginState.waiting,
};

/// The device sign-in in progress: where to open, the one-time code, and how it is going.
class CodexLogin {
  const CodexLogin({
    this.url,
    this.code,
    this.state = CodexLoginState.waiting,
    this.message = '',
  });
  final String? url;

  /// The code the sign-in page asks for. Shown in the app only, never logged.
  final String? code;
  final CodexLoginState state;
  final String message;
}

/// One usage window of a Codex account (`5h` or `7d`), as the board reads it.
Usage? _codexWindow(Object? windows, String label) {
  if (windows is! List) return null;
  for (final w in windows) {
    if (w is! Map || w['label'] != label) continue;
    final pct = w['used_percent'];
    if (pct is! num) return null;
    final at = w['resets_at'];
    return Usage(
      clampPercent(pct),
      at is int ? DateTime.fromMillisecondsSinceEpoch(at * 1000) : null,
      null,
    );
  }
  return null;
}

int? _codexCapIn(Object? v) => v is int && validCodexCap(v) ? v : null;

/// One Codex account row of `codex.accounts`.
class CodexAccount {
  const CodexAccount({
    required this.number,
    this.email,
    this.plan,
    this.active = false,
    this.disabled = false,
    this.signedIn = false,
    this.problem,
    this.fiveHour,
    this.sevenDay,
    this.usageAt,
    this.caps = (codexCapDefault, codexCapDefault),
    this.capSet = (null, null),
    this.limited = false,
  });
  final int number;
  final String? email;
  final String? plan;
  final bool active;
  final bool disabled;

  /// The tokens still work; false shows red with [problem] (`sign in again`).
  final bool signedIn;
  final String? problem;
  final Usage? fiveHour;
  final Usage? sevenDay;

  /// When the windows were read.
  final DateTime? usageAt;

  /// The effective caps (five hour, weekly), the default where none was set.
  final (int, int) caps;

  /// What the user set; null is the default.
  final (int?, int?) capSet;
  final bool limited;

  /// The title line: the email, or a numbered placeholder.
  String get title => email ?? 'account $number';

  static CodexAccount? fromJson(Object? a) {
    if (a is! Map || a['number'] is! int) return null;
    final caps = _obj(a, 'caps');
    final set = _obj(a, 'cap_set');
    final usage = _obj(a, 'usage');
    final at = a['usage_at'];
    final windows = usage?['windows'];
    return CodexAccount(
      number: a['number'] as int,
      email: _text(a, 'email'),
      plan: _text(a, 'plan'),
      active: a['active'] == true,
      disabled: a['disabled'] == true,
      signedIn: a['signed_in'] == true,
      problem: _text(a, 'problem'),
      fiveHour: _codexWindow(windows, '5h'),
      sevenDay: _codexWindow(windows, '7d'),
      usageAt: at is int
          ? DateTime.fromMillisecondsSinceEpoch(at * 1000)
          : null,
      caps: (
        _codexCapIn(caps?['five_hour']) ?? codexCapDefault,
        _codexCapIn(caps?['weekly']) ?? codexCapDefault,
      ),
      capSet: (_codexCapIn(set?['five_hour']), _codexCapIn(set?['weekly'])),
      limited: a['limited'] == true,
    );
  }

  /// The line under the bars: why the account is not usable, or what is holding it back.
  (String, Level)? get note {
    if (!signedIn) return (problem ?? 'sign in again', Level.bad);
    final p = problem;
    if (p != null) return (p, Level.warn);
    return null;
  }

  /// `usage read 20m ago` past 15 minutes, `usage unknown` with no windows; null when fresh.
  String? usageNote(DateTime now) {
    if (fiveHour == null && sevenDay == null) return 'usage unknown';
    final at = usageAt;
    if (at == null || now.difference(at) <= staleAfter) return null;
    return 'usage read ${agoText(now.difference(at))}';
  }
}

/// The `codex` key of `GET /api/accounts` (and of every Codex action's answer): the accounts,
/// the one in use, the rotation switch and the sign-in in progress. Null when the key is missing
/// (a daemon that predates Codex accounts: no card).
class CodexState {
  const CodexState({
    this.accounts = const [],
    this.active,
    this.rotate = false,
    this.login,
  });
  final List<CodexAccount> accounts;
  final int? active;
  final bool rotate;
  final CodexLogin? login;

  static CodexState? fromBody(String body) {
    final Object? v;
    try {
      v = jsonDecode(body);
    } on FormatException {
      return null;
    }
    final c = _obj(v, 'codex') ?? _obj(_obj(v, 'accounts'), 'codex');
    if (c == null) return null;
    final list = c['accounts'];
    final login = _obj(c, 'login');
    return CodexState(
      accounts: [
        if (list is List)
          for (final a in list) ?CodexAccount.fromJson(a),
      ],
      active: c['active'] is int ? c['active'] as int : null,
      rotate: c['rotate'] == true,
      login: login == null
          ? null
          : CodexLogin(
              url: _text(login, 'url'),
              code: _text(login, 'code'),
              state: codexLoginState(_text(login, 'state')),
              message: _text(login, 'message') ?? '',
            ),
    );
  }
}
