import '../net/models.dart';
import 'live_text.dart';

/// One session's transcript as the store holds it: items by id, the rev cursor, streaming text
/// buffers and the paging state.
class Transcript {
  final byId = <String, Item>{};

  /// Highest rev received through `Changes` for this session (the resume cursor); null until any.
  int? rev;

  /// Subscribers (screens) holding the session open.
  int refs = 0;

  /// Rows came for this session on the connection that is up now (set by the store; false
  /// again when the link comes up anew).
  bool fresh = false;

  /// The `next_before` of the last page: more history exists before this seq. Null once the
  /// start was reached; [olderUnknown] until the first page was asked.
  int? nextBefore;
  bool olderUnknown = true;
  bool loadingOlder = false;

  /// The text of the items being written, by item id: `Delta.offset` counts UTF-8 bytes of the
  /// daemon's accumulated text (headless.rs: `acc.len()`).
  final _live = <String, LiveText>{};

  List<Item>? _sorted;

  /// Items ordered by seq (item id breaks ties).
  List<Item> get sorted => _sorted ??= byId.values.toList()
    ..sort((a, b) {
      final c = a.seq.compareTo(b.seq);
      return c != 0 ? c : a.itemId.compareTo(b.itemId);
    });

  int? get oldestSeq => byId.isEmpty ? null : sorted.first.seq;
  int get newestSeq => byId.isEmpty ? 0 : sorted.last.seq;

  /// Stores [item] unless a copy with a higher rev is already held. The row of a finished item has
  /// all of its text; the row of one still being written says how it begins, and may well be
  /// behind: the first piece can be here before the row that opens the item.
  bool put(Item item) {
    final old = byId[item.itemId];
    if (old != null && old.rev > item.rev) return false;
    byId[item.itemId] = item;
    if (item.status != ItemStatus.inProgress ||
        !(_live[item.itemId]?.beginsWith(_begin(item)) ?? true)) {
      _live.remove(item.itemId);
    }
    _sorted = null;
    return true;
  }

  /// The body's text, not the preview: offsets count from the start of the full text.
  static String _begin(Item? item) => item?.bodyJson?['text'] as String? ?? '';

  bool remove(String itemId) {
    _live.remove(itemId);
    _sorted = null;
    return byId.remove(itemId) != null;
  }

  void clear() {
    byId.clear();
    _live.clear();
    _sorted = null;
    rev = null;
    nextBefore = null;
    olderUnknown = true;
  }

  /// Applies a `Delta`: [offset] is the UTF-8 byte offset the daemon appended at. One past what is
  /// held shows after a `…`: the daemon does not send again what was missed. One that comes after
  /// the row said the item is done is late: the row has all of the text, and nothing would close
  /// it again. Returns whether the text changed.
  bool applyDelta(String itemId, int offset, String text) {
    final item = byId[itemId];
    if (item != null && item.status != ItemStatus.inProgress) return false;
    final live = _live[itemId] ??= LiveText()..beginsWith(_begin(item));
    return live.add(offset, text);
  }

  /// The text to show for [item]: what is there of it while it is written, else its body's text.
  String textOf(Item item) => _live[item.itemId]?.text ?? item.text;

  bool streaming(String itemId) => _live.containsKey(itemId);
}
