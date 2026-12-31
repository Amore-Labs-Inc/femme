/// The text field's side of a note: the Markdown it holds drawn as what it says, and every change
/// of it on its way in: from the keyboard, a button, the way back, or another device.
library;

import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';

import '../../state/notes/edit.dart';
import '../../state/notes/text.dart';
import '../theme.dart';

const noteSize = 17.0;
const noteLine = 1.36;

/// The first line's words, and the field while it is empty: the first letter is a title's.
const noteTitle = TextStyle(
  fontSize: 25,
  fontWeight: FontWeight.w700,
  height: 1.3,
);

/// How much a list line takes at least: its tick is pressed with a thumb.
const noteRow = 34.0;

/// The part of it over the letters' foot: a line that wraps stays together.
const _above = 28.0;

/// How far in a step of a list goes.
const noteStep = 24.0;

/// Typing within this long of the last letter is taken back with it.
const _oneGo = Duration(milliseconds: 1200);

/// The most text the steps back hold together.
const _kept = 4 << 20;

/// Drawn, but takes no room: the text keeps its marks, and the field its places.
const _hidden = TextStyle(
  fontSize: 0.01,
  letterSpacing: 0,
  color: Color(0x00000000),
);

/// The note's text, drawn as what it says.
class NoteController extends TextEditingController {
  NoteController({
    super.text,
    DateTime Function()? now,
    Future<void> Function()? phone,
  }) : _now = now ?? DateTime.now,
       _keyboard = KeyboardText(phone ?? _ofPhone);

  final DateTime Function() _now;

  /// The phone does nothing for a name it does not know, but answers it, and in its turn: after
  /// the texts the field sent it on the same channel.
  static Future<void> _ofPhone() =>
      SystemChannels.textInput.invokeMethod<void>('TextInput.femmeTook');

  // ---- changes ----

  final _undo = <TextEditingValue>[];

  /// When a letter was last typed, and where the cursor was then.
  (DateTime, int)? _typedAt;

  final KeyboardText _keyboard;

  bool get canUndo => _undo.isNotEmpty;

  bool get isComposing =>
      value.isComposingRangeValid && !value.composing.isCollapsed;

  /// What the field runs over each change the keyboard makes.
  late final TextInputFormatter formatter = TextInputFormatter.withFunction(
    _fromKeyboard,
  );

  TextEditingValue _fromKeyboard(TextEditingValue old, TextEditingValue now) {
    final late = _keyboard.heard(old, now);
    if (late != null) {
      // a press like any other: Return in a list goes on with the list
      final then = typed(old, late);
      if (then.text != late.text) _keyboard.told(late, then);
      return then;
    }
    final then = typed(old, now);
    if (then.text != now.text) _keyboard.told(now, then);
    final s = old.selection;
    if (s.isValid &&
        !s.isCollapsed &&
        then.text != old.text &&
        old.text.trim().isNotEmpty &&
        s.textBefore(old.text).trim().isEmpty &&
        s.textAfter(old.text).trim().isEmpty) {
      _over ??= old.text;
    }
    return then;
  }

  String? _over;

  /// What was selected whole and typed over since this was last asked, the first of it.
  String? takeOver() {
    final over = _over;
    _over = null;
    return over;
  }

  @override
  set value(TextEditingValue v) {
    final was = value;
    if (v.text != was.text) {
      _remember(was, v);
      super.value = v.selection.isValid ? snapped(was, v, linesOf(v.text)) : v;
    } else {
      super.value = snapped(was, v, lines);
    }
  }

  void _remember(TextEditingValue was, TextEditingValue v) {
    final c = changeOf(was.text, v.text, caret: v.selection.extentOffset);
    final last = _typedAt;
    final now = _now();
    // letters typed, or taken, one after the other go back together
    final small = c.added.length + c.removed.length <= 2;
    final goesOn =
        small &&
        last != null &&
        now.difference(last.$1) < _oneGo &&
        last.$2 == c.at + c.removed.length;
    if (!goesOn) {
      _undo.add(was);
      var held = _undo.fold(0, (n, v) => n + v.text.length);
      while (held > _kept && _undo.length > 1) {
        held -= _undo.removeAt(0).text.length;
      }
    }
    _typedAt = small ? (now, c.at + c.added.length) : null;
  }

