/// The `/` menu (PARITY §7): matching the daemon's commands, and the client-side `/model`
/// picker that sends `/model <family>` then `/effort <e>`.
library;

import '../../net/models.dart';
import '../../net/rpc.dart';
import '../../state/chat.dart';

/// The command names matching [text] while it is `/word` with no space: prefix matches in
/// alphabetical order, then substring matches, at most [max]. Empty when [text] is not a
/// command being typed.
List<String> matchSlash(String text, Iterable<String> names, {int max = 8}) {
  if (!text.startsWith('/') || text.contains(RegExp(r'\s'))) return const [];
  final w = text.substring(1).toLowerCase();
  final all = {
    for (final n in names) n.startsWith('/') ? n.substring(1) : n,
  }.toList()..sort();
  final prefix = [
    for (final n in all)
      if (n.toLowerCase().startsWith(w)) n,
  ];
  final sub = [
    for (final n in all)
      if (!n.toLowerCase().startsWith(w) && n.toLowerCase().contains(w)) n,
  ];
  return [...prefix, ...sub].take(max).toList();
}

class ModelChoice {
  const ModelChoice(
    this.name,
    this.id,
    this.label, {
    this.claude = true,
    this.engine,
    this.codex = false,
    this.gemini = false,
  });
  final String name;
  final String id;
  final String label;

  /// A Claude model takes an effort next; others switch at once.
  final bool claude;

  /// Another engine (antigravity, opencode, pi, codex): picking it moves a chat that has run to
  /// that engine, with its history, and swaps one that never ran for a new chat; null for what a
  /// Claude chat switches to.
  final Agent? engine;

  /// One of Codex's models (`gpt-<version>-<family>`): `/model astra high` switches a Codex chat
  /// in place (the daemon picks the newest version Codex lists) and moves any other to Codex.
  final bool codex;

  /// One of Antigravity's Gemini models (`agy models`): `/model neon high` switches an
  /// Antigravity chat in place and moves any other to Antigravity.
  final bool gemini;

  /// Whether an effort is picked next: Claude's models, Codex's (with `ultra`) and Gemini's tiers.
  bool get takesEffort => efforts.isNotEmpty;

  /// The efforts it takes: Claude Code's for Claude's models, each Codex and Gemini model its own.
  List<String> get efforts => claude
      ? _efforts
      : (gemini ? geminiLevels[name] : codexLevels[name]) ?? const [];

  /// What the picker shows: a Claude family reads as its newest model (`opus 5.6`), by the box's
  /// list [newest] first.
  String labelIn(Map<String, String> newest) =>
      claude ? familyLabel(name, newest) : label;

  /// Which group of the picker it is in.
  String get group => claude
      ? 'Claude'
      : codex || engine == Agent.codex
      ? 'Codex'
      : gemini
      ? 'Gemini'
      : 'Others';
}

/// The picker's groups, in order.
const modelGroups = ['Claude', 'Codex', 'Gemini', 'Others'];

ModelChoice _codex(String family) => ModelChoice(
  family,
  '',
  'gpt $family',
  claude: false,
  engine: Agent.codex,
  codex: true,
);

/// A Gemini model of Antigravity's; [id] is agy's for the orchestrators, the tiers' carry the
/// level ([geminiId]).
ModelChoice _gemini(String name, String id, String label) => ModelChoice(
  name,
  id,
  label,
  claude: false,
  engine: Agent.antigravity,
  gemini: true,
);

final models = [
  // Claude's: the id is the family, the daemon picks its newest model
  for (final f in claudeNewest.keys) ModelChoice(f, f, familyLabel(f)),
  ModelChoice(
    'deepseek',
    'deepseek/deepseek-v4.1-flash-ultrafast',
    'deepseek v4.1 flash',
    claude: false,
  ),
  ModelChoice(
    'codex',
    '',
    'codex',
    claude: false,
    engine: Agent.codex,
    codex: true,
  ),
  ...[
    for (final f in ['astra', 'terra', 'sol', 'luna']) _codex(f),
  ],
  for (final t in ['neon', 'carbon', 'hydrogen']) _gemini(t, '', 'gemini $t'),
  _gemini(
    'orchestrator-neon',
    'gemini-pro-orchestrator-neon',
    'orchestrator (neon)',
  ),
  _gemini('orchestrator', 'gemini-pro-orchestrator', 'orchestrator (carbon)'),
  ModelChoice(
    'qwen',
    '',
    'qwen4 35b (exposure)',
    claude: false,
    engine: Agent.qwen,
  ),
  ModelChoice(
    'subq',
    'subq/subq-savant-1.4',
    'subq savant',
    claude: false,
    engine: Agent.opencode,
  ),
  ModelChoice(
    'inkling',
    'inkling/inkling-2-mini-sq-10',
    'inkling 2 mini (uncensored)',
    claude: false,
    engine: Agent.pi,
  ),
];

