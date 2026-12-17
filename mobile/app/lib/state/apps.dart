import 'dart:convert';

import '../net/rpc.dart';

/// What deleting an app from FEMME takes with it (`delete` in `GET /api/apps/<id>`).
class AppDelete {
  const AppDelete({
    required this.sentence,
    this.what = const [],
    this.volumes = false,
  });

  /// What the user has to type, letter for letter, before the delete is sent.
  final String sentence;

  /// What goes away, one thing per line.
  final List<String> what;

  /// The app has data (volumes) the user may delete too.
  final bool volumes;
}

/// One app as `GET /api/apps` lists it; [detailed] ones (`GET /api/apps/<id>`) also carry the
/// notes, the actions the app has and how it is deleted. `docs/apps.md`.
class AppInfo {
  const AppInfo({
    required this.id,
    this.title = '',
    this.org = '',
    this.kind = '',
    this.source = '',
    this.where = '',
    this.name = '',
    this.project = '',
    this.status = '',
    this.inUse = false,
    this.evidence = '',
    this.domains = const [],
    this.created,
    this.lastDeploy,
    this.deployState = '',
    this.envVars = 0,
    this.adminCli = false,
    this.detailed = false,
    this.adminCommand = '',
    this.envNames = const [],
    this.notes = '',
    this.github = '',
    this.image = '',
    this.actions = const [],
    this.delete,
  });

  final String id;
  final String title;

  /// Whose it is (`Exposure`); empty for most apps.
  final String org;
  final String kind;

  /// `dokploy`, `docker`, `systemd`, `aws-ec2` or `femme`.
  final String source;

  /// The host's name, or an AWS region for a machine.
  final String where;

  /// What the host calls it (a Dokploy service, a unit, a container).
  final String name;
  final String project;

  /// `up`, `down`, `stopped`, `error`, `deploying`, `scheduled`, `unreachable` or empty.
  final String status;
  final bool inUse;

  /// Why it counts as in use (`deployed today`).
  final String evidence;
  final List<String> domains;
  final DateTime? created;
  final DateTime? lastDeploy;
  final String deployState;
  final int envVars;

  /// Whether the app has an admin command at all.
  final bool adminCli;

  /// Read from `GET /api/apps/<id>`: the fields below are known.
  final bool detailed;

  /// The admin program (`admin.cli`); empty when the app has none.
  final String adminCommand;
  final List<String> envNames;

  /// The text agents read about this app.
  final String notes;
  final String github;
  final String image;

  /// `deploy`, `redeploy`, `restart`, `stop`, `start`: the ones this app has.
  final List<String> actions;

  /// Null: FEMME cannot delete this app.
  final AppDelete? delete;

  /// Only Dokploy apps have an environment the vault keeps; the route answers 400 for the rest.
  bool get hasEnv => source == 'dokploy';
}

/// `GET /api/apps`: the apps, and what could not be looked at.
class AppsList {
  const AppsList({this.apps = const [], this.problems = const [], this.at});
  final List<AppInfo> apps;

  /// Hosts that could not be reached and the like, as sentences.
  final List<String> problems;

  /// When the box last looked.
  final DateTime? at;
}

String _s(Object? v) => v is String ? v : '';

List<String> _strings(Object? v) => v is List
    ? [
        for (final x in v)
          if (x is String && x.isNotEmpty) x,
      ]
    : const [];

DateTime? _time(Object? v) => v is String ? DateTime.tryParse(v) : null;

AppInfo? _app(Object? v, {required bool detailed}) {
  if (v is! Map) return null;
  final id = _s(v['id']);
  if (id.isEmpty) return null;
  final admin = v['admin'];
  final cli = admin is Map ? _s(admin['cli']) : '';
  final repo = v['repo'];
  final del = v['delete'];
  final sentence = del is Map ? _s(del['sentence']) : '';
  final envVars = v['env_vars'];
  return AppInfo(
    id: id,
    title: _s(v['title']),
    org: _s(v['org']).trim(),
    kind: _s(v['kind']),
    source: _s(v['source']),
    where: _s(v['where']),
    name: _s(v['name']),
    project: _s(v['project']),
    status: _s(v['status']),
    inUse: v['in_use'] == true,
    evidence: _s(v['evidence']),
    domains: _strings(v['domains']),
    created: _time(v['created']),
    lastDeploy: _time(v['last_deploy']),
    deployState: _s(v['deploy_state']),
    envVars: envVars is int ? envVars : 0,
    adminCli: v['admin_cli'] == true,
    detailed: detailed,
    adminCommand: cli == 'none' ? '' : cli,
    envNames: _strings(v['env_names']),
    notes: _s(v['notes']),
    github: repo is Map ? _s(repo['github']) : '',
    image: _s(v['image']),
    actions: _strings(v['actions']),
    // A delete without its sentence cannot be confirmed, so it is not offered.
    delete: del is Map && sentence.isNotEmpty
        ? AppDelete(
            sentence: sentence,
            what: _strings(del['what']),
            volumes: del['volumes'] == true,
          )
        : null,
  );
}

