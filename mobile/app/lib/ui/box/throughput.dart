import 'package:flutter/cupertino.dart';

import '../../state/box.dart';
import '../../state/throughput.dart';
import '../femme.dart';
import '../theme.dart';
import '../widgets.dart';
import 'poll.dart';
import '../desk.dart';

/// The Box tab's row: `Throughput ›`, opening [ThroughputScreen]. It reads nothing itself, so a
/// box without the route costs nothing until the page is opened.
class ThroughputSection extends StatelessWidget {
  const ThroughputSection({super.key});

  @override
  Widget build(BuildContext context) => CupertinoListSection.insetGrouped(
    backgroundColor: FemmeColors.paperC,
    decoration: sectionBox(context),
    children: [
      ListRow(
        leading: const Icon(CupertinoIcons.speedometer),
        title: const Text('Throughput'),
        trailing: const RowChevron(),
        onTap: () {
          tapHaptic();
          Navigator.of(context).push(
            CupertinoPageRoute<void>(builder: (_) => const ThroughputScreen()),
          );
        },
      ),
    ],
  );
}

/// How fast each model wrote in FEMME's chats over a period (fastest first; those with too few
/// samples grey at the end, with no rank and no bar), then Exposure Inference's servers. Pull down
/// to read again.
class ThroughputScreen extends StatefulWidget {
  const ThroughputScreen({super.key});

  @override
  State<ThroughputScreen> createState() => _ThroughputScreenState();
}

class _ThroughputScreenState extends State<ThroughputScreen> with Polling {
  int _days = 7;
  Throughput? _data;
  Object? _error;
  final Set<String> _open = {};

  /// Counts the reads, so a slow answer for an old period does not overwrite a newer one.
  int _round = 0;

  @override
  Duration get every => const Duration(minutes: 5);

  @override
  Future<void> poll() => _read();

  Future<void> _read() async {
    final link = Femme.of(context).link;
    final round = ++_round;
    try {
      final body = await boardCall(
        (r) => link.req(r),
        'GET',
        throughputPath(_days),
      );
      final data = parseThroughput(body);
      if (!mounted || round != _round) return;
      setState(() {
        _data = data;
        _error = null;
      });
    } catch (e) {
      if (!mounted || round != _round) return;
      setState(() => _error = e);
    }
  }

  void _pick(int days) {
    if (days == _days) return;
    setState(() {
      _days = days;
      _data = null;
      _error = null;
    });
    _read();
  }

  Widget _modelRow(ModelSpeed m, int? rank, double max, Color muted) {
    final open = _open.contains(m.key);
    final small = TextStyle(fontSize: 13, color: muted);
    final wait = waitText(m);
    final grey = m.few ? muted : null;
    return GestureDetector(
      key: ValueKey('tp-${m.key}'),
      behavior: HitTestBehavior.opaque,
      onTap: () {
        tapHaptic();
        setState(() => open ? _open.remove(m.key) : _open.add(m.key));
      },
      child: Padding(
        padding: const EdgeInsets.fromLTRB(16, 10, 16, 10),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            SizedBox(
              width: 26,
              child: Text(
                rank == null ? '' : '$rank',
                style: TextStyle(
                  fontSize: 15,
                  fontWeight: FontWeight.w700,
                  color: rank == 1
                      ? FemmeColors.linkC.resolveFrom(context)
                      : muted,
                ),
              ),
            ),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Row(
                    children: [
                      Flexible(
                        child: Text(
                          m.label,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(
                            fontSize: 16,
                            fontWeight: FontWeight.w600,
                            color: grey,
                          ),
                        ),
                      ),
                      const SizedBox(width: 6),
                      _Tag(m.engine),
                    ],
                  ),
                  if (!m.few) ...[
                    const SizedBox(height: 6),
                    SpeedBar(speedFraction(m.median, max)),
                  ],
                  const SizedBox(height: 4),
                  Text(
                    speedText(m),
                    style: TextStyle(fontSize: 14, color: grey),
                  ),
                  if (wait != null) Text(wait, style: small),
                  if (open)
                    Padding(
                      padding: const EdgeInsets.only(top: 6),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          for (final l in modelDetailLines(m))
                            Text(l, style: small),
                        ],
                      ),
                    ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final data = _data;
    final error = _error;
    final old = error != null && throughputUnsupported(error);
    final errors = throughputErrorsText(data?.errors ?? const []);
    Widget pad(Widget child, {double top = 16}) => SliverToBoxAdapter(
      child: Padding(
        padding: EdgeInsets.fromLTRB(20, top, 20, 0),
        child: child,
      ),
    );
    final max = fastestModel(data?.models ?? const []);
    final ranks = modelRanks(data?.models ?? const []);
    final legend = legendText(data?.models ?? const []);
    return CupertinoPageScaffold(
      backgroundColor: FemmeColors.deskC.resolveFrom(context),
      child: CustomScrollView(
        physics: const AlwaysScrollableScrollPhysics(),
        slivers: [
          CupertinoSliverNavigationBar(
            largeTitle: const Text('Throughput'),
            previousPageTitle: 'Box',
            backgroundColor: FemmeColors.deskC.resolveFrom(context),
          ),
          if (!old) CupertinoSliverRefreshControl(onRefresh: _read),
          SliverPaper(
            slivers: [
              if (!old)
                pad(
                  SizedBox(
                    width: double.infinity,
                    child: CupertinoSlidingSegmentedControl<int>(
                      thumbColor: FemmeColors.panelC.resolveFrom(context),
                      key: const ValueKey('tp-period'),
                      groupValue: _days,
                      children: {
                        for (final (d, label) in throughputPeriods)
                          d: Text(label),
                      },
                      onValueChanged: (d) {
                        if (d != null) _pick(d);
                      },
                    ),
                  ),
                  top: 8,
                ),
              if (data == null && error == null)
                const SliverToBoxAdapter(
                  child: Padding(
                    padding: EdgeInsets.all(32),
                    child: CupertinoActivityIndicator(),
                  ),
                ),
              if (error != null)
                pad(
                  Text(
                    describeThroughputError(error),
                    style: TextStyle(
                      color: old
                          ? muted
                          : FemmeColors.badC.resolveFrom(context),
                    ),
                  ),
                ),
              if (data != null) ...[
                if (data.models.isEmpty)
                  pad(
                    Text(
                      'No turns measured in this period.',
                      style: TextStyle(color: muted),
                    ),
                    top: 24,
                  )
                else
                  SliverToBoxAdapter(
                    child: CupertinoListSection.insetGrouped(
                      backgroundColor: FemmeColors.paperC,
                      decoration: sectionBox(context),
                      header: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          const Text('Models'),
                          if (legend != null)
                            Text(
                              legend,
                              style: TextStyle(
                                fontSize: 13,
                                fontWeight: FontWeight.w400,
                                color: muted,
                              ),
                            ),
                        ],
                      ),
                      children: [
                        for (final (i, m) in data.models.indexed)
                          _modelRow(m, ranks[i], max, muted),
                      ],
                    ),
                  ),
                if (data.exposure case final x?)
                  SliverToBoxAdapter(child: ExposureSection(x)),
                if (errors != null)
                  pad(
                    Text(errors, style: TextStyle(fontSize: 13, color: muted)),
                    top: 4,
                  ),
              ],
              const SliverPadding(padding: EdgeInsets.only(bottom: 24)),
            ],
          ),
        ],
      ),
    );
  }
}

