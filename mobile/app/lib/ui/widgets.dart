import 'dart:async';

import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';

import '../net/link.dart';
import '../net/models.dart' hide Row;
import '../net/rpc.dart';
import '../state/box.dart';
import 'chat.dart';
import 'chat/look.dart' show toast;
import 'femme.dart';
import 'files.dart';
import 'follow.dart';
import 'link_status.dart';
import 'terminal.dart';
import 'theme.dart';
import 'desk.dart';

/// The desktop's lanes (`desktop/src/sidebar.rs` `Lane::of`): working, needs you (amber), idle
/// or starting (queue), failed (interrupted, paused, crashed, failed: red), closed.
Color statusColor(Session s) {
  if (s.status == SessionStatus.working) return FemmeColors.work;
  if (s.needsYou) return FemmeColors.pause;
  return switch (s.status) {
    SessionStatus.interrupted ||
    SessionStatus.paused ||
    SessionStatus.failed ||
    SessionStatus.crashed => FemmeColors.bad,
    SessionStatus.closed => FemmeColors.done,
    _ => FemmeColors.queue,
  };
}

/// The status dot: an 8 px filled circle in the lane colour, with a hairline a shade darker so
/// the pale idle grey still reads on a white card. VoiceOver says [label], or the lane's word.
class StatusDot extends StatelessWidget {
  const StatusDot(this.color, {super.key, this.label});
  final Color color;

  /// What VoiceOver says; null: the lane's word for [color] ([laneWord]).
  final String? label;

  @override
  Widget build(BuildContext context) => Semantics(
    label: label ?? laneWord(color),
    child: Container(
      width: 8,
      height: 8,
      decoration: BoxDecoration(
        color: color,
        shape: BoxShape.circle,
        border: Border.all(
          color: Color.lerp(color, const Color(0xFF000000), .25)!,
          width: .5,
        ),
      ),
    ),
  );
}

/// The word for a lane colour ([statusColor]): `working`, `needs you`, `idle`, `failed`,
/// `closed`, `pull request`; `status` for any other colour.
String laneWord(Color c) => switch (c) {
  FemmeColors.work => 'working',
  FemmeColors.pause => 'needs you',
  FemmeColors.queue => 'idle',
  FemmeColors.bad => 'failed',
  FemmeColors.done => 'closed',
  FemmeColors.pr => 'pull request',
  _ => 'status',
};

class SessionTile extends StatelessWidget {
  const SessionTile(this.session, {super.key, this.subtitle, this.onTap});
  final Session session;
  final String? subtitle;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) => ListRow(
    leading: StatusDot(statusColor(session), label: wireStatus(session)),
    leadingSize: 8,
    title: Text(session.title),
    subtitle: Text(
      subtitle ?? '${wireStatus(session)} · ${session.cwd}',
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
    ),
    onTap: onTap,
  );
}

String wireStatus(Session s) => s.needsYou ? 'needs you' : s.status.name;

/// The status word a row shows and VoiceOver says: `needs you`, `done`, `working`, else the
/// status name (`idle`, `paused`, `failed`, …).
String statusWord(Session s) {
  if (s.needsYou) return 'needs you';
  if (s.attention == Attention.done) return 'done';
  return switch (s.status) {
    SessionStatus.working || SessionStatus.starting => 'working',
    final st => st.name,
  };
}

/// `ws 41 ms · femmed 0.9.1` (`online · …` before the first round-trip sample) / `connecting…` /
/// `offline: <why>` / `not enrolled: pair again` (the box refused this phone's token; tapping the
/// line opens the pairing screen).
String linkLine(LinkState s) => switch (s.phase) {
  LinkPhase.offline when s.notEnrolled => 'not enrolled: pair again',
  LinkPhase.online =>
    '${s.rtt == null ? 'online' : 'ws ${rttText(s.rtt!)}'}'
        '${s.serverVersion == null ? '' : ' · femmed ${s.serverVersion}'}',
  LinkPhase.connecting => 'connecting…',
  LinkPhase.offline =>
    'offline${s.reason == null ? '' : ': ${s.reason}'}${_retry(s.retryAt)}',
};

