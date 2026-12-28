import 'package:flutter/cupertino.dart';

import '../../state/apps.dart';
import '../../state/box.dart';
import '../femme.dart';
import '../theme.dart';
import '../widgets.dart';
import 'app_delete.dart';
import 'app_dot.dart';
import 'app_env.dart';
import 'app_pages.dart';
import 'poll.dart';
import 'reveal.dart';

/// One app: how it is doing, when it was deployed, its actions (the ones the box says it has),
/// its admin command, and the way into its environment, domains, notes, events and logs. At the
/// bottom, deleting it. It reads the app again every 10 s while shown.
class AppDetailScreen extends StatefulWidget {
  const AppDetailScreen({super.key, required this.app});

  /// The app as the list had it; the details are read here.
  final AppInfo app;

  @override
  State<AppDetailScreen> createState() => _AppDetailScreenState();
}

class _AppDetailScreenState extends State<AppDetailScreen> with Polling {
  late AppInfo _app = widget.app;
  String? _error;

  /// The action being run, if one is.
  String? _running;

  /// What the last action answered.
  String? _note;

  @override
  Duration get every => const Duration(seconds: 10);

  AppInfo get app => _app;

  @override
  Future<void> poll() async {
    final link = Femme.of(context).link;
    try {
      final a = parseApp(await boardCall(link.req, 'GET', appPath(app.id)));
      if (mounted) {
        setState(() {
          _app = a;
          _error = null;
        });
      }
    } catch (e) {
      if (mounted) setState(() => _error = describeAppsError(e));
    }
  }

  Future<void> _act(String action) async {
    final link = Femme.of(context).link;
    final label = actionLabel(action);
    if (actionConfirms(action)) {
      actionHaptic();
      final q = actionQuestion(app, action);
      final ok = await confirmAction(
        context,
        title: q.title,
        message: q.message,
        action: label,
        destructive: action == 'stop',
      );
      if (!ok || !mounted) return;
    }
    setState(() {
      _running = action;
      _note = null;
    });
    try {
      final body = await boardCall(
        (r) => link.req(r, timeout: const Duration(minutes: 3)),
        'POST',
        appPath(app.id, '/action'),
        body: {'action': action},
      );
      actionHaptic();
      final done = parseDone(body);
      _note = done.isEmpty ? '$label: done' : done;
    } catch (e) {
      if (mounted) {
        await showNote(context, '$label failed', describeAppsError(e));
      }
    }
    if (!mounted) return;
    setState(() => _running = null);
    await poll();
  }

  Future<void> _push(Widget page) async {
    tapHaptic();
    await Navigator.of(context)
        .push(CupertinoPageRoute<void>(builder: (_) => page));
    if (mounted) await poll();
  }

  Future<void> _delete() async {
    tapHaptic();
    final gone = await showAppDelete(context, app);
    if (gone && mounted) Navigator.of(context).pop();
  }

  Widget _actions() => Padding(
    padding: const EdgeInsets.fromLTRB(20, 12, 20, 0),
    child: Wrap(
      spacing: 8,
      runSpacing: 8,
      children: [
        for (final a in app.actions)
          CupertinoButton.tinted(
            key: ValueKey('action-$a'),
            sizeStyle: CupertinoButtonSize.medium,
            minimumSize: const Size(44, 44),
            color: a == 'stop' ? FemmeColors.bad : null,
            onPressed: _running != null ? null : () => _act(a),
            child: _running == a
                ? const CupertinoActivityIndicator()
                : Text(
                    actionLabel(a),
                    style: a == 'stop'
                        ? TextStyle(
                            color: FemmeColors.badC.resolveFrom(context),
                          )
                        : null,
                  ),
          ),
      ],
    ),
  );