/// Exposure Inference's servers, fastest first: requests and errors, a bar for the median tok/s,
/// the median request time, and tokens.
class ExposureSection extends StatelessWidget {
  const ExposureSection(this.stats, {super.key});
  final ExposureStats stats;

  @override
  Widget build(BuildContext context) {
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final small = TextStyle(fontSize: 13, color: muted);
    final max = fastestServer(stats.servers);
    return CupertinoListSection.insetGrouped(
      backgroundColor: FemmeColors.paperC,
      decoration: sectionBox(context),
      header: const Text('Exposure Inference'),
      children: [
        if (stats.servers.isEmpty)
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 10, 16, 10),
            child: Text('No requests in this period.', style: small),
          ),
        for (final s in stats.servers)
          Padding(
            key: ValueKey('tp-x-${s.backend}'),
            padding: const EdgeInsets.fromLTRB(16, 10, 16, 10),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  s.backend,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(
                    fontSize: 15,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                if (s.model.isNotEmpty) Text(s.model, style: small),
                const SizedBox(height: 6),
                SpeedBar(speedFraction(s.tps?.median, max)),
                const SizedBox(height: 4),
                Text(serverSpeedText(s), style: const TextStyle(fontSize: 14)),
                Text(serverCountsText(s), style: small),
                Text(serverTokensText(s), style: small),
              ],
            ),
          ),
      ],
    );
  }
}

/// A pink bar, [fraction] of the width.
class SpeedBar extends StatelessWidget {
  const SpeedBar(this.fraction, {super.key});
  final double fraction;

  @override
  Widget build(BuildContext context) => Align(
    alignment: Alignment.centerLeft,
    child: FractionallySizedBox(
      widthFactor: fraction,
      child: Container(
        height: 8,
        decoration: BoxDecoration(
          color: FemmeColors.accent.withValues(alpha: 0.6),
          borderRadius: BorderRadius.circular(4),
        ),
      ),
    ),
  );
}

/// The engine as a small grey pill.
class _Tag extends StatelessWidget {
  const _Tag(this.text);
  final String text;

  @override
  Widget build(BuildContext context) => Container(
    padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
    decoration: BoxDecoration(
      color: FemmeColors.panelC.resolveFrom(context),
      borderRadius: BorderRadius.circular(6),
    ),
    child: Text(
      text,
      style: TextStyle(
        fontSize: 12,
        color: FemmeColors.mutedC.resolveFrom(context),
      ),
    ),
  );
}
