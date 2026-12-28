import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';

import '../../net/rpc.dart';
import '../../state/apps.dart';
import '../../state/box.dart';
import '../../state/box_flows.dart';
import '../femme.dart';
import '../theme.dart';
import '../widgets.dart';
import 'github.dart';
import 'poll.dart';
import 'reveal.dart';

/// The board's API keys: list, add (the secret shown once), connect GitHub, revoke.
class KeysSection extends StatefulWidget {
  const KeysSection({super.key});

  @override
  State<KeysSection> createState() => _KeysSectionState();
}

class _KeysSectionState extends State<KeysSection> with Polling {
  List<ApiKey>? _keys;
  String? _error;

  /// Each key's GitHub side (a sign-in in progress shows its code), by name.
  Map<String, KeyGithub> _github = const {};

  @override
  Duration get every => const Duration(seconds: 10);

  Future<Resp> _req(Object r) => Femme.of(context).link.req(r);

  @override
  Future<void> poll() async {
    try {
      final body = await boardCall(_req, 'GET', '/api/keys');
      if (mounted) {
        setState(() {
          _keys = parseKeys(body);
          _github = parseKeysGithub(body);
          _error = null;
        });
      }
    } catch (e) {
      if (mounted) setState(() => _error = describeError(e));
    }
  }

  Future<void> _add() async {
    final made = await showCupertinoSheet<(String, String)>(
      context: context,
      scrollableBuilder: (_, _) => const _NewKeySheet(),
    );
    if (made == null || !mounted) return;
    try {
      final body = await boardCall(
        _req,
        'POST',
        '/api/keys',
        body: {'name': made.$1, 'github_token': made.$2},
      );
      actionHaptic();
      final secret = parseNewKeySecret(body);
      await poll();
      if (secret != null && mounted) await _showSecret(made.$1, secret);
    } catch (e) {
      if (mounted) await showProblem(context, 'Key not made', e);
    }
  }

  Future<void> _showSecret(String name, String secret) =>
      showCupertinoDialog<void>(
        context: context,
        builder: (c) => CupertinoAlertDialog(
          title: Text('Key $name'),
          content: Column(
            children: [
              const Text('Copy it now: the box never shows it again.'),
              const SizedBox(height: 8),
              Text(
                secret,
                style: const TextStyle(
                  fontFamily: monoFamily,
                  fontFamilyFallback: monoFallback,
                  fontSize: 13,
                ),
              ),
            ],
          ),
          actions: [
            CupertinoDialogAction(
              onPressed: () {
                Clipboard.setData(ClipboardData(text: secret));
                tapHaptic();
              },
              child: const Text('Copy'),
            ),
            CupertinoDialogAction(
              isDefaultAction: true,
              onPressed: () => Navigator.pop(c),
              child: const Text('Done'),
            ),
          ],
        ),
      );

  /// A key's actions: connect GitHub (or go back to its code), revoke.
  Future<void> _actions(ApiKey k) async {
    final waiting = _github[k.name]?.device != null;
    final pick = await showCupertinoModalPopup<String>(
      context: context,
      builder: (c) => CupertinoActionSheet(
        title: Text(k.name),
        message: Text('pushes as ${k.account}'),
        actions: [
          CupertinoActionSheetAction(
            onPressed: () => Navigator.pop(c, 'github'),
            child: Text(waiting ? 'GitHub code' : 'Connect GitHub'),
          ),
          CupertinoActionSheetAction(
            isDestructiveAction: true,
            onPressed: () => Navigator.pop(c, 'revoke'),
            child: const Text('Revoke'),
          ),
        ],
        cancelButton: CupertinoActionSheetAction(
          onPressed: () => Navigator.pop(c),
          child: const Text('Cancel'),
        ),
      ),
    );
    if (!mounted) return;
    switch (pick) {
      case 'github':
        await _connect(k);
      case 'revoke':
        await _revoke(k);
    }
  }

  /// "connect GitHub": the device-code sheet, then the list as it is now.
  Future<void> _connect(ApiKey k) async {
    final key = _github[k.name] ?? KeyGithub(k.name, k.account, null, k.error);
    await showConnectGithub(context, _req, key);
    if (mounted) await poll();
  }

  Future<void> _revoke(ApiKey k) async {
    final ok = await confirmAction(
      context,
      title: 'Revoke ${k.name}?',
      message: 'Anything using it stops working.',
      action: 'Revoke',
    );
    if (!ok || !mounted) return;
    try {
      final body = await boardCall(
        _req,
        'DELETE',
        '/api/keys/${Uri.encodeComponent(k.name)}',
      );
      actionHaptic();
      if (mounted) setState(() => _keys = parseKeys(body));
      await poll();
    } catch (e) {
      if (mounted) await showProblem(context, 'Not revoked', e);
    }
  }

  @override
  Widget build(BuildContext context) {
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final keys = _keys;
    return CupertinoListSection.insetGrouped(
      backgroundColor: FemmeColors.washC,
      decoration: sectionBox(context),
      header: const Text('API keys'),
      children: [
        if (keys == null && _error == null)
          const CupertinoListTile(title: CupertinoActivityIndicator()),
        if (_error != null)
          CupertinoListTile(
            title: Text(_error!, style: TextStyle(color: muted)),
          ),
        for (final k in keys ?? const <ApiKey>[])
          CupertinoListTile(
            leading: const Icon(CupertinoIcons.lock),
            title: Text(k.name),
            onTap: () => _actions(k),
            subtitle: Text(
              [
                '…${k.hint}',
                'pushes as ${k.account}',
                if (k.created != null) '${ago(k.created!)} ago',
                if (_github[k.name]?.device != null) 'GitHub code waiting',
                ?k.error,
              ].join(' · '),
              maxLines: 2,
              overflow: TextOverflow.ellipsis,
            ),
            trailing: CupertinoButton(
              sizeStyle: CupertinoButtonSize.small,
              padding: EdgeInsets.zero,
              onPressed: () => _revoke(k),
              child: Text(
                'Revoke',
                style: TextStyle(color: FemmeColors.badC.resolveFrom(context)),
              ),
            ),
          ),
        if (_error == null || keys != null)
          CupertinoListTile(
            leading: const Icon(CupertinoIcons.add_circled),
            title: const Text('Add key'),
            onTap: _add,
          ),
      ],
    );
  }
}

