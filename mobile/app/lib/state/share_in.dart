/// Sharing to FEMME from other apps, the app's half: whom the share sheet offers, and how what
/// was shared is doing. The files and the channel are named in `ios/ShareExtension/FORMATS.md`.
///
/// The bytes never pass through here: the sheet and the app's native part send them. No name and
/// no id is ever logged.
library;

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import '../net/link.dart' show linkUrl;
import '../net/models.dart';
import 'archive.dart';
import 'org.dart';
import 'store.dart';

/// How one share is doing. A word this app does not know is skipped with its file.
enum ShareState { sending, sent, failed, refused }

/// One thing shared to a chat, as the phone keeps it.
@immutable
class Shared {
  const Shared({
    required this.id,
    required this.sid,
    required this.target,
    required this.created,
    required this.state,
    this.files = 0,
    this.pieces = 0,
    this.have = 0,
    this.error,
  });

  final String id;

  /// The chat it goes to, and its name when it was shared.
  final String sid;
  final String target;
  final DateTime created;
  final ShareState state;
  final int files;
  final int pieces;
  final int have;

  /// Why it did not arrive, in one of the words of FORMATS.md.
  final String? error;

  /// How much of it the box has, from 0 to 1.
  double get part => pieces <= 0 ? 0 : (have / pieces).clamp(0, 1).toDouble();

  /// Null for a file this app cannot read: another version, half of one, or nothing to show yet.
  static Shared? parse(String text) {
    try {
      final j = jsonDecode(text);
      if (j is! Map || j['v'] != 1) return null;
      final state = ShareState.values.asNameMap()[j['state']];
      if (state == null) return null;
      return Shared(
        id: j['id'] as String,
        sid: j['sid'] as String,
        target: j['target'] as String? ?? '',
        created: DateTime.fromMillisecondsSinceEpoch(
          (j['created'] as num).toInt() * 1000,
        ),
        state: state,
        files: (j['files'] as num?)?.toInt() ?? 0,
        pieces: (j['pieces'] as num?)?.toInt() ?? 0,
        have: (j['have'] as num?)?.toInt() ?? 0,
        error: j['error'] as String?,
      );
    } catch (_) {
      return null;
    }
  }

  @override
  bool operator ==(Object other) =>
      other is Shared &&
      other.id == id &&
      other.state == state &&
      other.have == have &&
      other.error == error;

  @override
  int get hashCode => Object.hash(id, state, have, error);
}

/// Whom the sheet offers: the managers in the box's order, then the [chats] worked on last. The
/// rest, the archived ones among them, come after as `more`: the sheet has them for its search
/// and does not list them.
List<Map<String, Object>> shareTargets(
  Org? org,
  Iterable<Session> live, {
  Set<String> archived = const {},
  int chats = 12,
}) {
  final out = <Map<String, Object>>[];
  final seen = <String>{};
  void add(String sid, String name, String kind, {bool more = false}) {
    if (name.isEmpty || !seen.add(sid)) return;
    out.add({'sid': sid, 'name': name, 'kind': kind, if (more) 'more': true});
  }

  for (final p in org?.people ?? const <Manager>[]) {
    final seats = p.seats.where((s) => s.sid != null);
    // a pair takes its messages at one seat; a fight has no single one, so its first
    final seat =
        seats.where((s) => s.key == p.to).firstOrNull ?? seats.firstOrNull;
    if (seat != null) add(seat.sid!, p.title, 'manager');
  }
  final own = {
    for (final p in org?.people ?? const <Manager>[])
      for (final s in p.seats) ?s.sid,
  };
  final rest =
      live.where((s) => s.agent != Agent.shell && !own.contains(s.id)).toList()
        ..sort((a, b) => b.rev.compareTo(a.rev));
  final listed = rest
      .where((s) => !archived.contains(s.id))
      .take(chats)
      .toList();
  for (final s in listed) {
    add(s.id, s.title, 'chat');
  }
  // those listed are in `seen` and not added twice
  for (final s in rest) {
    add(s.id, s.title, 'chat', more: true);
  }
  return out;
}

/// The address the sheet sends to: `https` where the link is `wss`, and the box alone, as the app
/// also takes an address with the link's path in it.
String shareBase(String host) {
  final u = linkUrl(host);
  return '${u.scheme == 'ws' ? 'http' : 'https'}://${u.authority}';
}

/// The one of the app. Without the App Group (or on a phone whose build has no sheet) it does
/// nothing and [here] stays false.
class ShareIn extends ChangeNotifier {
  ShareIn({@visibleForTesting MethodChannel? channel})
    : _channel = channel ?? const MethodChannel('femme/share');

  final MethodChannel _channel;
  Future<String?>? _folder;
  Future<void> _last = Future.value();
  String? _written;
  List<Shared> _rows = const [];
  Timer? _tick;
  Timer? _later;
  bool _isHere = false;
  bool _isGone = false;

  /// This build can share.
  bool get here => _isHere;