/// A round-trip time in whole milliseconds: `41 ms`.
String rttText(Duration d) => '${(d.inMicroseconds / 1000).round()} ms';

String _retry(DateTime? at) {
  if (at == null) return '';
  final s = at.difference(DateTime.now()).inSeconds;
  return s > 0 ? ' · retry in $s s' : '';
}

Color linkColor(LinkState s) => switch (s.phase) {
  LinkPhase.online => FemmeColors.work,
  LinkPhase.connecting => FemmeColors.pause,
  LinkPhase.offline => FemmeColors.bad,
};

/// A tab's page: large title, the link line under it (tap: [openLinkStatus]), then [slivers].
class TabPage extends StatelessWidget {
  const TabPage({
    super.key,
    required this.title,
    required this.status,
    required this.slivers,
    this.leading,
    this.trailing,
    this.onRefresh,
    this.dot,
  });
  final String title;
  final String status;
  final List<Widget> slivers;
  final Widget? leading;
  final Widget? trailing;
  final Future<void> Function()? onRefresh;

  /// A coloured dot before [status] (the link's phase).
  final Color? dot;

  @override
  Widget build(BuildContext context) => CupertinoPageScaffold(
    // The desk under everything, the header included; the rest lies on one sheet of paper that
    // scrolls with the page.
    backgroundColor: FemmeColors.deskC.resolveFrom(context),
    child: CustomScrollView(
      physics: const AlwaysScrollableScrollPhysics(),
      slivers: [
        CupertinoSliverNavigationBar(
          largeTitle: Text(title),
          leading: leading,
          trailing: trailing,
          backgroundColor: FemmeColors.deskC.resolveFrom(context),
          border: null,
        ),
        if (onRefresh != null)
          CupertinoSliverRefreshControl(onRefresh: onRefresh),
        SliverPaper(
          slivers: [
            SliverToBoxAdapter(
              child: LinkLine(status: status, dot: dot),
            ),
            ...slivers,
          ],
        ),
        const SliverPadding(padding: EdgeInsets.only(bottom: 8)),
      ],
    ),
  );
}

/// How the link to the box does, in a line; a tap opens [openLinkStatus].
class LinkLine extends StatelessWidget {
  const LinkLine({
    super.key,
    required this.status,
    this.dot,
    this.centered = false,
  });
  final String status;

  /// A coloured dot before [status] (the link's phase).
  final Color? dot;

  /// In the middle of its row, as wide as its words (the home's one status line). The home is
  /// the desk, so its words take the desk's quiet colour.
  final bool centered;

  @override
  Widget build(BuildContext context) {
    final words = Text(
      status,
      maxLines: 2,
      overflow: TextOverflow.ellipsis,
      textAlign: centered ? TextAlign.center : TextAlign.start,
      style: TextStyle(
        fontSize: 13,
        color: (centered ? FemmeColors.onDeskC : FemmeColors.mutedC)
            .resolveFrom(context),
      ),
    );
    return GestureDetector(
      key: const ValueKey('link-line'),
      behavior: HitTestBehavior.opaque,
      onTap: () => openLinkStatus(context),
      child: ConstrainedBox(
        constraints: BoxConstraints(minHeight: centered ? 44 : 0),
        child: Padding(
          padding: const EdgeInsets.fromLTRB(20, 4, 20, 4),
          child: Row(
            mainAxisSize: centered ? MainAxisSize.min : MainAxisSize.max,
            children: [
              if (dot != null) ...[
                // the line beside it says the same in words
                ExcludeSemantics(child: StatusDot(dot!)),
                const SizedBox(width: 8),
              ],
              centered ? Flexible(child: words) : Expanded(child: words),
            ],
          ),
        ),
      ),
    );
  }
}

