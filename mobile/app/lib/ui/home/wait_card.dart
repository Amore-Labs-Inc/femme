import 'package:flutter/cupertino.dart';

import '../box/reveal.dart' show SelectText;
import '../theme.dart';
import 'shapes.dart';

/// Where an answer he tapped is: on its way, with the box, or not gone.
/// Where a tapped answer is. [unsure]: it left the phone and no reply came (the link went,
/// the box was slow), so it may have arrived; [missed]: the chat was read anew after that and
/// the question still stands; [failed]: it never left, or the box refused it.
enum AnswerPhase { sending, sent, unsure, missed, failed }

/// An answer as the agent wrote it, `Label — what it means`, taken apart. A description that is
/// empty or only repeats the label says nothing and is left out.
(String label, String? detail) answerParts(String option) {
  final dash = option.indexOf(' — ');
  if (dash < 0) return (option, null);
  final label = option.substring(0, dash).trim();
  final detail = option.substring(dash + 3).trim();
  if (label.isEmpty) return (option, null);
  final says = detail.isNotEmpty && detail.toLowerCase() != label.toLowerCase();
  return (label, says ? detail : null);
}

/// The one thing that waits, in the app's soft shape: who asks, the question, its
/// answers as round buttons, or as rows when they come with what each one means (one tap answers
/// for real, so that must be readable here). One tap answers, at once: no hold and no undo. Then the card says
/// where the answer is ([phase]), with `Try again` when it did not go. The top line opens the chat
/// (long questions are read there); the question itself stays text, so it can be selected.
class WaitCard extends StatelessWidget {
  const WaitCard({
    super.key,
    required this.who,
    required this.onOpen,
    this.prompt,
    this.about,
    this.aboutSaid = false,
    this.code = false,
    this.whole = false,
    this.mustOpen = false,
    this.openLabel = 'Open request',
    this.armed = true,
    this.options = const [],
    this.onAnswer,
    this.apart = const {},
    this.other = false,
    this.phase,
    this.chosen,
    this.onRetry,
    this.more = 0,
    this.note,
    this.body,
  });

  /// `Desk asks`.
  final String who;

  /// The question; null when the phone has none to show.
  final String? prompt;

  /// A quiet line over [prompt]: what the agent says the command is for.
  final String? about;

  /// [who] already holds the words of [about] (the box words its question from them). Then
  /// they are not said twice, unless [who] does not fit its two lines: what is allowed is
  /// never only half readable, so the line stands whole under it again.
  final bool aboutSaid;

  /// [prompt] is a command: it is set as code.
  final bool code;

  /// The answers are offered only while all of [prompt] shows: one that is cut (a long command)
  /// gets `Open request` in their place, and is answered in the chat, where all of it is.
  final bool whole;

  /// The answers are not offered here whatever fits: the card does not have all of what is asked
  /// (a command it knows the first line of, a plan). [openLabel] opens it in their place.
  final bool mustOpen;
  final String openLabel;

  /// False for the first moments of a request that has just come onto the card: its answers
  /// take no tap then, so a finger on its way to the request before does not answer this one.
  final bool armed;

  /// The answers the agent gave, as they came; only these.
  final List<String> options;
  final void Function(int i)? onAnswer;

  /// There are more answers than shown, or words of his own are allowed: those are in the chat.
  final bool other;

  /// Answers that stand on a row of their own under a hair line (`Always allow`): as much one
  /// tap as the others, and not to be hit by a thumb that meant the one beside it.
  final Set<int> apart;

  /// An answer was tapped: this is where it is, [chosen] is its words, [onRetry] sends it again.
  final AnswerPhase? phase;
  final String? chosen;
  final VoidCallback? onRetry;

  /// How many more wait behind this one.
  final int more;

  /// A quiet line in place of a question (`waiting on you`).
  final String? note;

  /// In place of [prompt] and [options]: a question with its own controls (several to tick).
  final Widget? body;
  final VoidCallback onOpen;

