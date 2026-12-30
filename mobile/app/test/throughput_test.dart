import 'dart:convert';

import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/throughput.dart';
import 'package:femme_mobile/ui/box/throughput.dart';
import 'package:femme_mobile/ui/theme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';

import 'apps_fake.dart';

const _body = '''
{
  "days": 7,
  "updated_at": 1797780000000,
  "models": [
    {"engine": "claude", "model": "claude-opus-5-5", "label": "opus 5.5", "turns": 120,
     "tok_s": {"median": 31.2, "p90": 55.0}, "ttft_ms": {"median": 2100, "p90": 6000},
     "wall_ms": 7200000, "model_ms": 5400000, "tool_ms": 1800000,
     "tokens": {"input": 120000, "output": 340000, "cache_read": 9000000, "cache_write": 50000},
     "cost_usd": null},
    {"engine": "pi", "model": "deepseek-v4", "label": "deepseek", "turns": 1,
     "tok_s": {"median": 15.6, "p90": null}, "ttft_ms": null,
     "wall_ms": 45000, "model_ms": 40000, "tool_ms": 5000,
     "tokens": {"input": 900, "output": 624}, "cost_usd": 0.4213},
    {"engine": "codex", "model": "?", "label": "", "turns": 3, "tok_s": null},
    {"turns": 9},
    "junk"
  ],
  "exposure": {
    "requests": 16,
    "servers": [
      {"backend": "qwen4-burst-od-use2", "model": "qwen4-35b-a3b", "requests": 16, "errors": 0,
       "tps": {"median": 43.3, "p90": 51.0}, "ms": {"median": 15570, "p90": 40000},
       "tokens_in": 234511, "tokens_out": 3191, "tokens_cached": 116952},
      {"model": "nameless"}
    ]
  },
  "errors": ["exposure: HTTP 404", ""]
}
''';

/// What a box that counts per model call answers.
const _new = '''
{
  "days": 7,
  "models": [
    {"engine": "claude", "model": "claude-opus-5-6", "label": "opus 5.6",
     "turns": 3445, "calls": 15390, "timed": 12926, "few": false, "estimated": false,
     "tok_s": {"median": 139.6, "p90": 175.0}, "effective": {"median": 109.2, "p90": 131.0},
     "ttft_ms": {"median": 1283, "p90": null},
     "wall_ms": 7200000, "model_ms": 5400000, "tool_ms": 1800000,
     "tokens": {"input": 120000, "output": 340000, "cache_read": 9000000, "cache_write": 50000},
     "cost_usd": null},
    {"engine": "codex", "model": "astra-6.3", "label": "astra-6.3",
     "turns": 312, "calls": 2100, "timed": 640, "few": false, "estimated": true,
     "tok_s": {"median": 86.6, "p90": 120.0}, "effective": {"median": 24.1, "p90": null},
     "ttft_ms": {"median": 3900, "p90": 12000}, "tokens": {}, "cost_usd": null},
    {"engine": "codex", "model": "luna-6", "label": "luna-6",
     "turns": 1, "calls": 1, "timed": 0, "few": true, "estimated": false,
     "tok_s": null, "effective": null, "ttft_ms": null, "tokens": {}, "cost_usd": null}
  ],
  "exposure": null,
  "errors": []
}
''';

