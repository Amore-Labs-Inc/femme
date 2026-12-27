import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';

import '../net/ids.dart';
import '../net/link.dart';
import '../net/models.dart';
import '../net/rpc.dart';
import 'box.dart';
import 'outbox.dart';
import 'prefs.dart';
import 'transcript.dart';

/// The app's copy of the box: sessions, panes, issues, the transcripts of open sessions and the
/// outbox. Fed by a [Link]'s events; screens listen to it.
class Store extends ChangeNotifier {
  /// [keeper] holds the outbox across restarts (default: the loaded [Prefs]); the entries it
  /// held come back at once and are sent on the next connection.
  Store({OutboxKeeper? keeper}) : _keeper = keeper ?? Prefs.current {
    _restoreOutbox();
  }

  final OutboxKeeper? _keeper;
  String? _savedOutbox;

  Requester? _link;
  StreamSubscription<S2C>? _sub;

  /// The daemon database's epoch from the last `Welcome`; null before the first.
  int? epoch;

  /// Highest rev held for the global scope; null until its first `Changes`.
  int? globalRev;

  final sessions = <String, Session>{};

  /// Sessions known to have closed: tombstoned (their last row, or null when it was never held)
  /// or carrying a `closed` row. An open chat reads it to say `session closed`.
  final _closed = <String, Session?>{};
  final issues = <int, Issue>{};

  /// Keyed by [PaneId.key] (`sid:no`).
  final panes = <String, Pane>{};
  final _transcripts = <String, Transcript>{};
  final _outbox = <String, OutboxEntry>{};

  /// Each Claude family's newest model as the box lists it (`opus` → `claude-opus-5-6`); empty
  /// until it answers, and for an older box that has no list.
  Map<String, String> claudeModels = const {};

  /// Connects the store to [link]: its cursors, its Welcome, its events.
  void attach(Link link) {
    attachRequester(link);
    link.cursors = cursors;
    link.onWelcome = onWelcome;
    link.onOnline = onOnline;
    _sub = link.events.listen(apply);
  }

  /// Uses [r] for requests (tests pass a fake).
  void attachRequester(Requester r) => _link = r;

  @override
  void dispose() {
    _sub?.cancel();
    for (final t in _retries.values) {
      t.cancel();
    }
    super.dispose();
  }

  // ---- resume ----

  /// What `Hello` carries: every scope held, from where it is held. Scopes not held yet are
  /// subscribed explicitly in [onOnline].
  Cursors cursors() => Cursors(
    epoch: epoch ?? 0,
    globalRev: globalRev,
    sessions: {
      for (final e in _transcripts.entries)
        if (e.value.refs > 0 && e.value.rev != null) e.key: e.value.rev!,
    },
  );

  /// How often the link has come up (counted at each `Welcome`, before any of its events).
  int connects = 0;

  /// Whether rows of [sid] have come on the connection that is up now: what the phone holds of
  /// the chat is then no older than this connection.
  bool fresh(String sid) => _transcripts[sid]?.fresh ?? false;

  /// A new epoch means the daemon's database is not the one the cursors came from: forget it all.
  void onWelcome(int newEpoch) {
    connects++;
    for (final t in _transcripts.values) {
      t.fresh = false;
    }
    if (epoch != null && epoch != newEpoch) {
      sessions.clear();
      _closed.clear();
      issues.clear();
      panes.clear();
      globalRev = null;
      for (final t in _transcripts.values) {
        t.clear();
      }
      notifyListeners();
    }
    epoch = newEpoch;
  }

  /// Subscribes what the `Hello` cursors did not resume, and resends failed outbox entries.
  void onOnline() {
    if (globalRev == null) _subscribe(Scope.global, null);
    for (final e in _transcripts.entries) {
      if (e.value.refs > 0 && e.value.rev == null) {
        _subscribe(Scope.session(e.key), null);
      }
    }
    for (final o in _outbox.values) {
      if ((o.state == OutboxState.failed && o.retryable) || o.unsent) {
        retry(o.op).ignore();
      }
    }
    _readModels();
  }