  @override
  Widget build(BuildContext context) {
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final level = appLevel(app.status);
    final deployed = deployLine(app, DateTime.now());
    final small = TextStyle(fontSize: 13, color: muted);
    return CupertinoPageScaffold(
      backgroundColor: groupedBackground(context),
      navigationBar: CupertinoNavigationBar(
        middle: Text(app.id),
        previousPageTitle: 'Apps',
      ),
      child: SafeArea(
        child: ListView(
          children: [
            if (app.title.isNotEmpty && app.title != app.id)
              Padding(
                padding: const EdgeInsets.fromLTRB(20, 16, 20, 0),
                child: Text(
                  app.title,
                  style: const TextStyle(
                    fontSize: 20,
                    fontWeight: FontWeight.w700,
                  ),
                ),
              ),
            Padding(
              padding: const EdgeInsets.fromLTRB(20, 12, 20, 0),
              child: Row(
                children: [
                  AppDot(level),
                  const SizedBox(width: 8),
                  Expanded(
                    child: Text(
                      [
                        appStatusWord(app.status),
                        if (app.where.isNotEmpty) app.where,
                        if (!app.inUse) 'not in use',
                      ].join(' · '),
                      style: TextStyle(
                        fontWeight: FontWeight.w600,
                        color: level == AppLevel.bad
                            ? FemmeColors.badC.resolveFrom(context)
                            : null,
                      ),
                    ),
                  ),
                ],
              ),
            ),
            if (deployed != null)
              Padding(
                padding: const EdgeInsets.fromLTRB(20, 4, 20, 0),
                child: Text(deployed, style: small),
              ),
            if (_error != null)
              Padding(
                padding: const EdgeInsets.fromLTRB(20, 8, 20, 0),
                child: Text(
                  _error!,
                  style: TextStyle(
                    fontSize: 13,
                    color: FemmeColors.badC.resolveFrom(context),
                  ),
                ),
              ),
            if (app.actions.isNotEmpty) _actions(),
            if (_note != null)
              Padding(
                padding: const EdgeInsets.fromLTRB(20, 8, 20, 0),
                child: Text(_note!, style: small),
              ),
            if (app.detailed)
              Padding(
                padding: const EdgeInsets.fromLTRB(20, 12, 20, 0),
                child: app.adminCli && app.adminCommand.isNotEmpty
                    ? SelectText.rich(
                        TextSpan(
                          children: [
                            TextSpan(text: 'Admin CLI  ', style: small),
                            TextSpan(text: app.adminCommand, style: monoStyle),
                          ],
                        ),
                      )
                    : Text('No admin CLI', style: small),
              ),
            CupertinoListSection.insetGrouped(
              backgroundColor: FemmeColors.washC,
              decoration: sectionBox(context),
              children: [
                if (app.hasEnv)
                  CupertinoListTile(
                    title: const Text('Environment'),
                    additionalInfo: Text('${app.envVars}'),
                    trailing: const CupertinoListTileChevron(),
                    onTap: () => _push(AppEnvScreen(appId: app.id)),
                  ),
                CupertinoListTile(
                  title: const Text('Domains'),
                  additionalInfo: Text('${app.domains.length}'),
                  trailing: const CupertinoListTileChevron(),
                  onTap: () => _push(AppDomainsScreen(app: app)),
                ),
                CupertinoListTile(
                  title: const Text('Notes'),
                  trailing: const CupertinoListTileChevron(),
                  onTap: () => _push(AppNotesScreen(app: app)),
                ),
                CupertinoListTile(
                  title: const Text('Events'),
                  trailing: const CupertinoListTileChevron(),
                  onTap: () => _push(AppEventsScreen(appId: app.id)),
                ),
                CupertinoListTile(
                  title: const Text('Logs'),
                  trailing: const CupertinoListTileChevron(),
                  onTap: () => _push(AppLogsScreen(appId: app.id)),
                ),
              ],
            ),
            if (app.delete != null)
              CupertinoListSection.insetGrouped(
                backgroundColor: FemmeColors.washC,
                decoration: sectionBox(context),
                children: [
                  CupertinoListTile(
                    title: Text(
                      'Delete…',
                      style: TextStyle(
                        color: FemmeColors.badC.resolveFrom(context),
                      ),
                    ),
                    onTap: _running != null ? null : _delete,
                  ),
                ],
              ),
            const SizedBox(height: 24),
          ],
        ),
      ),
    );
  }
}
