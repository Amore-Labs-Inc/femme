import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/usage.dart';
import 'package:flutter_test/flutter_test.dart';

/// Records what is sent; answers as [answer] says.
class UsageBox implements Requester {
  UsageBox(this.answer);
  final Future<Resp> Function() answer;
  final sent = <Object>[];
  @override
  bool isOnline = true;

  @override
  Future<Resp> req(
    Object req, {
    String? op,
    Duration? timeout,
    bool resend = true,
  }) {
    sent.add(req);
    return answer();
  }
}

void main() {
  test('a use goes to the box as a BoardApi POST /api/usage', () async {
    final box = UsageBox(
      () async => Resp('BoardApi', {'status': 204, 'body': ''}),
    );
    used(box, 'dark mode: on');
    expect(box.sent, [
      {
        'BoardApi': {
          'method': 'POST',
          'path': '/api/usage',
          'body': 'dark mode: on',
        },
      },
    ]);
  });

  test('an older box refusing it, or a throwing link, is dropped', () async {
    final refused = UsageBox(
      () async => throw const FemmeError('BadRequest', 'no such path'),
    );
    used(refused, 'settings');
    final throwing = UsageBox(() => throw StateError('boom'));
    used(throwing, 'settings');
    // Let the refused future complete: an unhandled error would fail the test.
    await Future<void>.delayed(Duration.zero);
    expect(refused.sent, hasLength(1));
  });

  test('offline it sends nothing', () {
    final box = UsageBox(
      () async => Resp('BoardApi', {'status': 204, 'body': ''}),
    )..isOnline = false;
    used(box, 'settings');
    expect(box.sent, isEmpty);
  });
}
