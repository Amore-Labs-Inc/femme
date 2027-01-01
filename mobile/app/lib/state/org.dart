import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';

import '../net/link.dart';
import '../net/models.dart';
import '../net/rpc.dart';
import 'box.dart';

/// How a manager's seat does, as the box says it (`docs/org.md`). A word this app does not know
/// reads as [idle], so a later state breaks nothing.
enum SeatState {
  none,
  asleep,
  idle,
  working,
  waiting,
  paused,
  interrupted,
  crashed,
  failed;

  static SeatState of(Object? word) {
    for (final s in values) {
      if (s.name == word) return s;
    }
    return idle;
  }
}

/// One lead of a manager: a model in a chair, with the chat it talks in (none before its first).
@immutable
class Seat {
  const Seat({
    required this.key,
    required this.name,
    this.look,
    this.color,
    this.model,
    this.effort,
    this.sid,
    this.state = SeatState.idle,
    this.since,
    this.line = '',
  });

  final String key;
  final String name;

  /// The figure's name in the art, as the box says it (`femme-astra`, `desk-neon`: mostly the
  /// person and the seat's key, but the box may name another); the app may not have it.
  final String? look;

  /// The seat's own colour, `0xAARRGGBB`.
  final int? color;

  /// The model its chat runs (the one the seat asks for before it has a chat), and its effort;
  /// empty or absent where that does not apply.
  final String? model;
  final String? effort;
  final String? sid;
  final SeatState state;

  /// Since when [state] holds: the running turn's start, else the last thing in the chat.
  final DateTime? since;

  /// Its newest words or tool call, one line; may be empty.
  final String line;
}

/// Someone the user talks with: an area, and one or two seats.
@immutable
class Manager {
  const Manager({
    required this.id,
    required this.title,
    this.area = '',
    this.top = false,
    this.to,
    this.seats = const [],
  });

  final String id;
  final String title;
  final String area;
  final bool top;

  /// For a pair: the seat a message goes to, or `fight` for both.
  final String? to;
  final List<Seat> seats;
}

/// A manager's offer to move the user to another one, in the chat [from].
typedef MoveOffer = ({String id, String from, String title, String why});

/// How a watched chat does, in the box's words.
enum WatchState {
  out('out of tokens'),
  stopped('stopped'),
  asks('asks'),
  working('working'),
  idle('idle');

  const WatchState(this.word);
  final String word;

  /// Somebody should look at it.
  bool get isTrouble => this == out || this == stopped || this == asks;
}

/// A chat another one keeps an eye on. [name] is ready to show; [state] is null for a word this
/// app does not know; [note] says why, and may be empty. [isWait]: it lasts only as long as a
/// command that runs, and nobody can end it here.
typedef ChatWatch = ({
  String id,
  String chat,
  String name,
  WatchState? state,
  String note,
  bool isWait,
});

/// The answer to `GET /api/org/small`.
@immutable
class Org {
  const Org({
    required this.rev,
    required this.people,
    this.filed = const {},
    this.archive = const {},
    this.offers = const [],
    this.watches = const {},
  });

  final int rev;

  /// In the box's order: the house's floors, from the top.
  final List<Manager> people;

  /// Every open chat that belongs to someone (seats too): chat id to [Manager.id].
  final Map<String, String> filed;

  /// The open chats nobody has talked to for a while and in which nothing waits or runs: listed
  /// under `Archive`, and as open as any other. Which ones is the box's to say, never worked out
  /// here; empty from a box too old to say.
  final Set<String> archive;

  /// The open offers, of every chat.
  final List<MoveOffer> offers;

  /// What each chat watches, by the watching chat's id; in the box's order.
  final Map<String, List<ChatWatch>> watches;

  Manager? person(String id) => people.where((p) => p.id == id).firstOrNull;

  /// Whose [sid] is; null for a chat that is nobody's.
  Manager? ownerOf(String sid) {
    final id = filed[sid];
    if (id != null) return person(id);
    for (final p in people) {
      if (p.seats.any((s) => s.sid == sid)) return p;
    }
    return null;
  }

