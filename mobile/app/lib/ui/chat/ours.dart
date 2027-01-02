import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';

import '../../net/models.dart' hide Row;
import '../femme.dart';
import 'attached.dart';
import 'look.dart';
import 'markdown.dart';
import 'media.dart';
import 'rows.dart';
import 'when.dart';

const _femmes = '(FEMME:';

/// Whether FEMME wrote this message itself (a watch, a timer): every one begins so, in every
/// harness. See [isPasted] for the one that only looks so.
bool isFemmes(String text) => text.startsWith(_femmes);

/// Whether the user sent this text from one of the apps, whatever it begins with: the box says so
/// on a new message. An old one goes by how it begins.
bool isPasted(Map<String, dynamic>? body) => body?['pasted'] == true;

/// A message and the note FEMME put under it (who started this chat, where the user came from):
/// its last paragraph, when that is FEMME's.
({String said, String? note}) splitNote(String text) {
  final at = text.lastIndexOf('\n\n$_femmes');
  if (at < 0 || text.indexOf('\n\n', at + 2) >= 0) {
    return (said: text, note: null);
  }
  return (
    said: text.substring(0, at).trimRight(),
    note: text.substring(at + 2),
  );
}

/// A message that came from another chat: who sent it, and its own words.
typedef FromChat = ({String chat, String name, String text});

final _from = RegExp(
  r'^\[from FEMME chat (\S+?)(?: "(.*)")?; answer with: [^\n]*\]\n',
);

FromChat? fromChat(String text) {
  final m = _from.firstMatch(text);
  if (m == null) return null;
  final chat = m[1]!;
  final name = m[2] ?? '';
  return (
    chat: chat,
    name: name.isEmpty ? chat : name,
    text: text.substring(m.end).trim(),
  );
}

String _oneLine(String s) => s.replaceAll(RegExp(r'\s+'), ' ').trim();

/// What a line of FEMME's says in a row that has no shorter word for it.
String _firstWords(String text) =>
    'FEMME · ${_oneLine(text.substring(_femmes.length))}';

/// What a line of FEMME's says in one row: the box's short words, or the first of [text].
String _short(Map<String, dynamic>? body, String text) =>
    switch (body?['short']) {
      final String s when s.trim().isNotEmpty => s.trim(),
      _ => _firstWords(text),
    };

/// A message in the user's place: theirs, another chat's, or a line of FEMME's own.
class MessageRow extends StatelessWidget {
  const MessageRow(this.item, {super.key});
  final Item item;

  @override
  Widget build(BuildContext context) {
    final isOurs = isFemmes(item.text) || fromChat(item.text) != null;
    final isTheirs =
        !isOurs ||
        item.itemId.startsWith('local:') ||
        isPasted(ChatScope.of(context).json(item));
    return isTheirs ? UserBubble(item) : FemmeRow(item);
  }
}

/// The note under a message: a quiet row, a tap shows all of it.
class FemmeNote extends StatelessWidget {
  const FemmeNote(this.note, {super.key, required this.id});
  final String note;
  final String id;

  @override
  Widget build(BuildContext context) => FoldLine(
    id: id,
    label: _firstWords(note),
    isOneLine: true,
    onLongPress: () => messageMenu(context, note),
    child: () => _all(context, note),
  );
}

Widget _all(BuildContext context, String text) => GestureDetector(
  onLongPress: () => messageMenu(context, text),
  child: Padding(
    padding: const EdgeInsets.fromLTRB(16, 0, 16, 8),
    child: Md(text, size: 14),
  ),
);

/// A line of FEMME's own, or a message from another chat with its name in front: one quiet row, a
/// tap shows all of it.
class FemmeRow extends StatelessWidget {
  const FemmeRow(this.item, {super.key});
  final Item item;

  @override
  Widget build(BuildContext context) {
    final c = ChatScope.of(context);
    final body = c.json(item);
    final whole = c.text(item, Femme.of(context).store.textOf);
    final from = fromChat(whole);
    final text = from?.text ?? whole;
    final (text: said, :paths) = splitAttached(text);
    // it can wait for hours while the chat works: when it happened, not when it was given
    final at = switch (body?['at']) {
      final int ms => ms,
      _ => item.ts,
    };
    final time = answeredAt(
      DateTime.fromMillisecondsSinceEpoch(at),
      DateTime.now(),
      h24: isH24(context),
    );
    final isLost = item.status == ItemStatus.failed;
    void again() {
      HapticFeedback.lightImpact();
      resendItem(context, item).ignore();
    }

    final row = FoldLine(
      id: item.itemId,
      who: from?.name ?? '',
      // the words of a chat fill the line: when they came stands over them once it is open
      label: from == null
          ? '${_short(body, whole)}, $time'
          : c.isOpen(item.itemId)
          ? ', $time'
          : ': ${said.isEmpty ? paths.map(fileName).join(', ') : _oneLine(said)}',
      isOneLine: true,
      onLongPress: () =>
          messageMenu(context, text, resend: isLost ? again : null),
      child: () => Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (said.isNotEmpty) _all(context, said),
          if (paths.isNotEmpty)
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 0, 16, 8),
              child: AttachedFiles(paths: paths),
            ),
        ],
      ),
    );
    if (!isLost) return row;
    final agent =
        Femme.of(context).store.sessions[item.sid]?.agent ?? Agent.claude;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        row,
        GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: again,
          child: Padding(
            padding: const EdgeInsets.fromLTRB(16, 2, 16, 10),
            child: Text(
              notGot(agent),
              style: small(context, color: badText(context)),
            ),
          ),
        ),
      ],
    );
  }
}
