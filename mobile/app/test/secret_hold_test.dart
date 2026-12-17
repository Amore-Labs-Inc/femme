import 'package:femme_mobile/state/secret_hold.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  testWidgets('a revealed value is dropped after 30 seconds', (t) async {
    final hold = SecretHold();
    var changes = 0;
    hold.addListener(() => changes++);
    expect(hold.holding, isFalse);

    hold.show('DATABASE_URL', 's3cret');
    expect(hold.valueOf('DATABASE_URL'), 's3cret');
    expect(hold.valueOf('OTHER'), isNull);
    expect(hold.secondsLeft, 30);

    await t.pump(const Duration(seconds: 10));
    expect(hold.secondsLeft, 20);
    expect(hold.valueOf('DATABASE_URL'), 's3cret');

    await t.pump(const Duration(seconds: 19));
    expect(hold.secondsLeft, 1);
    expect(hold.holding, isTrue);

    await t.pump(const Duration(seconds: 1));
    expect(hold.holding, isFalse);
    expect(hold.valueOf('DATABASE_URL'), isNull);
    expect(hold.name, isNull);
    expect(hold.secondsLeft, 0);
    expect(changes, greaterThan(2));

    // nothing left ticking
    final before = changes;
    await t.pump(const Duration(seconds: 60));
    expect(changes, before);
    hold.dispose();
  });

  testWidgets('showing another secret drops the first and starts 30 s again', (
    t,
  ) async {
    final hold = SecretHold();
    hold.show('A', 'one');
    await t.pump(const Duration(seconds: 25));
    hold.show('B', 'two');
    expect(hold.valueOf('A'), isNull);
    expect(hold.valueOf('B'), 'two');
    expect(hold.secondsLeft, 30);
    await t.pump(const Duration(seconds: 29));
    expect(hold.valueOf('B'), 'two');
    await t.pump(const Duration(seconds: 1));
    expect(hold.holding, isFalse);
    hold.dispose();
  });

  testWidgets('drop forgets at once; the value is in no description', (
    t,
  ) async {
    final hold = SecretHold();
    hold.show('A', 's3cret');
    expect('$hold', isNot(contains('s3cret')));
    hold.drop();
    expect(hold.holding, isFalse);
    expect(hold.valueOf('A'), isNull);
    await t.pump(const Duration(seconds: 31));
    expect(hold.holding, isFalse);

    hold.show('A', 's3cret');
    hold.dispose();
    expect(hold.valueOf('A'), isNull);
    await t.pump(const Duration(seconds: 31));
  });
}