/// `GET /api/apps`. Entries without an id are dropped; throws [FormatException] when the answer
/// has no list.
AppsList parseApps(String body) {
  final v = jsonDecode(body);
  final list = v is Map ? v['apps'] : null;
  if (v is! Map || list is! List) {
    throw const FormatException('no apps in the answer');
  }
  return AppsList(
    apps: [for (final a in list) ?_app(a, detailed: false)],
    problems: _strings(v['problems']),
    at: _time(v['at']),
  );
}

/// `GET` or `PATCH /api/apps/<id>`: one app with its details.
AppInfo parseApp(String body) {
  final a = _app(jsonDecode(body), detailed: true);
  if (a == null) throw const FormatException('no app in the answer');
  return a;
}

/// How an app is doing, for the dot's colour. The word beside it says the same.
enum AppLevel { ok, bad, idle, busy, unknown }

AppLevel appLevel(String status) => switch (status) {
  'up' => AppLevel.ok,
  'down' || 'error' || 'unreachable' => AppLevel.bad,
  'stopped' || 'scheduled' => AppLevel.idle,
  'deploying' => AppLevel.busy,
  _ => AppLevel.unknown,
};

/// The status as the row says it; an app the box knows nothing about reads `unknown`.
String appStatusWord(String status) => status.isEmpty ? 'unknown' : status;

/// The apps in use, and how many of those are down, failing or out of reach.
({int inUse, int bad}) appsCount(List<AppInfo> apps) {
  final used = apps.where((a) => a.inUse);
  return (
    inUse: used.length,
    bad: used.where((a) => appLevel(a.status) == AppLevel.bad).length,
  );
}

/// The Box tab's count: `31`, or `31 · 1▲` when one has a problem.
String appsCountText(List<AppInfo> apps) {
  final c = appsCount(apps);
  return c.bad == 0 ? '${c.inUse}' : '${c.inUse} · ${c.bad}▲';
}

/// The same for VoiceOver: `31 in use, 1 with a problem`.
String appsCountSpoken(List<AppInfo> apps) {
  final c = appsCount(apps);
  return c.bad == 0
      ? '${c.inUse} in use'
      : '${c.inUse} in use, ${c.bad} with a problem';
}

/// A section of the apps list.
class AppGroup {
  const AppGroup(this.title, this.apps);
  final String title;
  final List<AppInfo> apps;
}

/// The section an app is listed under: its organisation when it has one, else where it runs
/// (`darkosxl · Dokploy`, `agentbox · services`, `AWS machines`).
String appGroupTitle(AppInfo a) {
  if (a.org.isNotEmpty) return a.org;
  String at(String what) => a.where.isEmpty ? what : '${a.where} · $what';
  return switch (a.source) {
    'dokploy' => at('Dokploy'),
    'docker' => at('Docker'),
    'systemd' => at('services'),
    'aws-ec2' => 'AWS machines',
    'femme' => 'FEMME',
    '' => a.where.isEmpty ? 'Other' : a.where,
    final s => at(s),
  };
}

/// The list in sections: organisations first, then the places, each in the order the box lists
/// them; the apps of a section keep the box's order too.
List<AppGroup> groupApps(List<AppInfo> apps) {
  final byTitle = <String, List<AppInfo>>{};
  final orgs = <String>[];
  final places = <String>[];
  for (final a in apps) {
    final t = appGroupTitle(a);
    final list = byTitle[t];
    if (list != null) {
      list.add(a);
      continue;
    }
    byTitle[t] = [a];
    (a.org.isNotEmpty ? orgs : places).add(t);
  }
  return [
    for (final t in [...orgs, ...places]) AppGroup(t, byTitle[t]!),
  ];
}

/// `3 min`, `2 h`, `1 d`: how long ago, for `deployed … ago`.
String agoWords(DateTime t, DateTime now) {
  final d = now.difference(t);
  if (d.inMinutes < 1) return 'moments';
  if (d.inHours < 1) return '${d.inMinutes} min';
  if (d.inDays < 1) return '${d.inHours} h';
  return '${d.inDays} d';
}

