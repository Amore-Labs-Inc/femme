/// The box's throughput leaderboard (`GET /api/throughput/<days>` over `Req::BoardApi`): how fast
/// each model wrote in FEMME's own chats, and Exposure Inference's servers, with the text the
/// Throughput page shows for them. Parsing never throws on a missing field; only a body that is
/// not a JSON object is a [FormatException]. A box from before the count per model call sends no
/// `calls`, `few`, `estimated` or `effective`: its rows are ranked and drawn as they always were.
library;

import 'dart:convert';

import 'package:intl/intl.dart';

import '../net/rpc.dart';
import 'box.dart';

/// The periods the page offers, in days (0 = all time), with their labels.
const throughputPeriods = [(1, '1d'), (7, '7d'), (30, '30d'), (0, 'all')];

/// The route for a period.
String throughputPath(int days) => '/api/throughput/$days';

/// A median and its 90th percentile.
class Spread {
  const Spread(this.median, this.p90);
  final double median;
  final double? p90;
}

/// Tokens a model read and wrote.
class TokenCounts {
  const TokenCounts({
    this.input = 0,
    this.output = 0,
    this.cacheRead = 0,
    this.cacheWrite = 0,
  });
  final int input;
  final int output;
  final int cacheRead;
  final int cacheWrite;
}

/// One model's row.
class ModelSpeed {
  const ModelSpeed({
    required this.engine,
    required this.model,
    required this.label,
    this.turns = 0,
    this.calls,
    this.timed,
    this.few = false,
    this.estimated = false,
    this.tokS,
    this.effective,
    this.ttftMs,
    this.wallMs = 0,
    this.modelMs = 0,
    this.toolMs = 0,
    this.tokens = const TokenCounts(),
    this.costUsd,
  });

  /// `claude`, `codex`, `pi`, `antigravity`, `opencode`, `qwen`.
  final String engine;

  /// As the engine names it; `?` when unknown.
  final String model;
  final String label;
  final int turns;

  /// Model calls in the period; null from a box that counted per turn.
  final int? calls;

  /// The model calls [tokS] rests on.
  final int? timed;

  /// Too few timed calls for a speed: not ranked, no bar.
  final bool few;

  /// [tokS] and [ttftMs] were worked out from the CLI's transcripts, which do not say when the
  /// first token came.
  final bool estimated;

  /// Output tokens a second while the model writes, first token to last: a median over model
  /// calls (over turns from an older box). Null when nothing could be measured.
  final Spread? tokS;

  /// Output tokens a second from the request on, the wait for the first token included.
  final Spread? effective;

  /// Request to first token; null when unknown.
  final Spread? ttftMs;
  final int wallMs;
  final int modelMs;
  final int toolMs;
  final TokenCounts tokens;

  /// Only for pay-per-use models.
  final double? costUsd;

  String get key => '$engine/$model';

  /// The speed the bar shows; null with too few samples.
  double? get median => few ? null : tokS?.median;

  /// `≈` before a number that was worked out, not measured.
  String get _about => estimated ? '≈' : '';
}

/// One Exposure Inference server.
class ExposureServer {
  const ExposureServer({
    required this.backend,
    this.model = '',
    this.requests = 0,
    this.errors = 0,
    this.tps,
    this.ms,
    this.tokensIn = 0,
    this.tokensOut = 0,
    this.tokensCached = 0,
  });
  final String backend;
  final String model;
  final int requests;
  final int errors;
  final Spread? tps;
  final Spread? ms;
  final int tokensIn;
  final int tokensOut;
  final int tokensCached;
}

/// Exposure Inference's own numbers.
class ExposureStats {
  const ExposureStats({this.requests = 0, this.servers = const []});
  final int requests;

  /// Fastest first, in the daemon's order.
  final List<ExposureServer> servers;
}

/// The whole answer.
class Throughput {
  const Throughput({
    this.days = 7,
    this.updatedAt,
    this.models = const [],
    this.exposure,
    this.errors = const [],
  });
  final int days;
  final DateTime? updatedAt;

  /// Fastest first, in the daemon's order; those with too few samples last.
  final List<ModelSpeed> models;

  /// Null when unknown.
  final ExposureStats? exposure;

  /// The sources that failed, e.g. `exposure: HTTP 404`.
  final List<String> errors;
}

String _str(Map m, String key) {
  final v = m[key];
  return v is String ? v : '';
}

int _int(Map m, String key) {
  final v = m[key];
  return v is num ? v.round() : 0;
}

int? _intOrNull(Object? v) => v is num ? v.round() : null;

double? _dbl(Object? v) => v is num ? v.toDouble() : null;

Spread? _spread(Object? v) {
  if (v is! Map) return null;
  final m = _dbl(v['median']);
  return m == null ? null : Spread(m, _dbl(v['p90']));
}

