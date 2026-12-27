import 'package:femme_mobile/ui/chat/markdown.dart';
import 'package:femme_mobile/ui/theme.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';

Widget _app(Widget child) => CupertinoApp(
  theme: femmeTheme(Brightness.light),
  home: CupertinoPageScaffold(child: SingleChildScrollView(child: child)),
);

bool _shows(String s) =>
    find.textContaining(s, findRichText: true).evaluate().isNotEmpty;

void main() {
  testWidgets('a list number has room that grows with the text', (t) async {
    double room() => t
        .getSize(
          find
              .ancestor(of: find.text('2.'), matching: find.byType(SizedBox))
              .first,
        )
        .width;
    addTearDown(t.platformDispatcher.clearAllTestValues);
    await t.pumpWidget(_app(const Md('1. one\n2. two\n3. three')));
    final plain = room();
    await t.pumpWidget(const SizedBox());

    // at a fixed 24 pt a large `2.` broke into `2` and `.` on two lines
    t.platformDispatcher.textScaleFactorTestValue = 2.0;
    await t.pumpWidget(_app(const Md('1. one\n2. two\n3. three')));
    // twice the number's own room; the small gap beside it stays as it is
    expect(room(), greaterThan(plain * 1.8));
    expect(room(), greaterThanOrEqualTo(16 * 2 * 1.5));
    await t.pumpWidget(const SizedBox());
  });

  test('an open fence is closed at the end, a closed one is left alone', () {
    expect(
      closeOpen('see\n\n```rust\nfn main'),
      'see\n\n```rust\nfn main\n```',
    );
    expect(closeOpen('```\na\n'), '```\na\n```');
    expect(closeOpen('~~~~\na\n~~~'), '~~~~\na\n~~~\n~~~~');
    const done = 'x\n\n```py\nprint(1)\n```\n\nafter';
    expect(closeOpen(done), done);
    // a backtick in a backtick info string is not a fence
    expect(closeOpen('``` a`b'), '``` a`b');
  });

  test(
    'a lone ** in the last paragraph is literal, pairs and code are kept',
    () {
      expect(closeOpen('half **bold'), r'half \*\*bold');
      expect(closeOpen('**a** and **b'), r'**a** and \*\*b');
      expect(closeOpen('**a** done'), '**a** done');
      expect(closeOpen('`**` in code'), '`**` in code');
      // an earlier paragraph is not touched
      expect(closeOpen('one **x\n\ntwo'), 'one **x\n\ntwo');
      // inside an open fence nothing is escaped, the fence is closed
      expect(closeOpen('```\n**'), '```\n**\n```');
    },
  );

  testWidgets('a fenced block shows its language; one without shows none', (
    tester,
  ) async {
    await tester.pumpWidget(
      _app(const Md('```rust\nfn main() {}\n```\n\n```\nplain\n```')),
    );
    expect(find.text('rust'), findsOneWidget);
    expect(find.text('fn main() {}'), findsOneWidget);
    expect(find.text('plain'), findsOneWidget);
  });

  testWidgets('streaming text with an open fence keeps what follows it', (
    tester,
  ) async {
    await tester.pumpWidget(
      _app(const Md('before\n\n```sh\nls -la\nmore', streaming: true)),
    );
    expect(_shows('before'), isTrue);
    expect(find.text('sh'), findsOneWidget);
    expect(find.text('ls -la\nmore'), findsOneWidget);
    await tester.pumpWidget(_app(const Md('the **fix is', streaming: true)));
    expect(_shows('the **fix is'), isTrue);
  });
}
