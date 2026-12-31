/// The parts of the notes' pages: a row of a list, the head of a list, the buttons under a note.
library;

import 'package:flutter/cupertino.dart';

import '../../state/chat.dart' show sessionTitle;
import '../../state/notes/api.dart';
import '../desk.dart';
import '../femme.dart';
import '../theme.dart';
import '../widgets.dart';

/// Where the words of a row begin, and the line between two rows with them.
const _rowEdge = 20.0;

/// One note of a list, as it is drawn.
class NoteRow extends StatelessWidget {
  const NoteRow({
    super.key,
    required this.title,
    this.when = '',
    this.whose = '',
    this.snippet = '',
    this.done = 0,
    this.total = 0,
    required this.onTap,
  });
  final String title;

  /// How long ago it changed, or that it is not at the box yet.
  final String when;

  /// In All Notes: whose it is.
  final String whose;
  final String snippet;
  final int done, total;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final link = FemmeColors.linkC.resolveFrom(context);
    return ListRow(
      title: Text(
        title.isEmpty ? 'New note' : title,
        style: const TextStyle(fontWeight: FontWeight.w600),
      ),
      subtitle: Text.rich(
        TextSpan(
          children: [
            TextSpan(text: when),
            if (whose.isNotEmpty)
              TextSpan(
                text: '  $whose',
                style: TextStyle(color: link),
              ),
            if (snippet.isNotEmpty) TextSpan(text: '  $snippet'),
          ],
        ),
        maxLines: 1,
        overflow: TextOverflow.ellipsis,
      ),
      additionalInfo: total == 0
          ? null
          : Text(
              '$done/$total',
              style: TextStyle(
                fontSize: 14,
                color: done == total ? null : link,
              ),
            ),
      padding: const EdgeInsetsDirectional.fromSTEB(_rowEdge, 7, 14, 9),
      onTap: onTap,
    );
  }
}

/// What a scope is called here: a chat as its own page has it (the box knows only the name it was
/// given, and else its handle), and a manager by name.
String scopeTitle(BuildContext context, NoteScope s) {
  final sid = s.sid;
  final chat = sid == null ? null : Femme.of(context).store.session(sid);
  return chat == null ? s.title : sessionTitle(chat);
}

/// A block of notes under a [head].
class NoteSection extends StatelessWidget {
  const NoteSection({
    super.key,
    this.head,
    this.onNew,
    this.newLabel = 'New note',
    required this.rows,
  });
  final String? head;

  /// A new note in this block.
  final VoidCallback? onNew;

  /// What a screen reader calls it: which block it writes into.
  final String newLabel;
  final List<Widget> rows;

  @override
  Widget build(BuildContext context) => CupertinoListSection.insetGrouped(
    backgroundColor: FemmeColors.paperC,
    decoration: sectionBox(context),
    dividerMargin: _rowEdge,
    additionalDividerMargin: 0,
    header: head == null
        ? null
        : Row(
            children: [
              Expanded(child: Text(head!)),
              if (onNew != null)
                CupertinoButton(
                  padding: EdgeInsets.zero,
                  minimumSize: const Size(44, 44),
                  onPressed: onNew,
                  child: Icon(
                    CupertinoIcons.add_circled,
                    semanticLabel: newLabel,
                  ),
                ),
            ],
          ),
    children: rows,
  );
}

/// What the buttons under a note do.
enum NotePress { check, bullet, heading, bold, undo, away }

/// The buttons over the keyboard.
class NoteBar extends StatelessWidget {
  const NoteBar({super.key, required this.onPress, this.canUndo = true});
  final void Function(NotePress) onPress;
  final bool canUndo;

  @override
  Widget build(BuildContext context) {
    final ink = FemmeColors.inkC.resolveFrom(context);
    final muted = FemmeColors.mutedC.resolveFrom(context);
    Widget button(NotePress p, IconData icon, String label, {bool on = true}) =>
        Expanded(
          child: CupertinoButton(
            key: ValueKey('note-${p.name}'),
            padding: EdgeInsets.zero,
            minimumSize: const Size(44, 46),
            onPressed: on ? () => onPress(p) : null,
            child: Icon(
              icon,
              size: 23,
              color: on ? ink : muted,
              semanticLabel: label,
            ),
          ),
        );
    return DecoratedBox(
      decoration: BoxDecoration(
        border: Border(
          top: BorderSide(color: FemmeColors.lineC.resolveFrom(context)),
        ),
      ),
      child: Row(
        children: [
          button(NotePress.check, CupertinoIcons.checkmark_circle, 'Checklist'),
          button(NotePress.bullet, CupertinoIcons.list_bullet, 'Bullets'),
          button(NotePress.heading, CupertinoIcons.textformat_size, 'Heading'),
          button(NotePress.bold, CupertinoIcons.bold, 'Bold'),
          button(
            NotePress.undo,
            CupertinoIcons.arrow_uturn_left,
            'Undo',
            on: canUndo,
          ),
          button(
            NotePress.away,
            CupertinoIcons.keyboard_chevron_compact_down,
            'Put the keyboard away',
          ),
        ],
      ),
    );
  }
}
