/// One note: a page to type into. What is typed goes to [Notes] with each letter; this page
/// knows what it was typed over.
library;

import 'dart:async';

import 'package:flutter/cupertino.dart';

import '../../state/notes/api.dart';
import '../../state/notes/edit.dart';
import '../../state/notes/notes.dart';
import '../../state/notes/outbox.dart';
import '../chat/markdown.dart' show openLink;
import '../desk.dart';
import '../theme.dart';
import '../widgets.dart';
import 'controller.dart';
import 'editor.dart';
import 'look.dart';

/// Opens note [id] of [scope], or a new one there when [id] is null. [from] is the chat whose
/// notes are on show: what is not simply its own says whose it is.
Future<void> openNote(
  BuildContext context,
  Notes notes, {
  String? id,
  required String scope,
  String? from,
}) => Navigator.of(context).push(
  CupertinoPageRoute<void>(
    builder: (_) => NotePage(
      notes: notes,
      id: id ?? Notes.newId(),
      scope: scope,
      isNew: id == null,
      from: from,
    ),
  ),
);

class NotePage extends StatefulWidget {
  const NotePage({
    super.key,
    required this.notes,
    required this.id,
    required this.scope,
    this.isNew = false,
    this.from,
  });
  final Notes notes;
  final String id, scope;
  final bool isNew;
  final String? from;

  @override
  State<NotePage> createState() => _NotePageState();
}

/// Another device's words wait till he has not typed for this long: the keyboard hears of them a
/// moment late, and what is typed in that moment is about the text before.
const _quiet = Duration(seconds: 1);

class _NotePageState extends State<NotePage> with WidgetsBindingObserver {
  /// Null until the note's text is here.
  NoteController? _text;
  final _focus = FocusNode();

  /// What the text was typed over; null: the box has no such note yet.
  NoteBase? _base;

  /// The text as [Notes] was told last.
  String _told = '';

  /// The rev of the note whose words are on show. A higher one that is known has more to show:
  /// it came while a word was being composed, or while something typed was not sent yet.
  int _rev = 0;
  late int _era = _notes.era;

  /// Runs while he types, and then has the words put in that waited for it.
  Timer? _typing;

  /// Why the text is not here.
  String? _trouble;

  /// The page goes on its own account: nothing is left to do with the note.
  bool _done = false;

  Notes get _notes => widget.notes;

  @override
  void initState() {
    super.initState();
    _notes.show(widget.id, _onNote);
    _focus.addListener(_redraw);
    WidgetsBinding.instance.addObserver(this);
    final d = _notes.draft(widget.id);
    final n = _notes[widget.id];
    if (d != null) {
      _start(d.text, d.base);
    } else if (n != null && !n.isDeleted) {
      _start(n.body, NoteBase.of(n));
    } else if (widget.isNew) {
      _start('', null);
    } else {
      unawaited(_fetch());
    }
  }

  void _start(String text, NoteBase? base) {
    text = tidy(text);
    _base = base;
    _rev = base?.rev ?? 0;
    _told = text;
    _text = NoteController(text: text)..addListener(_changed);
  }

  Future<void> _fetch() async {
    setState(() => _trouble = null);
    try {
      final n = await _notes.fetch(widget.id);
      if (mounted) setState(() => _start(n.body, NoteBase.of(n)));
    } on NoteTrouble catch (e) {
      if (mounted) setState(() => _trouble = e.why);
    }
  }

  void _redraw() => setState(() {});

  double _keyboard = 0;

  /// iOS takes the keyboard from the field while it shows a dialog of its own (a shake asks
  /// whether to undo), and brings it back with no field behind it: what is typed then goes
  /// nowhere. So a keyboard that comes up over the note gets it.
  @override
  void didChangeMetrics() {
    final now = View.of(context).viewInsets.bottom, was = _keyboard;
    _keyboard = now;
    if (now > was &&
        !_focus.hasFocus &&
        _text != null &&
        (ModalRoute.of(context)?.isCurrent ?? true)) {
      _focus.requestFocus();
    }
  }

  /// Another database at the box: its revs start anew, and nothing it says is older than what is
  /// on show. What was typed over is merged there.
  void _meet() {
    if (_era == _notes.era) return;
    _era = _notes.era;
    _rev = 0;
    final base = _base;
    if (base != null) _base = NoteBase(base.text, 0);
  }

