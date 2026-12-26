import '../net/link.dart';
import '../net/rpc.dart';

/// Tells the box which chat is open on this phone (`POST /api/push/here`): it does not ring for a
/// chat the user is writing in. The box forgets it with the connection, which ends when the app
/// goes to the background, so it is said again on each new one. A box too old to know refuses it.
class OnShow {
  OnShow(this._link, this._sid) {
    _last = this;
    _link.state.addListener(_follow);
    _follow();
  }

  final Link _link;
  final String _sid;
  bool _told = false;

  /// The chat opened last: one that closes under it says nothing.
  static OnShow? _last;

  void _follow() {
    final online = _link.isOnline;
    if (online && !_told && identical(_last, this)) _say(_sid);
    _told = online;
  }

  void _say(String? sid) => _link
      .req(
        Req.boardApi(
          'POST',
          '/api/push/here',
          body: '{"sid":${sid == null ? 'null' : '"$sid"'},"front":true}',
        ),
        resend: false,
      )
      .ignore();

  void dispose() {
    _link.state.removeListener(_follow);
    if (!identical(_last, this)) return;
    _last = null;
    if (_link.isOnline) _say(null);
  }
}
