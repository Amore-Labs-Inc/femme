import 'dart:async';

import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';

import '../net/models.dart' hide Row;
import '../net/rpc.dart';
import '../state/chat.dart'
    show
        ChatController,
        ReplyHold,
        mayHaveArrived,
        modelAndEffort,
        modelBesideEffort;
import '../state/org.dart';
import '../state/store.dart';
import 'chat/attachments.dart';
import 'chat/look.dart' show toast;
import 'chat/media.dart' show ChatScope;
import 'chat/question.dart'
    show QuestionBody, asksApproval, isPermission, isPlanApproval;
import 'femme.dart';
import 'home/ask_box.dart';
import 'home/figure.dart';
import 'home/float_menu.dart';
import 'home/menu.dart';
import 'home/shapes.dart';
import 'home/wait_card.dart';
import 'me/shared.dart' show NotSentLine;
import 'new_chat.dart';
import 'pushes_line.dart';
import 'theme.dart';
import 'widgets.dart';
import 'photos/host.dart';

/// The open question of a transcript: the newest `Question` item still `Pending`, unanswered.
Question? pendingQuestion(List<Item> items) =>
    pendingQuestionItem(items)?.question;

/// The item holding [pendingQuestion].
Item? pendingQuestionItem(List<Item> items) {
  for (final i in items.reversed) {
    if (i.kind != ItemKind.question || i.status != ItemStatus.pending) continue;
    final q = i.question;
    if (q != null && q.answered == null && q.reason == null) return i;
  }
  return null;
}

/// How many waiting chats the tab keeps subscribed for their question.
const _maxHeld = 4;

/// The home: almost empty. A menu and a new chat at the top, the manager he talks to and one
/// line in the middle, the message box at the bottom; over the box, only when something waits,
/// the one card that says so.
class NowTab extends StatefulWidget {
  const NowTab({super.key, this.boxOpen = false});

  /// The message box is shown grown without the cursor in it (pictures of it).
  final bool boxOpen;

  @override
  State<NowTab> createState() => _NowTabState();
}

class _NowTabState extends State<NowTab> {
  final _held = <String>{};

  /// The answer he tapped, by chat: which question, which answer, and where it is. It stays
  /// until that question is gone, so a second tap cannot send a second answer.
  final _went =
      <String, ({String request, int i, AnswerPhase phase, ReplyHold? hold})>{};

  /// The request on the card. It keeps its place until it is gone, whatever arrives meanwhile,
  /// so the card never changes under a finger; and for [_settle] after it came its answers take
  /// no tap ([_armed]).
  ({String sid, String request})? _shown;
  bool _armed = false;
  Timer? _arm;
  static const _settle = Duration(milliseconds: 700);

  /// The least air over and under the figure and its line.
  static const _air = 24.0;

  /// The id of the open request of [sid], '' while the phone has not read it.
  String _request(Store store, String sid) =>
      pendingQuestionItem(store.items(sid))?.question?.requestId ?? '';

  /// [waiting] (oldest first) with the request on the card in front. Notes a new one.
  List<Session> _placed(Store store, List<Session> waiting) {
    final was = _shown;
    if (was != null) {
      final at = waiting.indexWhere(
        (s) => s.id == was.sid && _request(store, s.id) == was.request,
      );
      if (at >= 0) return [waiting[at], ...waiting]..removeAt(at + 1);
    }
    _arm?.cancel();
    _arm = null;
    if (waiting.isEmpty) {
      _shown = null;
      return waiting;
    }
    final s = waiting.first;
    _shown = (sid: s.id, request: _request(store, s.id));
    _armed = false;
    _arm = Timer(_settle, () {
      if (mounted) setState(() => _armed = true);
    });
    return waiting;
  }

  /// Per waiting session, the chat's question state, for the multi-select card.
  final _chats = <String, ChatController>{};
  final _words = TextEditingController();
  final _focus = FocusNode();
  DraftFiles? _files;

  /// Completed: the message that waits for its files is taken back.
  Completer<void>? _back;
  Store? _store;
  OrgWatch? _org;

