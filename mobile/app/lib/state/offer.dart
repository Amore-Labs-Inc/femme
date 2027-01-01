import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';

import '../net/link.dart';
import '../net/rpc.dart';
import 'box.dart';
import 'org.dart';

/// The open offer of one chat, as the box has it ([OrgWatch] holds the question until something
/// changes), so an offer comes and goes here at once, whoever answers it. A box too old to know
/// has none.
class OfferWatch extends ChangeNotifier {
  OfferWatch(this._org, this._link, this.sid) {
    _org.addListener(_follow);
    _follow();
  }

  final OrgWatch _org;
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

  bool _gone = false;

  /// The chat is on the screen, or not: nothing is asked then.
  void visible(bool on) => _org.watch(this, on);

  void _follow() {
    final org = _org.org;
    // not known yet is no word of the box's: what is shown stays
    if (org == null && !_org.unknown) return;
    _hear(org?.offers.where((o) => o.from == sid).firstOrNull);
  }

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
    _org
      ..removeListener(_follow)
      ..watch(this, false);
    super.dispose();
  }
}
