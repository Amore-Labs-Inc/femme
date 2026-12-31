/// Questions and permission prompts (BODIES.md §3.7): the inline card, the bottom sheet, the
/// answered summary, and the card of a session blocked with no question held.
library;

import 'dart:async';

import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';

import '../../net/models.dart' hide Row;
import '../../state/chat.dart';
import '../femme.dart';
import '../terminal.dart';
import '../desk.dart';
import '../theme.dart';
import 'look.dart';
import 'media.dart';
import 'tool_row.dart';
import 'tool_summary.dart';

/// The question in [item]'s body (inline, or its fetched blob).
Question? questionOf(ChatController c, Item item) {
  if (item.kind != ItemKind.question) return null;
  final j = c.json(item);
  if (j == null || j['request_id'] == null) return null;
  return Question.fromJson(j);
}

/// Open: pending, not answered, no reason. Codex and pi leave answered questions `Pending`
/// (BODIES.md surprise 6), so for them the session must still be blocked too.
bool questionOpen(Item item, Question? q, Session? s) {
  if (q == null || item.status != ItemStatus.pending) return false;
  if (q.answered != null || q.reason != null) return false;
  if (s != null && s.agent != Agent.claude && !s.needsYou) return false;
  return true;
}

/// `Allow` / `Deny` on a `<call>:ask` item.
bool isPermission(Item item, Question q) =>
    item.itemId.endsWith(':ask') &&
    q.options.length == 2 &&
    q.options[0] == 'Allow' &&
    q.options[1] == 'Deny';

/// A question one of whose answers approves something (a plan's `Approve · bypass`, which also
/// switches every later permission question off). It is answered only where all of what is
/// approved can be read, and none of its answers is painted as the one to take.
bool asksApproval(Question q) =>
    q.options.any((o) => o.trimLeft().toLowerCase().startsWith('approve'));

/// An approval of a plan whose `Plan` row is held: the plan row draws it.
bool isPlanApproval(Item item, List<Item> all) {
  if (!item.itemId.endsWith(':ask')) return false;
  final id = item.itemId.substring(0, item.itemId.length - 4);
  return all.any((i) => i.itemId == id && i.kind == ItemKind.plan);
}

/// What was answered: labels joined, the text, or `cancelled`.
String answerLabel(Question q) {
  final a = q.answered;
  if (a == null) return '';
  if (a.isCancel) return 'cancelled';
  if (a.text != null) return a.text!;
  String at(int i) =>
      i >= 0 && i < q.options.length ? _label(q.options[i]) : '#$i';
  if (a.option != null) return at(a.option!);
  return (a.options ?? const []).map(at).join(', ');
}

String _label(String option) {
  final i = option.indexOf(' — ');
  return i < 0 ? option : option.substring(0, i);
}

class QuestionRow extends StatelessWidget {
  const QuestionRow(this.item, this.all, {super.key});
  final Item item;
  final List<Item> all;

  @override
  Widget build(BuildContext context) {
    if (isPlanApproval(item, all)) return const SizedBox.shrink();
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 8),
      child: Container(
        padding: const EdgeInsets.all(12),
        decoration: BoxDecoration(
          color: wash(context),
          borderRadius: BorderRadius.circular(cardRadius),
        ),
        // its ticks and typed words are this request's alone
        child: QuestionBody(item, all, key: ValueKey('q-${item.itemId}')),
      ),
    );
  }
}

/// Prompt, options and answer controls of one question; the answered summary once closed.
class QuestionBody extends StatefulWidget {
  const QuestionBody(this.item, this.all, {super.key, this.inPlan = false});
  final Item item;
  final List<Item> all;
  final bool inPlan;

  @override
  State<QuestionBody> createState() => _QuestionBodyState();
}

class _QuestionBodyState extends State<QuestionBody> {
  final _text = TextEditingController();

  /// What is ticked and typed, kept by the chat ([ChatController.draft]) so that it outlives
  /// this widget: the rows are read anew after a break in the link.
  AnswerDraft? _draft;

  void _hold(AnswerDraft d) {
    if (identical(d, _draft)) return;
    _draft?.removeListener(_drawn);
    _draft = d..addListener(_drawn);
    if (_text.text != d.text) _text.text = d.text;
  }

