// The notes' pages over a made-up box: what is typed, ticked, deleted, and what comes from another
// device while a finger is on the keys.
import 'dart:async';
import 'dart:io';

import 'package:femme_mobile/state/notes/notes.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/ui/home/menu.dart';
import 'package:femme_mobile/ui/chat.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/notes/editor.dart';
import 'package:femme_mobile/ui/notes/note_page.dart';
import 'package:femme_mobile/ui/notes/notes_page.dart';
import 'package:femme_mobile/ui/theme.dart';
import 'package:flutter/cupertino.dart';

import 'package:flutter/gestures.dart' show PointerDeviceKind;
import 'package:flutter/rendering.dart' show RenderParagraph;
import 'package:flutter/services.dart'
    show SystemChannels, UndoDirection, UndoManager;
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'demo_fake.dart';
import 'notes_fake.dart';

const chat = 'chat:c1';

class Stage {
  Stage(this.t, this.box, this.notes);
  final WidgetTester t;
  final NotesBox box;
  final Notes notes;

  Future<void> wait([int ms = 600]) async {
    for (var i = 0; i < 3; i++) {
      await t.pump(Duration(milliseconds: ms ~/ 3));
    }
  }

  Future<void> tap(String key) async {
    await t.tap(find.byKey(ValueKey(key)));
    await wait(900);
  }

  /// What the field has.
  TextEditingValue get value =>
      t.widget<NoteField>(find.byType(NoteField)).controller.value;
  String get text => value.text;

  /// What the keyboard believes the field has.
  TextEditingValue get remote {
    final told = t.testTextInput.editingState;
    if (!identical(told, _told)) {
      _told = told;
      _keyboard = TextEditingValue.fromJSON(told!);
    }
    return _keyboard;
  }

  Map<String, dynamic>? _told;
  TextEditingValue _keyboard = TextEditingValue.empty;

  /// The phone does not say from now on what texts it has, till [Completer.complete].
  Completer<void> holdAnswers() {
    final held = Completer<void>();
    final phone = t.binding.defaultBinaryMessenger;
    phone.allMessagesHandler = (channel, handler, message) async {
      final about = SystemChannels.textInput;
      if (channel == about.name &&
          about.codec.decodeMethodCall(message).method.endsWith('femmeTook')) {
        await held.future;
      }
      return handler?.call(message);
    };
    addTearDown(() => phone.allMessagesHandler = null);
    return held;
  }

  /// The keyboard puts [words] where it believes the cursor is.
  Future<void> key(String words, {TextEditingValue? over}) async {
    final v = over ?? remote;
    final s = v.selection;
    _keyboard = TextEditingValue(
      text: v.text.replaceRange(s.start, s.end, words),
      selection: TextSelection.collapsed(offset: s.start + words.length),
    );
    t.testTextInput.updateEditingValue(_keyboard);
    await t.pump();
  }

  Future<void> type(String words) async {
    for (final c in words.characters) {
      await key(c);
    }
  }

  /// Marks the words from [from] to [to], or puts the cursor there.
  Future<void> select(int from, [int? to]) async {
    t.widget<NoteField>(find.byType(NoteField)).controller.selection =
        TextSelection(baseOffset: from, extentOffset: to ?? from);
    await t.pump();
  }
}

/// A page that opens the menu as Home does.
class _Home extends StatelessWidget {
  const _Home();
  @override
  Widget build(BuildContext context) => CupertinoButton(
    key: const ValueKey('open-menu'),
    onPressed: () => Navigator.of(context).push(
      CupertinoPageRoute<void>(
        builder: (_) => const CupertinoPageScaffold(child: MenuPanel()),
      ),
    ),
    child: const Text('Menu'),
  );
}

