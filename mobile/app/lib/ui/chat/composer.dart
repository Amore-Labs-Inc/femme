/// The composer: a growing text field, `+` for files, prompt history, the `/` menu with the
/// `/model` picker, Stop while the agent works, and send (queue when idle, steer while working,
/// long-press = interrupt then send). Drafts are kept per chat.
library;

import 'dart:async';

import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';

import '../../net/link.dart';
import '../../net/models.dart' hide Row;
import '../../net/rpc.dart';
import '../../state/chat.dart';
import '../../state/store.dart';
import '../chat.dart' show ChatScreen;
import '../femme.dart';
import '../home/float_menu.dart';
import '../home/shapes.dart';
import '../theme.dart';
import 'attached.dart';
import 'held.dart';
import 'attachments.dart';
import 'look.dart';
import 'media.dart';
import 'slash.dart';
import 'ours.dart';
import 'watches.dart';
import '../desk.dart';
import '../photos/host.dart';

/// The user's earlier prompts of this session, newest first, without `Attached:` lines and FEMME's
/// notes, no repeats; what FEMME or another chat wrote is none of them.
List<String> promptHistory(List<Item> items, {int max = 20}) {
  final out = <String>[];
  for (final i in items.reversed) {
    if (i.kind != ItemKind.userMessage || i.parent != null) continue;
    final t = splitNote(splitAttached(i.text).text).said.trim();
    if (t.isEmpty ||
        t.startsWith(compactionPrefix) ||
        ((isFemmes(t) || fromChat(i.text) != null) && !isPasted(i.bodyJson)) ||
        out.contains(t)) {
      continue;
    }
    out.add(t);
    if (out.length >= max) break;
  }
  return out;
}

/// Whether stop takes the prompt back (the desktop's Esc rule, Claude Code's own): the newest
/// main-thread row that is not a note is still the user's message, so nothing of a reply has shown.
bool takesBack(List<Item> items) {
  for (final i in items.reversed) {
    if (i.parent != null ||
        i.kind == ItemKind.event ||
        i.kind == ItemKind.turnStart) {
      continue;
    }
    return i.kind == ItemKind.userMessage && i.status != ItemStatus.failed;
  }
  return false;
}

class Composer extends StatefulWidget {
  const Composer({super.key, required this.sid});
  final String sid;

  @override
  State<Composer> createState() => _ComposerState();
}

class _ComposerState extends State<Composer> {
  final _text = TextEditingController();
  final _focus = FocusNode();
  final _fieldKey = GlobalKey();
  late final DraftFiles _files;

