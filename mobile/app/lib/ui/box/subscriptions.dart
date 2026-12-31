import 'package:flutter/cupertino.dart';
import 'package:url_launcher/url_launcher.dart';

import '../../state/box.dart';
import '../../state/subscriptions.dart';
import '../femme.dart';
import '../theme.dart';
import '../widgets.dart';
import 'poll.dart';
import '../desk.dart';

/// The Box tab's row: `Subscriptions ›`, opening [SubscriptionsScreen]. It reads nothing itself,
/// so a box without the route costs nothing until the page is opened.
class SubscriptionsSection extends StatelessWidget {
  const SubscriptionsSection({super.key});

  @override
  Widget build(BuildContext context) => CupertinoListSection.insetGrouped(
    backgroundColor: FemmeColors.paperC,
    decoration: sectionBox(context),
    children: [
      ListRow(
        leading: const Icon(CupertinoIcons.creditcard),
        title: const Text('Subscriptions'),
        trailing: const RowChevron(),
        onTap: () {
          tapHaptic();
          Navigator.of(context).push(
            CupertinoPageRoute<void>(
              builder: (_) => const SubscriptionsScreen(),
            ),
          );
        },
      ),
    ],
  );
}

/// What the box pays for: the monthly total per currency, then one row per subscription (next
/// renewal first). Pull down to make the box read every source again now.
class SubscriptionsScreen extends StatefulWidget {
  const SubscriptionsScreen({super.key});

  @override
  State<SubscriptionsScreen> createState() => _SubscriptionsScreenState();
}

