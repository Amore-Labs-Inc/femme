import 'package:flutter/cupertino.dart';

import '../../net/models.dart' hide Row;
import '../femme.dart';
import 'markdown.dart';
import 'media.dart';
import 'rows.dart';
import 'when.dart';

const _femmes = '(FEMME:';

/// Whether FEMME wrote this message itself (a watch, a timer): every one begins so, in every
/// harness, and nothing else marks them.
bool isFemmes(String text) => text.startsWith(_femmes);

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
    child: () => _all(note),
  );
}

Widget _all(String text) => Padding(
  padding: const EdgeInsets.fromLTRB(16, 0, 16, 8),
  child: Md(text, size: 14),
);

/// A line of FEMME's own: one quiet row, a tap shows all of it.
class FemmeRow extends StatelessWidget {
  const FemmeRow(this.item, {super.key});
  final Item item;

  @override
  Widget build(BuildContext context) {
    final c = ChatScope.of(context);
    final body = c.json(item);
    final text = c.text(item, Femme.of(context).store.textOf);
    final short = switch (body?['short']) {
      final String s when s.trim().isNotEmpty => s.trim(),
      _ => _firstWords(text),
    };
    // it can wait for hours while the chat works: when it happened, not when it was given
    final at = switch (body?['at']) {
      final int ms => ms,
      _ => item.ts,
    };
    final time = clock(
      DateTime.fromMillisecondsSinceEpoch(at),
      h24: isH24(context),
    );
    final isLost = item.status == ItemStatus.failed;
    return FoldLine(
      id: item.itemId,
      label: '$short, $time${isLost ? ' · did not arrive' : ''}',
      red: isLost,
      isOneLine: true,
      child: () => _all(text),
    );
  }
}