  /// [p]'s open chats other than its seats' own, as [live] orders them.
  List<Session> linked(Manager p, Iterable<Session> live) {
    final own = {for (final s in p.seats) ?s.sid};
    return [
      for (final s in live)
        if (filed[s.id] == p.id && !own.contains(s.id)) s,
    ];
  }

  /// The open chats that belong to nobody.
  List<Session> nobodys(Iterable<Session> live) => [
    for (final s in live)
      if (ownerOf(s.id) == null) s,
  ];
}

int? _color(Object? hex) {
  if (hex is! String) return null;
  final h = hex.startsWith('#') ? hex.substring(1) : hex;
  if (h.length != 6) return null;
  final v = int.tryParse(h, radix: 16);
  return v == null ? null : 0xFF000000 | v;
}

Seat? _seat(Object? v) {
  if (v case {'key': final String key}) {
    final since = v['since'];
    return Seat(
      key: key,
      name: v['name'] is String ? v['name'] as String : key,
      look: v['look'] is String ? v['look'] as String : null,
      color: _color(v['color']),
      model: v['model'] is String ? v['model'] as String : null,
      effort: v['effort'] is String && (v['effort'] as String).isNotEmpty
          ? v['effort'] as String
          : null,
      sid: v['sid'] is String ? v['sid'] as String : null,
      state: SeatState.of(v['state']),
      since: since is int && since > 0
          ? DateTime.fromMillisecondsSinceEpoch(since)
          : null,
      line: v['line'] is String ? (v['line'] as String).trim() : '',
    );
  }
  return null;
}

Manager? _person(Object? v) {
  if (v case {'id': final String id}) {
    return Manager(
      id: id,
      title: v['title'] is String ? v['title'] as String : id,
      area: v['area'] is String ? v['area'] as String : '',
      top: v['top'] == true,
      to: v['to'] is String ? v['to'] as String : null,
      seats: [
        if (v['seats'] case final List<dynamic> seats)
          for (final s in seats) ?_seat(s),
      ],
    );
  }
  return null;
}

ChatWatch? _watch(Object? v) {
  if (v case {
    'id': final String id,
    'chat': final String chat,
    'name': final String name,
  }) {
    return (
      id: id,
      chat: chat,
      name: name,
      state: WatchState.values.asNameMap()[v['state']],
      note: v['note'] is String ? (v['note'] as String).trim() : '',
      isWait: v['wait'] == true,
    );
  }
  return null;
}

/// Reads `GET /api/org/small`; null for an answer that is not one. Parts it does not understand
/// are left out, one by one: a strange seat costs that seat, not the house.
Org? parseOrg(String body) {
  Object? v;
  try {
    v = jsonDecode(body);
  } on FormatException {
    return null;
  }
  if (v case {'rev': final int rev, 'people': final List<dynamic> people}) {
    final seen = <String>{};
    return Org(
      rev: rev,
      people: [
        for (final p in people)
          if (_person(p) case final Manager m when seen.add(m.id)) m,
      ],
      filed: {
        if (v['filed'] case final Map<dynamic, dynamic> filed)
          for (final e in filed.entries)
            if (e.key is String && e.value is String)
              e.key as String: e.value as String,
      },
      archive: {
        if (v['archive'] case final List<dynamic> archive)
          for (final sid in archive)
            if (sid is String) sid,
      },
      offers: [
        if (v['offers'] case final List<dynamic> offers)
          for (final o in offers)
            if (o case {
              'id': final String id,
              'from': final String from,
              'title': final String title,
            })
              (id: id, from: from, title: title, why: '${o['why'] ?? ''}'),
      ],
      watches: {
        if (v['watch'] case final Map<dynamic, dynamic> watch)
          for (final e in watch.entries)
            if ((e.key, e.value) case (final String by, final List<dynamic> of))
              by: [for (final w in of) ?_watch(w)],
      },
    );
  }
  return null;
}

/// Where the lists' part of the box's last answer is kept over a restart ([OrgWatch.listed]).
abstract interface class OrgKeeper {
  String? get orgJson;

