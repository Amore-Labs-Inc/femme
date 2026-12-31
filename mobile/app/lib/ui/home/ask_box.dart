import 'package:flutter/cupertino.dart';

import '../theme.dart';
import 'shapes.dart';

/// The round message box. At rest one line: `+`, the hint, send. With the cursor in it, or words
/// in it, it grows: the words on top, and under them who gets them and with which model.
class AskBox extends StatefulWidget {
  const AskBox({
    super.key,
    required this.hint,
    required this.onSend,
    this.onPlus,
    this.onTakeBack,
    this.chips = const [],
    this.above,
    this.controller,
    this.focus,
    this.enabled = true,
    this.open = false,
  });

  /// `Ask Desk`.
  final String hint;

  /// Sends the words; the box empties when it is done without throwing.
  final Future<void> Function(String text) onSend;

  /// The `+`: gets the button's own context, to float a menu over it. Null: no `+`.
  final void Function(BuildContext anchor)? onPlus;

  /// Not null while a message waits for its files: a tap on the turning send takes it back.
  final VoidCallback? onTakeBack;

  /// What is shown beside the `+` while the box is open: who gets it, model and effort.
  final List<Widget> chips;

  /// Over the words while the box is open (files that go with them).
  final Widget? above;
  final TextEditingController? controller;
  final FocusNode? focus;

  /// False: nothing can be sent now (no link); the hint says why.
  final bool enabled;

  /// Shown grown even without the cursor (pictures of it).
  final bool open;

  @override
  State<AskBox> createState() => _AskBoxState();
}

class _AskBoxState extends State<AskBox> {
  late final _text = widget.controller ?? TextEditingController();
  late final _focus = widget.focus ?? FocusNode();
  bool _sending = false;

  /// One field in both shapes of the box. Without the key the field would be built anew when
  /// the box grows, and the first tap would lose the focus it had just given: no keyboard.
  final _fieldKey = GlobalKey();

  @override
  void initState() {
    super.initState();
    _text.addListener(_changed);
    _focus.addListener(_changed);
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  @override
  void dispose() {
    _text.removeListener(_changed);
    _focus.removeListener(_changed);
    if (widget.controller == null) _text.dispose();
    if (widget.focus == null) _focus.dispose();
    super.dispose();
  }

  Future<void> _send() async {
    final words = _text.text.trim();
    if (words.isEmpty || _sending) return;
    setState(() => _sending = true);
    try {
      await widget.onSend(words);
      // Only the words that were sent leave the box: what he typed while they were on their
      // way stays.
      final now = _text.text;
      if (now.trim() == words) {
        _text.clear();
      } else if (now.trimLeft().startsWith(words)) {
        final rest = now.trimLeft().substring(words.length).trimLeft();
        _text.value = TextEditingValue(
          text: rest,
          selection: TextSelection.collapsed(offset: rest.length),
        );
      }
    } on Object {
      // the one who sends says what went wrong; the words stay in the box
    } finally {
      if (mounted) setState(() => _sending = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final ink = FemmeColors.inkC.resolveFrom(context);
    final muted = FemmeColors.mutedC.resolveFrom(context);
    // open with the focus, with words in it, and with a file picked (so the file shows at once)
    final open =
        widget.open ||
        _focus.hasFocus ||
        _text.text.isNotEmpty ||
        widget.above != null;
    final can = widget.enabled && !_sending && _text.text.trim().isNotEmpty;

    final plus = widget.onPlus == null
        ? null
        : Builder(
            builder: (anchor) => RoundButton(
              icon: CupertinoIcons.add,
              label: 'Add a picture or a file',
              size: 40,
              plain: true,
              onPressed: widget.enabled ? () => widget.onPlus!(anchor) : null,
            ),
          );
    final send = _sending && widget.onTakeBack != null
        ? SendingButton(onPressed: widget.onTakeBack!)
        : RoundButton(
            key: const ValueKey('ask-send'),
            icon: CupertinoIcons.arrow_up,
            label: 'Send',
            size: 40,
            filled: true,
            onPressed: can ? _send : null,
          );
    final field = KeyedSubtree(
      key: const ValueKey('ask-field'),
      child: CupertinoTextField(
        key: _fieldKey,
        controller: _text,
        focusNode: _focus,
        enabled: widget.enabled,
        minLines: 1,
        maxLines: open ? 6 : 1,
        textCapitalization: TextCapitalization.sentences,
        placeholder: widget.hint,
        placeholderStyle: TextStyle(fontSize: 17, color: muted),
        style: TextStyle(fontSize: 17, color: ink),
        cursorColor: FemmeColors.linkC.resolveFrom(context),
        decoration: null,
        padding: EdgeInsets.symmetric(
          horizontal: open ? 8 : 6,
          vertical: open ? 6 : 10,
        ),
      ),
    );

    return AnimatedSize(
      duration: MediaQuery.disableAnimationsOf(context)
          ? Duration.zero
          : const Duration(milliseconds: 180),
      curve: const Cubic(0.32, 0.72, 0, 1),
      alignment: Alignment.bottomCenter,
      child: Container(
        decoration: softBox(context, radius: open ? 28 : 32),
        padding: EdgeInsets.all(open ? 10 : 11),
        child: open
            ? Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  ?widget.above,
                  field,
                  const SizedBox(height: 6),
                  Row(
                    crossAxisAlignment: CrossAxisAlignment.end,
                    children: [
                      ?plus,
                      const SizedBox(width: 6),
                      Expanded(
                        child: Wrap(
                          spacing: 6,
                          runSpacing: 4,
                          crossAxisAlignment: WrapCrossAlignment.center,
                          children: widget.chips,
                        ),
                      ),
                      const SizedBox(width: 6),
                      send,
                    ],
                  ),
                ],
              )
            : Row(
                children: [
                  ?plus,
                  Expanded(child: field),
                  send,
                ],
              ),
      ),
    );
  }
}