  /// The manager the box's words go to, once he chose another than the first.
  String? _to;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final f = Femme.of(context);
    _store = f.store;
    final visible = TickerMode.valuesOf(context).enabled;
    _org = f.org?..watch(this, visible);
    _files ??= DraftFiles(f.link)..addListener(_redraw);
    final want = <String>{};
    if (visible) {
      for (final s in f.store.needsYou.take(_maxHeld)) {
        want.add(s.id);
      }
    }
    for (final sid in want.difference(_held)) {
      f.store.subscribe(sid);
    }
    for (final sid in _held.difference(want)) {
      f.store.unsubscribe(sid);
    }
    _held
      ..clear()
      ..addAll(want);
    final waiting = {for (final s in f.store.needsYou) s.id};
    _chats.removeWhere((sid, c) {
      if (waiting.contains(sid)) return false;
      c.dispose();
      return true;
    });
  }

  void _redraw() {
    if (mounted) setState(() {});
  }

  @override
  void dispose() {
    _arm?.cancel();
    _org?.watch(this, false);
    _files
      ?..removeListener(_redraw)
      ..dispose();
    _words.dispose();
    _focus.dispose();
    for (final w in _went.values) {
      w.hold?.dispose();
    }
    for (final c in _chats.values) {
      c.dispose();
    }
    for (final sid in _held) {
      _store?.unsubscribe(sid);
    }
    super.dispose();
  }

  Future<void> _refresh() async {
    final link = Femme.of(context).link;
    if (!link.isOnline) return;
    try {
      await link.req(Req.subscribe(Scope.global), resend: false);
    } catch (_) {
      // what is shown stays as it is
    }
  }

  /// Whether an answer whose reply was lost still waits for the chat to be read anew.
  bool _waitsForRead(ReplyHold? hold, String sid) =>
      hold?.held(Femme.of(context).store, sid, () {
        if (mounted) setState(() {});
      }) ??
      false;

  /// One tap, sent at once: no hold and no undo. It is not kept for later either: with no
  /// connection it is `not sent`, and `Try again` is his to tap.
  Future<void> _answer(Session s, Question q, int i) async {
    final link = Femme.of(context).link;
    // only the request that is on the card, and not in its first moments there
    if (!_armed || _shown != (sid: s.id, request: q.requestId)) return;
    final was = _went[s.id];
    if (was != null &&
        was.request == q.requestId &&
        (was.phase == AnswerPhase.sending ||
            was.phase == AnswerPhase.sent ||
            _waitsForRead(was.hold, s.id))) {
      return;
    }
    final connects = Femme.of(context).store.connects;
    void now(AnswerPhase p, {ReplyHold? hold}) {
      _went[s.id]?.hold?.dispose();
      if (!mounted) return;
      setState(
        () => _went[s.id] = (request: q.requestId, i: i, phase: p, hold: hold),
      );
    }

    actionHaptic();
    if (!link.isOnline) return now(AnswerPhase.failed);
    now(AnswerPhase.sending);
    try {
      await link.req(
        Req.answerQuestion(s.id, q.requestId, Answer.option(i)),
        resend: false,
      );
      now(AnswerPhase.sent);
    } catch (e) {
      // it left the phone: with no reply the card does not claim it was not sent, and when
      // the link went with it there is no second try until the chat was read anew
      now(
        mayHaveArrived(e) ? AnswerPhase.unsure : AnswerPhase.failed,
        hold: ReplyHold.after(e, connects),
      );
    }
  }

  /// Sends the box's words: to the chosen manager's chat (started when it has none), or, on a
  /// box that knows no managers, into a new chat. Then opens that chat.
  Future<void> _send(String text, Manager? who) async {
    final f = Femme.of(context);
    final nav = Navigator.of(context, rootNavigator: true);
    final files = _files!;
    actionHaptic();
    try {
      final isWaiting = files.uploading;
      if (isWaiting) {
        final back = Completer<void>();
        setState(() => _back = back);
        await Future.any([files.settled(), back.future]);
        if (mounted) setState(() => _back = null);
        if (back.isCompleted) throw const _TakenBack();
      }
      if (files.files.any((x) => x.state != UploadState.ready)) {
        throw const FemmeError(
          'Files',
          'A file did not go up. Tap it to try again, or take it out.',
        );
      }
      // What goes with it is settled here: a photo picked while the box starts a chat stays in the
      // row for the next message.
      final chosen = [...files.files];
      final String sid;
      if (who != null) {
        final chat = await chatOf(f.link, who);
        if (chat == null) {
          throw FemmeError('Org', '${who.title} has no chat');
        }
        sid = chat;
      } else {
        // a new chat of nobody's only on a box that has said it has no managers
        final watch = f.org;
        if (watch != null && watch.org == null && !watch.unknown) {
          throw const FemmeError('Org', 'the managers are still being read');
        }
        sid = (await f.link.req(
          Req.sessionCreate(cwd: '', model: chatModels.first.$2),
        )).session;
      }
      final sent = files.take(chosen);
      if (mounted) PhotoHost.maybeOf(context)?.close();
      // The outbox holds it from here: it shows in the chat and goes out when the link allows.
      sendWithFiles(f.store, f.link, sid, text, sent: sent).ignore();
      // it waited, and he went on to something else: that stays in front
      if (isWaiting && !(mounted && TickerMode.valuesOf(context).enabled)) {
        return;
      }
      _focus.unfocus();
      if (mounted) {
        nav.push(
          CupertinoPageRoute<void>(
            builder: (_) => sessionScreen(f.store.session(sid), sid),
          ),
        );
      }
    } on _TakenBack {
      rethrow; // the words and the files stay in the box
    } catch (e) {
      if (mounted) await showProblem(context, 'Not sent', e);
      rethrow;
    }
  }

  /// The `+`: where a picture or a file comes from, as a small sheet over the box.
  Future<void> _plus(BuildContext anchor) async {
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
    ]);
    if (pick == null || !mounted) return;
    final notes = await pickInto(
      context,
      _files!,
      from: pick,
      tray: PhotoHost.maybeOf(context),
    );
    if (mounted && notes.isNotEmpty) toast(context, notes.join('\n'));
  }

  /// Who gets the words: a small sheet with the managers.
  Future<void> _pickWho(BuildContext anchor, Org org, Manager now) async {
    final pick = await showFloatMenu<String>(anchor, [
      for (final m in org.people)
        FloatItem(
          m.id,
          m.title,
          leading: Figure(
            look: seatFor(m)?.look,
            color: seatFor(m)?.color,
            size: 26,
          ),
          chosen: m.id == now.id,
        ),
    ], width: 272);
    if (pick != null && mounted) setState(() => _to = pick);
  }

  Future<void> _menu() async {
    final f = Femme.of(context);
    final pick = await openMenu(context);
    if (pick == null || !mounted) return;
    tapHaptic();
    try {
      final sid = pick.sid ?? await chatOf(f.link, pick.manager!);
      if (sid != null && mounted) await pushChat(context, sid);
    } catch (e) {
      if (mounted) await showProblem(context, 'Could not open', e);
    }
  }

  /// Who a waiting chat is, as its card says it: the manager for a lead's own chat, the manager
  /// and the chat for one of its other chats, the chat alone when it is nobody's.
  String _who(Session s, Org? org) {
    final m = org?.ownerOf(s.id);
    if (m == null) return s.title;
    return m.seats.any((x) => x.sid == s.id)
        ? m.title
        : '${m.title} · ${s.title}';
  }

  /// A tool asks leave: `Allow` first and `Deny` among the answers of a `<call>:ask` item. The
  /// box sends those two today; one more (`Always allow`) is shown when an agent sends it.
  static bool _asksLeave(Item qi, Question q) =>
      isPermission(qi, q) ||
      (qi.itemId.endsWith(':ask') &&
          q.options.length == 3 &&
          q.options.first == 'Allow' &&
          q.options.contains('Deny'));

  /// Leave asked in a shape no rule here knows: a question that is not Claude's `<call>:ask`
  /// and that begins with `Allow ` (an ACP agent's `Allow <title>?`, whatever its answers are
  /// called: `Yes` and `No` will do) or has an answer that begins with `Allow` or `Accept`
  /// (Codex's `Accept`, `Allow once`). What it would allow is not on the card (no input is
  /// looked at), so it is only opened, as an `Approve` is.
  static bool _leaveUnknown(Item qi, Question q) =>
      !_asksLeave(qi, q) &&
      (q.prompt.trimLeft().toLowerCase().startsWith('allow ') ||
          q.options.any((o) {
            final l = o.trimLeft().toLowerCase();
            return l.startsWith('allow') || l.startsWith('accept');
          }));

  /// The chat and its waiting request, as one word: what the card and its scroll place are
  /// keyed by.
  String _waitId(Store store, Session s) => '${s.id}/${_request(store, s.id)}';

  Widget _card(Femme f, Org? org, List<Session> waiting) {
    final store = f.store;
    final s = waiting.first;
    final items = store.items(s.id);
    final qi = pendingQuestionItem(items);
    final q = qi?.question;
    final who = _who(s, org);
    final more = waiting.length - 1;
    void open() {
      tapHaptic();
      pushChat(context, s.id);
    }

    // one card per request: nothing of the one before (ticks, a tapped answer) carries over
    final key = ValueKey('card-${_waitId(store, s)}');
    if (qi == null || q == null) {
      return WaitCard(
        key: key,
        who: '$who waits',
        note: store.isSubscribed(s.id) ? 'waiting on you' : 'loading…',
        more: more,
        onOpen: open,
      );
    }
    // A plan is read where all of it is: the card only opens it.
    if (isPlanApproval(qi, items)) {
      return WaitCard(
        key: key,
        who: '$who has a plan',
        prompt: q.prompt,
        mustOpen: true,
        openLabel: 'Open plan',
        more: more,
        onOpen: open,
      );
    }
    // An approval is given where all of what is approved can be read: never on the card.
    if (asksApproval(q) || _leaveUnknown(qi, q)) {
      return WaitCard(
        key: key,
        who: '$who asks',
        prompt: q.prompt,
        mustOpen: true,
        more: more,
        onOpen: open,
      );
    }
    // Several options to tick: the chat's own question (checkmarks, Send, free text).
    if (q.multi) {
      final c = _chats.putIfAbsent(s.id, () => ChatController(s.id, f.link));
      return WaitCard(
        key: key,
        who: '$who asks',
        armed: _armed,
        more: more,
        onOpen: open,
        body: ChatScope(
          controller: c,
          // its ticks are this request's alone
          child: QuestionBody(qi, items, key: ValueKey('ticks-${key.value}')),
        ),
      );
    }
    final went = switch (_went[s.id]) {
      final w? when w.request == q.requestId && w.i < q.options.length => w,
      _ => null,
    };
    // a lost reply: no second try until the chat was read anew; then, with the question
    // still there, the card says that it did not arrive
    final held = went != null && _waitsForRead(went.hold, s.id);
    final phase = went != null && went.hold != null && !held
        ? AnswerPhase.missed
        : went?.phase;
    if (_asksLeave(qi, q)) {
      final callId = qi.itemId.substring(0, qi.itemId.length - 4);
      final call = items.where((i) => i.itemId == callId).firstOrNull;
      // What leave is asked for is the call's input. The preview is only its first line, so
      // it is never what an Allow is given on. The card can show the whole of one kind of
      // input: a command, with at most the words the agent says it is for and a time limit.
      // Anything else (no input, an empty one, any other key) is read where all of it is.
      final input = call?.bodyJson?['input'];
      final command = switch (input) {
        {'command': final String c}
            when c.trim().isNotEmpty &&
                input.keys.every(
                  const {'command', 'description', 'timeout'}.contains,
                ) =>
          c.trim(),
        _ => null,
      };
      final about = switch (input) {
        {'description': final String d} when command != null => d.trim(),
        _ => null,
      };
      // Claude words the question from these very words ('Allow <description>?'): then the
      // top line has said them, and the card says them a second time only when that line is cut.
      final aboutSaid =
          about != null && about.isNotEmpty && q.prompt.contains(about);
      final known = command != null;
      final first = call?.preview.trim() ?? '';
      final what = command ?? first;
      return WaitCard(
        key: key,
        who: q.prompt.isEmpty ? '$who asks' : '$who · ${q.prompt}',
        prompt: what.isEmpty ? null : what,
        about: about,
        aboutSaid: aboutSaid,
        code: true,
        // a command is approved only where all of it can be read
        whole: true,
        mustOpen: !known,
        armed: _armed,
        options: q.options,
        // `Always allow`, when the agent offers it: on its own row
        apart: {
          for (final (i, o) in q.options.indexed)
            if (o.toLowerCase().startsWith('always')) i,
        },
        phase: phase,
        chosen: went == null ? null : q.options[went.i],
        onRetry: went == null || held ? null : () => _answer(s, q, went.i),
        more: more,
        onAnswer: (i) => _answer(s, q, i),
        onOpen: open,
      );
    }
    return WaitCard(
      key: key,
      who: '$who asks',
      prompt: q.prompt,
      armed: _armed,
      // three answers are drawn; more, or words of his own, are behind the pill beside them
      options: q.options.take(3).toList(),
      other: q.options.length > 3 || q.freeText || q.options.isEmpty,
      phase: phase,
      chosen: went == null ? null : q.options[went.i],
      onRetry: went == null || held ? null : () => _answer(s, q, went.i),
      more: more,
      onAnswer: (i) => _answer(s, q, i),
      onOpen: open,
    );
  }

  @override
  Widget build(BuildContext context) {
    final f = Femme.of(context);
    final store = f.store;
    final link = f.link.state.value;
    final org = f.org?.org;
    final ink = FemmeColors.inkC.resolveFrom(context);

    final people = org?.people ?? const <Manager>[];
    final who =
        people.where((p) => p.id == _to).firstOrNull ?? people.firstOrNull;
    final seat = who == null ? null : seatFor(who);
    // The managers are known (or the box has said it has none, or nobody watches them).
    final known = org != null || (f.org?.unknown ?? true);

    // The oldest request first: the one that has waited longest is the one on the card.
    int since(Session s) =>
        pendingQuestionItem(store.items(s.id))?.ts ?? (1 << 62);
    final waiting = _placed(
      store,
      [...store.needsYou]..sort((a, b) {
        final by = since(a).compareTo(since(b));
        return by != 0 ? by : a.id.compareTo(b.id);
      }),
    );

    // the chip's quiet words: the seat's model, and its effort once
    final model = switch (seat) {
      Seat(:final model?) when model.isNotEmpty => modelAndEffort(
        model,
        seat.effort,
      ),
      _ => null,
    };

    // The home has no header to say it: the clock and the marks at the top are dark on the
    // pink desk and light on the plum one.
    return AnnotatedRegion<SystemUiOverlayStyle>(
      value: CupertinoTheme.brightnessOf(context) == Brightness.dark
          ? SystemUiOverlayStyle.light
          : SystemUiOverlayStyle.dark,
      child: CupertinoPageScaffold(
        backgroundColor: FemmeColors.deskC.resolveFrom(context),
        child: SafeArea(
          bottom: false,
          child: LayoutBuilder(
            builder: (context, page) => Column(
              children: [
                Padding(
                  padding: const EdgeInsets.fromLTRB(16, 8, 16, 0),
                  child: Row(
                    mainAxisAlignment: MainAxisAlignment.spaceBetween,
                    children: [
                      RoundButton(
                        key: const ValueKey('home-menu'),
                        icon: CupertinoIcons.line_horizontal_3,
                        label: 'Menu',
                        onPressed: _menu,
                      ),
                      RoundButton(
                        key: const ValueKey('home-new'),
                        icon: CupertinoIcons.square_pencil,
                        label: 'New chat',
                        onPressed: () => openNewChat(context),
                      ),
                    ],
                  ),
                ),
                // The middle gives way first: to the card, to the box as it grows, to the keyboard.
                Expanded(
                  child: LayoutBuilder(
                    builder: (context, mid) {
                      // The figure and its line need air round them (24 pt above and below):
                      // where a high card or the keyboard leaves less, both go rather than stand
                      // pressed against an edge or half covered.
                      final scaler = MediaQuery.textScalerOf(context);
                      final greets =
                          mid.maxHeight >=
                          (seat == null ? 0 : 44 + 14) +
                              scaler.scale(26) * 1.15 +
                              (link.online ? 0 : 6 + scaler.scale(15) * 1.4) +
                              2 * _air;
                      // a tap on the empty part, or a drag, puts the keyboard away
                      return GestureDetector(
                        key: const ValueKey('home-empty'),
                        behavior: HitTestBehavior.translucent,
                        onTap: _focus.unfocus,
                        child: CustomScrollView(
                          keyboardDismissBehavior:
                              ScrollViewKeyboardDismissBehavior.onDrag,
                          physics: const AlwaysScrollableScrollPhysics(),
                          slivers: [
                            CupertinoSliverRefreshControl(onRefresh: _refresh),
                            SliverFillRemaining(
                              hasScrollBody: false,
                              child: Center(
                                child: Padding(
                                  padding: EdgeInsets.symmetric(
                                    horizontal: 24,
                                    vertical: greets ? _air : 4,
                                  ),
                                  child: Column(
                                    mainAxisSize: MainAxisSize.min,
                                    children: [
                                      if (greets && seat != null) ...[
                                        Figure(
                                          look: seat.look,
                                          color: seat.color,
                                        ),
                                        const SizedBox(height: 14),
                                      ],
                                      if (greets)
                                        Text(
                                          'Back at it',
                                          key: const ValueKey('home-line'),
                                          textAlign: TextAlign.center,
                                          // the phone's own font, like all the rest
                                          style: TextStyle(
                                            fontSize: 26,
                                            fontWeight: FontWeight.w500,
                                            height: 1.15,
                                            color: ink,
                                          ),
                                        ),
                                      // The link is said only when it is not fine, and then
                                      // also where the greeting has no room.
                                      if (!link.online)
                                        Padding(
                                          padding: EdgeInsets.only(
                                            top: greets ? 6 : 0,
                                          ),
                                          child: LinkLine(
                                            status: linkLine(link),
                                            dot: linkColor(link),
                                            centered: true,
                                          ),
                                        ),
                                    ],
                                  ),
                                ),
                              ),
                            ),
                          ],
                        ),
                      );
                    },
                  ),
                ),
                const PushesLine(),
                if (f.share case final share?) NotSentLine(share: share),
                if (waiting.isNotEmpty)
                  // The one thing that waits: never more than half the page; it scrolls in itself
                  // when there is more of it (answers with long descriptions, very large words),
                  // and its lower edge then fades to say so.
                  MoreBelow(
                    // by request, as the card in it: the next one starts at its top, not where
                    // the one before was scrolled to (its answers would be live with its
                    // question above the edge)
                    key: ValueKey('more-${_waitId(store, waiting.first)}'),
                    maxHeight: page.maxHeight * 0.5,
                    padding: const EdgeInsets.fromLTRB(16, 0, 16, 10),
                    child: _card(f, org, waiting),
                  ),
                Padding(
                  padding: const EdgeInsets.fromLTRB(16, 0, 16, 8),
                  child: AskBox(
                    hint: who == null ? 'Ask' : 'Ask ${who.title}',
                    controller: _words,
                    focus: _focus,
                    // not while the managers are still being read: the words would start a
                    // chat of nobody's when they were meant for one of them
                    enabled: link.online && known,
                    open: widget.boxOpen,
                    onSend: (text) => _send(text, who),
                    onPlus: _plus,
                    onTakeBack: switch (_back) {
                      final back? => () {
                        if (!back.isCompleted) back.complete();
                      },
                      null => null,
                    },
                    above: _files!.files.isEmpty ? null : FileChips(_files!),
                    chips: [
                      // who gets the words, and with which model: one chip; a tap changes who
                      if (who != null)
                        Builder(
                          builder: (anchor) => Pill(
                            // of two leads the name alone would mean both: say which one
                            who.seats.length > 1 && seat != null
                                ? '${who.title} · ${seat.name}'
                                : who.title,
                            key: const ValueKey('ask-who'),
                            note: model,
                            // the model alone where it and the effort do not both fit
                            shortNote: seat == null
                                ? null
                                : modelBesideEffort(seat.model, seat.effort),
                            chevron: people.length > 1,
                            leading: Figure(
                              look: seat?.look,
                              color: seat?.color,
                              size: 20,
                            ),
                            onPressed: people.length > 1
                                ? () => _pickWho(anchor, org!, who)
                                : null,
                          ),
                        ),
                    ],
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// The message was taken back while it waited for its files.
class _TakenBack implements Exception {
  const _TakenBack();
}
