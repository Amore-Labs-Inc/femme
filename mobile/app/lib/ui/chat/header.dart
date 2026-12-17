/// The chat's header: the title (tap = session info), the status / model / permission line
/// under it, and the `…` menu (terminal, files, info, rename, close).
library;

import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';

import '../../net/models.dart' hide Row;
import '../../net/rpc.dart';
import '../../state/chat.dart';
import '../femme.dart';
import '../files.dart';
import '../new_chat.dart';
import '../session_info.dart';
import '../terminal.dart';
import '../widgets.dart';
import 'look.dart';
import 'turns.dart';

ObstructingPreferredSizeWidget chatNavBar(BuildContext context, String sid) {
  final s = Femme.of(context).store.sessions[sid];
  return CupertinoNavigationBar(
    middle: Semantics(
      button: true,
      hint: 'session info',
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: () => showSessionInfo(context, sid),
        child: ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 44),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              Flexible(
                child: Text(
                  s == null ? 'chat' : sessionTitle(s),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
              ),
              const SizedBox(width: 4),
              Icon(
                CupertinoIcons.info_circle,
                size: 16,
                color: muted(context),
                semanticLabel: 'session info',
              ),
            ],
          ),
        ),
      ),
    ),
    trailing: Semantics(
      label: 'more actions',
      button: true,
      excludeSemantics: true,
      child: CupertinoButton(
        padding: EdgeInsets.zero,
        minimumSize: const Size(44, 44),
        onPressed: () => showChatMenu(context, sid),
        child: const Icon(CupertinoIcons.ellipsis_circle),
      ),
    ),
  );
}

/// The line under the header: status dot and word, model · effort, permission mode.
class SubtitleStrip extends StatelessWidget {
  const SubtitleStrip({super.key, required this.sid});
  final String sid;

  @override
  Widget build(BuildContext context) {
    final f = Femme.of(context);
    final s = f.store.sessions[sid];
    if (s == null) {
      return Padding(
        padding: const EdgeInsets.all(8),
        child: Text(
          f.link.isOnline ? 'loading…' : linkLine(f.link.state.value),
          style: mono(context, size: 12, color: muted(context)),
        ),
      );
    }
    final claude = s.agent == Agent.claude;
    return Container(
      decoration: BoxDecoration(
        border: Border(
          bottom: BorderSide(
            color: separator(context),
            width: hairline(context),
          ),
        ),
      ),
      padding: const EdgeInsets.symmetric(horizontal: 12),
      child: Wrap(
        spacing: 8,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          Padding(
            padding: const EdgeInsets.symmetric(vertical: 8),
            child: Chip(
              label: f.link.isOnline ? wireStatus(s) : 'offline',
              color: statusColor(s),
            ),
          ),
          if (s.agent != Agent.shell) Chip(label: modelEffort(s)),
          // pushes about this chat are off: a tap turns them back on
          if (f.push?.isMuted(sid) ?? false)
            Chip(
              label: 'notifications off',
              color: muted(context),
              onTap: () => toggleMute(context, sid),
            ),
          if (claude)
            Chip(
              label: permissionLabel(s.permission),
              color: permissionColor(s.permission),
              onTap: () async {
                final err = await cyclePermission(f.link, sid);
                if (err != null && context.mounted) {
                  toast(context, 'permission mode: $err');
                }
              },
            ),
        ],
      ),
    );
  }
}

/// The request that forks [s]: a copy of its conversation as a chat of its own, on the same
/// engine and in the same folder. Null when it cannot be forked: a shell, a terminal, or a chat
/// whose engine has not named its conversation yet.
Object? forkOf(Session s) {
  final sid = s.agentSid;
  if (s.agent == Agent.shell || s.mode != Mode.headless) return null;
  if (sid == null || sid.isEmpty) return null;
  return Req.sessionCreate(
    cwd: s.cwd,
    agent: s.agent,
    resume: sid,
    fork: true,
  );
}

