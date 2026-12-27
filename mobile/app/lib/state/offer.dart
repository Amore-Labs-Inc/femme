import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';

import '../net/link.dart';
import '../net/rpc.dart';
import 'box.dart';

/// A manager's offer to move the user to another one, in the chat [from].
typedef MoveOffer = ({String id, String from, String title, String why});

/// The answer to `GET /api/org/small`: its revision and the open offers.
({int rev, List<MoveOffer> offers}) parseOffers(String body) {
  Object? v;
  try {
    v = jsonDecode(body);
  } on FormatException {
    v = null;
  }
  if (v case {'rev': final int rev, 'offers': final List<dynamic> all}) {
    return (
      rev: rev,
      offers: [
        for (final o in all)
          if (o case {
            'id': final String id,
            'from': final String from,
            'title': final String title,
          })
            (id: id, from: from, title: title, why: '${o['why'] ?? ''}'),
      ],
    );
  }
  return (rev: 0, offers: const []);
}

/// The open offer of one chat, as the box has it: it holds the question until something changes, so
/// an offer comes and goes here at once, whoever answers it. A box too old to know has none.
class OfferWatch extends ChangeNotifier {
  OfferWatch(this._link, this.sid) {
    _link.state.addListener(_follow);
  }

  final Link _link;
  final String sid;

  MoveOffer? offer;

  /// Go or Stay is on its way.
  bool sending = false;

  /// Why the last answer did not work.
  String? error;

  /// The offer as the box had it last. Not what is shown while an answer is on its way: the box
  /// takes an offer away while it is being answered, and gives it back when that failed.
  MoveOffer? _heard;

  bool _on = false;
  bool _unknown = false;
  bool _gone = false;

  /// Tells one run of questions from the next: the answer to an old one is dropped.
  int _run = 0;
  bool _asking = false;

  /// How long the box may hold a question, in seconds.
  static const hold = 25;

  /// The chat is on the screen, or not: nothing is asked then.
  void visible(bool on) {
    _on = on;
    _follow();
  }

  void _follow() {
    // the next connection may be to a newer box
    if (!_link.isOnline) _unknown = false;
    final ask = _on && _link.isOnline && !_unknown && !_gone;
    if (ask == _asking) return;
    _asking = ask;
    _run++;
    if (ask) _ask(_run).ignore();
  }

  Future<void> _ask(int run) async {
    int? rev;
    while (run == _run) {
      var rest = const Duration(seconds: 1);
      try {
        final got = parseOffers(
          await boardCall(
            _req,
            'GET',
            rev == null
                ? '/api/org/small'
                : '/api/org/small?since=$rev&wait=$hold',
          ),
        );
        if (run != _run) return;
        rev = got.rev;
        _hear(got.offers.where((o) => o.from == sid).firstOrNull);
      } on Exception catch (e) {
        if (run != _run) return;
        // no such read, or no org at all: no card. Anything else may pass
        if (e is FemmeError && (e.code == 'Http404' || e.code == 'Bad')) {
          _unknown = true;
          _hear(null);
          return _follow();
        }
        rev = null;
        rest = const Duration(seconds: 5);
      }
      await Future<void>.delayed(rest);
    }
  }

  Future<Resp> _req(Object req) => _link.req(
    req,
    timeout: const Duration(seconds: 60),
    resend: false,
    track: false,
  );

  void _hear(MoveOffer? o) {
    _heard = o;
    if (!sending) _show(o);
  }

  void _show(MoveOffer? o) {
    if (_gone || o == offer) return;
    if (o != null && o.id != _failed) error = null;
    offer = o;
    notifyListeners();
  }

  /// The offer that [error] is about.
  String? _failed;

  /// Answers the offer; the chat the message went to, after a Go that worked.
  Future<String?> answer(bool go) async {
    final o = offer;
    if (o == null || sending) return null;
    sending = true;
    error = _failed = null;
    notifyListeners();
    String? to;
    var there = false, busy = false;
    try {
      final body = await boardCall(
        // a chat may have to be started first
        (r) => _link.req(r, timeout: const Duration(minutes: 2)),
        'POST',
        '/api/org/offer',
        body: {'id': o.id, 'go': go},
      );
      if (jsonDecode(body) case {'sid': final String sid}) to = sid;
    } on FemmeError catch (e) {
      // 404: answered somewhere else
      if (there = e.code != 'Http404') error = e.msg;
      busy = e.code == 'Http409';
    } on Exception {
      there = true;
      error = 'the box did not answer';
    }
    sending = false;
    if (there) {
      // one that another app is answering is no failure of this offer, should it come back
      _failed = busy ? null : o.id;
      // what the box said meanwhile may be older than this; the next word of it decides
      if (_heard != null) offer = _heard;
      if (offer?.id != o.id) error = null;
    } else {
      offer = _heard?.id == o.id ? null : _heard;
    }
    if (!_gone) notifyListeners();
    return to;
  }

  @override
  void dispose() {
    _gone = true;
    _link.state.removeListener(_follow);
    _follow();
    super.dispose();
  }
}
