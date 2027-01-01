import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';

import '../../state/box.dart';
import '../../state/org.dart';
import '../desk.dart';
import '../femme.dart';
import '../theme.dart';
import '../widgets.dart';
import 'look.dart';

/// The chats this one keeps an eye on, over its message box: one row that scrolls sideways, the
/// word once and a chip each, in the box's order (trouble first). None: nothing, and no room taken.
class WatchRow extends StatefulWidget {
  const WatchRow({super.key, required this.sid});
  final String sid;

  @override
  State<WatchRow> createState() => _WatchRowState();
}

class _WatchRowState extends State<WatchRow> {
  OrgWatch? _org;

  /// Ended here; the box's next answer has them no more.
  final _ended = <String>{};

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _org = Femme.of(context).org
      ?..watch(this, TickerMode.valuesOf(context).enabled);
  }

  @override
  void dispose() {
    _org?.watch(this, false);
    super.dispose();
  }

  Future<void> _end(ChatWatch w) async {
    final link = Femme.of(context).link;
    HapticFeedback.selectionClick();
    setState(() => _ended.add(w.id));
    try {
      await boardCall(link.req, 'POST', '/api/org/unwatch', body: {'id': w.id});
    } catch (e) {
      if (!mounted) return;
      setState(() => _ended.remove(w.id));
      await showProblem(context, 'Still watching ${w.name}', e);
    }
  }

  void _open(ChatWatch w) {
    HapticFeedback.selectionClick();
    if (Femme.of(context).store.session(w.chat) != null) {
      pushChat(context, w.chat);
      return;
    }
    // a wait can be for a chat of the laptop's own, which only the desktop has
    _tell(
      '${w.name} is not on this phone',
      'It runs on the laptop. You can open it there, in the desktop app.',
    );
  }

  Future<void> _why(ChatWatch w) {
    HapticFeedback.mediumImpact();
    return _tell(_said(w), w.note.isEmpty ? 'No reason was given.' : w.note);
  }

  Future<void> _tell(String title, String words) {
    return showCupertinoDialog<void>(
      context: context,
      barrierDismissible: true,
      builder: (ctx) => AskDialog(
        title: Text(title),
        content: Text(words),
        actions: [
          AskAction(
            isDefaultAction: true,
            onPressed: () => Navigator.pop(ctx),
            child: const Text('OK'),
          ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final all = Femme.of(context).org?.org?.watches[widget.sid] ?? const [];
    _ended.retainAll({for (final w in all) w.id});
    // in the box's order, as on the desktop
    final shown = [
      for (final w in all)
        if (!_ended.contains(w.id)) w,
    ];
    if (shown.isEmpty) return const SizedBox(width: double.infinity);
    return SizedBox(
      width: double.infinity,
      child: SingleChildScrollView(
        key: const ValueKey('watch-row'),
        scrollDirection: Axis.horizontal,
        padding: const EdgeInsets.symmetric(horizontal: 16),
        child: Row(
          spacing: 6,
          children: [
            // each chip says it whole to who listens
            ExcludeSemantics(
              child: Padding(
                padding: const EdgeInsets.only(right: 2),
                child: Text(
                  'watching',
                  style: small(
                    context,
                    color: FemmeColors.onDeskC.resolveFrom(context),
                  ),
                ),
              ),
            ),
            for (final w in shown)
              _Chip(
                w,
                key: ValueKey('watch-${w.id}'),
                onOpen: () => _open(w),
                onHold: () => _why(w),
                onEnd: w.isWait ? null : () => _end(w),
              ),
          ],
        ),
      ),
    );
  }
}

String _said(ChatWatch w) =>
    ['watching ${w.name}', if (w.state case final s?) s.word].join(' · ');

/// A worker's title can be a whole sentence; its beginning says which one it is.
String _short(String name) {
  final all = name.characters;
  return all.length <= 24 ? name : '${all.take(23).toString().trimRight()}…';
}

class _Chip extends StatelessWidget {
  const _Chip(
    this.w, {
    super.key,
    required this.onOpen,
    required this.onHold,
    required this.onEnd,
  });
  final ChatWatch w;
  final VoidCallback onOpen;
  final VoidCallback onHold;

  /// Null: it ends by itself.
  final VoidCallback? onEnd;

  @override
  Widget build(BuildContext context) {
    final quiet = TextStyle(fontSize: 13, color: muted(context));
    final strong = quiet.copyWith(color: ink(context));
    final state = w.state;
    // what wants the owner's eye stands out; the word says it, not a colour
    final isLoud = state?.isTrouble ?? false;
    return Stack(
      children: [
        // the chip that is seen is lower than what can be tapped
        Positioned.fill(
          top: 6,
          bottom: 6,
          child: DecoratedBox(
            decoration: BoxDecoration(
              color: paper(context),
              borderRadius: BorderRadius.circular(16),
            ),
          ),
        ),
        ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 44),
          child: IntrinsicHeight(
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Semantics(
                  button: true,
                  label: _said(w),
                  hint: 'Opens that chat. Hold for why.',
                  excludeSemantics: true,
                  onTap: onOpen,
                  onLongPress: onHold,
                  child: GestureDetector(
                    behavior: HitTestBehavior.opaque,
                    onTap: onOpen,
                    onLongPress: onHold,
                    child: Padding(
                      padding: EdgeInsets.fromLTRB(
                        12,
                        10,
                        onEnd == null ? 12 : 0,
                        10,
                      ),
                      child: Row(
                        children: [
                          Text(_short(w.name), style: strong),
                          if (state != null) ...[
                            Text(' · ', style: quiet),
                            Text(
                              state.word,
                              style: isLoud
                                  ? strong.copyWith(fontWeight: FontWeight.w600)
                                  : quiet,
                            ),
                          ],
                        ],
                      ),
                    ),
                  ),
                ),
                if (onEnd case final onEnd?) ...[
                  // between the two nothing happens, so that the one is not hit for the other
                  const SizedBox(width: 6),
                  CupertinoButton(
                    key: ValueKey('unwatch-${w.id}'),
                    padding: EdgeInsets.zero,
                    minimumSize: const Size(44, 44),
                    onPressed: onEnd,
                    child: Icon(
                      CupertinoIcons.xmark,
                      size: 12,
                      color: muted(context),
                      semanticLabel: 'stop watching ${w.name}',
                    ),
                  ),
                ],
              ],
            ),
          ),
        ),
      ],
    );
  }
}