  /// Reads [claudeModels] from the box (`GET /api/models`). An older box refuses: what is held
  /// stays, and the labels come from the built-in table.
  Future<void> _readModels() async {
    final link = _link;
    if (link == null || !link.isOnline) return;
    try {
      // `track: false`: an older box's refusal must not show as the link's last failed request.
      final body = await boardCall(
        (r) => link is Link
            ? link.req(r, resend: false, track: false)
            : link.req(r, resend: false),
        'GET',
        '/api/models',
      );
      final v = jsonDecode(body);
      final c = v is Map ? v['claude'] : null;
      if (c is! Map) return;
      claudeModels = {
        for (final e in c.entries)
          if (e.key is String && e.value is String)
            e.key as String: e.value as String,
      };
      notifyListeners();
    } catch (_) {
      // no list: the built-in table
    }
  }

  void _subscribe(Scope scope, int? after) {
    final link = _link;
    if (link == null || !link.isOnline) return;
    final sent = link.req(Req.subscribe(scope, after: after), resend: false);
    final sid = scope.sid;
    if (sid == null) {
      sent.ignore();
      return;
    }
    sent.then<void>(
      (_) {},
      onError: (Object e) {
        // A lost link resubscribes on the next connection ([cursors], [onOnline]).
        if (e is! LinkLost) _retryLater(sid);
      },
    );
  }

  /// How long a refused session subscribe waits before it is tried again (the desktop's
  /// `RETRY`, `desktop/src/transcript/live.rs`).
  Duration subscribeRetry = const Duration(seconds: 3);
  final _retries = <String, Timer>{};

  /// The box refused to subscribe [sid]: ask again while the chat stays open.
  void _retryLater(String sid) {
    _retries[sid]?.cancel();
    _retries[sid] = Timer(subscribeRetry, () {
      _retries.remove(sid);
      final t = _transcripts[sid];
      if (t == null || t.refs == 0 || isClosed(sid)) return;
      _subscribe(Scope.session(sid), t.rev);
    });
  }

  // ---- events ----

  void apply(S2C msg) {
    switch (msg) {
      case Changes():
        _applyChanges(msg);
      case Delta(:final sid, :final itemId, :final offset, :final text):
        final t = _transcripts[sid];
        if (t != null && t.applyDelta(itemId, offset, text)) notifyListeners();
      default:
        break;
    }
  }

  void _applyChanges(Changes c) {
    final sid = c.scope.sid;
    if (sid == null) {
      if (c.reset) {
        sessions.clear();
        panes.clear();
        issues.clear();
      }
      for (final r in c.rows) {
        _applyGlobal(r);
      }
      globalRev = c.reset ? c.rev : _max(globalRev, c.rev);
    } else {
      final t = _transcripts.putIfAbsent(sid, Transcript.new);
      if (c.reset) t.clear();
      t.fresh = true;
      for (final r in c.rows) {
        switch (r) {
          case ItemRow(:final item):
            t.put(item);
            _reconcile(item);
          case Tombstone(entity: Entity.item, :final id):
            t.remove(id.substring(id.indexOf('/') + 1));
          default:
            break;
        }
      }
      t.rev = c.reset ? c.rev : _max(t.rev, c.rev);
    }
    notifyListeners();
  }

  void _applyGlobal(Row r) {
    switch (r) {
      case SessionRow(:final session):
        final old = sessions[session.id];
        if (old == null || old.rev <= session.rev) {
          sessions[session.id] = session;
          if (_ended(session)) {
            _closed[session.id] = session;
          } else {
            _closed.remove(session.id);
          }
        }
      case PaneRow(:final pane):
        final old = panes[pane.id.key];
        if (old == null || old.rev <= pane.rev) panes[pane.id.key] = pane;
      case IssueRow(:final issue):
        final old = issues[issue.id];
        if (old == null || old.rev <= issue.rev) issues[issue.id] = issue;
      case Tombstone(:final entity, :final id):
        switch (entity) {
          case Entity.session:
            _closed[id] = sessions.remove(id) ?? _closed[id];
            // An open chat keeps what it shows: an ended transcript can still be read.
            if (!isSubscribed(id)) _transcripts[id]?.clear();
            panes.removeWhere((_, p) => p.id.sid == id);
          case Entity.pane:
            panes.remove(id);
          case Entity.issue:
            issues.remove(int.tryParse(id));
          case Entity.item:
            break;
        }
      default:
        break;
    }
  }