  /// The draft changed, here or where the same question is drawn a second time.
  void _drawn() {
    final d = _draft;
    if (d == null || !mounted) return;
    if (_text.text != d.text) _text.text = d.text;
    setState(() {});
  }

  @override
  void dispose() {
    _draft?.removeListener(_drawn);
    _text.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final c = ChatScope.of(context);
    final store = Femme.of(context).store;
    final item = widget.item;
    final q = questionOf(c, item);
    final mutedC = muted(context);
    if (q == null) {
      return Text('? ${item.preview}', style: TextStyle(color: mutedC));
    }
    final open = questionOpen(item, q, store.sessions[item.sid]);
    final st = c.answers[item.itemId];
    // off while an answer is on its way, and after one whose reply was lost until the chat
    // was read anew: nobody picks another answer on top of one that may have gone through
    final sending = st?.sending == true || c.held(item, store);
    final note = c.note(item, store);
    final permission = isPermission(item, q);
    final approval = asksApproval(q);

    void send(Answer a) {
      HapticFeedback.lightImpact();
      c.answer(item, q.requestId, a, connects: store.connects);
    }

    final children = <Widget>[];
    if (!widget.inPlan) {
      children.add(
        Text(
          q.prompt,
          style: TextStyle(
            fontSize: 17,
            fontWeight: FontWeight.w600,
            color: ink(context),
          ),
        ),
      );
    }
    if (permission) {
      final callId = item.itemId.substring(0, item.itemId.length - 4);
      final call = widget.all.where((i) => i.itemId == callId).firstOrNull;
      final body = call == null ? null : c.json(call);
      if (body != null) {
        final input = inputText(body['input']);
        children.add(
          CodeBlock(
            capped(input.isEmpty ? '${body['name']}' : input, maxLines: 40),
            label: '${body['name'] ?? 'tool'}',
          ),
        );
      }
    }
    if (!open) {
      _draft?.removeListener(_drawn);
      _draft = null;
      c.dropDraft(q.requestId);
      final why = q.reason;
      children.add(
        Padding(
          padding: const EdgeInsets.only(top: 6),
          child: Text(
            why != null
                ? 'not answered: $why'
                : q.answered != null
                ? '→ ${answerLabel(q)}'
                : 'answered',
            style: mono(
              context,
              size: 13,
              color: why != null ? badText(context) : mutedC,
            ),
          ),
        ),
      );
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: children,
      );
    }