  /// Send was pressed while files were still on their way.
  HeldSend? _held;
  late final Store _store;
  late final Requester _link;
  bool _hasFiles = false;
  Timer? _save;
  bool _loaded = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (!_hasFiles) {
      _hasFiles = true;
      final f = Femme.of(context);
      _store = f.store;
      _link = f.link;
      // a message sent here that still waits for its files
      final held = HeldSend.take(_store, widget.sid);
      _files = (held?.files ?? DraftFiles(f.link))..addListener(_rebuild);
      if (held != null) {
        _text.text = held.text;
        if (held.isWaiting) _hold(held);
      }
      // the box grows while it has the focus
      _focus.addListener(_rebuild);
    }
  }

  void _rebuild() {
    if (mounted) setState(() {});
  }

  @override
  void initState() {
    super.initState();
    _text.addListener(_onText);
    ChatController.loadDraft(widget.sid).then((d) {
      if (!mounted) return;
      if (_text.text.isEmpty && d.isNotEmpty) _text.text = d;
      _loaded = true;
    });
  }

  @override
  void dispose() {
    _save?.cancel();
    final held = _held;
    // Another box of this chat has the message by now: its words and files are not ours any more.
    final isTaken = held != null && !identical(held.box, this);
    if (_loaded && !isTaken) ChatController.saveDraft(widget.sid, _text.text);
    // a message that waits for its files goes on without the box, and keeps them
    if (held != null) {
      held.leave(this);
      _files.removeListener(_rebuild);
    } else {
      _files.dispose();
    }
    _text.dispose();
    _focus.dispose();
    super.dispose();
  }

  void _onText() {
    setState(() {});
    if (_held case final held?) {
      if (!identical(held.box, this)) return;
      held.text = _text.text;
    }
    if (!_loaded) return;
    _save?.cancel();
    _save = Timer(const Duration(milliseconds: 400), () {
      ChatController.saveDraft(widget.sid, _text.text);
    });
  }

  void _setText(String t) {
    _text.value = TextEditingValue(
      text: t,
      selection: TextSelection.collapsed(offset: t.length),
    );
    _focus.requestFocus();
  }

  Session? get _session => Femme.of(context).store.sessions[widget.sid];
  bool get _working => _session?.status == SessionStatus.working;

  /// Sends [text]; the error it failed with, or null.
  Future<Object?> _sendText(
    String text,
    PromptHow how, {
    List<DraftFile> files = const [],
  }) async {
    final store = _store;
    try {
      await sendWithFiles(
        store,
        _link,
        widget.sid,
        text,
        how: how,
        sent: files,
      );
      // The daemon stores no message for a `/command`: drop its bubble once accepted.
      if (text.startsWith('/')) {
        for (final o in store.outbox) {
          if (o.sid == widget.sid && o.text == text) store.discard(o.op);
        }
      }
      return null;
    } catch (e) {
      // the bubble shows the failure and offers retry
      return e;
    }
  }

  void _hold(HeldSend held) {
    _held = held;
    held.showIn(this, () {
      setState(() => _held = null);
      _send(interrupt: held.isInterrupt);
    });
  }

  void _takeBack() {
    HapticFeedback.selectionClick();
    _held?.takeBack();
    setState(() => _held = null);
  }

  Future<void> _send({bool interrupt = false}) async {
    final text = _text.text.trimRight();
    if (text.trim().isEmpty && _files.isEmpty) return;
    if (_files.uploading) {
      // it goes out by itself as soon as the files are up
      final held = HeldSend(
        _store,
        _link,
        widget.sid,
        _files,
        text: text,
        isInterrupt: interrupt,
      );
      setState(() => _hold(held));
      return held.start();
    }
    if (_files.failed) {
      return toast(context, 'an upload failed: retry or remove it');
    }
    if (_session?.agent == Agent.shell) {
      return toast(context, 'this is a shell: use the terminal');
    }
    // `/model` alone opens its picker
    if (text.trim() == '/model' && _files.isEmpty) return _modelSheet();
    final how = HeldSend.how(_store, widget.sid, text, isInterrupt: interrupt);
    interrupt ? HapticFeedback.mediumImpact() : HapticFeedback.lightImpact();
    // Kept with their bytes: an upload the box has swept since goes up again.
    final sent = [
      for (final f in _files.files)
        if (f.state == UploadState.ready) f,
    ];
    _files.clear();
    _text.clear();
    PhotoHost.maybeOf(context)?.close();
    ChatController.saveDraft(widget.sid, '');
    await _sendText(text, how, files: sent);
  }

  /// [m] as the pickers show it: a Claude family by the box's list of newest models.
  String _label(ModelChoice m) => m.labelIn(_store.claudeModels);

  /// A finished `/model` pick: a switch within the engine sends [modelPrompts]; another engine
  /// moves a chat that ran ([movePrompt]) and swaps one that never ran for a new chat.
  /// [keep]: the pick came from the chip, not from typing `/model`: the draft in the box stays,
  /// and goes along when the chat is swapped for a new one.
  Future<void> _pickModel(
    ModelChoice m,
    String? effort, {
    bool keep = false,
  }) async {
    HapticFeedback.lightImpact();
    final draft = keep ? _text.text : '';
    if (!keep) _text.clear();
    final s = _session;
    if (needsNewChat(s?.agent, m)) {
      // Another engine: a chat that ran ([chatRan], from its transcript) moves to it with its
      // history (the daemon refuses during a turn, and says why); one that surely never ran is
      // swapped for a new chat on it in its folder.
      if (s == null) return toast(context, 'no session');
      final store = _store;
      final ran = chatRan(
        store.transcriptKnown(widget.sid) ? store.items(widget.sid) : null,
        context: s.context != null,
        older: store.hasOlder(widget.sid),
      );
      if (ran) {
        final err = await _sendText(movePrompt(m, effort), PromptHow.queue);
        if (err != null && mounted) {
          toast(context, 'could not move to ${_label(m)}: ${errorText(err)}');
        }
        return;
      }
      final link = Femme.of(context).link;
      final nav = Navigator.of(context);
      try {
        final sid = (await link.req(freshChat(m, s.cwd, effort))).session;
        // a Codex model: the new Codex chat is told which (`/model astra high`)
        final first = afterFresh(m, effort);
        if (first != null) await link.req(Req.prompt(sid, first));
        if (draft.isNotEmpty) ChatController.saveDraft(sid, draft);
        await link.req(Req.sessionClose(widget.sid));
        await nav.pushReplacement(
          CupertinoPageRoute<void>(builder: (_) => ChatScreen(sid: sid)),
        );
      } catch (e) {
        if (mounted) toast(context, 'could not start ${_label(m)}: $e');
      }
      return;
    }
    for (final p in modelPrompts(m, effort)) {
      await _sendText(p, PromptHow.queue);
    }
  }

  /// `/model`'s picker: the engines' models under their names, the chat's own ticked, then the
  /// efforts of one that takes them (Codex's end at `ultra`). The pick goes to [_pickModel].
  Future<void> _modelSheet({bool typed = true}) async {
    // typed as `/model`: those words go; opened from the chip, a draft stays
    if (typed) {
      _text.clear();
      ChatController.saveDraft(widget.sid, '');
    }
    final s = _session;
    final now = currentModel(s?.agent, s?.model);
    final m = await showCupertinoModalPopup<ModelChoice>(
      context: context,
      builder: (ctx) => MenuSheet(
        title: const Text('Model'),
        actions: [
          for (final g in modelGroups) ...[
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 10, 16, 4),
              child: Text(
                g,
                style: TextStyle(
                  fontSize: 13,
                  color: FemmeColors.mutedC.resolveFrom(ctx),
                ),
              ),
            ),
            for (final c in models.where((c) => c.group == g))
              MenuAction(
                key: ValueKey('model-${c.name}'),
                isDefaultAction: c == now,
                onPressed: () => Navigator.pop(ctx, c),
                child: Text(c == now ? '${_label(c)}  ✓' : _label(c)),
              ),
          ],
        ],
        cancelButton: MenuAction(
          onPressed: () => Navigator.pop(ctx),
          child: const Text('Cancel'),
        ),
      ),
    );
    if (m == null || !mounted) return;
    if (!m.takesEffort) return _pickModel(m, null, keep: !typed);
    // Antigravity has the level in the model's id
    final mine = m != now
        ? null
        : m.gemini
        ? geminiLevel(s?.model)
        : s?.effort;
    final e = await showCupertinoModalPopup<String>(
      context: context,
      builder: (ctx) => MenuSheet(
        title: Text('${_label(m)}: how hard it thinks'),
        actions: [
          for (final e in m.efforts)
            MenuAction(
              key: ValueKey('effort-$e'),
              isDefaultAction: e == mine,
              onPressed: () => Navigator.pop(ctx, e),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Text(e == mine ? '$e  ✓' : e),
                  if (effortNote(m, e).isNotEmpty)
                    Text(
                      effortNote(m, e),
                      textAlign: TextAlign.center,
                      style: TextStyle(
                        fontSize: 13,
                        color: FemmeColors.mutedC.resolveFrom(ctx),
                      ),
                    ),
                ],
              ),
            ),
        ],
        cancelButton: MenuAction(
          onPressed: () => Navigator.pop(ctx),
          child: const Text('Cancel'),
        ),
      ),
    );
    if (e != null && mounted) await _pickModel(m, e, keep: !typed);
  }

  /// Stop: only once confirmed ([confirmStop]), so a stray tap next to send stops nothing.
  Future<void> _interrupt() async {
    HapticFeedback.mediumImpact();
    final chat = ChatScope.of(context);
    // with no connection nothing is stopped: said at once, before anything is asked
    if (!chat.link.isOnline) {
      toast(context, 'not stopped: $notConnected');
      return;
    }
    if (!await confirmStop(context, _session?.bgTasks ?? const []) ||
        !mounted) {
      return;
    }
    final items = Femme.of(context).store.items(widget.sid);
    if (_session?.agent == Agent.claude && takesBack(items)) {
      try {
        // the prompt comes back to edit; a daemon that only interrupted answers no text
        final text = await chat.takeBack();
        if (text != null && mounted) {
          final had = _text.text;
          _setText(had.isEmpty ? text : '$text\n$had');
        }
        return;
      } catch (_) {
        // an older daemon does not know the request: interrupt as before (with the link
        // gone meanwhile that says 'not connected' and sends nothing)
      }
    }
    final err = await chat.run(Req.interrupt(widget.sid));
    if (err != null && mounted) toast(context, 'not stopped: $err');
  }

  /// Long-press on send/steer: stops the turn and sends now, once confirmed ([confirmStop]).
  Future<void> _interruptThenSend() async {
    HapticFeedback.mediumImpact();
    if (!await confirmStop(context, _session?.bgTasks ?? const []) ||
        !mounted) {
      return;
    }
    await _send(interrupt: true);
  }

  /// The `+`: a small sheet over the box with where a picture or a file comes from, and the
  /// chat's earlier prompts when it has any.
  Future<void> _attach(BuildContext anchor) async {
    final earlier = promptHistory(Femme.of(context).store.items(widget.sid))
        .isNotEmpty;
    final pick = await showFloatMenu<String>(anchor, [
      const FloatItem('camera', 'Camera', icon: CupertinoIcons.camera),
      const FloatItem('photos', 'Photos', icon: CupertinoIcons.photo),
      const FloatItem('files', 'Files', icon: CupertinoIcons.doc),
      if (canPaste)
        const FloatItem(
          'paste',
          'Paste',
          icon: CupertinoIcons.doc_on_clipboard,
        ),
      if (earlier)
        const FloatItem(
          'earlier',
          'Earlier prompts',
          icon: CupertinoIcons.clock,
          rule: true,
        ),
    ]);
    if (pick == null || !mounted) return;
    if (pick == 'earlier') return _history();
    final notes = await pickInto(
      context,
      _files,
      from: pick,
      tray: PhotoHost.maybeOf(context),
    );
    if (notes.isNotEmpty && mounted) toast(context, notes.join('\n'));
  }

  Future<void> _history() async {
    final items = Femme.of(context).store.items(widget.sid);
    final h = promptHistory(items);
    markUsed(context, 'earlier prompts');
    if (h.isEmpty) return toast(context, 'no earlier prompts');
    final pick = await showCupertinoModalPopup<String>(
      context: context,
      builder: (ctx) => MenuSheet(
        title: const Text('Earlier prompts'),
        actions: [
          for (final t in h)
            MenuAction(
              onPressed: () => Navigator.pop(ctx, t),
              child: Text(
                t,
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
                style: const TextStyle(fontSize: 15),
              ),
            ),
        ],
        cancelButton: MenuAction(
          onPressed: () => Navigator.pop(ctx),
          child: const Text('Cancel'),
        ),
      ),
    );
    if (pick != null) _setText(pick);
  }

  String _placeholder(Femme f) {
    final s = _session;
    if (!f.link.isOnline) return 'not connected';
    if (s == null) return 'no session';
    if (s.agent == Agent.shell) return 'this is a shell';
    // as on the home: whose chat it is; model and effort are in the chip of the open box
    final who = f.org?.org?.ownerOf(widget.sid);
    return who == null ? 'Message' : 'Ask ${who.title}';
  }

  Widget? _suggestions(BuildContext context) {
    final text = _text.text;
    final step = modelStep(text);
    final List<(String, String?, VoidCallback)> rows = switch (step) {
      PickModel(:final choices) => [
        for (final m in choices)
          (
            'model ${_label(m)}',
            m.takesEffort ? 'then pick an effort' : 'switches now',
            () => m.takesEffort
                ? _setText('/model ${m.name} ')
                : _pickModel(m, null),
          ),
      ],
      PickEffort(:final model, :final choices) => [
        for (final e in choices)
          ('effort $e', effortNote(model, e), () => _pickModel(model, e)),
      ],
      null => [
        for (final n in matchSlash(text, ChatScope.of(context).commands))
          ('/$n', null, () => n == 'model' ? _modelSheet() : _setText('/$n ')),
      ],
    };
    if (rows.isEmpty) return null;
    return Container(
      constraints: const BoxConstraints(maxHeight: 280),
      margin: const EdgeInsets.fromLTRB(12, 0, 12, 6),
      decoration: BoxDecoration(
        color: paper(context),
        borderRadius: BorderRadius.circular(cardRadius),
        boxShadow: softShadow,
      ),
      clipBehavior: Clip.antiAlias,
      child: ListView(
        key: const ValueKey('slash-popup'),
        shrinkWrap: true,
        padding: EdgeInsets.zero,
        children: [
          for (final (i, (label, sub, tap)) in rows.indexed) ...[
            if (i > 0)
              Container(
                margin: const EdgeInsets.only(left: 12),
                height: hairline(context),
                color: separator(context),
              ),
            GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: () {
                HapticFeedback.selectionClick();
                tap();
              },
              child: Container(
                constraints: const BoxConstraints(minHeight: 44),
                padding: const EdgeInsets.symmetric(
                  horizontal: 12,
                  vertical: 10,
                ),
                child: Row(
                  children: [
                    Expanded(
                      child: Text(label, style: mono(context, size: 14)),
                    ),
                    if (sub != null)
                      Text(
                        sub,
                        style: mono(context, size: 11, color: muted(context)),
                      ),
                  ],
                ),
              ),
            ),
          ],
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final f = Femme.of(context);
    final working = _working;
    final shell = _session?.agent == Agent.shell;
    final canSend = !shell && (_text.text.trim().isNotEmpty || !_files.isEmpty);
    final s = _session;
    final open = _focus.hasFocus && s != null && !shell;
    final plus = Builder(
      builder: (anchor) => RoundButton(
        icon: CupertinoIcons.add,
        label: 'attach',
        size: 40,
        plain: true,
        onPressed: shell ? null : () => _attach(anchor),
      ),
    );
    // one field in both shapes of the box: the key keeps its focus and cursor when it moves
    final field = CupertinoTextField(
      key: _fieldKey,
      controller: _text,
      focusNode: _focus,
      minLines: 1,
      maxLines: 6,
      enabled: !shell,
      keyboardType: TextInputType.multiline,
      textCapitalization: TextCapitalization.sentences,
      placeholder: _placeholder(f),
      placeholderStyle: TextStyle(fontSize: 17, color: muted(context)),
      padding: EdgeInsets.symmetric(horizontal: 8, vertical: open ? 6 : 10),
      style: TextStyle(fontSize: 17, color: ink(context)),
      cursorColor: ink(context),
      decoration: null,
    );
    final stop = working
        ? _IconBtn(
            CupertinoIcons.stop_fill,
            _interrupt,
            'interrupt',
            color: badText(context),
          )
        : null;
    final send = GestureDetector(
      onLongPress: canSend && _held == null ? _interruptThenSend : null,
      child: _held != null
          ? SendingButton(onPressed: _takeBack)
          : RoundButton(
              icon: working
                  ? CupertinoIcons.arrow_turn_down_right
                  : CupertinoIcons.arrow_up,
              label: working ? 'steer' : 'send',
              size: 40,
              filled: true,
              onPressed: canSend ? () => _send() : null,
            ),
    );
    final suggestions = _suggestions(context);
    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        // the list of commands takes the room of the watches while it is up
        suggestions ?? WatchRow(sid: widget.sid),
        FileChips(_files),
        // The same round box as on the home: + at the left, the one thing to do at the right.
        // With the focus it grows: the words on top, under them + and the chip that says which
        // model answers and how hard it thinks (a tap changes it).
        Container(
          // the box lies on the desk, like the one on the home
          color: FemmeColors.deskC.resolveFrom(context),
          padding: const EdgeInsets.fromLTRB(16, 6, 16, 8),
          child: Container(
            decoration: softBox(context, radius: composerRadius),
            padding: const EdgeInsets.all(8),
            child: open
                ? Column(
                    mainAxisSize: MainAxisSize.min,
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      field,
                      const SizedBox(height: 6),
                      Row(
                        crossAxisAlignment: CrossAxisAlignment.end,
                        children: [
                          plus,
                          const SizedBox(width: 6),
                          Expanded(
                            child: Align(
                              alignment: Alignment.centerLeft,
                              child: Pill(
                                modelEffort(s),
                                key: const ValueKey('composer-model'),
                                chevron: true,
                                onPressed: () => _modelSheet(typed: false),
                              ),
                            ),
                          ),
                          ?stop,
                          send,
                        ],
                      ),
                    ],
                  )
                : Row(
                    crossAxisAlignment: CrossAxisAlignment.end,
                    children: [
                      plus,
                      Expanded(child: field),
                      ?stop,
                      send,
                    ],
                  ),
          ),
        ),
      ],
    );
  }
}

