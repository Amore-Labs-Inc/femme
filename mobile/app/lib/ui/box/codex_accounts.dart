import 'dart:async';

import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';
import 'package:url_launcher/url_launcher.dart';

import '../../net/link.dart';
import '../../state/box.dart';
import '../femme.dart';
import '../theme.dart';
import '../widgets.dart';
import 'accounts.dart';
import 'poll.dart';
import 'prs.dart';

/// The box's Codex accounts (cswap for Codex, the daemon's `codex` key of `/api/accounts`): the
/// rows with their bars, caps, switch, disable, remove, rotation, and the device sign-in. Every
/// action answers with the accounts body, which replaces this card's state. Hidden when the
/// daemon has no `codex` key (it predates Codex accounts).
class CodexAccountsSection extends StatefulWidget {
  const CodexAccountsSection({super.key});

  @override
  State<CodexAccountsSection> createState() => _CodexAccountsSectionState();
}

class _CodexAccountsSectionState extends State<CodexAccountsSection>
    with Polling {
  CodexState? _state;

  /// The daemon answered without a `codex` key: no card at all.
  bool _absent = false;
  String? _error;
  bool _busy = false;

  /// Caps typed but not sent yet, by account number (sent 500 ms after the last change).
  final _pending = <int, (int?, int?)>{};
  Timer? _send;

  /// Reads the login while a device sign-in is waiting (the poll itself runs every 10 s).
  Timer? _wait;

  /// The link the caps are sent on, kept for the flush in [dispose].
  late Link _link;

  @override
  Duration get every => const Duration(seconds: 10);

  @override
  void didChangeDependencies() {
    _link = Femme.of(context).link;
    super.didChangeDependencies();
  }

  @override
  void dispose() {
    _send?.cancel();
    _wait?.cancel();
    _flushCaps();
    super.dispose();
  }

  Future<String> _call(String method, String path, {Object? body}) =>
      boardCall((r) => _link.req(r), method, path, body: body);

  @override
  Future<void> poll() async {
    try {
      final body = await _call('GET', '/api/accounts');
      if (mounted) _apply(body);
    } catch (e) {
      if (mounted) setState(() => _error = describeError(e));
    }
  }

  /// Takes the accounts body: the card's state, or no card when the body has no `codex` key.
  void _apply(String body) {
    final parsed = CodexState.fromBody(body);
    final before = _state?.login?.state;
    setState(() {
      _absent = parsed == null;
      _state = parsed;
      _error = null;
    });
    _syncWait(before);
  }

  /// A device sign-in waiting on the board is read every 2 s; done gives the haptic.
  void _syncWait(CodexLoginState? before) {
    final now = _state?.login?.state;
    final waiting = now == CodexLoginState.waiting;
    if (waiting && _wait == null) {
      _wait = Timer.periodic(const Duration(seconds: 2), (_) => poll());
    } else if (!waiting) {
      _wait?.cancel();
      _wait = null;
    }
    if (before == CodexLoginState.waiting && now == CodexLoginState.done) {
      actionHaptic();
    }
  }

  /// One action: its answer is the accounts body. A refusal shows as a problem with [what].
  Future<void> _act(
    String what,
    String method,
    String path, {
    Object? body,
    bool haptic = false,
  }) async {
    if (_busy) return;
    if (haptic) actionHaptic();
    setState(() => _busy = true);
    try {
      final text = await _call(method, path, body: body);
      if (mounted) _apply(text);
    } catch (e) {
      if (mounted) await showProblem(context, what, e);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  void _switch(CodexAccount a) => _act(
    'Switch failed',
    'POST',
    '/api/accounts/codex/switch',
    body: {'account': a.number},
    haptic: true,
  );

  void _disable(CodexAccount a) => _act(
    'Not saved',
    'POST',
    '/api/accounts/codex/disable',
    body: {'account': a.number, 'disabled': !a.disabled},
  );

  void _rotate(bool on) =>
      _act('Not saved', 'POST', '/api/accounts/codex/rotate', body: {'on': on});

  Future<void> _remove(CodexAccount a) async {
    final sure = await showCupertinoDialog<bool>(
      context: context,
      builder: (ctx) => CupertinoAlertDialog(
        title: Text('Remove ${a.title}?'),
        content: Text(
          a.active
              ? 'Its sign-in is deleted from the box. Codex goes on with '
                    'another account, or is signed out when this is the only one.'
              : 'Its sign-in is deleted from the box.',
        ),
        actions: [
          CupertinoDialogAction(
            onPressed: () => Navigator.pop(ctx, false),
            child: const Text('Cancel'),
          ),
          CupertinoDialogAction(
            isDestructiveAction: true,
            onPressed: () => Navigator.pop(ctx, true),
            child: const Text('Remove'),
          ),
        ],
      ),
    );
    if (sure != true) return;
    await _act('Remove failed', 'DELETE', '/api/accounts/codex/${a.number}');
  }

  /// `+ add`: starts the device sign-in; the link and code show in the card.
  void _add() => _act(
    'Sign-in not started',
    'POST',
    '/api/accounts/codex/login',
    body: const <String, Object>{},
    haptic: true,
  );

  void _cancelLogin() =>
      _act('Cancel failed', 'DELETE', '/api/accounts/codex/login');

  (int?, int?) _capOf(CodexAccount a) => _pending[a.number] ?? a.capSet;

  /// The stepper has already clicked ([CapStepper] haptics each step).
  void _setCap(int account, (int?, int?) v) {
    setState(() => _pending[account] = v);
    _send?.cancel();
    _send = Timer(const Duration(milliseconds: 500), _flushCaps);
  }

  void _flushCaps() {
    if (_pending.isEmpty) return;
    final todo = Map.of(_pending);
    _pending.clear();
    for (final e in todo.entries) {
      final (five, weekly) = e.value;
      if (!validCodexCaps(e.value)) continue;
      _call(
            'POST',
            '/api/accounts/codex/caps',
            body: {'account': e.key, 'five_hour': five, 'weekly': weekly},
          )
          .then((text) {
            if (mounted) _apply(text);
          })
          .catchError((Object err) {
            if (mounted) showProblem(context, 'Cap not saved', err);
          });
    }
  }

  @override
  Widget build(BuildContext context) {
    if (_absent) return const SizedBox.shrink();
    final codex = _state;
    final now = DateTime.now();
    final login = codex?.login;
    final signingIn = login != null && login.state == CodexLoginState.waiting;
    return CupertinoListSection.insetGrouped(
      backgroundColor: FemmeColors.washC,
      decoration: sectionBox(context),
      header: const Text('Codex accounts'),
      footer: codex == null
          ? null
          : sectionFooter(
              context,
              'Caps: the box moves to another account when one reaches them '
              '($capMin–$capMax %, empty = default $codexCapDefault %). '
              '${codex.rotate ? 'Rotation is on.' : 'Rotation is off: no automatic switch.'}',
            ),
      children: [
        if (codex == null && _error == null)
          const CupertinoListTile(title: CupertinoActivityIndicator()),
        if (codex == null && _error != null)
          CupertinoListTile(
            title: Text(
              _error!,
              style: TextStyle(color: FemmeColors.mutedC.resolveFrom(context)),
            ),
          ),
        if (codex != null)
          for (final a in codex.accounts)
            _CodexRow(
              account: a,
              now: now,
              busy: _busy,
              caps: _capOf(a),
              onSwitch: a.active ? null : () => _switch(a),
              onDisable: () => _disable(a),
              onRemove: () => _remove(a),
              onCap: (v) => _setCap(a.number, v),
            ),
        if (codex != null)
          CupertinoListTile(
            title: const Text('Rotate when a cap is reached'),
            trailing: CupertinoSwitch(
              value: codex.rotate,
              onChanged: _busy ? null : _rotate,
            ),
          ),
        if (codex != null &&
            login != null &&
            login.state != CodexLoginState.done)
          _CodexLoginView(login: login, onCancel: _busy ? null : _cancelLogin),
        if (codex != null)
          CupertinoListTile(
            leading: const Icon(CupertinoIcons.add_circled),
            title: const Text('Add Codex account'),
            onTap: _busy || signingIn ? null : _add,
          ),
      ],
    );
  }
}

/// One Codex account: number, email, active/disabled chips, bars, the note, caps and the
/// actions. A disabled account is dimmed but its actions stay (to enable it again).
class _CodexRow extends StatelessWidget {
  const _CodexRow({
    required this.account,
    required this.now,
    required this.busy,
    required this.caps,
    required this.onSwitch,
    required this.onDisable,
    required this.onRemove,
    required this.onCap,
  });
  final CodexAccount account;
  final DateTime now;
  final bool busy;
  final (int?, int?) caps;
  final VoidCallback? onSwitch;
  final VoidCallback onDisable;
  final VoidCallback? onRemove;
  final void Function((int?, int?)) onCap;

  @override
  Widget build(BuildContext context) {
    final a = account;
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final note = a.note;
    final usageNote = a.usageNote(now);
    return Opacity(
      opacity: a.disabled ? .5 : 1,
      child: Padding(
        padding: const EdgeInsets.fromLTRB(16, 10, 16, 10),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              children: [
                Expanded(
                  child: Text(
                    '${a.number}. ${a.title}',
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(fontWeight: FontWeight.w600),
                  ),
                ),
                if (a.active) const StatusChip('in use', FemmeColors.work),
                if (a.limited)
                  const StatusChip('limited', FemmeColors.pause, faint: true),
                if (a.disabled)
                  const StatusChip('disabled', FemmeColors.done, faint: true),
              ],
            ),
            if (a.plan != null)
              Text(a.plan!, style: TextStyle(color: muted, fontSize: 13)),
            if (a.fiveHour != null) UsageBar('5 h', a.fiveHour!, now),
            if (a.sevenDay != null) UsageBar('7 d', a.sevenDay!, now),
            if (usageNote != null)
              Padding(
                padding: const EdgeInsets.only(top: 4),
                child: Text(
                  usageNote,
                  style: TextStyle(color: muted, fontSize: 13),
                ),
              ),
            if (note != null)
              Padding(
                padding: const EdgeInsets.only(top: 4),
                child: Text(
                  note.$1,
                  style: TextStyle(
                    fontSize: 13,
                    fontWeight: FontWeight.w600,
                    color: note.$2 == Level.bad
                        ? FemmeColors.badC.resolveFrom(context)
                        : FemmeColors.warnTextC.resolveFrom(context),
                  ),
                ),
              ),
            Padding(
              padding: const EdgeInsets.only(top: 6),
              child: Row(
                children: [
                  Expanded(
                    child: CapStepper(
                      label: '5 h cap',
                      value: caps.$1,
                      fallback: a.caps.$1,
                      onChanged: busy ? (_) {} : (v) => onCap((v, caps.$2)),
                    ),
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: CapStepper(
                      label: '7 d cap',
                      value: caps.$2,
                      fallback: a.caps.$2,
                      onChanged: busy ? (_) {} : (v) => onCap((caps.$1, v)),
                    ),
                  ),
                ],
              ),
            ),
            Row(
              mainAxisAlignment: MainAxisAlignment.end,
              children: [
                if (onSwitch != null)
                  _SmallAction('Switch', onSwitch: busy ? null : onSwitch),
                _SmallAction(
                  a.disabled ? 'Enable' : 'Disable',
                  onSwitch: busy ? null : onDisable,
                ),
                _SmallAction(
                  'Remove',
                  onSwitch: busy ? null : onRemove,
                  color: FemmeColors.badC.resolveFrom(context),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }
}

class _SmallAction extends StatelessWidget {
  const _SmallAction(this.label, {required this.onSwitch, this.color});
  final String label;
  final VoidCallback? onSwitch;
  final Color? color;

  @override
  Widget build(BuildContext context) => CupertinoButton(
    sizeStyle: CupertinoButtonSize.small,
    padding: const EdgeInsets.only(left: 8),
    minimumSize: const Size(44, 44),
    onPressed: onSwitch,
    child: Text(label, style: color == null ? null : TextStyle(color: color)),
  );
}

/// The device sign-in in progress: the link to open, the one-time code to copy, cancel. A failed
/// one shows its message. The code is shown here and nowhere else (never logged or toasted).
class _CodexLoginView extends StatelessWidget {
  const _CodexLoginView({required this.login, required this.onCancel});
  final CodexLogin login;
  final VoidCallback? onCancel;

  Future<void> _open(String url) async {
    final u = Uri.tryParse(url);
    if (u != null) await launchUrl(u, mode: LaunchMode.externalApplication);
  }

  @override
  Widget build(BuildContext context) {
    final muted = FemmeColors.mutedC.resolveFrom(context);
    if (login.state == CodexLoginState.failed) {
      return CupertinoListTile(
        title: Text(
          login.message.isEmpty ? 'sign-in failed' : login.message,
          style: TextStyle(
            color: FemmeColors.badC.resolveFrom(context),
            fontSize: 13,
          ),
        ),
      );
    }
    final url = login.url;
    final code = login.code;
    if (url == null) {
      return CupertinoListTile(
        leading: const CupertinoActivityIndicator(),
        title: Text('getting the sign-in link', style: TextStyle(color: muted)),
      );
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(16, 10, 16, 4),
          child: Text(
            url,
            maxLines: 2,
            overflow: TextOverflow.ellipsis,
            style: TextStyle(
              fontFamily: monoFamily,
              fontFamilyFallback: monoFallback,
              fontSize: 12,
              color: muted,
            ),
          ),
        ),
        Row(
          children: [
            Expanded(
              child: CupertinoButton(
                onPressed: () => _open(url),
                child: const Text('Open link'),
              ),
            ),
            Expanded(
              child: CupertinoButton(
                onPressed: () {
                  Clipboard.setData(ClipboardData(text: url));
                  tapHaptic();
                },
                child: const Text('Copy link'),
              ),
            ),
          ],
        ),
        if (code != null)
          Row(
            children: [
              Expanded(
                child: Padding(
                  padding: const EdgeInsets.only(left: 16),
                  child: Text(
                    code,
                    style: TextStyle(
                      fontFamily: monoFamily,
                      fontFamilyFallback: monoFallback,
                      fontSize: 20,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                ),
              ),
              CupertinoButton(
                onPressed: () {
                  Clipboard.setData(ClipboardData(text: code));
                  tapHaptic();
                },
                child: const Text('Copy code'),
              ),
            ],
          ),
        Padding(
          padding: const EdgeInsets.fromLTRB(16, 4, 16, 6),
          child: Text(
            'Sign in on the page, enter the code, then wait here.',
            style: TextStyle(color: muted, fontSize: 13),
          ),
        ),
        CupertinoListTile(
          title: Text(
            'Cancel sign-in',
            style: TextStyle(color: FemmeColors.badC.resolveFrom(context)),
          ),
          onTap: onCancel,
        ),
      ],
    );
  }
}