  static bool _ended(Session s) =>
      s.closed != null || s.status == SessionStatus.closed;

  /// The session's row: the live one, else the last one held before it closed.
  Session? session(String sid) => sessions[sid] ?? _closed[sid];

  /// Whether [sid] is known to have closed (closed row or tombstone), as opposed to not known yet.
  bool isClosed(String sid) => _closed.containsKey(sid);

  static int _max(int? a, int b) => a == null || b > a ? b : a;

  // ---- transcripts ----

  /// Opens a session's transcript (counted: every [subscribe] needs one [unsubscribe]).
  void subscribe(String sid) {
    final t = _transcripts.putIfAbsent(sid, Transcript.new);
    if (t.refs++ == 0) _subscribe(Scope.session(sid), t.rev);
  }

  void unsubscribe(String sid) {
    final t = _transcripts[sid];
    if (t == null || t.refs == 0) return;
    if (--t.refs == 0) {
      _retries.remove(sid)?.cancel();
      final link = _link;
      if (link != null && link.isOnline) {
        link.req(Req.unsubscribe(Scope.session(sid)), resend: false).ignore();
      }
    }
  }

  bool isSubscribed(String sid) => (_transcripts[sid]?.refs ?? 0) > 0;

  /// Whether [sid]'s transcript has arrived: the box answers a subscribe with a first message,
  /// an empty one for an empty chat, so before it what [items] holds says nothing.
  bool transcriptKnown(String sid) => _transcripts[sid]?.rev != null;

  /// The session's items by seq, then its outbox entries as `Pending` user messages.
  List<Item> items(String sid) {
    _sweepOutbox();
    final t = _transcripts[sid];
    final real = t?.sorted ?? const <Item>[];
    final local = _outbox.values.where((o) => o.sid == sid).toList()
      ..sort((a, b) => a.ts.compareTo(b.ts));
    if (local.isEmpty) return real;
    final after = (t?.newestSeq ?? 0) + 1;
    return [...real, for (final o in local) o.asItem(after)];
  }

  /// The text to show for an item: its streaming text while it streams.
  String textOf(Item item) => _transcripts[item.sid]?.textOf(item) ?? item.text;

  bool streaming(Item item) =>
      _transcripts[item.sid]?.streaming(item.itemId) ?? false;

  /// More history exists (or might) before the oldest item held.
  bool hasOlder(String sid) {
    final t = _transcripts[sid];
    return t == null || t.olderUnknown || t.nextBefore != null;
  }

  /// Loads one page of history before the oldest item held. Returns how many items it added.
  Future<int> loadOlder(String sid, {int limit = 60}) async {
    final t = _transcripts.putIfAbsent(sid, Transcript.new);
    final before = t.olderUnknown ? t.oldestSeq : t.nextBefore;
    final link = _link;
    if (before == null || t.loadingOlder || link == null) return 0;
    t.loadingOlder = true;
    try {
      final page = (await link.req(
        Req.transcriptPage(sid, before, limit: limit),
      )).page;
      var added = 0;
      for (final i in page.items) {
        if (t.byId[i.itemId] == null && t.put(i)) added++;
      }
      t.nextBefore = page.nextBefore;
      t.olderUnknown = false;
      if (added > 0) notifyListeners();
      return added;
    } finally {
      t.loadingOlder = false;
    }
  }

  // ---- outbox ----

  List<OutboxEntry> get outbox => _outbox.values.toList();

  /// Sends a prompt. The bubble shows at once (as a local `Pending` item) and stays until the
  /// box's `UserMessage` row with the same op arrives. Throws what the request threw; the entry
  /// then shows as failed until [retry] or [discard].
  Future<void> send(
    String sid,
    String text, {
    PromptHow how = PromptHow.queue,
    List<Attachment> attachments = const [],
  }) {
    final o = OutboxEntry(
      op: Ulid.next(),
      sid: sid,
      text: text,
      how: how,
      attachments: attachments,
      ts: DateTime.now().millisecondsSinceEpoch,
    );
    _outbox[o.op] = o;
    notifyListeners();
    return _deliver(o);
  }