class _IconBtn extends StatelessWidget {
  const _IconBtn(this.icon, this.onTap, this.label, {this.color});
  final IconData icon;
  final VoidCallback? onTap;
  final String label;
  final Color? color;

  @override
  Widget build(BuildContext context) => Semantics(
    label: label,
    button: true,
    excludeSemantics: true,
    child: CupertinoButton(
      padding: EdgeInsets.zero,
      minimumSize: const Size(44, 44),
      onPressed: onTap,
      child: Icon(
        icon,
        size: 24,
        color: onTap == null ? muted(context) : (color ?? ink(context)),
      ),
    ),
  );
}

/// What a stop ends besides the turn, as the desktop says it (`composer/esc.rs` `stops_too`):
/// `2 background agents stop too.`, `1 background shell stops too.`, `3 background tasks stop
/// too.` (mixed); with nothing in the background, the general warning.
String stopsToo(List<String> tasks) {
  final n = tasks.length;
  if (n == 0) return 'Background agents stop too.';
  final what = tasks.every((t) => t == 'local_agent')
      ? 'agent'
      : tasks.every((t) => t == 'local_bash')
      ? 'shell'
      : 'task';
  return n == 1
      ? '1 background $what stops too.'
      : '$n background ${what}s stop too.';
}

/// Asks before a turn is stopped: Claude Code stops the session's background work with it
/// ([tasks]: their `task_type`s, counted in the message), so a stop is never one stray tap. True
/// only for "Stop"; Cancel or a tap outside is false.
Future<bool> confirmStop(
  BuildContext context, [
  List<String> tasks = const [],
]) async {
  final yes = await showCupertinoModalPopup<bool>(
    context: context,
    builder: (ctx) => MenuSheet(
      title: const Text('Stop this turn?'),
      message: Text(stopsToo(tasks)),
      actions: [
        MenuAction(
          isDestructiveAction: true,
          onPressed: () => Navigator.pop(ctx, true),
          child: const Text('Stop'),
        ),
      ],
      cancelButton: MenuAction(
        onPressed: () => Navigator.pop(ctx, false),
        child: const Text('Cancel'),
      ),
    ),
  );
  return yes ?? false;
}