  /// Null removes it.
  void saveOrg(String? json);
}

/// What a floor of the house says, loudest first: a manager shows the loudest of its seats.
enum FloorState {
  waiting,
  failed,
  crashed,
  working,
  done,
  interrupted,
  paused,
  idle,
  asleep,
  none,
}

/// A manager as the house shows it. [seat] is the one that speaks (null without seats); [sid] the
/// chat a tap on what waits should open, when it is not the seat's own.
typedef Floor = ({
  Manager who,
  FloorState state,
  DateTime? since,
  String line,
  Seat? seat,
  String? sid,
});

FloorState _ofSeat(Seat seat, Session? chat) {
  if (chat != null && chat.needsYou) return FloorState.waiting;
  final said = switch (seat.state) {
    SeatState.waiting => FloorState.waiting,
    SeatState.failed => FloorState.failed,
    SeatState.crashed => FloorState.crashed,
    SeatState.working => FloorState.working,
    SeatState.interrupted => FloorState.interrupted,
    SeatState.paused => FloorState.paused,
    SeatState.idle => FloorState.idle,
    SeatState.asleep => FloorState.asleep,
    SeatState.none => FloorState.none,
  };
  // "Done" is not a seat's state: it is the chat's own mark that it finished and wants a look.
  if (chat != null &&
      chat.attention == Attention.done &&
      said.index > FloorState.done.index) {
    return FloorState.done;
  }
  return said;
}

/// [m]'s floor: the loudest of its seats, and waiting when any chat of its own needs the user.
/// [session] looks a chat up in the phone's own list (which knows "needs you" and "done" first).
Floor floorOf(
  Manager m,
  Org org,
  Session? Function(String sid) session, {
  Iterable<Session> live = const [],
}) {
  Seat? loud;
  var state = FloorState.none;
  for (final seat in m.seats) {
    final s = _ofSeat(seat, seat.sid == null ? null : session(seat.sid!));
    if (loud == null || s.index < state.index) {
      loud = seat;
      state = s;
    }
  }
  if (state != FloorState.waiting) {
    final asks = org.linked(m, live).where((s) => s.needsYou).firstOrNull;
    if (asks != null) {
      return (
        who: m,
        state: FloorState.waiting,
        since: null,
        line: asks.title,
        seat: loud,
        sid: asks.id,
      );
    }
  }
  return (
    who: m,
    state: state,
    since: loud?.since,
    line: loud?.line ?? '',
    seat: loud,
    sid: loud?.sid,
  );
}

/// The seat of [m] a message goes to: the one its switch names, else its first.
Seat? seatFor(Manager m) =>
    m.seats.where((s) => s.key == m.to).firstOrNull ?? m.seats.firstOrNull;

/// The chat a message to [m] goes to. A manager nobody has talked to yet has none: the box is
/// asked to start its chats (`POST /api/org/open`). Throws a [FemmeError] when the box cannot;
/// null when [m] has no seat at all.
Future<String?> chatOf(Link link, Manager m) async {
  final seat = seatFor(m);
  if (seat == null) return null;
  if (seat.sid != null) return seat.sid;
  final body = await boardCall(
    // a chat may have to be started first
    (r) => link.req(r, timeout: const Duration(minutes: 2)),
    'POST',
    '/api/org/open',
    body: {'person': m.id},
  );
  Object? v;
  try {
    v = jsonDecode(body);
  } on FormatException {
    v = null;
  }
  if (v case {'sids': final List<dynamic> sids}) {
    final at = m.seats.indexOf(seat);
    if (at < sids.length && sids[at] is String) return sids[at] as String;
  }
  throw const FemmeError('Org', 'the box did not open a chat');
}

/// The managers and whose each chat is, as the box has them. ONE question for the whole app: the
/// box holds it until something changes, and it is asked only while something on screen wants it
/// ([watch]) and the link is up, so a phone in a pocket asks nothing.
class OrgWatch extends ChangeNotifier {
  OrgWatch(this._link, {this._keeper}) {
    _link.state.addListener(_follow);
  }

  final Link _link;
  final OrgKeeper? _keeper;

