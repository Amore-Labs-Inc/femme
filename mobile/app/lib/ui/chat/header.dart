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
import '../notes/notes_page.dart';
import '../session_info.dart';
import '../terminal.dart';
import '../theme.dart';
import '../widgets.dart';
import 'look.dart';
import 'turns.dart';
import '../desk.dart';

ObstructingPreferredSizeWidget chatNavBar(BuildContext context, String sid) {
  final s = Femme.of(context).store.sessions[sid];
  return CupertinoNavigationBar(
    // the header is part of the desk
    backgroundColor: FemmeColors.deskC,
    border: null,
    middle: Semantics(
      button: true,
      hint: 'session info',
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: () => showSessionInfo(context, sid),
        child: ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 44, minWidth: 44),
          // the name alone: a tap on it opens what the box knows about the chat
          child: Center(
            widthFactor: 1,
            child: Text(
              s == null ? 'chat' : sessionTitle(s),
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
            ),
          ),
        ),
      ),
    ),
    trailing: Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        NotesButton(sid: sid),
        Semantics(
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
      ],
    ),
  );
}

/// The line under the header, there only while something is not fine: the chat is not loaded
/// yet, or the connection is down. State, model and permission mode are behind the `…`.
class SubtitleStrip extends StatelessWidget {
  const SubtitleStrip({super.key, required this.sid});
  final String sid;

  @override
  Widget build(BuildContext context) {
    final f = Femme.of(context);
    final known = f.store.sessions[sid] != null;
    if (known && f.link.isOnline) return const SizedBox.shrink();
    return Padding(
      padding: const EdgeInsets.all(8),
      child: Text(
        f.link.isOnline ? 'loading…' : linkLine(f.link.state.value),
        style: mono(context, size: 12, color: muted(context)),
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
  return Req.sessionCreate(cwd: s.cwd, agent: s.agent, resume: sid, fork: true);
}

Future<void> showChatMenu(BuildContext context, String sid) async {
  final f = Femme.of(context);
  final foreground = hasForegroundTask(f.store.items(sid), (i) => i.bodyJson);
  final s = f.store.sessions[sid];
  final canFork = s != null && forkOf(s) != null;
  final pick = await showCupertinoModalPopup<String>(
    context: context,
    builder: (ctx) => MenuSheet(
      // what the line under the header said: state, then model and effort
      message: s == null
          ? null
          : Text(
              [
                f.link.isOnline ? wireStatus(s) : 'offline',
                if (s.agent != Agent.shell) modelEffort(s),
              ].join(' · '),
            ),
      actions: [
        if (foreground)
          MenuAction(
            onPressed: () => Navigator.pop(ctx, 'background'),
            child: const Text('Background all'),
          ),
        for (final (k, label) in [
          ('terminal', 'Terminal'),
          ('files', 'Files'),
          ('info', 'Session info'),
          // a tap moves to the next mode, as the chip under the header did
          if (s?.agent == Agent.claude)
            ('permission', 'Permissions: ${permissionLabel(s!.permission)}'),
          ('rename', 'Rename'),
          if (canFork) ('fork', 'Fork'),
          if (canMute(context)) ('mute', muteLabel(context, sid)),
        ])
          MenuAction(
            onPressed: () => Navigator.pop(ctx, k),
            child: Text(label),
          ),
        MenuAction(
          isDestructiveAction: true,
          onPressed: () => Navigator.pop(ctx, 'close'),
          child: const Text('Close chat'),
        ),
      ],
      cancelButton: MenuAction(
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
    case 'permission':
      final err = await cyclePermission(f.link, sid);
      if (err != null && context.mounted) {
        toast(context, 'permission mode: $err');
      }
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
    builder: (ctx) => AskDialog(
      title: const Text('Rename chat'),
      content: Padding(
        padding: const EdgeInsets.only(top: 8),
        child: CupertinoTextField(
          controller: text,
          decoration: fieldBox(ctx),
          placeholderStyle: fieldHint(ctx),
          autofocus: true,
          placeholder: s == null ? 'label' : sessionTitle(s),
          onSubmitted: (_) => Navigator.pop(ctx, true),
        ),
      ),
      actions: [
        AskAction(
          onPressed: () => Navigator.pop(ctx, false),
          child: const Text('Cancel'),
        ),
        AskAction(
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
    builder: (ctx) => AskDialog(
      title: const Text('Close this chat?'),
      content: const Text('It stops the agent.'),
      actions: [
        AskAction(
          onPressed: () => Navigator.pop(ctx, false),
          child: const Text('Cancel'),
        ),
        AskAction(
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
