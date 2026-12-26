import 'package:femme_mobile/net/models.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/ui/chat/composer.dart';
import 'package:flutter_test/flutter_test.dart';

import 'chat_items.dart';
import 'fixtures.dart';

void main() {
  test('stop takes the prompt back until a reply row shows', () {
    final prompt = it('u1', ItemKind.userMessage, status: ItemStatus.pending);
    final read = it('e1', ItemKind.event);
    expect(takesBack([]), isFalse);
    expect(takesBack([prompt, read]), isTrue);
    expect(
      takesBack([prompt, read, it('a1', ItemKind.assistantMessage)]),
      isFalse,
    );
    expect(takesBack([prompt, call('t1', 'Bash', {})]), isFalse);
    // a subagent's rows are not the main thread's reply
    expect(
      takesBack([prompt, it('s1', ItemKind.assistantMessage, parent: 't0')]),
      isTrue,
    );
    expect(
      takesBack([it('u2', ItemKind.userMessage, status: ItemStatus.failed)]),
      isFalse,
    );
  });

  test('stop takes back a prompt that started its turn', () {
    final end = it('e0', ItemKind.turnEnd);
    final prompt = it('u1', ItemKind.userMessage);
    final start = it('s1', ItemKind.turnStart);
    expect(takesBack([prompt, start]), isTrue);
    expect(
      takesBack([it('a0', ItemKind.assistantMessage), end, prompt, start]),
      isTrue,
    );
    // the turn's start may be written before the prompt, and notes do not count
    expect(takesBack([end, it('n1', ItemKind.event), start, prompt]), isTrue);
  });

  test('stop interrupts when a message waits behind running work', () {
    final prompt = it('u1', ItemKind.userMessage);
    final start = it('s1', ItemKind.turnStart);
    final waits = it('u2', ItemKind.userMessage, status: ItemStatus.pending);
    expect(takesBack([prompt, start, call('t1', 'Bash', {}), waits]), isFalse);
    // sent before anything of the reply showed: the turn was running all the same
    expect(takesBack([prompt, start, waits]), isFalse);
    expect(
      takesBack([prompt, start, it('a1', ItemKind.assistantMessage), waits]),
      isFalse,
    );
  });

  test('stop interrupts when a message sent into a turn was read', () {
    final prompt = it('u1', ItemKind.userMessage);
    final start = it('s1', ItemKind.turnStart);
    final read = it('u2', ItemKind.userMessage);
    expect(
      takesBack([prompt, start, it('a1', ItemKind.assistantMessage), read]),
      isFalse,
    );
    expect(
      takesBack([
        prompt,
        start,
        call('t1', 'Bash', {}),
        result('t1', 'ok'),
        read,
        it('n1', ItemKind.event),
      ]),
      isFalse,
    );
  });

  test('TakeBack and its answer on the wire', () {
    expect(Req.takeBack(sid), {
      'TakeBack': {'sid': sid},
    });
    final back = Resp.fromJson({
      'TakenBack': {'text': 'fix it'},
    });
    expect(back.takenBack, 'fix it');
    expect(Resp.fromJson('Ok').takenBack, isNull);
  });
}