    final draft = c.draft(q.requestId);
    _hold(draft);
    children.add(const SizedBox(height: 10));
    for (var i = 0; i < q.options.length; i++) {
      final o = q.options[i];
      final dash = o.indexOf(' — ');
      final label = dash < 0 ? o : o.substring(0, dash);
      final desc = dash < 0 ? null : o.substring(dash + 3);
      final ticked = draft.ticked(i);
      children.add(
        Padding(
          padding: const EdgeInsets.only(bottom: 8),
          child: _OptionButton(
            label: q.multi ? '${ticked ? '☑' : '☐'}  $label' : label,
            detail: desc,
            // the first answer is the one to take, but never of an approval: there the
            // first is the widest one, and all of them look alike
            primary: !q.multi && i == 0 && !approval,
            danger: permission && i == 1,
            onTap: sending
                ? null
                : q.multi
                ? () => draft.toggle(i)
                : () => send(Answer.option(i)),
          ),
        ),
      );
    }
    if (q.multi) {
      children.add(
        FillButton(
          onPressed: sending || draft.ticks.isEmpty
              ? null
              : () => send(Answer.options(draft.ticks)),
          child: const Text('Send'),
        ),
      );
    }
    if (q.freeText) {
      children.add(
        Padding(
          padding: const EdgeInsets.only(top: 4),
          child: CupertinoTextField(
            controller: _text,
            enabled: !sending,
            minLines: 1,
            maxLines: 4,
            placeholder: permission || widget.inPlan
                ? 'or say what to do instead'
                : 'or type an answer',
            textInputAction: TextInputAction.send,
            // paper with a hair line and quiet words: the system's own box is black on a dark
            // phone and its placeholder too faint to read
            decoration: BoxDecoration(
              color: paper(context),
              border: Border.all(color: FemmeColors.lineC.resolveFrom(context)),
              borderRadius: BorderRadius.circular(8),
            ),
            placeholderStyle: TextStyle(color: mutedC),
            onChanged: (t) => draft.text = t,
            onSubmitted: (t) {
              if (t.trim().isNotEmpty) send(Answer.text(t.trim()));
            },
            suffix: CupertinoButton(
              padding: const EdgeInsets.symmetric(horizontal: 8),
              minimumSize: const Size(44, 44),
              onPressed: sending
                  ? null
                  : () {
                      final t = _text.text.trim();
                      if (t.isNotEmpty) send(Answer.text(t));
                    },
              child: const Icon(
                CupertinoIcons.arrow_up_circle_fill,
                semanticLabel: 'send answer',
              ),
            ),
          ),
        ),
      );
    }
    children.add(
      Row(
        children: [
          if (st?.sending == true) ...[
            const CupertinoActivityIndicator(radius: 8),
            const SizedBox(width: 8),
            Text('sending…', style: mono(context, size: 12, color: mutedC)),
          ],
          if (note != null)
            Expanded(
              child: Text(
                note,
                style: mono(context, size: 12, color: badText(context)),
              ),
            ),
          if (note == null) const Spacer(),
          // it answers too (the agent hears that it was turned down), so it says what it
          // does; only a tap beside the sheet or a pull on its handle closes without an answer
          CupertinoButton(
            minimumSize: const Size(44, 44),
            onPressed: sending ? null : () => send(Answer.cancel),
            child: Text(
              permission
                  ? 'Dismiss (deny)'
                  : approval || widget.inPlan
                  ? 'Decline'
                  : 'Skip question',
            ),
          ),
        ],
      ),
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: children,
    );
  }
}

class _OptionButton extends StatelessWidget {
  const _OptionButton({
    required this.label,
    this.detail,
    this.onTap,
    this.primary = false,
    this.danger = false,
  });
  final String label;
  final String? detail;
  final VoidCallback? onTap;
  final bool primary;
  final bool danger;

  @override
  Widget build(BuildContext context) {
    final fill = primary
        ? FemmeColors.deepC.resolveFrom(context)
        : paper(context);
    final fg = primary
        ? FemmeColors.onDeepC.resolveFrom(context)
        : (danger ? badText(context) : ink(context));
    return GestureDetector(
      onTap: onTap,
      child: Opacity(
        opacity: onTap == null ? 0.5 : 1,
        child: Container(
          constraints: const BoxConstraints(minHeight: 44),
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
          decoration: BoxDecoration(
            color: fill,
            borderRadius: BorderRadius.circular(cardRadius),
            border: Border.all(
              color: separator(context),
              width: hairline(context),
            ),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                label,
                style: TextStyle(
                  fontSize: 16,
                  fontWeight: FontWeight.w600,
                  color: fg,
                ),
              ),
              if (detail != null && detail!.isNotEmpty)
                Text(
                  detail!,
                  style: TextStyle(
                    fontSize: 14,
                    color: primary ? fg : muted(context),
                  ),
                ),
            ],
          ),
        ),
      ),
    );
  }
}

/// The first open question of the session, if any.
Item? pendingQuestion(ChatController c, List<Item> items, Session? s) {
  for (final i in items) {
    if (i.kind == ItemKind.question && questionOpen(i, questionOf(c, i), s)) {
      return i;
    }
  }
  return null;
}

/// The question as a bottom sheet; closes itself once it is answered.
Future<void> showQuestionSheet(
  BuildContext context,
  ChatController c,
  String itemId,
) => showCupertinoModalPopup<void>(
  context: context,
  builder: (ctx) => ChatScope(controller: c, child: _QuestionSheet(itemId)),
);

class _QuestionSheet extends StatefulWidget {
  const _QuestionSheet(this.itemId);
  final String itemId;
  @override
  State<_QuestionSheet> createState() => _QuestionSheetState();
}

class _QuestionSheetState extends State<_QuestionSheet> {
  bool _closing = false;

  /// Runs while the phone does not hold the question (see [_awayFor]).
  Timer? _away;