  @override
  Widget build(BuildContext context) {
    final ink = FemmeColors.inkC.resolveFrom(context);
    final words = code
        ? TextStyle(
            fontFamily: monoFamily,
            fontFamilyFallback: monoFallback,
            fontSize: 15,
            height: 1.35,
            color: ink,
          )
        : TextStyle(fontSize: 17, height: 1.3, color: ink);
    final scaler = MediaQuery.textScalerOf(context);
    return LayoutBuilder(
      builder: (context, box) {
        // the card's own padding: 16 left, 8 + 8 right
        final cut =
            mustOpen ||
            whole &&
                prompt != null &&
                (TextPainter(
                  text: TextSpan(text: prompt, style: words),
                  textDirection: TextDirection.ltr,
                  textScaler: scaler,
                  maxLines: _lines,
                )..layout(maxWidth: box.maxWidth - 34)).didExceedMaxLines;
        var said = aboutSaid;
        if (said) {
          // in the font the card is drawn in, or the measure is of other letters
          final base = DefaultTextStyle.of(context).style;
          // the top line's room: the card's padding, `n more` beside it, its small arrow
          final beside = more > 0
              ? (TextPainter(
                      text: TextSpan(
                        text: '$more more',
                        style: base.merge(const TextStyle(fontSize: 14)),
                      ),
                      textDirection: TextDirection.ltr,
                      textScaler: scaler,
                    )..layout()).width +
                    8
              : 0.0;
          // measured as it is drawn: the words (bold where the phone asks for bold text),
          // then the small arrow after the last one, which grows with the text as the words do
          final arrow = Size(scaler.scale(17), scaler.scale(13));
          final drawn = MediaQuery.boldTextOf(context)
              ? base.merge(_top).merge(_bold)
              : base.merge(_top);
          final top =
              TextPainter(
                  text: TextSpan(
                    text: who,
                    style: drawn,
                    children: const [
                      WidgetSpan(child: SizedBox(width: 17, height: 13)),
                    ],
                  ),
                  textDirection: TextDirection.ltr,
                  textScaler: scaler,
                  maxLines: _topLines,
                )
                ..setPlaceholderDimensions([
                  PlaceholderDimensions(
                    size: arrow,
                    alignment: PlaceholderAlignment.middle,
                  ),
                ])
                // the card's padding (16 + 8) and its hairline on both sides
                ..layout(maxWidth: box.maxWidth - 26 - beside);
          said = !top.didExceedMaxLines;
        }
        return _card(context, words, cut, said);
      },
    );
  }

  /// The top line: two lines at most.
  static const _topLines = 2;
  static const _top = TextStyle(fontSize: 15, fontWeight: FontWeight.w600);
  static const _bold = TextStyle(fontWeight: FontWeight.bold);

  /// How many lines of a question the card shows.
  static const _lines = 3;

