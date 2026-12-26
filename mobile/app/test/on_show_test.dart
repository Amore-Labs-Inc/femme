import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/on_show.dart';
import 'package:flutter_test/flutter_test.dart';

class _Box extends Link {
  _Box() : super(clientInstance: 1);
  final said = <Object?>[];
  bool on = true;

  @override
  bool get isOnline => on;

  void turn(bool online) {
    on = online;
    state.value = LinkState(online ? LinkPhase.online : LinkPhase.offline);
  }

  @override
  Future<Resp> req(
    Object req, {
    String? op,
    Duration? timeout,
    bool resend = true,
    bool track = true,
  }) async {
    said.add(((req as Map)['BoardApi'] as Map)['body']);
    return const Resp('BoardApi', {'status': 200, 'body': '{}'});
  }
}

const _a = '{"sid":"a","front":true}', _b = '{"sid":"b","front":true}';
const _none = '{"sid":null,"front":true}';

void main() {
  test('the box hears which chat is open, on each new connection', () {
    final box = _Box()..turn(true);
    final chat = OnShow(box, 'a');
    expect(box.said, [_a]);
    box.turn(false);
    box.turn(true);
    expect(box.said, [_a, _a]);
    chat.dispose();
    expect(box.said, [_a, _a, _none]);
    box.turn(false);
    box.turn(true);
    expect(box.said.length, 3, reason: 'a closed chat says nothing');
  });

  test('a chat that closes under another one does not take it away', () {
    final box = _Box()..turn(true);
    final a = OnShow(box, 'a');
    final b = OnShow(box, 'b');
    a.dispose();
    expect(box.said, [_a, _b]);
    b.dispose();
    expect(box.said.last, _none);
  });
}