class _NewKeySheet extends StatefulWidget {
  const _NewKeySheet();

  @override
  State<_NewKeySheet> createState() => _NewKeySheetState();
}

class _NewKeySheetState extends State<_NewKeySheet> {
  final _name = TextEditingController();
  final _token = TextEditingController();

  @override
  void dispose() {
    _name.dispose();
    _token.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final ok = validKeyName(_name.text.trim());
    return SheetPage(
      title: 'New API key',
      doneLabel: 'Add',
      onDone: ok
          ? () =>
                Navigator.of(context)
                    .pop((_name.text.trim(), _token.text.trim()))
          : null,
      child: ListView(
        children: [
          CupertinoListSection.insetGrouped(
            backgroundColor: FemmeColors.washC,
            decoration: sectionBox(context),
            footer: sectionFooter(
              context,
              'Name: lowercase letters, digits and -, up to 32. The GitHub token is optional: '
              'without one its clones push as the box.',
            ),
            children: [
              Padding(
                padding: const EdgeInsets.all(10),
                child: CupertinoTextField(
                  decoration: fieldBox(context),
                  controller: _name,
                  autofocus: true,
                  autocorrect: false,
                  placeholder: 'name',
                  onChanged: (_) => setState(() {}),
                ),
              ),
              Padding(
                padding: const EdgeInsets.all(10),
                child: CupertinoTextField(
                  decoration: fieldBox(context),
                  controller: _token,
                  autocorrect: false,
                  obscureText: true,
                  placeholder: 'GitHub token (optional)',
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }
}

/// The key vault (`femmed keys`, `docs/keys.md`): each key's name and what it is for. The eye
/// asks the phone to check who holds it, then the box for the value, which stays on screen for
/// 30 seconds ([SecretHolder]). Hidden on a box too old to show a value.
class VaultKeysSection extends StatefulWidget {
  const VaultKeysSection({super.key, this.auth = const LocalDeviceAuth()});
  final DeviceAuth auth;

  @override
  State<VaultKeysSection> createState() => _VaultKeysSectionState();
}

class _VaultKeysSectionState extends State<VaultKeysSection>
    with Polling, SecretHolder {
  List<VaultKey>? _keys;
  String? _error;

  /// The box answered an apps route, so it knows the vault's request too. Until then the request
  /// is not sent: a box that does not know a request drops the connection (D2 in
  /// `docs/00_STATE.md`), and the apps routes came after the vault's.
  bool _known = false;
  bool _old = false;

  @override
  Duration get every => const Duration(seconds: 30);

  @override
  Future<void> poll() async {
    final link = Femme.of(context).link;
    try {
      if (!_known) {
        await boardCall(link.req, 'GET', '/api/apps/events?last=1');
        _known = true;
      }
      final keys = parseVaultKeys((await link.req(Req.vaultKeys)).vaultKeys);
      if (mounted) {
        setState(() {
          _keys = keys;
          _error = null;
          _old = false;
        });
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _old = !_known && appsTooOld(e);
          _error = describeAppsError(e);
        });
      }
    }
  }

  Widget _row(VaultKey k, Color muted) {
    final shown = hold.valueOf(k.name) != null;
    return Padding(
      key: ValueKey('vault-${k.name}'),
      padding: const EdgeInsets.fromLTRB(20, 8, 4, 8),
      child: Row(
        children: [
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                SelectText(
                  k.name,
                  style: monoStyle.copyWith(fontWeight: FontWeight.w700),
                ),
                if (k.about.isNotEmpty)
                  Text(k.about, style: TextStyle(fontSize: 13, color: muted)),
                if (shown)
                  RevealedValue(hold: hold, name: k.name)
                else
                  Text(
                    secretMask,
                    style: TextStyle(fontSize: 13, color: muted),
                  ),
              ],
            ),
          ),
          if (!shown)
            RevealButton(
              name: k.name,
              onPressed: () => reveal(
                auth: widget.auth,
                name: k.name,
                path: vaultRevealPath(k.name),
              ),
            ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    if (_old) return const SizedBox.shrink();
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final keys = _keys;
    return CupertinoListSection.insetGrouped(
      backgroundColor: FemmeColors.washC,
      decoration: sectionBox(context),
      header: const Text('Key vault'),
      footer: sectionFooter(
        context,
        'Keys agents use by name. A value is shown for 30 seconds, after the phone checked it is you.',
      ),
      children: [
        if (keys == null && _error == null)
          const CupertinoListTile(title: CupertinoActivityIndicator()),
        if (_error != null)
          CupertinoListTile(
            title: Text(_error!, maxLines: 2, style: TextStyle(color: muted)),
          ),
        if (keys != null && keys.isEmpty)
          CupertinoListTile(
            title: Text('no keys in the vault', style: TextStyle(color: muted)),
          ),
        for (final k in keys ?? const <VaultKey>[]) _row(k, muted),
      ],
    );
  }
}