class _SubscriptionsScreenState extends State<SubscriptionsScreen>
    with Polling {
  Subscriptions? _subs;
  Object? _error;

  /// Counts the reads, so a slow GET does not overwrite a fresher refresh.
  int _round = 0;

  /// The box caches the list for 6 h; reading again each minute keeps `updated … ago` true.
  @override
  Duration get every => const Duration(minutes: 1);

  @override
  Future<void> poll() => _read(fresh: false);

  Future<void> _read({required bool fresh}) async {
    final link = Femme.of(context).link;
    final round = ++_round;
    try {
      final body = await boardCall(
        // reading every source again takes a while
        (r) => link.req(r, timeout: fresh ? const Duration(minutes: 2) : null),
        fresh ? 'POST' : 'GET',
        fresh ? '/api/subscriptions/refresh' : '/api/subscriptions',
        body: fresh ? const {} : null,
      );
      final subs = parseSubscriptions(body);
      if (!mounted || round != _round) return;
      setState(() {
        _subs = subs;
        _error = null;
      });
    } catch (e) {
      if (!mounted || round != _round) return;
      setState(() => _error = e);
    }
  }

  Widget _row(Subscription s, DateTime now, Color muted) {
    final when = subWhenText(s);
    final soon = subRenewsSoon(s, now);
    final amber = FemmeColors.warnTextC.resolveFrom(context);
    final url = s.manageUrl == null ? null : Uri.tryParse(s.manageUrl!);
    final tag = paidByTag(s.paidBy);
    return ListRow(
      key: ValueKey('sub-${s.id}'),
      backgroundColor: soon ? FemmeColors.accent.withValues(alpha: 0.10) : null,
      title: Text(s.name, overflow: TextOverflow.ellipsis),
      subtitle: Text.rich(
        TextSpan(
          children: [
            TextSpan(text: subPriceText(s)),
            if (when != null) ...[
              const TextSpan(text: ' · '),
              TextSpan(
                text: when,
                style: s.cancelling
                    ? TextStyle(color: amber)
                    : soon
                    ? TextStyle(
                        color: FemmeColors.linkC.resolveFrom(context),
                        fontWeight: FontWeight.w600,
                      )
                    : null,
              ),
            ],
            if (s.detail.isNotEmpty)
              TextSpan(
                text: '\n${s.detail}',
                style: TextStyle(color: muted),
              ),
          ],
        ),
        maxLines: 3,
        overflow: TextOverflow.ellipsis,
      ),
      additionalInfo: tag.isEmpty ? null : _Tag(tag),
      trailing: url == null ? null : const RowChevron(),
      onTap: url == null
          ? null
          : () {
              tapHaptic();
              launchUrl(url, mode: LaunchMode.externalApplication);
            },
    );
  }

  @override
  Widget build(BuildContext context) {
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final now = DateTime.now();
    final subs = _subs;
    final error = _error;
    final old = error != null && subsUnsupported(error);
    final updated = subsUpdatedText(subs?.updatedAt, now);
    final errors = subsErrorsText(subs?.errors ?? const []);
    Widget pad(Widget child, {double top = 16}) => SliverToBoxAdapter(
      child: Padding(
        padding: EdgeInsets.fromLTRB(20, top, 20, 0),
        child: child,
      ),
    );
    return CupertinoPageScaffold(
      backgroundColor: FemmeColors.deskC.resolveFrom(context),
      child: CustomScrollView(
        physics: const AlwaysScrollableScrollPhysics(),
        slivers: [
          CupertinoSliverNavigationBar(
            largeTitle: const Text('Subscriptions'),
            previousPageTitle: 'Box',
            backgroundColor: FemmeColors.deskC.resolveFrom(context),
          ),
          if (!old)
            CupertinoSliverRefreshControl(onRefresh: () => _read(fresh: true)),
          SliverPaper(
            slivers: [
              if (subs == null && error == null)
                const SliverToBoxAdapter(
                  child: Padding(
                    padding: EdgeInsets.all(32),
                    child: CupertinoActivityIndicator(),
                  ),
                ),
              if (error != null)
                pad(
                  Text(
                    describeSubsError(error),
                    style: TextStyle(
                      color: old
                          ? muted
                          : FemmeColors.badC.resolveFrom(context),
                    ),
                  ),
                ),
              if (subs != null) ...[
                pad(
                  Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        subsTotalText(subs.monthlyTotal),
                        key: const ValueKey('subs-total'),
                        style: const TextStyle(
                          fontSize: 28,
                          fontWeight: FontWeight.w700,
                        ),
                      ),
                      Text(
                        ['a month', ?updated].join(' · '),
                        style: TextStyle(fontSize: 13, color: muted),
                      ),
                    ],
                  ),
                  top: 8,
                ),
                if (subs.subs.isEmpty)
                  pad(
                    Text(
                      'No current subscriptions found.',
                      style: TextStyle(color: muted),
                    ),
                    top: 24,
                  )
                else
                  SliverToBoxAdapter(
                    child: CupertinoListSection.insetGrouped(
                      backgroundColor: FemmeColors.paperC,
                      decoration: sectionBox(context),
                      children: [
                        for (final s in subs.subs) _row(s, now, muted),
                      ],
                    ),
                  ),
                if (subs.aws case final aws?)
                  SliverToBoxAdapter(child: AwsSpendSection(aws)),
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

/// The AWS account's spend: this month with the forecast and what credits covered, this month's
/// biggest services, then a bar per past month (the gross spend, and what was paid after credits).
class AwsSpendSection extends StatelessWidget {
  const AwsSpendSection(this.aws, {super.key});
  final AwsSpend aws;

  @override
  Widget build(BuildContext context) {
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final head = awsThisMonthText(aws);
    final past = awsPastMonths(aws);
    final small = TextStyle(fontSize: 13, color: muted);
    return CupertinoListSection.insetGrouped(
      backgroundColor: FemmeColors.paperC,
      decoration: sectionBox(context),
      header: const Text('AWS'),
      children: [
        ListRow(
          title: Text(
            head ?? 'AWS: no months read yet',
            key: const ValueKey('aws-now'),
            maxLines: 3,
            style: const TextStyle(fontSize: 15),
          ),
        ),
        for (final (name, usage) in aws.topServices)
          ListRow(
            title: Text(
              name,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: const TextStyle(fontSize: 15),
            ),
            additionalInfo: Text(awsMoney(usage, aws.currency)),
          ),
        if (past.isNotEmpty)
          Padding(
            padding: const EdgeInsets.fromLTRB(20, 10, 16, 10),
            child: Column(
              children: [
                for (final m in past)
                  Padding(
                    padding: const EdgeInsets.symmetric(vertical: 3),
                    child: Row(
                      children: [
                        SizedBox(
                          width: 72,
                          child: Text(awsMonthLabel(m.month), style: small),
                        ),
                        Expanded(
                          child: Align(
                            alignment: Alignment.centerLeft,
                            child: FractionallySizedBox(
                              widthFactor: awsBarFraction(m, past),
                              child: Container(
                                height: 8,
                                decoration: BoxDecoration(
                                  color: FemmeColors.accent.withValues(
                                    alpha: 0.6,
                                  ),
                                  borderRadius: BorderRadius.circular(4),
                                ),
                              ),
                            ),
                          ),
                        ),
                        const SizedBox(width: 8),
                        Text(awsMonthText(m, aws.currency), style: small),
                      ],
                    ),
                  ),
              ],
            ),
          ),
      ],
    );
  }
}

/// Who pays, as a small grey pill: `Mercury`, `Cem's card`.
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
