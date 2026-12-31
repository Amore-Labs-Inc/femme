/// The notes of a chat, its manager's apart from them, and all notes with the search.
library;

import 'package:flutter/cupertino.dart';

import '../../state/notes/notes.dart';
import '../chat/look.dart' show toast;
import '../desk.dart';
import '../femme.dart';
import '../theme.dart';
import '../widgets.dart';
import 'look.dart';
import 'note_page.dart';

/// Opens the notes of chat [sid]; without one, all there are.
void openNotes(BuildContext context, Notes notes, [String? sid]) {
  markUsed(context, 'notes');
  Navigator.of(context).push(
    CupertinoPageRoute<void>(
      builder: (_) => NotesPage(notes: notes, sid: sid),
    ),
  );
}

/// The way to a chat's notes, in its header. Nothing on a box from before notes.
class NotesButton extends StatelessWidget {
  const NotesButton({super.key, required this.sid});
  final String sid;

  @override
  Widget build(BuildContext context) {
    final notes = Femme.of(context).notes;
    if (notes == null) return const SizedBox.shrink();
    return ListenableBuilder(
      listenable: notes,
      builder: (context, _) => !notes.isKnown
          ? const SizedBox.shrink()
          : CupertinoButton(
              key: const ValueKey('chat-notes'),
              padding: EdgeInsets.zero,
              minimumSize: const Size(44, 44),
              onPressed: () => openNotes(context, notes, sid),
              child: const Icon(
                CupertinoIcons.square_list,
                semanticLabel: 'notes',
              ),
            ),
    );
  }
}

class NotesPage extends StatefulWidget {
  const NotesPage({super.key, required this.notes, this.sid});
  final Notes notes;

  /// Null: all notes, of no chat.
  final String? sid;

  @override
  State<NotesPage> createState() => _NotesPageState();
}

class _NotesPageState extends State<NotesPage> {
  final _search = TextEditingController();
  late bool _all = widget.sid == null;

  Notes get _notes => widget.notes;

  @override
  void initState() {
    super.initState();
    _notes.watch();
    if (widget.sid case final sid?) _notes.look(sid);
  }

  @override
  void dispose() {
    _notes.unwatch();
    _search.dispose();
    super.dispose();
  }

  void _new([String? scope]) => openNote(
    context,
    _notes,
    scope: scope ?? 'chat:${widget.sid}',
    from: widget.sid,
  );

  Widget _row(NoteHead h) => NoteRow(
    key: ValueKey('note-${h.id}'),
    title: h.said.title,
    snippet: h.said.snippet,
    done: h.said.done,
    total: h.said.total,
    when: h.refused
        ? 'only on this phone'
        : h.waits
        ? 'not sent yet'
        : ago(DateTime.fromMillisecondsSinceEpoch(h.at)),
    whose: _all ? scopeTitle(context, _notes.scope(h.scope)) : '',
    onTap: () =>
        openNote(context, _notes, id: h.id, scope: h.scope, from: widget.sid),
  );

  @override
  Widget build(BuildContext context) => CupertinoPageScaffold(
    navigationBar: CupertinoNavigationBar(
      border: null,
      backgroundColor: FemmeColors.deskC,
      middle: Text(widget.sid == null ? 'All notes' : 'Notes'),
      // a note is always some chat's: of none, there is nothing to write it on
      trailing: widget.sid == null
          ? null
          : CupertinoButton(
              key: const ValueKey('notes-new'),
              padding: EdgeInsets.zero,
              minimumSize: const Size(44, 44),
              onPressed: _new,
              child: const Icon(
                CupertinoIcons.square_pencil,
                semanticLabel: 'New note in this chat',
              ),
            ),
    ),
    child: DeskBody(
      child: ListenableBuilder(
        listenable: _notes,
        builder: (context, _) => Column(
          children: [
            Expanded(
              child: CustomScrollView(
                keyboardDismissBehavior:
                    ScrollViewKeyboardDismissBehavior.onDrag,
                slivers: [
                  if (widget.sid != null)
                    SliverToBoxAdapter(child: _switch(context)),
                  if (widget.sid case final sid? when !_all)
                    ..._chat(context, sid)
                  else
                    ..._allNotes(context),
                  const SliverPadding(padding: EdgeInsets.only(bottom: 16)),
                ],
              ),
            ),
            ?_foot(context),
          ],
        ),
      ),
    ),
  );

