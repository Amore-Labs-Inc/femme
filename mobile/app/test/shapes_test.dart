import 'package:femme_mobile/ui/home/shapes.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';

Widget _in(double width) => CupertinoApp(
  home: Center(
    child: SizedBox(
      width: width,
      child: Align(
        alignment: Alignment.centerLeft,
        child: Pill(
          'Desk',
          note: 'opus 5.6 · medium',
          chevron: true,
          onPressed: () {},
        ),
      ),
    ),
  ),
);

void main() {
  testWidgets('a pill shows its quiet words whole, or not at all', (t) async {
    final note = find.textContaining('opus 5.6 · medium', findRichText: true);
    await t.pumpWidget(_in(600));
    expect(note, findsOneWidget);
    expect(find.textContaining('Desk', findRichText: true), findsOneWidget);

    // no room for all of it (large text, a small phone): the name alone, not `Desk opu…`
    await t.pumpWidget(_in(160));
    expect(note, findsNothing);
    expect(find.textContaining('opu', findRichText: true), findsNothing);
    final name = find.textContaining('Desk', findRichText: true);
    expect(name, findsOneWidget);
    expect(t.getSize(name).width, lessThanOrEqualTo(160));
  });

  testWidgets('where all of them do not fit, the shorter words before none', (
    t,
  ) async {
    Widget chip(double wide) => CupertinoApp(
      home: Center(
        child: SizedBox(
          width: wide,
          child: Align(
            alignment: Alignment.centerLeft,
            child: Pill(
              'Desk',
              note: 'gemini-4-neon · xhigh',
              shortNote: 'gemini-4-neon',
              chevron: true,
              onPressed: () {},
            ),
          ),
        ),
      ),
    );
    final all = find.textContaining('· xhigh', findRichText: true);
    final model = find.textContaining('gemini-4-neon', findRichText: true);
    await t.pumpWidget(chip(700));
    expect(all, findsOneWidget);

    // the model alone, whole
    await t.pumpWidget(chip(360));
    expect(all, findsNothing);
    expect(model, findsOneWidget);
    expect(t.getSize(model).width, lessThanOrEqualTo(360));

    // nor that: the name alone, nothing cut
    await t.pumpWidget(chip(160));
    expect(model, findsNothing);
    expect(find.textContaining('gem', findRichText: true), findsNothing);
    expect(find.textContaining('Desk', findRichText: true), findsOneWidget);
  });
}
