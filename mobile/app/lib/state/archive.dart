import '../net/models.dart';
import 'org.dart';
import 'store.dart';

/// The fold of the whole archive, as `Prefs.archiveOpen` has it.
const archiveFold = 'archive';

/// The open chats listed under `Archive`: the box's list ([Org.archive]), less those whose own row
/// is newer than it and says they are at work or ask, or that have a message of this phone's on
/// its way. The box takes those out a moment later; until then they do not hide.
Set<String> archivedOf(Store store, Org? org) {
  final said = org?.archive ?? const <String>{};
  if (said.isEmpty) return said;
  final sending = {for (final o in store.outbox) o.sid};
  return {
    for (final s in store.live)
      if (said.contains(s.id) &&
          !s.needsYou &&
          s.status != SessionStatus.working &&
          s.status != SessionStatus.starting &&
          !sending.contains(s.id))
        s.id,
  };
}

/// The archived chats of one manager; those of nobody have no [owner] and come last.
typedef Shelf = ({Manager? owner, List<Session> chats});

/// [chats] under whose they are, the managers in the box's order, each one's chats as they came.
List<Shelf> shelves(Iterable<Session> chats, Org? org) {
  final by = <String?, List<Session>>{};
  for (final s in chats) {
    by.putIfAbsent(org?.ownerOf(s.id)?.id, () => []).add(s);
  }
  return [
    for (final p in org?.people ?? const <Manager>[])
      if (by[p.id] case final chats?) (owner: p, chats: chats),
    if (by[null] case final chats?) (owner: null, chats: chats),
  ];
}

/// What [shelf]'s fold is called.
String shelfTitle(Shelf shelf) => shelf.owner?.title ?? 'Other';

/// What [shelf]'s fold is kept as; no manager's id can be it.
String shelfFold(Shelf shelf) => '$archiveFold/${shelf.owner?.id ?? ''}';