  Widget _switch(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(16, 12, 16, 0),
    child: CupertinoSlidingSegmentedControl<bool>(
      groupValue: _all,
      backgroundColor: FemmeColors.washC.resolveFrom(context),
      thumbColor: FemmeColors.panelC.resolveFrom(context),
      onValueChanged: (v) => setState(() => _all = v ?? false),
      children: const {false: Text('This chat'), true: Text('All notes')},
    ),
  );

  Iterable<Widget> _chat(BuildContext context, String sid) {
    final shelf = _notes.ofChat(sid);
    final manager = shelf.manager;
    return [
      if (shelf.own.isNotEmpty)
        SliverToBoxAdapter(
          child: NoteSection(rows: [for (final h in shelf.own) _row(h)]),
        )
      else
        SliverToBoxAdapter(
          child: CupertinoButton(
            key: const ValueKey('notes-first'),
            padding: EdgeInsets.symmetric(
              horizontal: 24,
              vertical: manager == null ? 96 : 36,
            ),
            onPressed: _new,
            child: Text(
              'No notes on this chat yet.\nTap here to write one.',
              textAlign: TextAlign.center,
              style: TextStyle(
                fontSize: 16,
                color: FemmeColors.mutedC.resolveFrom(context),
              ),
            ),
          ),
        ),
      if (manager != null)
        SliverToBoxAdapter(
          child: NoteSection(
            // with large words the name must still be read: two lines, not three
            head:
                '${MediaQuery.textScalerOf(context).scale(10) > 15 ? 'Manager' : 'Manager notes'}'
                ' · ${_notes.scope(manager).title}',
            onNew: () => _new(manager),
            newLabel: 'New note in the manager’s notes',
            rows: [
              for (final h in shelf.theirs) _row(h),
              if (shelf.theirs.isEmpty)
                ListRow(
                  title: Text(
                    'None yet',
                    style: TextStyle(
                      color: FemmeColors.mutedC.resolveFrom(context),
                    ),
                  ),
                ),
            ],
          ),
        ),
    ];
  }