  /// How long the question may be missing from the phone before the sheet gives up. After a
  /// break in the link the box sends the chat anew, and for a moment the phone holds none of
  /// its rows: that is not the question being over, and a sheet that closed on it took the
  /// answers away from under the finger.
  static const _awayFor = Duration(seconds: 3);

  /// Closes the sheet once this frame is drawn. Only for [build]: a frame is running there.
  void _close() {
    if (_closing) return;
    _closing = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) Navigator.of(context).maybePop();
    });
  }

  /// Closes the sheet now. For the timer: no frame runs then, and a callback after "the next
  /// frame" would wait until something else redraws, with an empty sheet standing meanwhile.
  void _gaveUp() {
    if (!mounted || _closing) return;
    _closing = true;
    Navigator.of(context).maybePop();
  }

  @override
  void dispose() {
    _away?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final c = ChatScope.of(context);
    final store = Femme.of(context).store;
    final all = store.items(c.sid);
    final item = all.where((i) => i.itemId == widget.itemId).firstOrNull;
    final q = item == null ? null : questionOf(c, item);
    if (item == null || q == null) {
      // not known just now (the rows are being read again, the body is on its way)
      _away ??= Timer(_awayFor, _gaveUp);
    } else {
      _away?.cancel();
      _away = null;
      // it goes only when the box says the question is over: answered, withdrawn, done
      if (!questionOpen(item, q, store.sessions[c.sid])) _close();
    }
    final h = MediaQuery.of(context).size.height;
    return Container(
      constraints: BoxConstraints(maxHeight: h * 0.85),
      decoration: BoxDecoration(
        color: paper(context),
        border: Border(
          top: BorderSide(color: separator(context), width: hairline(context)),
        ),
      ),
      child: SafeArea(
        top: false,
        child: SingleChildScrollView(
          padding: EdgeInsets.fromLTRB(
            16,
            12,
            16,
            16 + MediaQuery.of(context).viewInsets.bottom,
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              // a pull down on the handle closes the sheet, as a tap beside it does: neither
              // answers anything
              GestureDetector(
                key: const ValueKey('sheet-handle'),
                behavior: HitTestBehavior.opaque,
                onVerticalDragEnd: (d) {
                  if ((d.primaryVelocity ?? 0) > 0) _gaveUp();
                },
                child: Padding(
                  padding: const EdgeInsets.only(top: 4, bottom: 10),
                  child: Center(
                    child: Container(
                      width: 36,
                      height: 4,
                      color: muted(context),
                    ),
                  ),
                ),
              ),
              Text(
                store.sessions[c.sid] == null
                    ? 'needs you'
                    : '${sessionTitle(store.sessions[c.sid]!)} · needs you',
                style: mono(context, size: 12, color: muted(context)),
              ),
              const SizedBox(height: 6),
              if (item != null)
                QuestionBody(item, all, key: ValueKey('q-${item.itemId}')),
            ],
          ),
        ),
      ),
    );
  }
}

/// A session blocked with no question held (a TUI dialog, a question not loaded): says so and
/// offers the terminal.
class BlockedCard extends StatelessWidget {
  const BlockedCard({super.key, required this.sid});
  final String sid;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 8),
    child: Container(
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: FemmeColors.pause.withValues(alpha: 0.14),
        borderRadius: BorderRadius.circular(cardRadius),
      ),
      child: Row(
        children: [
          const StatusSquare(FemmeColors.pause),
          const SizedBox(width: 8),
          Expanded(
            child: Text(
              'The agent is waiting for you, but its question is not here. It may be a dialog on its screen.',
              style: TextStyle(fontSize: 15, color: ink(context)),
            ),
          ),
          CupertinoButton(
            minimumSize: const Size(44, 44),
            onPressed: () => Navigator.of(context).push(
              CupertinoPageRoute<void>(
                builder: (_) => TerminalScreen(sid: sid),
              ),
            ),
            child: const Text('Terminal'),
          ),
        ],
      ),
    ),
  );
}

class StatusSquare extends StatelessWidget {
  const StatusSquare(this.color, {super.key});
  final Color color;
  @override
  Widget build(BuildContext context) => Container(
    width: 10,
    height: 10,
    decoration: BoxDecoration(color: color, shape: BoxShape.circle),
  );
}