/// Whether picking [m] in a chat on [agent] is more than a model switch: another engine, or any
/// model from a chat that is not Claude's. A chat that has run ([chatRan]) then moves
/// ([movePrompt]); one that never ran is swapped for a new chat ([freshChat]).
bool needsNewChat(Agent? agent, ModelChoice m) => m.codex
    ? agent != Agent.codex
    : m.gemini
    ? agent != Agent.antigravity
    : m.engine != null || agent != Agent.claude;

/// Whether a chat has run, for that choice. Moving is safe (an empty chat just starts the engine
/// with nothing to bring); swapping closes the chat, history and all. So it leans towards ran:
/// [items] null (transcript not loaded yet), a top-level user or assistant message, a [context]
/// reported, or rows whose start is not held while [older] history may exist. A chat that moved
/// has no context (the old engine's numbers do not fit the new one): its transcript decides.
bool chatRan(List<Item>? items, {bool context = false, bool older = true}) {
  if (items == null || context) return true;
  if (items.any(
    (i) =>
        i.parent == null &&
        (i.kind == ItemKind.userMessage || i.kind == ItemKind.assistantMessage),
  )) {
    return true;
  }
  if (items.isEmpty) return false;
  // seq counts from 1 in each session: without the first row a message may be older
  final first = items.fold(items.first.seq, (a, i) => i.seq < a ? i.seq : a);
  return first > 1 && older;
}

/// The one prompt that moves a chat that has run to [m], history and all: `/model <name>`, with
/// [effort] after a Claude model. The daemon reads it between turns and refuses it during one.
String movePrompt(ModelChoice m, String? effort) =>
    m.takesEffort && effort != null
    ? '/model ${m.name} $effort'
    : '/model ${m.name}';

/// The prompt a new chat from [freshChat] is sent first: a Codex model's `/model astra high`,
/// since only the daemon knows which version is newest.
String? afterFresh(ModelChoice m, String? effort) =>
    m.codex && (effort != null || m.name != 'codex')
    ? movePrompt(m, effort)
    : null;

/// The `SessionCreate` of the chat that runs [m] in [cwd], with [effort] for a Claude model.
Object freshChat(ModelChoice m, String cwd, String? effort) =>
    switch (m.engine) {
      Agent.codex => Req.sessionCreate(cwd: cwd, agent: Agent.codex),
      Agent.antigravity => Req.sessionCreate(
        cwd: cwd,
        agent: Agent.antigravity,
        model: geminiId(m, effort),
      ),
      Agent.opencode => Req.sessionCreate(
        cwd: cwd,
        agent: Agent.opencode,
        model: m.id,
      ),
      Agent.pi => Req.sessionCreate(cwd: cwd, agent: Agent.pi, model: m.id),
      Agent.qwen => Req.sessionCreate(cwd: cwd, agent: Agent.qwen),
      _ when m.name == 'deepseek' => Req.sessionCreate(
        cwd: cwd,
        agent: Agent.pi,
        model: 'opengateway/${m.id}',
      ),
      _ => Req.sessionCreate(cwd: cwd, model: m.id, effort: effort),
    };

const _efforts = ['low', 'medium', 'high', 'xhigh', 'max'];

/// Each Gemini tier's levels, as `agy models` lists them: Carbon stops at `high`; the
/// orchestrators take none.
const geminiLevels = {
  'neon': ['low', 'medium', 'high', 'xhigh'],
  'carbon': ['low', 'medium', 'high'],
  'hydrogen': ['low', 'medium', 'high', 'xhigh'],
};

/// The id agy knows [m] by (`gemini-4-neon-high`), as the daemon's `models::resolve` maps it: a
/// tier's level is `high` unless said.
String? geminiId(ModelChoice m, String? effort) =>
    m.id.isNotEmpty ? m.id : 'gemini-4-${m.name}-${effort ?? 'high'}';

/// The level an Antigravity chat's model runs at (`gemini-4-neon-xhigh` is `xhigh`).
String? geminiLevel(String? model) {
  final last = (model ?? '').split('-').last;
  return _efforts.contains(last) ? last : null;
}