/// The rows of a list section: a block of the wash set into the page's paper. Pass it as the
/// section's `decoration`, with `backgroundColor: FemmeColors.paperC` beside it; [inset] is for
/// `CupertinoListSection.insetGrouped`, whose rows have round corners.
BoxDecoration sectionBox(BuildContext context, {bool inset = true}) =>
    BoxDecoration(
      color: FemmeColors.washC.resolveFrom(context),
      borderRadius: inset ? const BorderRadius.all(Radius.circular(10)) : null,
    );

/// The box of a text field that stands by itself: paper with a hair line, in place of the
/// system's white or black one. One that is off ([on] false) has the ground of a block instead.
BoxDecoration fieldBox(BuildContext context, {bool on = true}) => BoxDecoration(
  color: (on ? FemmeColors.paperC : FemmeColors.washC).resolveFrom(context),
  border: Border.all(color: FemmeColors.lineC.resolveFrom(context)),
  borderRadius: const BorderRadius.all(Radius.circular(8)),
);

/// The words in an empty field (the system's own are too faint to read).
TextStyle fieldHint(BuildContext context) => TextStyle(
  fontWeight: FontWeight.w400,
  color: FemmeColors.mutedC.resolveFrom(context),
);

/// A section footer as iOS sets it: footnote (13 pt), secondary label colour. Pass it as an
/// inset grouped section's `footer`, which already gives it the side margins.
Widget sectionFooter(BuildContext context, String text) => Text(
  text,
  style: TextStyle(
    fontSize: 13,
    height: 1.25,
    color: FemmeColors.mutedC.resolveFrom(context),
  ),
);

/// A titled list section, or nothing when [children] is empty.
Widget section(String header, List<Widget> children, {Widget? footer}) =>
    SliverToBoxAdapter(
      child: children.isEmpty
          ? const SizedBox.shrink()
          : Builder(
              builder: (context) => CupertinoListSection.insetGrouped(
                backgroundColor: FemmeColors.paperC,
                decoration: sectionBox(context),
                header: Text(header),
                footer: footer,
                children: children,
              ),
            ),
    );

/// A quiet centred line for empty states.
Widget emptyLine(String text) => SliverFillRemaining(
  hasScrollBody: false,
  child: Center(
    child: Builder(
      builder: (context) => Text(
        text,
        style: TextStyle(color: FemmeColors.mutedC.resolveFrom(context)),
      ),
    ),
  ),
);

// ---- small helpers ----

/// A shell, or an agent run in its TUI: its centre is the terminal, not the chat
/// (`desktop/src/app.rs` shows a `TerminalView` for these).
bool opensTerminal(Session? s) =>
    s != null && (s.agent == Agent.shell || s.mode == Mode.tui);

/// What tapping a session opens: [TerminalScreen] for a shell or TUI session, else [ChatScreen]
/// (also while the store has not seen the session yet).
Widget sessionScreen(Session? s, String sid) => Following(
  sid: sid,
  child: opensTerminal(s) ? TerminalScreen(sid: sid) : ChatScreen(sid: sid),
);

/// Opens a session over the whole screen, the row of places included (its message box takes the
/// row's place): the terminal for a shell or TUI session, the chat otherwise.
Future<void> pushChat(BuildContext context, String sid) {
  final s = Femme.of(context).store.session(sid);
  return Navigator.of(
    context,
    rootNavigator: true,
  ).push(CupertinoPageRoute<void>(builder: (_) => sessionScreen(s, sid)));
}

void tapHaptic() => HapticFeedback.selectionClick();
void actionHaptic() => HapticFeedback.mediumImpact();

/// `now`, `5m`, `3h`, `2d` ago from [now].
String ago(DateTime t, {DateTime? now}) {
  final d = (now ?? DateTime.now()).difference(t);
  if (d.inMinutes < 1) return 'now';
  if (d.inHours < 1) return '${d.inMinutes}m';
  if (d.inDays < 1) return '${d.inHours}h';
  return '${d.inDays}d';
}