ModelSpeed? _model(Object? v) {
  if (v is! Map) return null;
  final engine = _str(v, 'engine');
  final model = _str(v, 'model');
  if (engine.isEmpty && model.isEmpty) return null;
  final label = _str(v, 'label');
  final t = v['tokens'];
  return ModelSpeed(
    engine: engine,
    model: model.isEmpty ? '?' : model,
    label: label.isNotEmpty ? label : (model.isEmpty ? '?' : model),
    turns: _int(v, 'turns'),
    calls: _intOrNull(v['calls']),
    timed: _intOrNull(v['timed']),
    few: v['few'] == true,
    estimated: v['estimated'] == true,
    tokS: _spread(v['tok_s']),
    effective: _spread(v['effective']),
    ttftMs: _spread(v['ttft_ms']),
    wallMs: _int(v, 'wall_ms'),
    modelMs: _int(v, 'model_ms'),
    toolMs: _int(v, 'tool_ms'),
    tokens: t is Map
        ? TokenCounts(
            input: _int(t, 'input'),
            output: _int(t, 'output'),
            cacheRead: _int(t, 'cache_read'),
            cacheWrite: _int(t, 'cache_write'),
          )
        : const TokenCounts(),
    costUsd: _dbl(v['cost_usd']),
  );
}

ExposureStats? _exposure(Object? v) {
  if (v is! Map) return null;
  return ExposureStats(
    requests: _int(v, 'requests'),
    servers: [
      if (v['servers'] is List)
        for (final s in v['servers'] as List)
          if (s is Map && _str(s, 'backend').isNotEmpty)
            ExposureServer(
              backend: _str(s, 'backend'),
              model: _str(s, 'model'),
              requests: _int(s, 'requests'),
              errors: _int(s, 'errors'),
              tps: _spread(s['tps']),
              ms: _spread(s['ms']),
              tokensIn: _int(s, 'tokens_in'),
              tokensOut: _int(s, 'tokens_out'),
              tokensCached: _int(s, 'tokens_cached'),
            ),
    ],
  );
}

/// The answer. Models with neither engine nor model are dropped.
Throughput parseThroughput(String body) {
  final v = jsonDecode(body);
  if (v is! Map) throw const FormatException('not an object');
  final at = v['updated_at'];
  final errs = v['errors'];
  return Throughput(
    days: v['days'] is num ? (v['days'] as num).round() : 7,
    updatedAt: at is num && at > 0
        ? DateTime.fromMillisecondsSinceEpoch(at.toInt())
        : null,
    models: [
      if (v['models'] is List)
        for (final m in v['models'] as List) ?_model(m),
    ],
    exposure: _exposure(v['exposure']),
    errors: [
      if (errs is List)
        for (final e in errs)
          if (e is String && e.isNotEmpty) e,
    ],
  );
}

String _round(double v) => v >= 10 || v == v.roundToDouble()
    ? v.round().toString()
    : v.toStringAsFixed(1);

/// The speed under a bar: `140 tok/s`, `≈140 tok/s` when it was worked out, `few samples`;
/// `tok/s unknown` when nothing was measured.
String speedText(ModelSpeed m) {
  if (m.few) return 'few samples';
  final v = m.median;
  return v == null ? 'tok/s unknown' : '${m._about}${_round(v)} tok/s';
}

/// `850 ms`, `2.1 s`, `16 s`.
String secondsText(double ms) {
  if (ms < 1000) return '${ms.round()} ms';
  return '${_round(ms / 1000)} s';
}

/// The row's last line: `first token 1.3 s · effective 109 tok/s`; null when neither is known.
String? waitText(ModelSpeed m) {
  final parts = [
    if (m.ttftMs case final t?)
      'first token ${m._about}${secondsText(t.median)}',
    if (m.effective case final e?) 'effective ${_round(e.median)} tok/s',
  ];
  return parts.isEmpty ? null : parts.join(' · ');
}

/// A total duration: `45 s`, `12 min`, `2 h 5 min`.
String durationText(int ms) {
  final s = (ms / 1000).round();
  if (s < 60) return '$s s';
  final m = (s / 60).round();
  if (m < 60) return '$m min';
  final h = m ~/ 60;
  final r = m % 60;
  return r == 0 ? '$h h' : '$h h $r min';
}

/// A token count, short: `120`, `3.2k`, `340k`, `9.0M`.
String countText(int n) {
  if (n < 1000) return '$n';
  if (n < 1000000) {
    final k = n / 1000;
    return k < 10 ? '${k.toStringAsFixed(1)}k' : '${k.round()}k';
  }
  final m = n / 1000000;
  return m < 100 ? '${m.toStringAsFixed(1)}M' : '${m.round()}M';
}