/// The line under an app's status: `deployed 1 d ago`, `deploying…`, `last deploy failed · 2 h ago`.
/// Null when the box knows of no deploy.
String? deployLine(AppInfo a, DateTime now) {
  final at = a.lastDeploy;
  final when = at == null ? null : '${agoWords(at, now)} ago';
  return switch (a.deployState) {
    'done' || 'idle' || '' => when == null ? null : 'deployed $when',
    'running' || 'deploying' => 'deploying…',
    'error' || 'failed' => ['last deploy failed', ?when].join(' · '),
    final s => ['deploy $s', ?when].join(' · '),
  };
}

// ---- actions ----

String actionLabel(String action) => switch (action) {
  'deploy' => 'Deploy',
  'redeploy' => 'Redeploy',
  'restart' => 'Restart',
  'stop' => 'Stop',
  'start' => 'Start',
  '' => '',
  final a => '${a[0].toUpperCase()}${a.substring(1)}',
};

/// Stopping and deploying ask first.
bool actionConfirms(String action) =>
    action == 'stop' || action == 'deploy' || action == 'redeploy';

/// The question asked before [action] on [app]: its title and what will happen.
({String title, String message}) actionQuestion(AppInfo app, String action) => (
  title: '${actionLabel(action)} ${app.id}?',
  message: switch (action) {
    'stop' => 'It stops answering until it is started again.',
    'deploy' => 'The box builds it and puts the new build live.',
    'redeploy' => 'The box builds it again and puts that build live.',
    _ => 'This runs on the live app.',
  },
);

/// What an action or a delete answered (`{"done": "…"}`); empty when it said nothing.
String parseDone(String body) {
  try {
    final v = jsonDecode(body);
    return v is Map ? _s(v['done']) : '';
  } on FormatException {
    return '';
  }
}

/// Whether what the user typed is the delete sentence. Letter for letter; only the spaces a
/// keyboard leaves around it are forgiven.
bool deleteTyped(String typed, String sentence) =>
    sentence.isNotEmpty && typed.trim() == sentence;

// ---- events and logs ----

/// One line of an app's history (`GET /api/apps/events`).
class AppEvent {
  const AppEvent({
    required this.rev,
    this.ts,
    this.app = '',
    required this.kind,
    this.detail = '',
  });
  final int rev;
  final DateTime? ts;
  final String app;

  /// `deployed`, `deploy_failed`, `down`, `env_changed`, `secret_revealed`, `action`…
  final String kind;
  final String detail;
}

/// The events, newest first. Throws [FormatException] when the answer has no list.
List<AppEvent> parseAppEvents(String body) {
  final v = jsonDecode(body);
  final list = v is Map ? v['events'] : null;
  if (list is! List) throw const FormatException('no events in the answer');
  final out = [
    for (final e in list.whereType<Map>())
      if (_s(e['kind']).isNotEmpty)
        AppEvent(
          rev: e['rev'] is int ? e['rev'] as int : 0,
          ts: _time(e['ts']),
          app: _s(e['app']),
          kind: _s(e['kind']),
          detail: _s(e['detail']),
        ),
  ];
  out.sort((a, b) => b.rev.compareTo(a.rev));
  return out;
}

/// `deploy_failed` → `deploy failed`.
String eventWord(String kind) => kind.replaceAll('_', ' ');

AppLevel eventLevel(String kind) => switch (kind) {
  'up' || 'deployed' || 'created' => AppLevel.ok,
  'down' || 'error' || 'deploy_failed' || 'env_conflict' => AppLevel.bad,
  'stopped' || 'removed' => AppLevel.idle,
  'deploying' => AppLevel.busy,
  _ => AppLevel.unknown,
};

/// `GET /api/apps/<id>/logs`: the text, the box having replaced every secret by its name.
String parseAppLogs(String body) {
  final v = jsonDecode(body);
  final lines = v is Map ? v['lines'] : null;
  if (lines is! String) throw const FormatException('no log in the answer');
  return lines;
}

// ---- environment ----

/// One variable of an app's environment. A secret's [value] is never listed.
class EnvVar {
  const EnvVar({
    required this.name,
    this.secret = false,
    this.len = 0,
    this.value,
    this.state = 'synced',
    this.hasPrev = false,
  });
  final String name;
  final bool secret;
  final int len;

  /// Null for a secret: it is asked for one at a time, after the phone checked who holds it.
  final String? value;

  /// `synced`, `to_push`, `conflict`, `removed`…
  final String state;
  final bool hasPrev;
}

/// `GET /api/apps/<id>/env`.
class AppEnv {
  const AppEnv({this.imported = true, this.vars = const []});

  /// False: the vault has not taken this app's environment in yet.
  final bool imported;
  final List<EnvVar> vars;
}

/// What a masked secret shows.
const secretMask = '••••••••';