/// `4:05`, `1:02:03`: an elapsed time.
String elapsed(Duration d) {
  final s = d.inSeconds.clamp(0, 1 << 31);
  final h = s ~/ 3600, m = (s % 3600) ~/ 60, sec = s % 60;
  final mm = h > 0 ? m.toString().padLeft(2, '0') : '$m';
  return '${h > 0 ? '$h:' : ''}$mm:${sec.toString().padLeft(2, '0')}';
}

/// `/home/<u>`, `/Users/<u>` and `/root` as `~`.
String homeShort(String path) {
  final p = path.endsWith('/') && path.length > 1
      ? path.substring(0, path.length - 1)
      : path;
  final m = RegExp(r'^(/home/[^/]+|/Users/[^/]+|/root)(/.*)?$').firstMatch(p);
  if (m == null) return p;
  return '~${m.group(2) ?? ''}';
}

/// Asks before a destructive or irreversible action. True when confirmed.
Future<bool> confirmAction(
  BuildContext context, {
  required String title,
  String? message,
  required String action,
  bool destructive = true,
}) async {
  final ok = await showCupertinoDialog<bool>(
    context: context,
    builder: (c) => AskDialog(
      title: Text(title),
      content: message == null ? null : Text(message),
      actions: [
        AskAction(
          isDefaultAction: true,
          onPressed: () => Navigator.pop(c, false),
          child: const Text('Cancel'),
        ),
        AskAction(
          isDestructiveAction: destructive,
          onPressed: () => Navigator.pop(c, true),
          child: Text(action),
        ),
      ],
    ),
  );
  return ok ?? false;
}

/// Shows what went wrong with an action (`box too old for this` for `Unsupported`).
Future<void> showProblem(BuildContext context, String what, Object e) {
  HapticFeedback.heavyImpact();
  return showCupertinoDialog<void>(
    context: context,
    builder: (c) => AskDialog(
      title: Text(what),
      content: Text(describeError(e)),
      actions: [
        AskAction(
          isDefaultAction: true,
          onPressed: () => Navigator.pop(c),
          child: const Text('OK'),
        ),
      ],
    ),
  );
}

/// Says that a message did not go, and [why]; its [words] can be copied when they are in no box.
Future<void> showUnsent(BuildContext context, String why, {String words = ''}) {
  HapticFeedback.heavyImpact();
  return showCupertinoDialog<void>(
    context: context,
    builder: (c) => AskDialog(
      title: const Text('Not sent'),
      content: Text(words.isEmpty ? why : '$why\n\n$words'),
      actions: [
        if (words.isNotEmpty)
          AskAction(
            onPressed: () {
              Clipboard.setData(ClipboardData(text: words));
              Navigator.pop(c);
            },
            child: const Text('Copy the words'),
          ),
        AskAction(
          isDefaultAction: true,
          onPressed: () => Navigator.pop(c),
          child: const Text('OK'),
        ),
      ],
    ),
  );
}

/// A sheet page with Cancel leading and [doneLabel] trailing.
class SheetPage extends StatelessWidget {
  const SheetPage({
    super.key,
    required this.title,
    required this.child,
    this.onDone,
    this.doneLabel = 'Done',
    this.busy = false,
  });
  final String title;
  final Widget child;

  /// Null greys Done out.
  final VoidCallback? onDone;
  final String doneLabel;
  final bool busy;

  @override
  Widget build(BuildContext context) => CupertinoPageScaffold(
    backgroundColor: FemmeColors.deskC,
    navigationBar: CupertinoNavigationBar(
      automaticallyImplyLeading: false,
      middle: Text(title),
      leading: CupertinoButton(
        padding: EdgeInsets.zero,
        onPressed: () => Navigator.of(context).pop(),
        child: const Text('Cancel'),
      ),
      trailing: busy
          ? const CupertinoActivityIndicator()
          : CupertinoButton(
              padding: EdgeInsets.zero,
              onPressed: onDone,
              child: Text(
                doneLabel,
                style: const TextStyle(fontWeight: FontWeight.w600),
              ),
            ),
    ),
    child: DeskBody(child: child),
  );
}

