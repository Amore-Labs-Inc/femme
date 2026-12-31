import 'package:flutter/cupertino.dart';

import '../../net/rpc.dart';
import '../../state/apps.dart';
import '../../state/box.dart';
import '../femme.dart';
import '../theme.dart';
import '../widgets.dart';
import 'app_detail.dart';
import 'app_dot.dart';
import 'poll.dart';
import '../desk.dart';

/// The Box tab's row: `Apps  31 · 1▲ ›` (in use, and how many of them have a problem), read
/// every 30 s while shown. A tap opens [AppsScreen].
class AppsSection extends StatefulWidget {
  const AppsSection({super.key});

  @override
  State<AppsSection> createState() => _AppsSectionState();
}

class _AppsSectionState extends State<AppsSection> with Polling {
  List<AppInfo>? _apps;
  String? _error;

  @override
  Duration get every => const Duration(seconds: 30);

  Future<Resp> _req(Object r) => Femme.of(context).link.req(r);

  @override
  Future<void> poll() async {
    try {
      final list = parseApps(await boardCall(_req, 'GET', '/api/apps'));
      if (mounted) {
        setState(() {
          _apps = list.apps;
          _error = null;
        });
      }
    } catch (e) {
      if (mounted) setState(() => _error = describeAppsError(e));
    }
  }

  @override
  Widget build(BuildContext context) {
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final apps = _apps;
    final bad = apps != null && appsCount(apps).bad > 0;
    return CupertinoListSection.insetGrouped(
      backgroundColor: FemmeColors.paperC,
      decoration: sectionBox(context),
      children: [
        ListRow(
          leading: const Icon(CupertinoIcons.square_stack_3d_up),
          title: const Text('Apps'),
          subtitle: _error != null && apps == null
              ? Text(
                  _error!,
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(color: muted),
                )
              : null,
          additionalInfo: apps == null
              ? null
              : Text(
                  appsCountText(apps),
                  semanticsLabel: appsCountSpoken(apps),
                  style: bad
                      ? TextStyle(color: FemmeColors.badC.resolveFrom(context))
                      : null,
                ),
          trailing: const RowChevron(),
          onTap: () async {
            tapHaptic();
            await Navigator.of(context).push(
              CupertinoPageRoute<void>(builder: (_) => const AppsScreen()),
            );
            if (mounted) await pollNow();
          },
        ),
      ],
    );
  }
}

/// The apps: sections by organisation, then by where they run; a dot and the status in words;
/// in use or all; pull to make the box look again now.
class AppsScreen extends StatefulWidget {
  const AppsScreen({super.key});

  @override
  State<AppsScreen> createState() => _AppsScreenState();
}

class _AppsScreenState extends State<AppsScreen> with Polling {
  AppsList? _list;
  String? _error;

  /// Also the apps not in use.
  bool _all = false;

  /// Counts the reads, so an answer for the other half of the switch is not shown.
  int _round = 0;

  @override
  Duration get every => const Duration(seconds: 30);

  @override
  Future<void> poll() => _read(fresh: false);

  Future<void> _read({required bool fresh}) async {
    final link = Femme.of(context).link;
    final round = ++_round;
    final query = [if (_all) 'all=1', if (fresh) 'fresh=1'].join('&');
    try {
      final body = await boardCall(
        // looking again now asks every host: give it time
        (r) => link.req(r, timeout: fresh ? const Duration(minutes: 2) : null),
        'GET',
        '/api/apps${query.isEmpty ? '' : '?$query'}',
      );
      final list = parseApps(body);
      if (!mounted || round != _round) return;
      setState(() {
        _list = list;
        _error = null;
      });
    } catch (e) {
      if (!mounted || round != _round) return;
      setState(() => _error = describeAppsError(e));
    }
  }

  void _show(bool all) {
    if (all == _all) return;
    tapHaptic();
    setState(() {
      _all = all;
      _list = null;
      _error = null;
    });
    pollNow();
  }