  Iterable<Widget> _allNotes(BuildContext context) {
    final found = _notes.all(_search.text);
    return [
      SliverToBoxAdapter(
        child: Padding(
          padding: const EdgeInsets.fromLTRB(16, 12, 16, 0),
          child: CupertinoSearchTextField(
            controller: _search,
            placeholder: 'Search all notes',
            placeholderStyle: fieldHint(context),
            itemColor: FemmeColors.mutedC,
            backgroundColor: FemmeColors.washC.resolveFrom(context),
            onChanged: (_) => setState(() {}),
          ),
        ),
      ),
      if (found.isEmpty)
        SliverToBoxAdapter(
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 24, vertical: 48),
            child: Text(
              _search.text.trim().isEmpty ? 'No notes.' : 'No matches.',
              textAlign: TextAlign.center,
              style: TextStyle(color: FemmeColors.mutedC.resolveFrom(context)),
            ),
          ),
        )
      else
        SliverToBoxAdapter(
          child: NoteSection(rows: [for (final h in found) _row(h)]),
        ),
      if (_search.text.trim().isEmpty && _notes.deleted.isNotEmpty)
        SliverToBoxAdapter(
          child: NoteSection(
            rows: [
              ListRow(
                key: const ValueKey('notes-deleted'),
                title: const Text('Recently deleted'),
                additionalInfo: Text('${_notes.deleted.length}'),
                trailing: const RowChevron(),
                onTap: () => Navigator.of(context).push(
                  CupertinoPageRoute<void>(
                    builder: (_) => DeletedNotesPage(notes: _notes),
                  ),
                ),
              ),
            ],
          ),
        ),
    ];
  }

  /// The line at the foot: a note just deleted with its way back, or what went wrong.
  Widget? _foot(BuildContext context) {
    final gone = _notes.gone;
    final title = switch (gone?.title ?? '') {
      '' => 'a note',
      final t => '“$t”',
    };
    final words = gone == null
        ? _notes.notice ?? _notes.waiting
        : switch (gone.how) {
            Went.here => 'Deleted $title',
            Went.elsewhere => '$title was deleted on another device',
            Went.over => 'What was typed over is kept as deleted: $title',
          };
    if (words == null) return null;
    final said = Padding(
      padding: const EdgeInsets.symmetric(vertical: 12),
      child: Text(
        words,
        maxLines: 2,
        overflow: TextOverflow.ellipsis,
        style: TextStyle(
          fontSize: 14,
          color: FemmeColors.mutedC.resolveFrom(context),
        ),
      ),
    );
    final undo = CupertinoButton(
      key: const ValueKey('notes-undo'),
      padding: const EdgeInsets.symmetric(horizontal: 10),
      minimumSize: const Size(44, 44),
      onPressed: _notes.undoBin,
      child: Text(
        'Bring back',
        style: TextStyle(
          fontSize: 15,
          color: FemmeColors.linkC.resolveFrom(context),
        ),
      ),
    );
    // with large text the button stands under the words
    final large = MediaQuery.textScalerOf(context).scale(17) > 17 * 1.35;
    return DecoratedBox(
      key: const ValueKey('notes-foot'),
      decoration: BoxDecoration(
        border: Border(
          top: BorderSide(color: FemmeColors.lineC.resolveFrom(context)),
        ),
      ),
      child: Padding(
        padding: const EdgeInsets.fromLTRB(18, 2, 8, 2),
        child: gone == null
            ? Align(alignment: Alignment.centerLeft, child: said)
            : large
            ? Column(children: [said, undo])
            : Row(
                children: [
                  Expanded(child: said),
                  undo,
                ],
              ),
      ),
    );
  }
}

/// The notes deleted in the last 30 days, each with its way back.
class DeletedNotesPage extends StatelessWidget {
  const DeletedNotesPage({super.key, required this.notes});
  final Notes notes;

  Future<void> _ask(BuildContext context, NoteHead h) async {
    final back = await showCupertinoModalPopup<bool>(
      context: context,
      builder: (c) => MenuSheet(
        title: Text(h.said.title),
        message: h.said.snippet.isEmpty ? null : Text(h.said.snippet),
        actions: [
          MenuAction(
            isDefaultAction: true,
            onPressed: () => Navigator.pop(c, true),
            child: const Text('Bring back'),
          ),
        ],
        cancelButton: MenuAction(
          onPressed: () => Navigator.pop(c),
          child: const Text('Cancel'),
        ),
      ),
    );
    if (back != true) return;
    final there = await notes.bringBack(h.id);
    if (context.mounted) {
      toast(context, there ? 'It is back' : notes.notice ?? 'not brought back');
    }
  }

  @override
  Widget build(BuildContext context) => CupertinoPageScaffold(
    navigationBar: const CupertinoNavigationBar(
      border: null,
      backgroundColor: FemmeColors.deskC,
      middle: Text('Recently deleted'),
    ),
    child: DeskBody(
      child: ListenableBuilder(
        listenable: notes,
        builder: (context, _) {
          final gone = notes.deleted;
          return CustomScrollView(
            slivers: [
              if (gone.isEmpty)
                emptyLine('Nothing was deleted lately.')
              else
                SliverToBoxAdapter(
                  child: NoteSection(
                    rows: [
                      for (final h in gone)
                        NoteRow(
                          key: ValueKey('deleted-${h.id}'),
                          title: h.said.title,
                          snippet: h.said.snippet,
                          whose: scopeTitle(context, notes.scope(h.scope)),
                          when: ago(DateTime.fromMillisecondsSinceEpoch(h.at)),
                          onTap: () => _ask(context, h),
                        ),
                    ],
                  ),
                ),
            ],
          );
        },
      ),
    ),
  );
}
