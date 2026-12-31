import 'package:femme_mobile/ui/keyboard.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  const up = FakeViewPadding(bottom: 330);

  Future<FocusNode> show(WidgetTester t) async {
    addTearDown(t.view.reset);
    final focus = FocusNode();
    addTearDown(focus.dispose);
    await t.pumpWidget(
      CupertinoApp(
        home: CupertinoPageScaffold(
          child: Center(
            child: KeepsKeyboard(
              focus: focus,
              child: CupertinoTextField(focusNode: focus),
            ),
          ),
        ),
      ),
    );
    await t.tap(find.byType(CupertinoTextField));
    t.view.viewInsets = up;
    await t.pump();
    expect(focus.hasFocus, isTrue);
    return focus;
  }

  /// A dialog of the phone's own comes and goes.
  Future<void> dialog(WidgetTester t) async {
    t.testTextInput.closeConnection();
    t.view.viewInsets = FakeViewPadding.zero;
    await t.pump();
    t.view.viewInsets = up;
    await t.pump();
  }

  testWidgets('after a dialog of iOS the keyboard types into the field again', (
    t,
  ) async {
    final focus = await show(t);
    await dialog(t);
    expect(focus.hasFocus, isTrue);
    t.testTextInput.enterText('still here');
    await t.pump();
    expect(find.text('still here'), findsOneWidget);
  });

  testWidgets('a keyboard for another field stays with that', (t) async {
    addTearDown(t.view.reset);
    final (own, other) = (FocusNode(), FocusNode());
    addTearDown(own.dispose);
    addTearDown(other.dispose);
    await t.pumpWidget(
      CupertinoApp(
        home: CupertinoPageScaffold(
          child: Column(
            children: [
              KeepsKeyboard(
                focus: own,
                child: CupertinoTextField(focusNode: own),
              ),
              CupertinoTextField(focusNode: other),
            ],
          ),
        ),
      ),
    );
    own.requestFocus();
    await t.pump();
    own.unfocus();
    await t.pump();
    other.requestFocus();
    await t.pump();
    t.view.viewInsets = up;
    await t.pump();
    expect([own.hasFocus, other.hasFocus], [false, true]);
  });

  testWidgets('a field of a page over it keeps the keyboard', (t) async {
    final focus = await show(t);
    final nav = Navigator.of(t.element(find.byType(KeepsKeyboard)));
    showCupertinoDialog<void>(
      context: nav.context,
      builder: (_) => const CupertinoAlertDialog(title: Text('Name')),
    );
    await t.pumpAndSettle();
    await dialog(t);
    expect(focus.hasFocus, isFalse);
  });
}