  Widget _card(BuildContext context, TextStyle words, bool cut, bool said) {
    final ink = FemmeColors.inkC.resolveFrom(context);
    final muted = FemmeColors.mutedC.resolveFrom(context);
    return Container(
      key: const ValueKey('waits'),
      decoration: softBox(context, radius: 24),
      padding: const EdgeInsets.fromLTRB(16, 2, 8, 12),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Expanded(
                child: CupertinoButton(
                  key: const ValueKey('waits-open'),
                  padding: EdgeInsets.zero,
                  minimumSize: const Size(44, 44),
                  alignment: Alignment.centerLeft,
                  onPressed: onOpen,
                  // the small arrow follows the last word, also on a second line
                  child: Text.rich(
                    key: const ValueKey('waits-who'),
                    semanticsLabel: who,
                    TextSpan(
                      text: who,
                      children: [
                        WidgetSpan(
                          alignment: PlaceholderAlignment.middle,
                          child: Padding(
                            padding: const EdgeInsets.only(left: 4),
                            child: Icon(
                              CupertinoIcons.chevron_right,
                              size: 13,
                              color: muted,
                            ),
                          ),
                        ),
                      ],
                    ),
                    // a question worded in a sentence is read whole
                    maxLines: _topLines,
                    overflow: TextOverflow.ellipsis,
                    style: _top.copyWith(color: ink),
                  ),
                ),
              ),
              if (more > 0)
                Padding(
                  padding: const EdgeInsets.only(right: 8),
                  child: Text(
                    '$more more',
                    style: TextStyle(fontSize: 14, color: muted),
                  ),
                ),
            ],
          ),
          Padding(
            padding: const EdgeInsets.only(right: 8),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                if (body != null)
                  IgnorePointer(ignoring: !armed, child: body!)
                else if (prompt != null) ...[
                  // what the command is for, whole: it is what he says yes to
                  if (about != null && about!.isNotEmpty && !said)
                    Padding(
                      padding: const EdgeInsets.only(bottom: 4),
                      child: Text(
                        about!,
                        key: const ValueKey('waits-about'),
                        style: TextStyle(fontSize: 14, color: muted),
                      ),
                    ),
                  // What can be answered here stands whole (the card scrolls in itself): one
                  // tap answers for real. Only where the card offers no answer (a command too
                  // long, a plan) is it cut to its three lines; the top line opens all of it.
                  SelectText(
                    prompt!,
                    maxLines: cut ? _lines : null,
                    overflow: cut ? TextOverflow.ellipsis : null,
                    style: words,
                  ),
                ] else if (note != null)
                  Text(note!, style: TextStyle(fontSize: 16, color: muted)),
                if (body == null && phase != null) ...[
                  const SizedBox(height: 10),
                  _went(context),
                ] else if (body == null && cut) ...[
                  const SizedBox(height: 10),
                  Align(
                    alignment: Alignment.centerLeft,
                    child: Pill(
                      openLabel,
                      key: const ValueKey('waits-read'),
                      outlined: true,
                      onPressed: onOpen,
                    ),
                  ),
                ] else if (body == null && (options.isNotEmpty || other)) ...[
                  const SizedBox(height: 10),
                  if (_explained) ...[
                    // answers that say what they mean: a row each, nothing of it cut
                    for (final (i, o) in options.indexed)
                      if (!apart.contains(i))
                        Padding(
                          padding: const EdgeInsets.only(bottom: 6),
                          child: _row(context, i, o),
                        ),
                    if (other)
                      Align(
                        alignment: Alignment.centerLeft,
                        child: Pill('Something else…', onPressed: onOpen),
                      ),
                  ] else
                    Wrap(
                      spacing: 8,
                      runSpacing: 4,
                      children: [
                        for (final (i, o) in options.indexed)
                          if (!apart.contains(i)) _answer(i, o),
                        // with no answer drawn the way to the rest must still say what it is
                        if (other)
                          Pill(
                            options.isEmpty
                                ? 'Answer in the chat'
                                : 'Something else…',
                            onPressed: onOpen,
                          ),
                      ],
                    ),
                  for (final (i, o) in options.indexed)
                    if (apart.contains(i)) ...[
                      Container(
                        height: 1,
                        margin: const EdgeInsets.symmetric(vertical: 8),
                        color: FemmeColors.lineC.resolveFrom(context),
                      ),
                      // what it means is never left off: with a description it is a row
                      if (answerParts(o).$2 != null)
                        _row(context, i, o)
                      else
                        Align(
                          alignment: Alignment.centerLeft,
                          child: _answer(i, o),
                        ),
                    ],
                ],
              ],
            ),
          ),
        ],
      ),
    );
  }

  /// One of the answers on the card says what it means: then they are rows, not round buttons.
  bool get _explained => options.indexed.any(
    (e) => !apart.contains(e.$1) && answerParts(e.$2).$2 != null,
  );

  Widget _answer(int i, String o) => Pill(
    answerParts(o).$1,
    key: ValueKey('answer-$i'),
    outlined: true,
    onPressed: onAnswer == null || !armed ? null : () => onAnswer!(i),
  );

  /// An answer with what it means under it, as wide as the card and as long as it is.
  Widget _row(BuildContext context, int i, String o) {
    final (label, detail) = answerParts(o);
    final on = onAnswer != null && armed;
    final ink = FemmeColors.inkC.resolveFrom(context);
    final muted = FemmeColors.mutedC.resolveFrom(context);
    return CupertinoButton(
      key: ValueKey('answer-$i'),
      padding: EdgeInsets.zero,
      minimumSize: const Size(44, 44),
      onPressed: on ? () => onAnswer!(i) : null,
      child: Container(
        width: double.infinity,
        constraints: const BoxConstraints(minHeight: 44),
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 9),
        decoration: softBox(context, radius: 16, lifted: false),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              label,
              style: TextStyle(
                fontSize: 15,
                fontWeight: FontWeight.w500,
                color: on ? ink : muted,
              ),
            ),
            if (detail != null)
              Padding(
                padding: const EdgeInsets.only(top: 2),
                child: Text(
                  detail,
                  key: ValueKey('answer-$i-means'),
                  style: TextStyle(fontSize: 14, height: 1.3, color: muted),
                ),
              ),
          ],
        ),
      ),
    );
  }

  /// In place of the answers once one was tapped: `Allow · sending…`, `Allow · sent`, or
  /// `Allow · not sent` with `Try again`. One that left the phone and got no reply says that
  /// it may have arrived, and `Try again` comes only when it is known that it did not
  /// ([onRetry] is null until then). Said aloud as it changes.
  Widget _went(BuildContext context) {
    final failed = phase != AnswerPhase.sending && phase != AnswerPhase.sent;
    final where = switch (phase!) {
      AnswerPhase.sending => 'sending…',
      AnswerPhase.sent => 'sent',
      AnswerPhase.unsure => 'no reply yet, it may have arrived',
      AnswerPhase.missed => 'it did not arrive',
      AnswerPhase.failed => 'not sent',
    };
    final line = chosen == null ? where : '${answerParts(chosen!).$1} · $where';
    return ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 44),
      child: Row(
        children: [
          Expanded(
            child: Semantics(
              liveRegion: true,
              child: Text(
                line,
                key: const ValueKey('waits-went'),
                style: TextStyle(
                  fontSize: 16,
                  fontWeight: failed ? FontWeight.w600 : FontWeight.w400,
                  color: (failed ? FemmeColors.inkC : FemmeColors.mutedC)
                      .resolveFrom(context),
                ),
              ),
            ),
          ),
          if (failed && onRetry != null)
            Pill(
              'Try again',
              key: const ValueKey('waits-retry'),
              outlined: true,
              onPressed: onRetry,
            ),
        ],
      ),
    );
  }
}