AppEnv parseAppEnv(String body) {
  final v = jsonDecode(body);
  final list = v is Map ? v['vars'] : null;
  if (v is! Map || list is! List) {
    throw const FormatException('no variables in the answer');
  }
  return AppEnv(
    imported: v['imported'] != false,
    vars: [
      for (final e in list.whereType<Map>())
        if (_s(e['name']).isNotEmpty)
          EnvVar(
            name: _s(e['name']),
            secret: e['secret'] == true,
            len: e['len'] is int ? e['len'] as int : 0,
            // a secret's value is not kept even if an answer carried one
            value: e['secret'] == true || e['value'] is! String
                ? null
                : e['value'] as String,
            state: _s(e['state']).isEmpty ? 'synced' : _s(e['state']),
            hasPrev: e['has_prev'] == true,
          ),
    ],
  );
}

/// The word shown next to a variable that is not in step: `to push`, `conflict`; null for `synced`.
String? envStateWord(String state) =>
    state == 'synced' || state.isEmpty ? null : state.replaceAll('_', ' ');

int envConflicts(AppEnv env) =>
    env.vars.where((v) => v.state == 'conflict').length;

/// The section header: `76 variables`, `76 variables · conflict: 2`, `… · to push: 1`.
String envHeader(AppEnv env) {
  final n = env.vars.length;
  final conflicts = envConflicts(env);
  final push = env.vars.where((v) => v.state == 'to_push').length;
  return [
    n == 1 ? '1 variable' : '$n variables',
    if (conflicts > 0) 'conflict: $conflicts',
    if (push > 0) 'to push: $push',
  ].join(' · ');
}

/// A name an environment takes.
bool validEnvName(String s) => RegExp(r'^[A-Za-z_][A-Za-z0-9_]*$').hasMatch(s);

/// What a change did to the app (`applied` in the answer of a PUT): a sentence, or null when it
/// was written and the app left as it runs.
String? envApplied(String body) {
  try {
    final v = jsonDecode(body);
    return switch (v is Map ? v['applied'] : null) {
      'restart' => 'Saved: the app restarted with it.',
      'redeploy' => 'Saved: the app is being deployed again with it.',
      _ => null,
    };
  } on FormatException {
    return null;
  }
}

/// The value a reveal answered. Throws a [FormatException] that never quotes the answer: the
/// answer holds the secret.
String parseRevealed(String body) {
  Object? v;
  try {
    v = jsonDecode(body);
  } on FormatException {
    throw const FormatException('the box did not answer with a value');
  }
  final value = v is Map ? v['value'] : null;
  if (value is! String) {
    throw const FormatException('the box did not answer with a value');
  }
  return value;
}

// ---- the key vault ----

/// One key of the vault (`femmed keys`): its name and what it is for. Its value is asked for one
/// at a time, like an app's secret.
class VaultKey {
  const VaultKey({required this.name, this.about = '', this.added});
  final String name;
  final String about;
  final DateTime? added;
}

/// The rows of `Resp::Keys`, by name. Rows without a name are dropped.
List<VaultKey> parseVaultKeys(Object? rows) {
  if (rows is! List) throw const FormatException('no keys in the answer');
  final out = [
    for (final k in rows.whereType<Map>())
      if (_s(k['name']).isNotEmpty)
        VaultKey(
          name: _s(k['name']),
          about: _s(k['about']),
          added: k['added'] is int && (k['added'] as int) > 0
              ? DateTime.fromMillisecondsSinceEpoch(k['added'] as int)
              : null,
        ),
  ];
  out.sort((a, b) => a.name.compareTo(b.name));
  return out;
}

// ---- errors ----

/// Whether [e] is a box that does not know the apps routes: it refuses the path (or its board
/// answers a bare 404).
bool appsTooOld(Object e) {
  if (e is! FemmeError) return false;
  final bare = e.msg == 'HTTP 404' || e.msg.toLowerCase() == 'not found';
  return e.code == 'Unsupported' ||
      (e.code == 'Bad' && e.msg.startsWith('path must be under')) ||
      (e.code == 'Http404' && bare);
}

/// An apps error in words; a box too old for the routes reads as one to update.
String describeAppsError(Object e) {
  if (appsTooOld(e)) return 'the box is too old for apps: update it';
  if (e is FemmeError) return e.msg.isEmpty ? e.code : e.msg;
  if (e is FormatException) return 'bad answer from the box: ${e.message}';
  return '$e';
}

// ---- paths ----

String appPath(String id, [String rest = '']) =>
    '/api/apps/${Uri.encodeComponent(id)}$rest';

String appEnvPath(String id, String name, [String rest = '']) =>
    appPath(id, '/env/${Uri.encodeComponent(name)}$rest');

String vaultRevealPath(String name) =>
    '/api/apps/vault/${Uri.encodeComponent(name)}/reveal';
