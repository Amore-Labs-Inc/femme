import 'package:flutter/cupertino.dart';

import '../../state/apps.dart';
import '../../state/box.dart';
import '../femme.dart';
import '../theme.dart';
import '../widgets.dart';
import 'poll.dart';
import 'prs.dart' show StatusChip;
import 'reveal.dart';
import '../desk.dart';

/// What the edit sheet hands back.
typedef EnvChange = ({String name, String value, bool? secret, bool deploy});

/// An app's environment as the vault keeps it: every name, plain values in full, secrets masked.
/// The eye on a secret asks the phone to check who holds it, then the box for the value, which
/// stays on screen for 30 seconds ([SecretHolder]). Add and edit in a sheet, remove, and settle
/// conflicts with Dokploy. Read again every 15 s while shown.
class AppEnvScreen extends StatefulWidget {
  const AppEnvScreen({
    super.key,
    required this.appId,
    this.auth = const LocalDeviceAuth(),
  });
  final String appId;
  final DeviceAuth auth;

  @override
  State<AppEnvScreen> createState() => _AppEnvScreenState();
}

class _AppEnvScreenState extends State<AppEnvScreen>
    with Polling, SecretHolder {
  AppEnv? _env;
  String? _error;
  bool _busy = false;

  /// What the last change did to the app.
  String? _note;

  @override
  Duration get every => const Duration(seconds: 15);

  String get _id => widget.appId;

  @override
  Future<void> poll() async {
    final link = Femme.of(context).link;
    try {
      final env = parseAppEnv(
        await boardCall(link.req, 'GET', appPath(_id, '/env')),
      );
      if (mounted) {
        setState(() {
          _env = env;
          _error = null;
        });
      }
    } catch (e) {
      if (mounted) setState(() => _error = describeAppsError(e));
    }
  }

  /// One change on the box, then the list again. [done] makes the note from the answer.
  Future<void> _change(
    String failed,
    String method,
    String path, {
    Object? body,
    String? Function(String answer)? done,
  }) async {
    final link = Femme.of(context).link;
    if (_busy) return;
    setState(() {
      _busy = true;
      _note = null;
    });
    try {
      final answer = await boardCall(
        // a change can restart or redeploy the app before it answers
        (r) => link.req(r, timeout: const Duration(minutes: 3)),
        method,
        path,
        body: body,
      );
      actionHaptic();
      _note = done?.call(answer);
    } catch (e) {
      if (mounted) await showNote(context, failed, describeAppsError(e));
    }
    if (!mounted) return;
    setState(() => _busy = false);
    await poll();
  }

  Future<void> _edit(EnvVar? v) async {
    tapHaptic();
    final c = await showCupertinoSheet<EnvChange>(
      context: context,
      scrollableBuilder: (_, _) => EnvSheet(v: v),
    );
    if (c == null || !mounted) return;
    // the value held for the old one is no longer the value
    if (hold.name == c.name) hold.drop();
    await _change(
      '${c.name} not saved',
      'PUT',
      appPath(_id, '/env'),
      body: {
        'name': c.name,
        'value': c.value,
        'secret': ?c.secret,
        'deploy': c.deploy,
      },
      done: (a) =>
          envApplied(a) ??
          (c.deploy
              ? 'Saved.'
              : 'Saved. The app runs as it was until it is next restarted.'),
    );
  }

  Future<void> _remove(EnvVar v) async {
    final ok = await confirmAction(
      context,
      title: 'Remove ${v.name}?',
      message: 'It is removed from $_id, which restarts without it.',
      action: 'Remove',
    );
    if (!ok || !mounted) return;
    if (hold.name == v.name) hold.drop();
    await _change(
      '${v.name} not removed',
      'DELETE',
      appEnvPath(_id, v.name),
      done: (_) => '${v.name} removed.',
    );
  }

  Future<void> _sync(String side) async {
    final n = envConflicts(_env ?? const AppEnv());
    final vars = n == 1 ? '1 variable' : '$n variables';
    final pull = side == 'pull';
    final ok = await confirmAction(
      context,
      title: pull ? "Take Dokploy's values?" : "Write the vault's values?",
      message: pull
          ? "For $vars changed on both sides, the vault's value is replaced by Dokploy's."
          : "For $vars changed on both sides, Dokploy's value is replaced by the vault's.",
      action: pull ? 'Take them' : 'Write them',
      destructive: true,
    );
    if (!ok || !mounted) return;
    await _change(
      'Conflict not settled',
      'POST',
      appPath(_id, '/env/sync'),
      body: {'side': side},
      done: (_) =>
          pull ? "Took Dokploy's values." : "Wrote the vault's values.",
    );
  }

  Future<void> _more(EnvVar v) async {
    tapHaptic();
    final pick = await showCupertinoModalPopup<String>(
      context: context,
      builder: (c) => MenuSheet(
        title: Text(v.name),
        actions: [
          MenuAction(
            onPressed: () => Navigator.pop(c, 'edit'),
            child: Text(v.secret ? 'Set a new value' : 'Edit'),
          ),
          MenuAction(
            isDestructiveAction: true,
            onPressed: () => Navigator.pop(c, 'remove'),
            child: const Text('Remove'),
          ),
        ],
        cancelButton: MenuAction(
          onPressed: () => Navigator.pop(c),
          child: const Text('Cancel'),
        ),
      ),
    );
    if (!mounted) return;
    switch (pick) {
      case 'edit':
        await _edit(v);
      case 'remove':
        await _remove(v);
    }
  }

  Widget _row(EnvVar v, Color muted) {
    final word = envStateWord(v.state);
    final shown = hold.valueOf(v.name) != null;
    return Padding(
      key: ValueKey('env-${v.name}'),
      padding: const EdgeInsets.fromLTRB(20, 8, 4, 8),
      child: Row(
        children: [
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Wrap(
                  spacing: 8,
                  runSpacing: 2,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    SelectText(
                      v.name,
                      style: monoStyle.copyWith(fontWeight: FontWeight.w700),
                    ),
                    if (word != null)
                      StatusChip(
                        word,
                        v.state == 'conflict'
                            ? FemmeColors.bad
                            : FemmeColors.pause,
                        faint: v.state != 'conflict' && v.state != 'to_push',
                      ),
                  ],
                ),
                const SizedBox(height: 2),
                if (shown)
                  RevealedValue(hold: hold, name: v.name)
                else if (v.secret)
                  Text(
                    '$secretMask · secret, ${v.len} chars',
                    style: TextStyle(fontSize: 13, color: muted),
                  )
                else
                  SelectText(v.value ?? '', style: monoStyle),
              ],
            ),
          ),
          if (v.secret && !shown)
            RevealButton(
              name: v.name,
              onPressed: () => reveal(
                auth: widget.auth,
                name: v.name,
                path: appEnvPath(_id, v.name, '/reveal'),
              ),
            ),
          Semantics(
            button: true,
            label: 'Change ${v.name}',
            child: CupertinoButton(
              padding: EdgeInsets.zero,
              minimumSize: const Size(44, 44),
              onPressed: _busy ? null : () => _more(v),
              child: const Icon(CupertinoIcons.ellipsis_circle, size: 22),
            ),
          ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final env = _env;
    final conflicts = env == null ? 0 : envConflicts(env);
    return CupertinoPageScaffold(
      backgroundColor: FemmeColors.deskC.resolveFrom(context),
      navigationBar: CupertinoNavigationBar(
        middle: const Text('Environment'),
        trailing: _busy
            ? const CupertinoActivityIndicator()
            : Semantics(
                button: true,
                label: 'Add a variable',
                child: CupertinoButton(
                  key: const ValueKey('env-add'),
                  padding: EdgeInsets.zero,
                  onPressed: env == null ? null : () => _edit(null),
                  child: const Icon(CupertinoIcons.add),
                ),
              ),
      ),
      child: DeskBody(
        child: ListView(
          children: [
            if (env == null && _error == null)
              const Padding(
                padding: EdgeInsets.all(32),
                child: CupertinoActivityIndicator(),
              ),
            if (_error != null)
              Padding(
                padding: const EdgeInsets.fromLTRB(20, 16, 20, 0),
                child: Text(
                  _error!,
                  style: TextStyle(
                    color: FemmeColors.badC.resolveFrom(context),
                  ),
                ),
              ),
            if (_note != null)
              Padding(
                padding: const EdgeInsets.fromLTRB(20, 12, 20, 0),
                child: Text(
                  _note!,
                  style: TextStyle(fontSize: 13, color: muted),
                ),
              ),
            if (conflicts > 0)
              CupertinoListSection.insetGrouped(
                backgroundColor: FemmeColors.paperC,
                decoration: sectionBox(context),
                header: Text('conflict: $conflicts'),
                footer: sectionFooter(
                  context,
                  'Changed both in Dokploy and in the vault since the box last looked. '
                  'Pick whose value stays.',
                ),
                children: [
                  ListRow(
                    title: const Text("Take Dokploy's values"),
                    onTap: _busy ? null : () => _sync('pull'),
                  ),
                  ListRow(
                    title: const Text("Write the vault's values"),
                    onTap: _busy ? null : () => _sync('push'),
                  ),
                ],
              ),
            if (env != null)
              CupertinoListSection.insetGrouped(
                backgroundColor: FemmeColors.paperC,
                decoration: sectionBox(context),
                header: Text(envHeader(env)),
                footer: sectionFooter(
                  context,
                  env.imported
                      ? 'A secret is shown for 30 seconds, after the phone checked it is you.'
                      : 'Not in the vault yet: `femmed apps secrets import` on the box takes it in.',
                ),
                children: [
                  if (env.vars.isEmpty)
                    ListRow(
                      title: Text(
                        'no variables',
                        style: TextStyle(color: muted),
                      ),
                    ),
                  for (final v in env.vars) _row(v, muted),
                ],
              ),
            const SizedBox(height: 24),
          ],
        ),
      ),
    );
  }
}