  /// The newest answer; null before the first, and on a box that has none.
  Org? org;

  Org? _last;

  /// What the lists of chats go by: [org], and until the first answer what the last one said the
  /// last time: whose each chat is and which are archived, so that the lists do not stand open and
  /// then close. It has no seats: nobody is talked to by it.
  Org? get listed {
    if (org != null || _unknown) return org;
    return _last ??= switch (_keeper?.orgJson) {
      final json? => parseOrg(json),
      null => null,
    };
  }

  void _keep(Org? o) {
    _last = null;
    final json = o == null
        ? null
        : jsonEncode({
            'rev': 0,
            'people': [
              for (final p in o.people) {'id': p.id, 'title': p.title},
            ],
            'filed': o.filed,
            'archive': [...o.archive],
          });
    if (_keeper != null && json != _keeper.orgJson) _keeper.saveOrg(json);
  }

  /// The box is too old to know managers: the app shows its flat lists.
  bool get unknown => _unknown;

  /// How long the box may hold a question, in seconds.
  static const hold = 25;

  final _wanted = <Object>{};
  bool _unknown = false;
  bool _gone = false;
  bool _asking = false;
  bool _wasOnline = false;

  /// Tells one run of questions from the next: the answer to an old one is dropped.
  int _run = 0;

  /// [who] (a screen's state) shows the org, or no longer does.
  void watch(Object who, bool on) {
    if (on ? _wanted.add(who) : _wanted.remove(who)) _follow();
  }

  /// Another box, or none: what was known is not true any more.
  void reset() {
    _unknown = false;
    _run++;
    _asking = false;
    // read anew: it is the keeper's to know whose box it was
    _last = null;
    if (org != null) {
      org = null;
      notifyListeners();
    }
    _follow();
  }

  void _follow() {
    if (_gone) return;
    final online = _link.isOnline;
    // A box that was too old may have been updated while the link was down.
    if (online && !_wasOnline) _unknown = false;
    _wasOnline = online;
    final ask = _wanted.isNotEmpty && online && !_unknown;
    if (ask == _asking) return;
    _asking = ask;
    _run++;
    if (ask) _ask(_run).ignore();
  }

  Future<void> _ask(int run) async {
    // null: not known, or not sure after a failure. A box whose org never changed is at 0
    var rev = org?.rev;
    var failures = 0;
    // The first question of a run is answered at once: the screen may have been away for long.
    var first = true;
    while (run == _run) {
      final path = first || rev == null
          ? '/api/org/small'
          : '/api/org/small?since=$rev&wait=$hold';
      first = false;
      final asked = DateTime.now();
      try {
        final got = parseOrg(await boardCall(_req, 'GET', path));
        if (run != _run) return;
        if (got == null) {
          failures++;
          rev = null;
        } else {
          failures = 0;
          rev = got.rev;
          org = got;
          _keep(got);
          notifyListeners();
        }
      } on FemmeError catch (e) {
        if (run != _run) return;
        // an older box has no such route (404 and its like), or refuses the path outright ('Bad')
        if (const {'Http404', 'Http405', 'Http501', 'Bad'}.contains(e.code)) {
          _unknown = true;
          _asking = false;
          if (org != null) org = null;
          _keep(null);
          notifyListeners();
          return;
        }
        failures++;
        rev = null;
      } on Exception {
        if (run != _run) return;
        failures++;
        rev = null;
      }
      // Never more than one question a second, and slower after each failure (30 s at most).
      final least = Duration(
        seconds: failures == 0 ? 1 : (1 << failures.clamp(0, 5)).clamp(1, 30),
      );
      final rest = least - DateTime.now().difference(asked);
      if (rest > Duration.zero) await Future<void>.delayed(rest);
    }
  }

  Future<Resp> _req(Object req) => _link.req(
    req,
    timeout: const Duration(seconds: hold + 35),
    resend: false,
    // one that is cut off is no failure to tell of: it is asked again
    track: false,
  );

  @override
  void dispose() {
    _gone = true;
    _run++;
    _link.state.removeListener(_follow);
    super.dispose();
  }
}
