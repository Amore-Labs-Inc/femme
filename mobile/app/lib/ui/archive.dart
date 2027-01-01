import 'package:flutter/cupertino.dart';

import '../net/models.dart' hide Row;
import '../state/archive.dart';
import '../state/org.dart';
import '../state/prefs.dart';

/// One fold of the archive: the folders' own fold (a small chevron, the word, how many) in the
/// quiet colour. [isOpen] is null while a search shows what it found in there: then it is a
/// heading, not a button.
class FoldRow extends StatelessWidget {
  const FoldRow({
    super.key,
    required this.title,
    required this.count,
    required this.isOpen,
    required this.color,
    required this.padding,
    required this.onTap,
  });
  final String title;
  final int count;
  final bool? isOpen;
  final Color color;
  final EdgeInsets padding;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final words = TextStyle(fontSize: 17, color: color);
    final tap = isOpen == null ? null : onTap;
    return Semantics(
      button: tap != null,
      header: tap == null,
      label: [
        title,
        '$count ${count == 1 ? 'chat' : 'chats'}',
        if (isOpen case final isOpen?) isOpen ? 'open' : 'closed',
      ].join(', '),
      excludeSemantics: true,
      onTap: tap,
      child: CupertinoButton(
        padding: padding,
        minimumSize: const Size(44, 48),
        alignment: Alignment.centerLeft,
        onPressed: tap,
        child: Row(
          children: [
            if (isOpen case final isOpen?) ...[
              Icon(
                isOpen
                    ? CupertinoIcons.chevron_down
                    : CupertinoIcons.chevron_right,
                size: 14,
                color: color,
              ),
              const SizedBox(width: 6),
            ],
            Flexible(
              child: Text(
                title,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: words,
              ),
            ),
            Text('  $count', style: words),
          ],
        ),
      ),
    );
  }
}

/// The archive at the end of a list of chats: one fold, closed until it is opened, and in it one
/// for each manager who has chats there. [chats] draws the chats of one fold, which stands [inset]
/// from the left. No chats, no fold.
List<Widget> archiveSlivers({
  required List<Session> archived,
  required Org? org,
  required Prefs prefs,
  required bool isSearching,
  required Color color,
  required double inset,
  required Widget Function(List<Session> chats, double inset) chats,
}) {
  if (archived.isEmpty) return const [];
  final kept = prefs.archiveOpen;
  bool isOpen(String fold) => isSearching || kept.contains(fold);
  Widget fold(String fold, String title, int count, double inset) =>
      SliverToBoxAdapter(
        child: FoldRow(
          key: ValueKey(fold),
          title: title,
          count: count,
          isOpen: isSearching ? null : isOpen(fold),
          color: color,
          padding: EdgeInsets.symmetric(horizontal: inset),
          onTap: () => prefs.toggleArchive(fold),
        ),
      );
  final all = shelves(archived, org);
  return [
    fold(archiveFold, 'Archive', archived.length, inset),
    if (isOpen(archiveFold))
      // all of them nobody's: nothing to tell apart
      if (all.every((s) => s.owner == null))
        chats(archived, inset)
      else
        for (final shelf in all) ...[
          fold(
            shelfFold(shelf),
            shelfTitle(shelf),
            shelf.chats.length,
            inset + 20,
          ),
          if (isOpen(shelfFold(shelf))) chats(shelf.chats, inset + 20),
        ],
  ];
}