/// One line of text in a sheet; null when cancelled.
Future<String?> textSheet(
  BuildContext context, {
  required String title,
  String initial = '',
  String placeholder = '',
}) {
  final ctl = TextEditingController(text: initial);
  return showCupertinoSheet<String>(
    context: context,
    scrollableBuilder: (c, _) => SheetPage(
      title: title,
      onDone: () => Navigator.of(c).pop(ctl.text),
      child: ListView(
        padding: const EdgeInsets.all(16),
        children: [
          CupertinoTextField(
            controller: ctl,
            autofocus: true,
            placeholder: placeholder,
            decoration: fieldBox(c),
            placeholderStyle: fieldHint(c),
            clearButtonMode: OverlayVisibilityMode.editing,
            onSubmitted: (v) => Navigator.of(c).pop(v),
          ),
        ],
      ),
    ),
  );
}

// ---- session actions ----

Future<void> renameSession(BuildContext context, Session s) async {
  final link = Femme.of(context).link;
  final v = await textSheet(
    context,
    title: 'Rename',
    initial: s.label ?? s.title,
    placeholder: 'label (empty clears it)',
  );
  if (v == null) return;
  final label = v.trim().isEmpty ? null : v.trim();
  try {
    await link.req(Req.sessionLabel(s.id, label));
    actionHaptic();
  } catch (e) {
    if (context.mounted) await showProblem(context, 'Rename failed', e);
  }
}

/// Asks, then ends the session for real (holder and agent stop). True when closed.
Future<bool> closeSession(BuildContext context, Session s) async {
  final link = Femme.of(context).link;
  final ok = await confirmAction(
    context,
    title: 'Close ${s.title}?',
    message: 'The agent stops and the session ends.',
    action: 'Close',
  );
  if (!ok) return false;
  try {
    await link.req(Req.sessionClose(s.id));
    actionHaptic();
    return true;
  } catch (e) {
    if (context.mounted) await showProblem(context, 'Close failed', e);
    return false;
  }
}

/// Whether the menus offer to mute `sid`: pushes are on for this phone (without them there is
/// nothing to turn off).
bool canMute(BuildContext context) => Femme.of(context).push?.on ?? false;

/// Turns the phone's pushes about one chat off or on (the box leaves it out of "needs you",
/// "finished" and Claude's own pushes), and says what it did.
Future<void> toggleMute(BuildContext context, String sid) async {
  final push = Femme.of(context).push;
  if (push == null) return;
  final mute = !push.isMuted(sid);
  actionHaptic();
  markUsed(context, 'mute chat: ${onOff(mute)}');
  await push.setMuted(sid, mute);
  if (!context.mounted) return;
  toast(
    context,
    mute
        ? 'Notifications for this chat are off'
        : 'Notifications for this chat are on',
  );
}

/// The menu line that goes with [toggleMute].
String muteLabel(BuildContext context, String sid) =>
    Femme.of(context).push?.isMuted(sid) ?? false
    ? 'Unmute notifications'
    : 'Mute notifications';

/// A chat that finished and was not looked at yet: `OK` is offered for it.
bool wantsOk(Session s) => !s.needsYou && s.attention == Attention.done;

/// The finished chats an `ok` went to (per store), with the state they were in then: a second
/// press while the box has not yet said anything new sends nothing.
final _okAt = Expando<Map<String, int>>('ok sent');

/// Says `ok` to a finished chat, once. It looks again at the moment of the press: the chat must
/// still be finished and not asking (the line may be older than that). The outbox keeps the word
/// under one id, so a bad connection does not make it two, and with no connection it goes when
/// there is one.
Future<void> okSession(BuildContext context, Session s) async {
  final store = Femme.of(context).store;
  final now = store.sessions[s.id];
  final sent = _okAt[store] ??= {};
  if (now == null || !wantsOk(now) || sent[s.id] == now.rev) return;
  sent[s.id] = now.rev;
  actionHaptic();
  try {
    await store.send(s.id, 'ok');
  } on LinkLost {
    // kept in the outbox: it shows in the chat and goes when the link is back
  } on TimeoutException {
    // the same
  } catch (e) {
    sent.remove(s.id);
    if (context.mounted) await showProblem(context, 'Not sent', e);
  }
}