void main() {
  group('parse', () {
    test('reads every field and drops what has no name', () {
      final t = parseThroughput(_body);
      expect(t.days, 7);
      expect(t.updatedAt, DateTime.fromMillisecondsSinceEpoch(1797780000000));
      expect(t.models.map((m) => m.label), ['opus 5.5', 'deepseek', '?']);
      final o = t.models[0];
      expect(o.engine, 'claude');
      expect(o.model, 'claude-opus-5-5');
      expect(o.key, 'claude/claude-opus-5-5');
      expect(o.turns, 120);
      expect(o.tokS!.median, 31.2);
      expect(o.tokS!.p90, 55.0);
      expect(o.ttftMs!.median, 2100);
      expect(o.wallMs, 7200000);
      expect(o.modelMs, 5400000);
      expect(o.toolMs, 1800000);
      expect(o.tokens.cacheRead, 9000000);
      expect(o.tokens.cacheWrite, 50000);
      expect(o.costUsd, isNull);
      final d = t.models[1];
      expect(d.tokS!.p90, isNull);
      expect(d.ttftMs, isNull);
      expect(d.tokens.cacheRead, 0);
      expect(d.costUsd, 0.4213);
      expect(t.models[2].tokS, isNull);
      final x = t.exposure!;
      expect(x.requests, 16);
      expect(x.servers.map((s) => s.backend), ['qwen4-burst-od-use2']);
      expect(x.servers[0].tps!.median, 43.3);
      expect(x.servers[0].tokensCached, 116952);
      expect(t.errors, ['exposure: HTTP 404']);
    });

    test('an empty object is empty; a non-object is an error', () {
      final t = parseThroughput('{}');
      expect(t.models, isEmpty);
      expect(t.exposure, isNull);
      expect(t.errors, isEmpty);
      expect(t.updatedAt, isNull);
      expect(parseThroughput('{"exposure": null}').exposure, isNull);
      expect(() => parseThroughput('[]'), throwsFormatException);
    });
  });

  group('text', () {
    test('speed, first token and effective speed', () {
      final m = parseThroughput(_new).models;
      expect(speedText(m[0]), '140 tok/s');
      expect(waitText(m[0]), 'first token 1.3 s · effective 109 tok/s');
      expect(speedText(m[1]), '≈87 tok/s');
      expect(waitText(m[1]), 'first token ≈3.9 s · effective 24 tok/s');
      expect(speedText(m[2]), 'few samples');
      expect(waitText(m[2]), isNull);
      expect(modelRanks(m), [1, 2, null]);
      expect(legendText(m), 'speed while writing, median per model call');
    });

    test('an older box: the same words, nothing grey, nothing marked', () {
      final m = parseThroughput(_body).models;
      expect(m.map((m) => m.few || m.estimated), everyElement(isFalse));
      expect(m.map((m) => m.calls), everyElement(isNull));
      expect(speedText(m[0]), '31 tok/s');
      expect(waitText(m[0]), 'first token 2.1 s');
      expect(waitText(m[1]), isNull);
      expect(speedText(m[2]), 'tok/s unknown');
      expect(modelRanks(m), [1, 2, 3]);
      expect(legendText(m), isNull);
    });

    test('durations, counts, cost', () {
      expect(durationText(45000), '45 s');
      expect(durationText(12 * 60000), '12 min');
      expect(durationText(7200000), '2 h');
      expect(durationText(7500000), '2 h 5 min');
      expect(countText(120), '120');
      expect(countText(3191), '3.2k');
      expect(countText(340000), '340k');
      expect(countText(9000000), '9.0M');
      expect(costText(0.4213), r'$0.42');
      expect(costText(1204.4), r'$1,204');
      expect(turnsText(1), '1 turn');
      expect(turnsText(3445), '3,445 turns');
      expect(callsText(1, 0), '1 model call, 0 of them timed');
      expect(callsText(15390, null), '15,390 model calls');
    });

    test('the details of a row', () {
      final m = parseThroughput(_new).models;
      expect(modelDetailLines(m[0]), [
        'fastest 10% of calls: 175 tok/s and up',
        'effective: 109 tok/s, waiting included',
        'effective, fastest 10%: 131 tok/s and up',
        '15,390 model calls, 12,926 of them timed',
        '3,445 turns',
        'model 1 h 30 min · tools 30 min · total 2 h',
        'tokens in 120k · out 340k',
        'cached tokens read 9.0M · written 50k',
        'claude-opus-5-6',
      ]);
      expect(
        modelDetailLines(m[1]),
        containsAll([
          'fastest 10% of calls: ≈120 tok/s and up',
          'slowest 10% of first tokens: ≈12 s and up',
          '≈ estimated: the log has no first-token time',
        ]),
      );
      expect(
        modelDetailLines(m[2]).last,
        'not ranked: fewer than 20 timed calls',
      );
      final old = parseThroughput(_body).models;
      expect(modelDetailLines(old[0]).take(3), [
        'fastest 10% of turns: 55 tok/s and up',
        'slowest 10% of first tokens: 6 s and up',
        '120 turns',
      ]);
      expect(modelDetailLines(old[1]), contains(r'cost $0.42'));
    });

    test('bars scale to the fastest', () {
      final t = parseThroughput(_body);
      final max = fastestModel(t.models);
      expect(max, 31.2);
      expect(speedFraction(t.models[0].tokS?.median, max), 1.0);
      expect(speedFraction(t.models[1].tokS?.median, max), closeTo(0.5, 0.001));
      expect(speedFraction(null, max), 0);
      expect(speedFraction(3, 0), 0);
      expect(fastestModel(const []), 0);
      expect(fastestServer(t.exposure!.servers), 43.3);
    });

    test('a server', () {
      final s = parseThroughput(_body).exposure!.servers[0];
      expect(serverCountsText(s), '16 requests · 0 errors');
      expect(serverSpeedText(s), '43 tok/s · median 16 s');
      expect(serverTokensText(s), 'in 235k · out 3.2k · cached 117k');
      expect(
        serverCountsText(
          const ExposureServer(backend: 'b', requests: 1, errors: 1),
        ),
        '1 request · 1 error',
      );
    });

    test('errors and an old box', () {
      expect(throughputErrorsText(const []), isNull);
      expect(
        throughputErrorsText(['exposure: HTTP 404']),
        "Couldn't read exposure: HTTP 404",
      );
      expect(throughputUnsupported(FemmeError('Http404', 'x')), isTrue);
      expect(throughputUnsupported(FemmeError('Http500', 'x')), isFalse);
      expect(throughputPath(0), '/api/throughput/0');
    });
  });

  group('page', () {
    testWidgets('ranks the models, opens a row, shows Exposure and errors', (
      t,
    ) async {
      final box = FakeBox()..answers['GET /api/throughput/7'] = (200, _body);
      await pumpBox(t, box, const ThroughputScreen());
      expect(box.calls, ['GET /api/throughput/7']);
      expect(find.text('opus 5.5'), findsOneWidget);
      expect(find.text('claude'), findsOneWidget);
      expect(find.text('31 tok/s'), findsOneWidget);
      expect(find.text('first token 2.1 s'), findsOneWidget);
      expect(
        find.text('model 1 h 30 min · tools 30 min · total 2 h'),
        findsNothing,
      );
      await t.tap(find.text('opus 5.5'));
      await t.pump();
      expect(
        find.text('model 1 h 30 min · tools 30 min · total 2 h'),
        findsOneWidget,
      );
      await t.scrollUntilVisible(
        find.text("Couldn't read exposure: HTTP 404"),
        200,
      );
      expect(find.text('qwen4-burst-od-use2'), findsOneWidget);
      expect(find.text('43 tok/s · median 16 s'), findsOneWidget);
      await closeBox(t);
    });

    testWidgets('too few samples: grey, no rank and no bar', (t) async {
      final box = FakeBox()..answers['GET /api/throughput/7'] = (200, _new);
      await pumpBox(t, box, const ThroughputScreen());
      expect(
        find.text('speed while writing, median per model call'),
        findsOneWidget,
      );
      expect(find.text('≈87 tok/s'), findsOneWidget);
      await t.scrollUntilVisible(find.text('few samples'), 200);
      expect(find.text('2'), findsOneWidget);
      expect(find.text('3'), findsNothing);
      expect(
        find.descendant(
          of: find.byKey(const ValueKey('tp-codex/luna-6')),
          matching: find.byType(SpeedBar),
        ),
        findsNothing,
      );
      final name = t.widget<Text>(
        find.descendant(
          of: find.byKey(const ValueKey('tp-codex/luna-6')),
          matching: find.text('few samples'),
        ),
      );
      final muted = FemmeColors.mutedC.resolveFrom(
        t.element(find.byType(ThroughputScreen)),
      );
      expect(name.style!.color, muted);
      await closeBox(t);
    });

    testWidgets('the period control reads that period', (t) async {
      final box = FakeBox()
        ..answers['GET /api/throughput/7'] = (200, _body)
        ..answers['GET /api/throughput/30'] = (
          200,
          jsonEncode({
            'days': 30,
            'models': [],
            'exposure': null,
            'errors': [],
          }),
        );
      await pumpBox(t, box, const ThroughputScreen());
      await t.tap(find.text('30d'));
      await t.pumpAndSettle();
      expect(box.calls.last, 'GET /api/throughput/30');
      expect(find.text('No turns measured in this period.'), findsOneWidget);
      expect(find.text('Exposure Inference'), findsNothing);
      await closeBox(t);
    });

    testWidgets('an old box: a quiet line to update it', (t) async {
      final box = FakeBox()..answers['GET /api/throughput/7'] = (404, '');
      await pumpBox(t, box, const ThroughputScreen());
      expect(
        find.text('Update FEMME on the box to see throughput.'),
        findsOneWidget,
      );
      expect(find.byType(CupertinoSlidingSegmentedControl<int>), findsNothing);
      await closeBox(t);
    });
  });
}