void main() {
  void run(
    String what,
    Future<void> Function(Stage) body, {
    NotesBox Function()? box,
    double wide = 393,
    double text = 1,
    Widget Function(Notes)? home,
  }) => testWidgets(what, (t) async {
    t.view
      ..devicePixelRatio = 1
      ..physicalSize = Size(wide, 852);
    t.platformDispatcher.textScaleFactorTestValue = text;
    addTearDown(t.view.reset);
    addTearDown(t.platformDispatcher.clearAllTestValues);
    SharedPreferences.setMockInitialValues({});
    final prefs = await Prefs.load();
    final b = box?.call() ?? NotesBox();
    final dir = Directory.systemTemp.createTempSync('femme-notes');
    addTearDown(() => dir.deleteSync(recursive: true));
    final notes = Notes(b, dir: dir, epoch: () => b.epoch, linkState: b.line);
    final m = made(quiet: true);
    await t.pumpWidget(
      Femme(
        store: m.store,
        link: m.link,
        prefs: prefs,
        org: m.org,
        notes: notes,
        child: CupertinoApp(
          theme: femmeTheme(Brightness.light),
          home: home?.call(notes) ?? NotesPage(notes: notes, sid: 'c1'),
        ),
      ),
    );
    final s = Stage(t, b, notes);
    await s.wait();
    await body(s);
    await t.pumpWidget(const SizedBox());
    await t.pump(const Duration(seconds: 2));
    notes.dispose();
    m.org.dispose();
    m.store.dispose();
    await t.pump(const Duration(seconds: 2));
  });

  NotesBox one(String body) => NotesBox()..put('n1', chat, body);

  run('a chat without notes: the first letter makes one', (s) async {
    await s.tap('notes-first');
    await s.wait(3000);
    expect(s.box.notes, isEmpty, reason: 'looking makes no note');
    await s.type('Süt\n[] ılık İçecek\nağ');
    expect(s.box.notes, isEmpty, reason: 'not a call for each letter');
    await s.wait();
    expect(s.box.texts, ['Süt\n- [ ] ılık İçecek\n- [ ] ağ']);
    expect(s.remote.text, s.text, reason: 'the keyboard knows it all');
    await s.t.pageBack();
    await s.wait(900);
    expect(find.text('Süt'), findsOneWidget);
    expect(find.text('0/2'), findsOneWidget);
    expect(s.box.calls.where((c) => c.startsWith('POST')), hasLength(1));
  });

  run('a tick takes a tap without the keyboard', (s) async {
    await s.tap('note-n1');
    final field = s.t.getTopLeft(find.byType(NoteField));
    final e = s.t.state<EditableTextState>(find.byType(EditableText));
    Offset row(int at) {
      final r = e.renderEditable;
      final caret = r.getLocalRectForCaret(TextPosition(offset: at));
      return Offset(field.dx + 26, r.localToGlobal(caret.center).dy);
    }

    await s.t.tapAt(row(8));
    await s.wait();
    expect(s.box.texts, ['T\n- [x] milk\n- [ ] eggs']);
    expect(s.t.testTextInput.isVisible, isFalse);
    await s.t.tapAt(row(19));
    await s.wait();
    expect(s.box.texts, ['T\n- [x] milk\n- [x] eggs']);
  }, box: () => one('T\n- [ ] milk\n- [ ] eggs'));

  run('ticks can be reached without seeing them', (s) async {
    await s.tap('note-n1');
    s.t.semantics.tap(find.semantics.byLabel('milk'));
    await s.wait();
    expect(s.box.texts, ['T\n- [x] milk']);
  }, box: () => one('T\n- [ ] milk'));

  run('another device writes in the note on show', (s) async {
    await s.tap('note-n1');
    await s.t.tap(find.byType(NoteField));
    await s.wait();
    await s.select(s.text.length);
    s.box.put('n1', chat, 'T\nbread\nmilk');
    await s.wait();
    expect(s.text, 'T\nbread\nmilk');
    expect(s.value.selection.extentOffset, s.text.length);
    await s.key('!');
    await s.wait();
    expect(s.box.texts, ['T\nbread\nmilk!']);
    // both at once: the box's merge comes back into the note
    s.box.isOnline = false;
    await s.key('?');
    s.box
      ..put('n1', chat, 'phone')
      ..isOnline = true;
    await s.wait(5000);
    expect(s.text, 'phone\nT\nbread\nmilk!?');
    expect(s.box.texts, [s.text]);
  }, box: () => one('T\nmilk'));

  run('a letter on its way when other words come in keeps both', (s) async {
    await s.tap('note-n1');
    await s.t.tap(find.byType(NoteField));
    await s.wait();
    await s.select(s.text.length);
    final was = s.value;
    final phone = s.holdAnswers();
    s.box.put('n1', chat, 'T\nbread\nmilk');
    await s.wait();
    expect(s.text, 'T\nbread\nmilk');
    // the keyboard had not heard of the bread yet
    await s.key('s', over: was);
    expect(s.text, 'T\nbread\nmilks');
    phone.complete();
    await s.wait();
    expect(s.box.texts, ['T\nbread\nmilks']);
  }, box: () => one('T\nmilk'));

  run('another device’s words wait till he pauses', (s) async {
    await s.tap('note-n1');
    await s.t.tap(find.byType(NoteField));
    await s.wait();
    await s.select(1);
    await s.type('a');
    // saved, and written in on another device, between two letters
    await s.t.pump(const Duration(milliseconds: 500));
    s.box.put('n1', chat, 'Ta\ntheirs');
    await s.t.pump(const Duration(milliseconds: 100));
    expect(s.text, 'Ta');
    await s.type('b');
    await s.t.pump(const Duration(milliseconds: 500));
    expect(s.text, 'Tab');
    await s.wait(1500);
    expect(s.text, s.box.texts.single);
    expect(s.text, contains('theirs'));
    expect(s.text, contains('Tab'));
  }, box: () => one('T'));

  run('nothing is changed under a word that is being composed', (s) async {
    await s.tap('note-n1');
    await s.t.tap(find.byType(NoteField));
    await s.wait();
    const composing = TextEditingValue(
      text: 'T\nmil',
      selection: TextSelection.collapsed(offset: 5),
      composing: TextRange(start: 2, end: 5),
    );
    s.t.testTextInput.updateEditingValue(composing);
    await s.wait(2100);
    expect(s.box.texts, ['T\nmil']);
    s.box.put('n1', chat, 'T\nbread\nmil');
    await s.wait();
    expect(s.text, 'T\nmil');
    // the word ends with a letter: it is merged at the box, and nothing is gone
    s.t.testTextInput.updateEditingValue(
      const TextEditingValue(
        text: 'T\nmilk',
        selection: TextSelection.collapsed(offset: 6),
      ),
    );
    await s.wait(1500);
    expect(s.box.merges, 1);
    expect(s.text, contains('bread'));
    expect(s.text, contains('milk'));
    // or without one: then the other words simply come in
    s.t.testTextInput.updateEditingValue(
      s.value.copyWith(composing: TextRange(start: 0, end: s.text.length)),
    );
    await s.t.pump();
    s.box.put('n1', chat, 'new');
    await s.wait();
    s.t.testTextInput.updateEditingValue(
      s.value.copyWith(composing: TextRange.empty),
    );
    await s.wait();
    expect(s.text, 'new');
  }, box: () => one('T'));

  run('taken back before it was sent, the other device’s words still come', (
    s,
  ) async {
    await s.tap('note-n1');
    await s.t.tap(find.byType(NoteField));
    await s.wait();
    await s.select(1);
    await s.type('x');
    s.box.put('n1', chat, 'T\nphone');
    await s.t.pump(const Duration(milliseconds: 50));
    expect(s.text, 'Tx');
    s.t.testTextInput.updateEditingValue(
      const TextEditingValue(
        text: 'T',
        selection: TextSelection.collapsed(offset: 1),
      ),
    );
    await s.wait(1500);
    expect(s.text, 'T\nphone');
    expect(
      [s.box.merges, s.box.texts],
      [
        0,
        ['T\nphone'],
      ],
    );
  }, box: () => one('T'));

  run('a word that is being composed is in its file at once, and sent later', (
    s,
  ) async {
    await s.tap('note-n1');
    await s.t.tap(find.byType(NoteField));
    await s.wait();
    s.t.testTextInput.updateEditingValue(
      const TextEditingValue(
        text: 'Tka',
        selection: TextSelection.collapsed(offset: 3),
        composing: TextRange(start: 1, end: 3),
      ),
    );
    await s.wait(900);
    expect(s.box.texts, ['T']);
    expect(s.notes.unsent, 1);
    await s.wait(1500);
    expect(s.box.texts, ['Tka'], reason: 'but not held for ever');
  }, box: () => one('T'));

  run('the way back: letters, a button, and never into other words', (s) async {
    await s.tap('note-n1');
    await s.t.tap(find.byType(NoteField));
    await s.wait();
    await s.select(1);
    await s.type('ea');
    await s.tap('note-check');
    expect(s.text, '- [ ] Tea');
    await s.tap('note-undo');
    expect(s.text, 'Tea');
    await s.tap('note-undo');
    expect(s.text, 'T');
    await s.wait();
    expect(s.box.texts, ['T']);
    await s.type('o');
    await s.wait();
    s.box.put('n1', chat, 'To\nphone');
    await s.wait();
    await s.tap('note-undo');
    expect(s.text, 'To\nphone', reason: 'nothing to take back');
  }, box: () => one('T'));

  run('the phone’s own undo is the note’s, and never goes into other words', (
    s,
  ) async {
    await s.tap('note-n1');
    await s.t.tap(find.byType(NoteField));
    await s.wait();
    await s.select(1);
    await s.type('ea');
    await s.wait();
    s.box.put('n1', chat, 'Tea\nphone');
    await s.wait(2100);
    expect(s.text, 'Tea\nphone');
    void shake() => UndoManager.client!.handlePlatformUndo(UndoDirection.undo);
    void key() => Actions.maybeInvoke(
      s.t.element(find.byType(EditableText)),
      const UndoTextIntent(SelectionChangedCause.keyboard),
    );
    for (final undo in [shake, key]) {
      undo();
      await s.wait();
      expect([s.text, s.box.texts.single], everyElement('Tea\nphone'));
    }
    // what was typed since goes back, and only that
    await s.type('!');
    for (final undo in [shake, shake, key]) {
      undo();
      await s.wait();
      expect([s.text, s.box.texts.single], everyElement('Tea\nphone'));
    }
    final field = s.t.widget<EditableText>(find.byType(EditableText));
    expect(field.smartDashesType, SmartDashesType.disabled);
    expect(field.smartQuotesType, SmartQuotesType.disabled);
    await s.tap('note-away');
    expect(UndoManager.client, isNull);
  }, box: () => one('T'));

  run('deleted elsewhere while something lies over it: only the note goes', (
    s,
  ) async {
    await s.tap('note-n1');
    final nav = s.t.state<NavigatorState>(find.byType(Navigator).first);
    unawaited(
      nav.push(CupertinoPageRoute<void>(builder: (_) => const Text('above'))),
    );
    await s.wait(1200);
    s.box.mark('n1', true);
    await s.wait(1200);
    expect(find.text('above'), findsOneWidget);
    nav.pop();
    await s.wait(1200);
    expect(find.byType(NotePage, skipOffstage: false), findsNothing);
    expect(find.byType(NotesPage), findsOneWidget);
  }, box: () => one('Lisbon'));

  run('the box has another database while a note is open: merged once', (
    s,
  ) async {
    s.box
      ..put('n1', chat, 'T.')
      ..put('n1', chat, 'T');
    await s.tap('note-n1');
    await s.t.tap(find.byType(NoteField));
    await s.wait();
    s.box
      ..isOnline = false
      ..notes.clear()
      ..rev = 0
      ..epoch = 8
      ..put('n1', chat, 'T')
      ..isOnline = true;
    await s.wait();
    await s.select(1);
    await s.type('x');
    await s.wait(1500);
    expect((s.box.merges, s.text), (1, s.box.texts.single));
    await s.type('y');
    await s.wait();
    await s.type('z');
    await s.wait();
    expect((s.box.merges, s.text), (1, s.box.texts.single));
  }, box: () => one('T'));

  run('deleted after the box got another database: gone, or kept if changed', (
    s,
  ) async {
    void anew(int epoch, String text) => s.box
      ..isOnline = false
      ..notes.clear()
      ..rev = 0
      ..epoch = epoch
      ..put('n1', chat, 'first')
      ..put('n1', chat, text)
      ..isOnline = true;
    await s.tap('note-n1');
    anew(8, 'T');
    await s.wait();
    await s.tap('note-delete');
    await s.wait();
    expect(
      [s.box.texts, s.box.goneTexts],
      [
        isEmpty,
        ['T'],
      ],
    );
    await s.tap('notes-undo');
    await s.tap('note-n1');
    // what is there now has not been on show here
    s.box.isOnline = false;
    await s.wait();
    s.box
      ..notes.clear()
      ..rev = 0
      ..epoch = 9
      ..put('n1', chat, 'T and theirs');
    await s.tap('note-delete');
    s.box.isOnline = true;
    await s.wait();
    expect(s.box.texts, ['T and theirs']);
  }, box: () => one('T'));

  run(
    'a dialog of the phone’s own takes the keyboard: it comes back to the note',
    (s) async {
      await s.tap('note-n1');
      await s.t.tap(find.byType(NoteField));
      await s.wait();
      await s.select(1);
      final focus = s.t.widget<NoteField>(find.byType(NoteField)).focus;
      s.t.view.viewInsets = const FakeViewPadding(bottom: 330);
      await s.wait();
      s.t.testTextInput.closeConnection();
      s.t.view.viewInsets = FakeViewPadding.zero;
      await s.wait();
      expect(focus.hasFocus, isFalse);
      s.t.view.viewInsets = const FakeViewPadding(bottom: 330);
      await s.wait();
      expect(focus.hasFocus, isTrue);
      await s.type('x');
      expect(s.text, 'Lxisbon');
      // put away it stays away
      await s.tap('note-away');
      s.t.view.viewInsets = FakeViewPadding.zero;
      await s.wait();
      expect(focus.hasFocus, isFalse);
    },
    box: () => one('Lisbon'),
  );

  run(
    'from Home\'s menu: all notes, also without a connection',
    (s) async {
      s.box.isOnline = false;
      await s.wait();
      await s.tap('open-menu');
      await s.tap('menu-notes');
      expect(find.byType(MenuPanel), findsNothing);
      expect(find.text('This chat'), findsNothing);
      expect(find.byKey(const ValueKey('notes-new')), findsNothing);
      await s.tap('note-n1');
      expect(s.text, 'Lisbon\nx');
    },
    box: () => one('Lisbon\nx'),
    home: (_) => const _Home(),
  );

  run('a last word of the keyboard does not bring a deleted note back', (
    s,
  ) async {
    await s.tap('note-n1');
    await s.t.tap(find.byType(NoteField));
    await s.wait();
    final c = s.t.widget<NoteField>(find.byType(NoteField)).controller;
    await s.t.tap(find.byKey(const ValueKey('note-delete')));
    c.text = 'Lisbon.';
    await s.wait(1200);
    expect(s.box.texts, isEmpty);
  }, box: () => one('Lisbon'));

  run('a long text is pasted whole', (s) async {
    final long = List.generate(3000, (i) => 'satır $i ğüşıöç').join('\n');
    await s.tap('notes-first');
    await s.key(long);
    await s.wait();
    expect(s.box.texts.single == long, isTrue);
  });

  run('deleted, and brought back from the list', (s) async {
    await s.tap('note-n1');
    await s.tap('note-delete');
    expect(s.box.texts, isEmpty);
    expect(find.textContaining('Deleted “Lisbon”'), findsOneWidget);
    await s.tap('notes-undo');
    expect(s.box.texts, ['Lisbon\nx']);
    expect(find.text('Lisbon'), findsOneWidget);
    // one that is emptied and left goes by itself
    await s.tap('note-n1');
    await s.t.enterText(find.byType(EditableText), '');
    await s.t.pageBack();
    await s.wait(900);
    expect(s.box.texts, isEmpty);
  }, box: () => one('Lisbon\nx'));

  run('all of it selected and typed over: the old text can be had back', (
    s,
  ) async {
    await s.tap('note-n1');
    await s.t.tap(find.byType(NoteField));
    await s.wait();
    await s.select(0, s.text.length);
    await s.type('Porto');
    await s.t.pageBack();
    await s.wait(900);
    expect(
      [s.box.texts, s.box.goneTexts],
      [
        ['Porto'],
        ['Lisbon\nx'],
      ],
    );
    await s.wait();
    expect(find.textContaining('typed over'), findsOneWidget);
    await s.tap('notes-undo');
    expect(s.box.texts, unorderedEquals(['Porto', 'Lisbon\nx']));
  }, box: () => one('Lisbon\nx'));

  run('selected and typed over, then undone: nothing is put away', (s) async {
    await s.tap('note-n1');
    await s.t.tap(find.byType(NoteField));
    await s.wait();
    await s.select(0, s.text.length);
    await s.key('P');
    s.t.widget<NoteField>(find.byType(NoteField)).controller.undo();
    await s.t.pageBack();
    await s.wait(900);
    expect(
      [s.box.texts, s.box.notes.length],
      [
        ['Lisbon\nx'],
        1,
      ],
    );
  }, box: () => one('Lisbon\nx'));

  run('recently deleted, at the foot of all notes', (s) async {
    await s.tap('note-n1');
    await s.tap('note-delete');
    await s.t.tap(find.text('All notes'));
    await s.wait();
    await s.tap('notes-deleted');
    await s.tap('deleted-n1');
    await s.t.tap(find.text('Bring back').last);
    await s.wait();
    expect(s.box.texts, ['Lisbon\nx']);
    expect(find.text('Nothing was deleted lately.'), findsOneWidget);
    await s.wait(4000);
  }, box: () => one('Lisbon\nx'));

  run('deleted on another device while it is on show', (s) async {
    await s.tap('note-n1');
    s.box.mark('n1', true);
    await s.wait(1200);
    expect(find.byType(NoteField), findsNothing);
    expect(find.textContaining('deleted on another device'), findsOneWidget);
  }, box: () => one('Lisbon'));

  run('without a connection it says where the words are', (s) async {
    s.box.isOnline = false;
    await s.tap('notes-first');
    await s.type('süt');
    await s.wait();
    expect(
      find.textContaining('Kept on this phone, not sent yet'),
      findsOneWidget,
    );
    await s.t.pageBack();
    await s.wait(900);
    expect(find.textContaining('not sent yet'), findsWidgets);
    s.box.isOnline = true;
    await s.wait(5000);
    expect(s.box.texts, ['süt']);
    expect(find.textContaining('not sent yet'), findsNothing);
  });

  run('a mouse on a tick or a button leaves the keyboard where it is', (
    s,
  ) async {
    await s.tap('notes-new');
    await s.type('T');
    await s.type('\n');
    final field = find.byType(EditableText);
    bool has() => s.t.widget<EditableText>(field).focusNode.hasFocus;
    Future<void> click(Offset at) async {
      final m = await s.t.startGesture(at, kind: PointerDeviceKind.mouse);
      await m.up();
      await s.wait();
      await m.removePointer();
    }

    await click(s.t.getCenter(find.byKey(const ValueKey('note-check'))));
    expect(has(), isTrue);
    expect(s.t.widget<EditableText>(field).controller.text, 'T\n- [ ] ');
  });

  run('a new note says whose it is until there is a word in it', (s) async {
    await s.tap('notes-new');
    final where = find.byKey(const ValueKey('note-where'));
    expect(where, findsOneWidget);
    final at = s.t.getTopLeft(find.byType(EditableText));
    await s.type('ş');
    expect(where, findsNothing);
    expect(s.t.getTopLeft(find.byType(EditableText)), at);
    // the cursor in the lines after it has their size, not the title's
    final style = s.t.widget<EditableText>(find.byType(EditableText)).style;
    expect(style.fontSize, 17);
  });

  run(
    'a worker shows its manager’s notes apart, all are searched',
    (s) async {
      expect(find.text('Manager notes · Desk'), findsOneWidget);
      expect(
        [
          for (final l in ['this chat', 'the manager’s notes'])
            find.bySemanticsLabel('New note in $l').evaluate().length,
        ],
        [1, 1],
      );
      expect(find.text('Plan'), findsOneWidget);
      expect(find.text('Elsewhere'), findsNothing);
      await s.t.tap(find.text('All notes'));
      await s.wait();
      expect(find.text('Elsewhere'), findsOneWidget);
      await s.t.enterText(find.byType(CupertinoSearchTextField), 'degisik');
      await s.wait();
      expect(find.text('Elsewhere'), findsOneWidget);
      expect(find.text('Plan'), findsNothing);
      await s.tap('note-n3');
      expect(find.text('Other chat'), findsOneWidget, reason: 'whose it is');
    },
    box: () =>
        NotesBox(
            manager: 'org:desk',
            names: {'org:desk': 'Desk', 'chat:c3': 'Other chat'},
          )
          ..put('n1', chat, 'Own')
          ..put('n2', 'org:desk', 'Plan')
          ..put('n3', 'chat:c3', 'Elsewhere\nDeğişik'),
  );

  run('a phone that gives no place says so', (s) async {
    final notes = Notes(s.box);
    addTearDown(notes.dispose);
    final id = Notes.newId();
    notes.typed(id, to: chat, text: 'T');
    expect(notes.notKept(id), isNotNull);
    await s.wait();
    expect((s.box.texts.single, notes.notKept(id)), ('T', null));
  });

  run(
    '320 wide with large text nothing runs over',
    (s) async {
      await s.t.tap(find.text('All notes'));
      await s.wait();
      await s.tap('note-n1');
      await s.t.tap(find.byType(NoteField));
      await s.wait();
      expect(find.byKey(const ValueKey('note-bold')), findsOneWidget);
      await s.tap('note-away');
      await s.tap('note-delete');
      expect(find.byKey(const ValueKey('notes-undo')), findsOneWidget);
    },
    wide: 320,
    text: 2,
    box: () => one('A rather long title for a note\n- [ ] a\n  - [x] b'),
  );

  run(
    'large text: the manager’s name is not cut',
    (s) async {
      final head = find.text('Manager · Boat club');
      final p = s.t.renderObject<RenderParagraph>(
        find.descendant(of: head, matching: find.byType(RichText)),
      );
      expect(p.didExceedMaxLines, isFalse);
    },
    wide: 320,
    text: 2,
    box: () =>
        NotesBox(manager: 'org:desk', names: {'org:desk': 'Boat club'})
          ..put('n2', 'org:desk', 'Plan'),
  );

  Widget chatPage(Notes _) => ChatScreen(sid: chatId(1));
  run('the way in is in the chat’s header', (s) async {
    await s.tap('chat-notes');
    expect(find.byType(NotesPage), findsOneWidget);
  }, home: chatPage);

  run(
    'a box from before notes: no way in, no error',
    (s) async {
      expect(find.byKey(const ValueKey('chat-notes')), findsNothing);
      expect(find.byType(ChatScreen), findsOneWidget);
    },
    home: chatPage,
    box: () => NotesBox()..old = true,
  );
}