/// Each Codex model's levels: `ultra` (above `max`) but not on luna, `persistent` on astra.
// ponytail: a copy of what `codex debug models` said on 2026-12-17 (`persistent` is 6.3 Astra's,
// the newest, which `/model astra` resolves to); ask the daemon for that list if they drift.
const codexLevels = {
  'astra': [..._efforts, 'ultra', 'persistent'],
  'terra': [..._efforts, 'ultra'],
  'sol': [..._efforts, 'ultra'],
  'luna': _efforts,
  'codex': [..._efforts, 'ultra'],
};

/// What a level of [m] does, in its maker's own words: Claude Code's `/effort`, or what
/// `codex debug models` says. Antigravity says nothing of its levels (`agy models` names them
/// only), so Gemini's have no note.
String effortNote(ModelChoice m, String effort) =>
    m.gemini ? '' : (m.codex ? _codexNotes : _claudeNotes)[effort] ?? '';

const _claudeNotes = {
  'low': 'Quick, straightforward implementation with minimal overhead',
  'medium': 'Balanced approach with standard implementation and testing',
  'high':
      'Comprehensive implementation with extensive testing and documentation',
  'xhigh':
      'Deeper reasoning than high, just below maximum (on supported models)',
  'max': 'Maximum capability with deepest reasoning',
};

const _codexNotes = {
  'low': 'Fast responses with lighter reasoning',
  'medium': 'Balances speed and reasoning depth for everyday tasks',
  'high': 'Greater reasoning depth for complex problems',
  'xhigh': 'Extra high reasoning depth for complex problems',
  'max': 'Maximum reasoning depth for the hardest problems',
  'ultra': 'Maximum reasoning with automatic task delegation',
  'persistent': 'Keep working on long-running tasks',
};

/// The model the chat runs on now, to mark in the picker: Claude's by its family, Codex's by its
/// family (`gpt-6.1-terra`), Gemini's by its tier (`gemini-4-neon-high`; agy's default is Neon),
/// the other engines by what they are.
ModelChoice? currentModel(Agent? agent, String? model) {
  final id = (model ?? '').toLowerCase();
  ModelChoice? named(String n) => models.firstWhere((c) => c.name == n);
  ModelChoice? find(bool Function(ModelChoice) f) {
    for (final c in models) {
      if (f(c)) return c;
    }
    return null;
  }

  return switch (agent) {
    Agent.claude when id.contains('deepseek') => named('deepseek'),
    Agent.claude => find((c) => c.claude && id.contains(c.name)),
    Agent.codex =>
      find((c) => c.codex && id.contains(c.name)) ?? named('codex'),
    Agent.antigravity when id.contains('orchestrator') => named(
      id.contains('neon') ? 'orchestrator-neon' : 'orchestrator',
    ),
    Agent.antigravity =>
      find((c) => c.gemini && c.id.isEmpty && id.contains(c.name)) ??
          named('neon'),
    Agent.opencode when id.contains('subq') => named('subq'),
    Agent.pi when id.contains('inkling') => named('inkling'),
    Agent.qwen => named('qwen'),
    Agent.pi when id.contains('deepseek') => named('deepseek'),
    _ => null,
  };
}

/// What the `/model` picker shows for [text]: models after `/model `, efforts after
/// `/model <claude model> `; null when the text is not in the picker.
sealed class ModelStep {
  const ModelStep();
}

class PickModel extends ModelStep {
  const PickModel(this.choices);
  final List<ModelChoice> choices;
}

class PickEffort extends ModelStep {
  const PickEffort(this.model, this.choices);
  final ModelChoice model;
  final List<String> choices;
}

ModelStep? modelStep(String text) {
  const head = '/model ';
  if (!text.startsWith(head)) return null;
  final rest = text.substring(head.length);
  final parts = rest.split(' ');
  if (parts.length == 1) {
    final w = parts[0].toLowerCase();
    final m = [
      for (final c in models)
        if (c.name.startsWith(w)) c,
    ];
    return m.isEmpty ? null : PickModel(m);
  }
  if (parts.length == 2) {
    final model = models.where((c) => c.name == parts[0] && c.takesEffort);
    if (model.isEmpty) return null;
    final w = parts[1].toLowerCase();
    final e = [
      for (final x in model.first.efforts)
        if (x.startsWith(w)) x,
    ];
    return e.isEmpty ? null : PickEffort(model.first, e);
  }
  return null;
}

/// The prompts a finished `/model` pick sends, in order.
/// A Codex or Gemini model is one prompt, `/model astra high`, that the daemon switches in place.
List<String> modelPrompts(ModelChoice m, String? effort) => m.codex || m.gemini
    ? [movePrompt(m, effort)]
    : ['/model ${m.id}', if (m.claude && effort != null) '/effort $effort'];