  void _changed() {
    // a last word of the keyboard to a page that goes: it would take the note out of the bin
    if (_done) return;
    _meet();
    final c = _text!;
    if (c.text != _told) {
      _told = c.text;
      _typing?.cancel();
      _typing = Timer(_quiet, () {
        final n = _notes[widget.id];
        if (n != null && n.rev > _rev) _onNote(n);
      });
      _notes.typed(
        widget.id,
        to: widget.scope,
        base: _base,
        text: c.text,
        isComposing: c.isComposing,
        over: c.takeOver(),
      );
    }
    // While something waits to be sent, the answer to it brings the other words. Taken back
    // before it was sent, there is no answer.
    if (c.isComposing || _notes.draft(widget.id) != null) return;
    final n = _notes[widget.id];
    if (n == null || n.rev <= _rev) return;
    // not from within the field's own change
    scheduleMicrotask(() {
      if (mounted) _onNote(n);
    });
  }

  /// The box has the note anew: all that was typed here is in it, or another device changed it.
  void _onNote(Note n) {
    final c = _text;
    if (!mounted || c == null || _done) return;
    if (_notes.draft(widget.id) != null) return;
    _meet();
    // an answer that a save has overtaken
    if (n.rev < _rev) return;
    if (n.isDeleted) {
      _notes.deletedElsewhere(n);
      return _leave();
    }
    final body = tidy(n.body);
    final was = _told;
    _told = body;
    final isTyping = _typing?.isActive ?? false;
    if (body == c.text || !isTyping && c.take(body)) {
      _base = NoteBase.of(n);
      _rev = n.rev;
    } else {
      // What is typed next is typed over what is on show (nothing waits, so it is what was sent
      // last), which the box has moved on from: with rev 0 it is merged there.
      _told = was;
      _base = NoteBase(c.text, 0);
    }
  }

  void _leave() {
    _done = true;
    final route = ModalRoute.of(context);
    if (route == null) return;
    // the chat it is of may lie over it: that stays
    final nav = Navigator.of(context);
    route.isCurrent ? nav.pop() : nav.removeRoute(route);
  }

  void _bin() {
    actionHaptic();
    _meet();
    _notes.bin(widget.id, base: _base, to: widget.scope);
    _leave();
  }

  void _press(NotePress p) {
    final c = _text!;
    switch (p) {
      case NotePress.check:
        c.press((v) => turned(v, Turn.check));
      case NotePress.bullet:
        c.press((v) => turned(v, Turn.bullet));
      case NotePress.heading:
        c.press((v) => turned(v, Turn.heading));
      case NotePress.bold:
        c.press(bolded);
      case NotePress.undo:
        c.undo();
      case NotePress.away:
        _focus.unfocus();
    }
  }

  @override
  void dispose() {
    _meet();
    final (notes, id, to, base, text, done) = (
      _notes,
      widget.id,
      widget.scope,
      _base,
      _text?.text,
      _done,
    );
    notes.show(id, null);
    // after this frame: what listens to the notes is being built or taken down in it
    scheduleMicrotask(() {
      if (!done && text != null) {
        // a note with nothing left in it goes
        if (text.trim().isEmpty && (base != null || notes.draft(id) != null)) {
          notes.bin(id, base: base, to: to);
        } else {
          notes.flush();
        }
      }
      notes.left(id);
    });
    WidgetsBinding.instance.removeObserver(this);
    _typing?.cancel();
    _text?.dispose();
    _focus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => CupertinoPageScaffold(
    navigationBar: CupertinoNavigationBar(
      border: null,
      backgroundColor: FemmeColors.deskC,
      middle: widget.isNew ? _where(context) : null,
      trailing: _text == null
          ? null
          : CupertinoButton(
              key: const ValueKey('note-delete'),
              padding: EdgeInsets.zero,
              minimumSize: const Size(44, 44),
              onPressed: _bin,
              child: const Icon(
                CupertinoIcons.trash,
                size: 22,
                semanticLabel: 'Delete this note',
              ),
            ),
    ),
    child: DeskBody(
      child: ListenableBuilder(
        listenable: _notes,
        builder: (context, _) => _body(context),
      ),
    ),
  );

  /// Which chat a new note is of, till there is a word in it. In the bar: a line over the words
  /// would push them up as it goes. Null where [_whose] says it.
  Widget? _where(BuildContext context) {
    final c = _text;
    final scope = _notes.scopeOf(widget.scope);
    if (c == null ||
        !(widget.from != null && _notes.isOwn(widget.from!, scope))) {
      return null;
    }
    final s = _notes.scope(scope);
    // what the chat's own page calls it; the box knows only the name it was given
    final title = s.manager
        ? s.title
        : scopeTitle(context, NoteScope('', sid: widget.from));
    return ListenableBuilder(
      listenable: Listenable.merge([c, _notes]),
      builder: (context, _) => c.text.trim().isNotEmpty
          ? const SizedBox.shrink()
          : Text(
              'New note in ${title.isEmpty ? 'this chat' : title}',
              key: const ValueKey('note-where'),
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(
                fontSize: 14,
                fontWeight: FontWeight.w400,
                color: FemmeColors.onDeskC.resolveFrom(context),
              ),
            ),
    );
  }

  Widget _body(BuildContext context) {
    final c = _text;
    if (c == null) return _missing(context);
    final whose = _whose(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        ?_state(context),
        Expanded(
          child: CustomScrollView(
            key: const ValueKey('note-scroll'),
            keyboardDismissBehavior: ScrollViewKeyboardDismissBehavior.manual,
            slivers: [
              if (whose != null) SliverToBoxAdapter(child: whose),
              SliverToBoxAdapter(
                child: NoteField(
                  controller: c,
                  focus: _focus,
                  autofocus: widget.isNew,
                  onLink: (url) => openLink(url),
                ),
              ),
              // the paper under the words: a tap there goes on writing
              SliverFillRemaining(
                hasScrollBody: false,
                child: GestureDetector(
                  key: const ValueKey('note-below'),
                  behavior: HitTestBehavior.opaque,
                  excludeFromSemantics: true,
                  onTap: () {
                    c.selection = TextSelection.collapsed(
                      offset: c.text.length,
                    );
                    _focus.requestFocus();
                  },
                ),
              ),
            ],
          ),
        ),
        if (_focus.hasFocus)
          ListenableBuilder(
            listenable: c,
            builder: (context, _) =>
                // part of the field: a mouse on it does not put the keyboard away
                TextFieldTapRegion(
                  child: NoteBar(onPress: _press, canUndo: c.canUndo),
                ),
          ),
      ],
    );
  }