Future<void> showChatMenu(BuildContext context, String sid) async {
  final f = Femme.of(context);
  final foreground = hasForegroundTask(f.store.items(sid), (i) => i.bodyJson);
  final s = f.store.sessions[sid];
  final canFork = s != null && forkOf(s) != null;
  final pick = await showCupertinoModalPopup<String>(
    context: context,
    builder: (ctx) => CupertinoActionSheet(
      actions: [
        if (foreground)
          CupertinoActionSheetAction(
            onPressed: () => Navigator.pop(ctx, 'background'),
            child: const Text('Background all'),
          ),
        for (final (k, label) in [
          ('terminal', 'Terminal'),
          ('files', 'Files'),
          ('info', 'Session info'),
          ('rename', 'Rename'),
          if (canFork) ('fork', 'Fork'),
          if (canMute(context)) ('mute', muteLabel(context, sid)),
        ])
          CupertinoActionSheetAction(
            onPressed: () => Navigator.pop(ctx, k),
            child: Text(label),
          ),
        CupertinoActionSheetAction(
          isDestructiveAction: true,
          onPressed: () => Navigator.pop(ctx, 'close'),
          child: const Text('Close chat'),
        ),
      ],
      cancelButton: CupertinoActionSheetAction(
        onPressed: () => Navigator.pop(ctx),
        child: const Text('Cancel'),
      ),
    ),
  );
  if (!context.mounted) return;
  final nav = Navigator.of(context);
  switch (pick) {
    case 'background':
      backgroundAll(context, sid);
    case 'terminal':
      nav.push(
        CupertinoPageRoute<void>(builder: (_) => TerminalScreen(sid: sid)),
      );
    case 'files':
      nav.push(CupertinoPageRoute<void>(builder: (_) => FilesScreen(sid: sid)));
    case 'info':
      showSessionInfo(context, sid);
    case 'rename':
      renameChat(context, sid);
    case 'fork':
      if (s != null) forkChat(context, s);
    case 'mute':
      toggleMute(context, sid);
    case 'close':
      closeChat(context, sid);
  }
}

/// Starts the fork of [s] and opens it; the chat itself goes on as it was.
Future<void> forkChat(BuildContext context, Session s) async {
  final create = forkOf(s);
  if (create != null) await startChat(context, create);
}

/// Moves every foreground task of the chat to the background (`Background` with no call id);
/// the turn goes on.
Future<void> backgroundAll(BuildContext context, String sid) async {
  HapticFeedback.selectionClick();
  try {
    await Femme.of(context).link.req(Req.background(sid), resend: false);
  } catch (e) {
    if (context.mounted) {
      toast(context, 'not moved to the background: ${errorText(e)}');
    }
  }
}

Future<void> renameChat(BuildContext context, String sid) async {
  final f = Femme.of(context);
  final s = f.store.sessions[sid];
  final text = TextEditingController(text: s?.label ?? '');
  final ok = await showCupertinoDialog<bool>(
    context: context,
    builder: (ctx) => CupertinoAlertDialog(
      title: const Text('Rename chat'),
      content: Padding(
        padding: const EdgeInsets.only(top: 8),
        child: CupertinoTextField(
          controller: text,
          autofocus: true,
          placeholder: s == null ? 'label' : sessionTitle(s),
          onSubmitted: (_) => Navigator.pop(ctx, true),
        ),
      ),
      actions: [
        CupertinoDialogAction(
          onPressed: () => Navigator.pop(ctx, false),
          child: const Text('Cancel'),
        ),
        CupertinoDialogAction(
          isDefaultAction: true,
          onPressed: () => Navigator.pop(ctx, true),
          child: const Text('Save'),
        ),
      ],
    ),
  );
  final t = text.text.trim();
  text.dispose();
  if (ok != true) return;
  try {
    await f.link.req(
      Req.sessionLabel(sid, t.isEmpty ? null : t),
      resend: false,
    );
  } catch (e) {
    if (context.mounted) toast(context, 'rename: ${errorText(e)}');
  }
}

Future<void> closeChat(BuildContext context, String sid) async {
  final f = Femme.of(context);
  final ok = await showCupertinoDialog<bool>(
    context: context,
    builder: (ctx) => CupertinoAlertDialog(
      title: const Text('Close this chat?'),
      content: const Text('It stops the agent.'),
      actions: [
        CupertinoDialogAction(
          onPressed: () => Navigator.pop(ctx, false),
          child: const Text('Cancel'),
        ),
        CupertinoDialogAction(
          isDestructiveAction: true,
          onPressed: () => Navigator.pop(ctx, true),
          child: const Text('Close chat'),
        ),
      ],
    ),
  );
  if (ok != true) return;
  try {
    await f.link.req(Req.sessionClose(sid), resend: false);
    if (context.mounted) Navigator.of(context).maybePop();
  } catch (e) {
    if (context.mounted) toast(context, 'close: ${errorText(e)}');
  }
}