String _whole(int n) => NumberFormat('#,##0', 'en_US').format(n);

/// `1 turn`, `3,445 turns`.
String turnsText(int n) => n == 1 ? '1 turn' : '${_whole(n)} turns';

/// `1 model call`, `15,390 model calls, 12,926 of them timed`.
String callsText(int calls, int? timed) =>
    '${_whole(calls)} model call${calls == 1 ? '' : 's'}'
    '${timed == null ? '' : ', ${_whole(timed)} of them timed'}';

/// What the bars are; null over an older box's rows, whose speed was per turn.
String? legendText(List<ModelSpeed> models) =>
    models.any((m) => m.calls != null)
    ? 'speed while writing, median per model call'
    : null;

/// Each model's rank from 1, in the daemon's order; null for one with too few samples.
List<int?> modelRanks(List<ModelSpeed> models) {
  var rank = 0;
  return [for (final m in models) m.few ? null : ++rank];
}

/// The detail lines a tapped row shows: the slow and fast ends of its numbers, what they rest on,
/// where the time went, the tokens, and why a number is marked or missing.
List<String> modelDetailLines(ModelSpeed m) {
  final t = m.tokens;
  final about = m._about;
  final of = m.calls == null ? 'turns' : 'calls';
  return [
    if (m.tokS?.p90 case final v? when !m.few)
      'fastest 10% of $of: $about${_round(v)} tok/s and up',
    if (m.effective case final e?)
      'effective: ${_round(e.median)} tok/s, waiting included',
    if (m.effective?.p90 case final v?)
      'effective, fastest 10%: ${_round(v)} tok/s and up',
    if (m.ttftMs?.p90 case final v?)
      'slowest 10% of first tokens: $about${secondsText(v)} and up',
    if (m.calls case final c?) callsText(c, m.timed),
    turnsText(m.turns),
    'model ${durationText(m.modelMs)} · tools ${durationText(m.toolMs)} · '
        'total ${durationText(m.wallMs)}',
    'tokens in ${countText(t.input)} · out ${countText(t.output)}',
    'cached tokens read ${countText(t.cacheRead)} · '
        'written ${countText(t.cacheWrite)}',
    if (m.costUsd case final c?) 'cost ${costText(c)}',
    if (m.model != m.label) m.model,
    if (m.few) 'not ranked: fewer than 20 timed calls',
    if (m.estimated) '≈ estimated: the log has no first-token time',
  ];
}

/// `$1.23`, `$1,204`.
String costText(double usd) => usd >= 100
    ? '\$${NumberFormat('#,##0', 'en_US').format(usd.round())}'
    : '\$${usd.toStringAsFixed(2)}';

/// How long a bar is next to the fastest, 0..1.
double speedFraction(double? v, double max) =>
    v == null || max <= 0 ? 0 : (v / max).clamp(0.0, 1.0);

/// The fastest model's median tok/s, 0 when none was measured.
double fastestModel(List<ModelSpeed> models) {
  var max = 0.0;
  for (final m in models) {
    final v = m.median ?? 0;
    if (v > max) max = v;
  }
  return max;
}

/// The fastest server's median tok/s.
double fastestServer(List<ExposureServer> servers) {
  var max = 0.0;
  for (final s in servers) {
    final v = s.tps?.median ?? 0;
    if (v > max) max = v;
  }
  return max;
}

/// A server's first line: `16 requests · 0 errors`.
String serverCountsText(ExposureServer s) =>
    '${s.requests} ${s.requests == 1 ? 'request' : 'requests'} · '
    '${s.errors} ${s.errors == 1 ? 'error' : 'errors'}';

/// `43 tok/s · median 16 s`.
String serverSpeedText(ExposureServer s) => [
  if (s.tps case final t?) '${_round(t.median)} tok/s',
  if (s.ms case final m?) 'median ${secondsText(m.median)}',
].join(' · ');

/// `in 235k · out 3.2k · cached 117k`.
String serverTokensText(ExposureServer s) =>
    'in ${countText(s.tokensIn)} · out ${countText(s.tokensOut)} · '
    'cached ${countText(s.tokensCached)}';

/// The failed sources as one line, or null when none failed.
String? throughputErrorsText(List<String> errors) =>
    errors.isEmpty ? null : "Couldn't read ${errors.join(' · ')}";

/// Whether a failed request means the box's daemon predates the route.
bool throughputUnsupported(Object e) =>
    e is FemmeError && (e.code == 'Unsupported' || e.code == 'Http404');

/// A failed request in words.
String describeThroughputError(Object e) {
  if (throughputUnsupported(e)) {
    return 'Update FEMME on the box to see throughput.';
  }
  if (e is FormatException) return 'bad throughput answer: ${e.message}';
  return describeError(e);
}