  Widget _row(AppInfo a) {
    final level = appLevel(a.status);
    final sub = [
      if (a.title.isNotEmpty && a.title != a.id) a.title,
      if (_all && !a.inUse) 'not in use',
    ].join(' · ');
    return ListRow(
      key: ValueKey('app-${a.id}'),
      leadingSize: 8,
      leading: AppDot(level),
      title: Text(a.id, overflow: TextOverflow.ellipsis),
      subtitle: sub.isEmpty
          ? null
          : Text(sub, maxLines: 1, overflow: TextOverflow.ellipsis),
      additionalInfo: Text(
        appStatusWord(a.status),
        style: level == AppLevel.bad
            ? TextStyle(color: FemmeColors.badC.resolveFrom(context))
            : null,
      ),
      trailing: const RowChevron(),
      onTap: () async {
        tapHaptic();
        await Navigator.of(context).push(
          CupertinoPageRoute<void>(builder: (_) => AppDetailScreen(app: a)),
        );
        if (mounted) await pollNow();
      },
    );
  }

  @override
  Widget build(BuildContext context) {
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final list = _list;
    final groups = list == null ? const <AppGroup>[] : groupApps(list.apps);
    final at = list?.at;
    return CupertinoPageScaffold(
      backgroundColor: FemmeColors.deskC.resolveFrom(context),
      child: CustomScrollView(
        physics: const AlwaysScrollableScrollPhysics(),
        slivers: [
          CupertinoSliverNavigationBar(
            largeTitle: const Text('Apps'),
            previousPageTitle: 'Box',
            backgroundColor: FemmeColors.deskC.resolveFrom(context),
          ),
          CupertinoSliverRefreshControl(onRefresh: () => _read(fresh: true)),
          SliverPaper(
            slivers: [
              SliverToBoxAdapter(
                child: Padding(
                  padding: const EdgeInsets.fromLTRB(20, 8, 20, 4),
                  child: CupertinoSlidingSegmentedControl<bool>(
                    thumbColor: FemmeColors.panelC.resolveFrom(context),
                    groupValue: _all,
                    onValueChanged: (v) => _show(v ?? false),
                    children: const {
                      false: Padding(
                        padding: EdgeInsets.symmetric(vertical: 6),
                        child: Text('In use'),
                      ),
                      true: Text('All'),
                    },
                  ),
                ),
              ),
              if (list == null && _error == null)
                const SliverToBoxAdapter(
                  child: Padding(
                    padding: EdgeInsets.all(32),
                    child: CupertinoActivityIndicator(),
                  ),
                ),
              if (_error != null)
                SliverToBoxAdapter(
                  child: Padding(
                    padding: const EdgeInsets.fromLTRB(20, 16, 20, 0),
                    child: Text(
                      _error!,
                      style: TextStyle(
                        color: FemmeColors.badC.resolveFrom(context),
                      ),
                    ),
                  ),
                ),
              if (list != null && list.apps.isEmpty)
                SliverToBoxAdapter(
                  child: Padding(
                    padding: const EdgeInsets.fromLTRB(20, 24, 20, 0),
                    child: Text(
                      _all ? 'no apps' : 'no apps in use',
                      style: TextStyle(color: muted),
                    ),
                  ),
                ),
              for (final g in groups)
                SliverToBoxAdapter(
                  child: CupertinoListSection.insetGrouped(
                    backgroundColor: FemmeColors.paperC,
                    decoration: sectionBox(context),
                    header: Text(g.title),
                    children: [for (final a in g.apps) _row(a)],
                  ),
                ),
              if (list != null)
                SliverToBoxAdapter(
                  child: Padding(
                    padding: const EdgeInsets.fromLTRB(20, 4, 20, 0),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        for (final p in list.problems)
                          Padding(
                            padding: const EdgeInsets.only(bottom: 4),
                            child: Text(
                              '▲ $p',
                              style: TextStyle(
                                fontSize: 13,
                                color: FemmeColors.badC.resolveFrom(context),
                              ),
                            ),
                          ),
                        if (at != null)
                          Text(
                            'The box looked ${agoWords(at, DateTime.now())} ago. '
                            'Pull down to look again now.',
                            style: TextStyle(fontSize: 13, color: muted),
                          ),
                      ],
                    ),
                  ),
                ),
              const SliverPadding(padding: EdgeInsets.only(bottom: 24)),
            ],
          ),
        ],
      ),
    );
  }
}