  Widget _missing(BuildContext context) => Center(
    child: Padding(
      padding: const EdgeInsets.all(24),
      child: _trouble == null
          ? const CupertinoActivityIndicator()
          : Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                Text(
                  'This note is not on the phone yet: $_trouble',
                  textAlign: TextAlign.center,
                  style: TextStyle(
                    color: FemmeColors.mutedC.resolveFrom(context),
                  ),
                ),
                CupertinoButton(
                  onPressed: _fetch,
                  child: const Text('Try again'),
                ),
              ],
            ),
    ),
  );

  /// What is not as it should be with the note's saving, in a line. Nothing while all is well.
  Widget? _state(BuildContext context) {
    final d = _notes.draft(widget.id);
    final kept = _notes.notKept(widget.id);
    final (words, bad) = kept != null
        ? (
            'Not kept on this phone: $kept. Copy the text before you leave.',
            true,
          )
        : d?.refused != null
        ? ('Kept on this phone only: ${d!.refused}', true)
        : _notes.unsaved(widget.id) != null
        ? (
            'Kept on this phone, not sent yet: ${_notes.unsaved(widget.id)}',
            false,
          )
        : ('', false);
    if (words.isEmpty) return null;
    return Padding(
      key: const ValueKey('note-state'),
      padding: const EdgeInsets.fromLTRB(18, 10, 18, 0),
      child: Text(
        words,
        style: TextStyle(
          fontSize: 13,
          color: (bad ? FemmeColors.badC : FemmeColors.mutedC).resolveFrom(
            context,
          ),
        ),
      ),
    );
  }

  /// Whose note it is, when it is not simply this chat's; a tap goes to that chat.
  Widget? _whose(BuildContext context) {
    final from = widget.from;
    final scope = _notes[widget.id]?.scope ?? widget.scope;
    if (from != null && _notes.isOwn(from, scope)) return null;
    final s = _notes.scope(scope);
    final sid = s.sid;
    final words = Text(
      s.manager ? '${s.title} · manager' : scopeTitle(context, s),
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      style: TextStyle(
        fontSize: 14,
        color: FemmeColors.linkC.resolveFrom(context),
      ),
    );
    final pad = EdgeInsets.only(left: gutterOf(context).column, right: 18);
    if (sid == null) {
      return Padding(
        padding: pad + const EdgeInsets.only(top: 12),
        child: words,
      );
    }
    return CupertinoButton(
      key: const ValueKey('note-whose'),
      padding: pad,
      minimumSize: const Size(44, 44),
      alignment: Alignment.centerLeft,
      onPressed: () => pushChat(context, sid),
      child: words,
    );
  }
}