  /// A change by a button: one step to take back.
  void press(TextEditingValue Function(TextEditingValue) change) {
    final was = value;
    final then = change(was.copyWith(composing: TextRange.empty));
    if (then == was) return;
    _typedAt = null;
    _keyboard.told(was, then);
    value = then;
    _typedAt = null;
  }

  /// One step back.
  void undo() {
    if (_undo.isEmpty) return;
    final then = _undo.removeLast().copyWith(composing: TextRange.empty);
    _typedAt = null;
    _keyboard.told(value, then);
    super.value = then;
  }

  /// The text as it came from another device. The way back ends here: it would take away what
  /// somebody else wrote. False: not now, the keyboard is composing a word.
  bool take(String body) {
    if (body == text) return true;
    if (isComposing) return false;
    _undo.clear();
    _typedAt = null;
    final then = taken(value, body);
    _keyboard.told(value, then, theirs: true);
    super.value = then;
    return true;
  }

  // ---- how it is drawn ----

  String? _of;
  List<NoteLine> _lines = const [];

  /// The lines of the text as it is.
  List<NoteLine> get lines {
    if (_of != text) {
      _of = text;
      _lines = linesOf(text);
    }
    return _lines;
  }

  @override
  TextSpan buildTextSpan({
    required BuildContext context,
    TextStyle? style,
    required bool withComposing,
  }) {
    final ink = FemmeColors.inkC.resolveFrom(context);
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final link = FemmeColors.linkC.resolveFrom(context);
    final chip = FemmeColors.panelC.resolveFrom(context);
    final base = (style ?? const TextStyle()).copyWith(
      fontSize: noteSize,
      height: noteLine,
      color: ink,
    );
    final t = text;
    if (t.isEmpty) return TextSpan(style: base.merge(noteTitle));
    final sel = selection;
    final composing = withComposing && value.isComposingRangeValid
        ? value.composing
        : TextRange.empty;
    final out = <InlineSpan>[];

    void put(int from, int to, TextStyle style) {
      // what the keyboard is still composing is underlined, as in any field
      final a = composing.start.clamp(from, to),
          b = composing.end.clamp(from, to);
      void span(int from, int to, TextStyle style) {
        if (from >= to) return;
        out.add(TextSpan(text: t.substring(from, to), style: style));
      }

      if (composing.isCollapsed || a >= b) return span(from, to, style);
      span(from, a, style);
      span(a, b, style.copyWith(decoration: TextDecoration.underline));
      span(b, to, style);
    }

    for (final (i, l) in lines.indexed) {
      if (i > 0) put(l.start - 1, l.start, base);
      final words = switch (l.kind) {
        LineKind.title => noteTitle,
        LineKind.heading => TextStyle(
          fontSize: const [21.0, 19.0, 17.0][l.level - 1],
          fontWeight: FontWeight.w700,
          height: 1.6,
        ),
        LineKind.check when l.done => TextStyle(color: muted),
        _ => const TextStyle(),
      };
      final own = base.merge(words);
      var mark = l.start;
      if (l.isList) {
        // stands for the first letter of the mark: the step in, and the room a line of a list has
        out.add(
          WidgetSpan(
            alignment: PlaceholderAlignment.aboveBaseline,
            baseline: TextBaseline.alphabetic,
            child: SizedBox(width: l.depth * noteStep, height: _above),
          ),
        );
        mark++;
      }
      put(mark, l.words, _hidden);
      for (final r in runsOf(t, l.words, l.end).$1) {
        final of = r.markOf;
        if (of != null && !(sel.start <= of.$2 && sel.end >= of.$1)) {
          put(r.start, r.end, _hidden);
          continue;
        }
        final s = r.style;
        put(
          r.start,
          r.end,
          own.copyWith(
            fontWeight: s.bold ? FontWeight.w700 : null,
            fontStyle: s.italic ? FontStyle.italic : null,
            fontFamily: s.code ? monoFamily : null,
            fontFamilyFallback: s.code ? monoFallback : null,
            fontSize: s.code ? own.fontSize! - 2 : null,
            backgroundColor: s.code ? chip : null,
            color: of != null
                ? muted
                : s.link
                ? link
                : s.code
                ? ink
                : null,
            decoration: s.link && of == null ? TextDecoration.underline : null,
            decorationColor: s.link ? link : null,
          ),
        );
      }
    }
    return TextSpan(style: base, children: out);
  }
}