  /// Sends a failed entry again under the same op (the box dedups it).
  Future<void> retry(String op) {
    final o = _outbox[op];
    if (o == null) return Future.value();
    o.state = OutboxState.sending;
    o.error = null;
    notifyListeners();
    return _deliver(o);
  }

  void discard(String op) {
    if (_outbox.remove(op) != null) notifyListeners();
  }

  Future<void> _deliver(OutboxEntry o) async {
    o.unsent = false;
    final link = _link;
    if (link == null) {
      _failed(o, 'not connected');
      throw const LinkLost('not connected');
    }
    try {
      await link.req(o.request, op: o.op, timeout: const Duration(minutes: 2));
      if (_outbox[o.op] == o) {
        // A `/command` leaves no UserMessage behind (the daemon stores none), so nothing would
        // ever reconcile its bubble: it goes with the answer.
        if (o.text.trimLeft().startsWith('/')) {
          _outbox.remove(o.op);
        } else {
          o.state = OutboxState.accepted;
        }
        notifyListeners();
      }
    } catch (e) {
      o.retryable = e is TimeoutException || e is LinkLost;
      _failed(o, e.toString());
      rethrow;
    }
  }

  /// An accepted entry the box never echoed (a message to a session that was closed meanwhile)
  /// is not shown forever: ten minutes, as the desktop does.
  void _sweepOutbox() {
    final cutoff = DateTime.now().millisecondsSinceEpoch - 10 * 60 * 1000;
    _outbox.removeWhere(
      (_, o) => o.state == OutboxState.accepted && o.ts < cutoff,
    );
  }

  /// Every change goes through here, so the outbox on disk follows it: the entries still on
  /// their way or failed (an accepted one has reached the box and needs no resend).
  @override
  void notifyListeners() {
    _saveOutbox();
    super.notifyListeners();
  }

  void _saveOutbox() {
    final keeper = _keeper;
    if (keeper == null) return;
    final keep = [
      for (final o in _outbox.values)
        if (o.state != OutboxState.accepted) o.toJson(),
    ];
    final json = keep.isEmpty ? null : jsonEncode(keep);
    if (json == _savedOutbox) return;
    _savedOutbox = json;
    keeper.saveOutbox(json);
  }

  void _restoreOutbox() {
    final json = _savedOutbox = _keeper?.outboxJson;
    if (json == null) return;
    try {
      for (final j in jsonDecode(json) as List) {
        final o = OutboxEntry.fromJson(j);
        if (o != null) _outbox[o.op] = o;
      }
    } catch (_) {
      // A bad write is dropped, not crashed on.
    }
  }

  void _failed(OutboxEntry o, String why) {
    if (_outbox[o.op] != o) return;
    o.state = OutboxState.failed;
    o.error = why;
    notifyListeners();
  }

  /// The box's row of a message we sent replaces our local one.
  void _reconcile(Item item) {
    if (item.kind != ItemKind.userMessage) return;
    final op = item.op;
    if (op != null) _outbox.remove(op);
  }

  // ---- derived lists ----

  /// Sessions waiting on the user, most recently changed first.
  List<Session> get needsYou => _sorted((s) => s.needsYou);

  /// Sessions that finished and want a look.
  List<Session> get done =>
      _sorted((s) => !s.needsYou && s.attention == Attention.done);

  List<Session> get working => _sorted(
    (s) =>
        !s.needsYou &&
        s.attention != Attention.done &&
        (s.status == SessionStatus.working ||
            s.status == SessionStatus.starting),
  );

  /// Everything else still open (idle, paused, interrupted, crashed, failed).
  List<Session> get idle => _sorted(
    (s) =>
        !s.needsYou &&
        s.attention != Attention.done &&
        s.status != SessionStatus.working &&
        s.status != SessionStatus.starting &&
        s.status != SessionStatus.closed,
  );

  /// The sessions the lists show: live ones, as the desktop's sidebar (a closed row stays until
  /// retention tombstones it).
  Iterable<Session> get live => sessions.values.where((s) => !_ended(s));

  List<Session> _sorted(bool Function(Session) where) =>
      live.where(where).toList()..sort((a, b) => b.rev.compareTo(a.rev));
}