/// A session row: tap opens the chat (the terminal for a shell / TUI session), swipe left closes
/// (confirmed), long-press opens a menu (OK for a finished chat, Rename, Terminal or Chat, Files,
/// Close).
class SessionActions extends StatelessWidget {
  const SessionActions({
    super.key,
    required this.session,
    required this.child,
    this.color,
    this.swipe = true,
  });
  final Session session;
  final Widget child;

  /// A swipe to the left closes the chat (after a yes). Off where a swipe means something else
  /// (the side menu, which a swipe closes).
  final bool swipe;

  /// The row's ground; the block of a list section when null.
  final Color? color;

  @override
  Widget build(BuildContext context) {
    return LayoutBuilder(
      builder: (context, box) => _row(context, box.maxWidth),
    );
  }

  Widget _row(BuildContext context, double width) {
    final s = session;
    final nav = Navigator.of(context);
    void go(Widget page) {
      Navigator.of(context, rootNavigator: true).pop();
      nav.push(CupertinoPageRoute<void>(builder: (_) => page));
    }

    return Dismissible(
      key: ValueKey('row-${s.id}'),
      direction: swipe ? DismissDirection.endToStart : DismissDirection.none,
      confirmDismiss: (_) => closeSession(context, s),
      background: Container(
        color: FemmeColors.badC.resolveFrom(context),
        alignment: Alignment.centerRight,
        padding: const EdgeInsets.symmetric(horizontal: 20),
        child: Text(
          'Close',
          style: TextStyle(
            color: FemmeColors.onDeepC.resolveFrom(context),
            fontWeight: FontWeight.w600,
          ),
        ),
      ),
      child: CupertinoContextMenu(
        enableHapticFeedback: true,
        actions: [
          if (wantsOk(s))
            HoldAction(
              trailingIcon: CupertinoIcons.checkmark,
              onPressed: () {
                Navigator.of(context, rootNavigator: true).pop();
                okSession(context, s);
              },
              child: const Text('OK'),
            ),
          HoldAction(
            trailingIcon: CupertinoIcons.pencil,
            onPressed: () {
              Navigator.of(context, rootNavigator: true).pop();
              renameSession(context, s);
            },
            child: const Text('Rename'),
          ),
          // The tap opens one of chat / terminal; the menu reaches the other.
          if (opensTerminal(s))
            HoldAction(
              trailingIcon: CupertinoIcons.bubble_left,
              onPressed: () => go(ChatScreen(sid: s.id)),
              child: const Text('Chat'),
            )
          else
            HoldAction(
              trailingIcon: CupertinoIcons.chevron_left_slash_chevron_right,
              onPressed: () => go(TerminalScreen(sid: s.id)),
              child: const Text('Terminal'),
            ),
          HoldAction(
            trailingIcon: CupertinoIcons.folder,
            onPressed: () => go(FilesScreen(sid: s.id)),
            child: const Text('Files'),
          ),
          if (canMute(context))
            HoldAction(
              trailingIcon: Femme.of(context).push!.isMuted(s.id)
                  ? CupertinoIcons.bell
                  : CupertinoIcons.bell_slash,
              onPressed: () {
                Navigator.of(context, rootNavigator: true).pop();
                toggleMute(context, s.id);
              },
              child: Text(muteLabel(context, s.id)),
            ),
          HoldAction(
            isDestructiveAction: true,
            trailingIcon: CupertinoIcons.xmark_circle,
            onPressed: () {
              Navigator.of(context, rootNavigator: true).pop();
              closeSession(context, s);
            },
            child: const Text('Close'),
          ),
        ],
        // The menu lifts the row out of the list into a box without a width; the row keeps
        // the width it had there, or one that fills its line could not be laid out.
        child: SizedBox(
          width: width.isFinite ? width : null,
          child: ColoredBox(
            color: color ?? FemmeColors.washC.resolveFrom(context),
            child: child,
          ),
        ),
      ),
    );
  }
}