  /// Newest first.
  List<Shared> get rows => _rows;

  Future<String?> folder() => _folder ??= () async {
    try {
      final path = await _channel.invokeMethod<String>('folder');
      _isHere = path != null;
      return path;
    } on MissingPluginException {
      return null;
    } on PlatformException {
      // asked again next time
      _folder = null;
      return null;
    }
  }();

  /// Tells the sheet whom to offer; writes only when that changed. One write at a time.
  Future<void> offer(String base, List<Map<String, Object>> targets) => _last =
      _last.then((_) => _offer(base, targets)).catchError((Object _) {});

  Future<void> _offer(String base, List<Map<String, Object>> targets) async {
    final same = jsonEncode([base, targets]);
    if (same == _written) return;
    final dir = await folder();
    if (dir == null) return;
    final to = File('$dir/targets.json');
    final tmp = File('${to.path}.tmp');
    await tmp.writeAsString(
      jsonEncode({
        'v': 1,
        'at': DateTime.now().millisecondsSinceEpoch ~/ 1000,
        'base': base,
        'targets': targets,
      }),
      flush: true,
    );
    await tmp.rename(to.path);
    _written = same;
  }

  /// Unpaired, or another box: whom it offered and what still waits is gone.
  Future<void> reset() => _last = _last
      .then((_) async {
        _written = null;
        if (await folder() == null) return;
        await _channel.invokeMethod<void>('reset');
        _show(const []);
      })
      .catchError((Object _) {});

  /// Reads how every share is doing.
  Future<void> look() async {
    final dir = await folder();
    if (dir == null) return;
    final got = <Shared>[];
    try {
      await for (final e in Directory('$dir/out').list(followLinks: false)) {
        final name = e.path.split('/').last;
        if (e is! Directory || name.startsWith('.')) continue;
        try {
          final s = Shared.parse(
            await File('${e.path}/status.json').readAsString(),
          );
          if (s != null) got.add(s);
        } on FileSystemException {
          // cleared while it was looked at, or not written yet
        }
      }
    } on FileSystemException {
      // nothing was ever shared
    }
    got.sort((a, b) {
      final c = b.created.compareTo(a.created);
      return c != 0 ? c : b.id.compareTo(a.id);
    });
    _show(got);
  }

  void _show(List<Shared> rows) {
    if (_isGone) return;
    // Nobody tells when one on its way has arrived or failed: it is asked after until then. One
    // that failed may still arrive, when the box's yes was late.
    _later?.cancel();
    final wait = rows.any((s) => s.state == ShareState.sending)
        ? 5
        : rows.any((s) => s.state == ShareState.failed)
        ? 30
        : null;
    _later = _tick == null && wait != null
        ? Timer(Duration(seconds: wait), look)
        : null;
    if (listEquals(rows, _rows)) return;
    _rows = rows;
    notifyListeners();
  }

  /// The list is on screen: it is read every two seconds.
  void watch(bool on) {
    _tick?.cancel();
    _tick = on
        ? Timer.periodic(const Duration(seconds: 2), (_) => look())
        : null;
    // off the page too: what is still on its way is then asked after less often (_show)
    look();
  }

  /// Sends again what the box does not have yet. False: there was nothing left to send.
  Future<bool> retry(String id) async {
    final did = await _channel.invokeMethod<bool>('retry', {'id': id}) ?? false;
    await look();
    return did;
  }

  /// Takes it off the phone; one still on its way is stopped.
  Future<void> forget(String id) async {
    await _channel.invokeMethod<void>('forget', {'id': id});
    await look();
  }

  @override
  void dispose() {
    _isGone = true;
    _tick?.cancel();
    _later?.cancel();
    super.dispose();
  }
}

/// Keeps the sheet's list as the box has it: written a moment after the managers or the chats
/// changed, however often that is while answers are written.
class ShareOffers {
  ShareOffers(this._share, this._store, this._org, this._host) {
    _store.addListener(_changed);
    _org.addListener(_changed);
  }
  final ShareIn _share;
  final Store _store;
  final OrgWatch _org;

  /// The box's address; null while unpaired.
  final String? Function() _host;
  static const pause = Duration(seconds: 3);
  Timer? _soon;

  void _changed() => _soon ??= Timer(pause, () {
    _soon = null;
    final host = _host();
    // the managers are still being read: a list without them would drop them from the sheet
    if (host == null || (_org.org == null && !_org.unknown)) return;
    final targets = shareTargets(
      _org.org,
      _store.live,
      archived: archivedOf(_store, _org.org),
    );
    if (targets.isNotEmpty) _share.offer(shareBase(host), targets).ignore();
  });

  /// Unpaired, or another box.
  void reset() {
    _soon?.cancel();
    _soon = null;
    _share.reset().ignore();
  }

  void dispose() {
    _soon?.cancel();
    _store.removeListener(_changed);
    _org.removeListener(_changed);
  }
}