/// Adding a variable ([v] null) or giving one a new value: Cancel and Done. A secret's old value
/// is never filled in; a plain one's is.
class EnvSheet extends StatefulWidget {
  const EnvSheet({super.key, this.v});
  final EnvVar? v;

  @override
  State<EnvSheet> createState() => _EnvSheetState();
}

class _EnvSheetState extends State<EnvSheet> {
  late final _name = TextEditingController(text: widget.v?.name ?? '');
  late final _value = TextEditingController(text: widget.v?.value ?? '');

  /// A new variable is masked unless the user says it is plain.
  late bool _secret = widget.v?.secret ?? true;
  bool _deploy = true;

  @override
  void dispose() {
    _name.dispose();
    _value.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final old = widget.v;
    final name = _name.text.trim();
    final value = _value.text;
    final changed =
        old == null || value != (old.value ?? '') || _secret != old.secret;
    final ok = validEnvName(name) && value.isNotEmpty && changed;
    return SheetPage(
      title: old == null ? 'New variable' : old.name,
      onDone: ok
          ? () => Navigator.of(context).pop<EnvChange>((
              name: name,
              value: value,
              secret: old == null || _secret != old.secret ? _secret : null,
              deploy: _deploy,
            ))
          : null,
      child: ListView(
        children: [
          CupertinoListSection.insetGrouped(
            backgroundColor: FemmeColors.paperC,
            decoration: sectionBox(context),
            footer: old == null && name.isNotEmpty && !validEnvName(name)
                ? sectionFooter(
                    context,
                    'A name is letters, digits and _, and does not start with a digit.',
                  )
                : null,
            children: [
              if (old == null)
                Padding(
                  padding: const EdgeInsets.all(10),
                  child: CupertinoTextField(
                    decoration: fieldBox(context),
                    placeholderStyle: fieldHint(context),
                    key: const ValueKey('env-name'),
                    controller: _name,
                    autofocus: true,
                    autocorrect: false,
                    enableSuggestions: false,
                    textCapitalization: TextCapitalization.characters,
                    placeholder: 'NAME',
                    style: monoStyle.copyWith(fontSize: 15),
                    onChanged: (_) => setState(() {}),
                  ),
                ),
              Padding(
                padding: const EdgeInsets.all(10),
                child: CupertinoTextField(
                  decoration: fieldBox(context),
                  placeholderStyle: fieldHint(context),
                  key: const ValueKey('env-value'),
                  controller: _value,
                  autofocus: old != null,
                  autocorrect: false,
                  enableSuggestions: false,
                  obscureText: _secret,
                  placeholder: old != null && old.secret
                      ? 'new value'
                      : 'value',
                  style: monoStyle.copyWith(fontSize: 15),
                  onChanged: (_) => setState(() {}),
                ),
              ),
            ],
          ),
          CupertinoListSection.insetGrouped(
            backgroundColor: FemmeColors.paperC,
            decoration: sectionBox(context),
            footer: sectionFooter(
              context,
              'Apply now: the app restarts (or is deployed again) with this value. '
              'Off: it is written, and the app runs as it is.',
            ),
            children: [
              ListRow(
                title: const Text('Secret'),
                subtitle: const Text('masked in lists and in what agents read'),
                trailing: CupertinoSwitch(
                  activeTrackColor: FemmeColors.deepC.resolveFrom(context),
                  key: const ValueKey('env-secret'),
                  value: _secret,
                  onChanged: (v) => setState(() => _secret = v),
                ),
              ),
              ListRow(
                title: const Text('Apply now'),
                trailing: CupertinoSwitch(
                  activeTrackColor: FemmeColors.deepC.resolveFrom(context),
                  key: const ValueKey('env-deploy'),
                  value: _deploy,
                  onChanged: (v) => setState(() => _deploy = v),
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }
}
