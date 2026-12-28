import 'dart:async';
import 'dart:io';

import 'package:femme_mobile/state/notes/notes.dart';
import 'package:femme_mobile/state/notes/outbox.dart';
import 'package:femme_mobile/state/notes/search.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'notes_fake.dart';

void main() {
  late Directory dir;
  final open = <Notes>[];
  setUp(() {
    dir = Directory.systemTemp.createTempSync('femme-notes');
  });
  tearDown(() {
    dir.deleteSync(recursive: true);
  });

  /// A test whose notes end with it, before its timers are counted.
  void run(String what, Future<void> Function(WidgetTester) body) =>
      testWidgets(what, (t) async {
        await body(t);
        for (final n in open) {
          n.dispose();
        }
        open.clear();
        await t.pump();
      });

  Notes start(NotesBox b, {String host = 'box.example', int epoch = 7}) {
    final n = Notes(
      b,
      dir: dir,
      host: () => host,
      epoch: () => epoch,
      linkState: b.line,
    );
    open.add(n);
    return n;
  }

  void end(Notes n) {
    open.remove(n);
    n.dispose();
  }

  String id(int n) => '01JD3Q8Z9X4K2M7N5P6R8S${n.toString().padLeft(4, '0')}';
  List<String> titles(List<NoteHead> l) => [for (final h in l) h.said.title];
  Future<void> wait(WidgetTester t, [int ms = 500]) =>
      t.pump(Duration(milliseconds: ms));

  run('an older box shows no way in, and what is typed is never hidden', (
    t,
  ) async {
    final b = NotesBox()..old = true;
    final n = start(b);
    await wait(t);
    expect(n.isKnown, isFalse);
    n.typed(id(1), to: 'chat:a', text: 'T');
    await wait(t);
    expect(
      [n.isKnown, titles(n.ofChat('a').own)],
      [
        true,
        ['T'],
      ],
    );
    b.old = false;
    await wait(t, 4100);
    expect(
      [b.texts, n.waiting],
      [
        ['T'],
        null,
      ],
    );
  });

  run('the copy opens and is searched without a connection', (t) async {
    final b = NotesBox(manager: 'org:x', names: {'org:x': 'Desk'})
      ..put(id(1), 'chat:a', 'Değişiklik\nılık süt')
      ..put(id(2), 'org:x', 'Plan')
      ..put(id(3), 'chat:c', 'Other');
    final n = start(b);
    await n.look('a');
    await wait(t, 1100);
    end(n);
    b.isOnline = false;
    final back = start(b);
    final shelf = back.ofChat('a');
    expect(
      [titles(shelf.own), titles(shelf.theirs)],
      [
        ['Değişiklik'],
        ['Plan'],
      ],
    );
    expect(back.scope('org:x').title, 'Desk');
    expect(titles(back.all('ILIK degisiklik')), ['Değişiklik']);
    expect(back.all('sut').single.said.snippet, 'ılık süt');
    expect(back.all('nowhere'), isEmpty);
  });

  run(
    'a letter is on the phone before anything is sent, and goes at the next start',
    (t) async {
      final b = NotesBox()..isOnline = false;
      final n = start(b);
      n.typed(id(1), to: 'chat:a', text: 'süt');
      // no pause, no goodbye: the app is simply gone
      open.remove(n);
      b.isOnline = true;
      start(b);
      await wait(t);
      expect(b.texts, ['süt']);
      n.dispose();
    },
  );

  run('leaving the screen sends at once', (t) async {
    final b = NotesBox();
    final n = start(b);
    await wait(t);
    n.typed(id(1), to: 'chat:a', text: 'T');
    expect(b.texts, isEmpty);
    n.didChangeAppLifecycleState(AppLifecycleState.inactive);
    await t.pump();
    expect(b.texts, ['T']);
  });

  run('a save whose answer is lost is looked at, not doubled', (t) async {
    final b = NotesBox()..put(id(1), 'chat:a', 'T');
    final n = start(b);
    await wait(t);
    final base = NoteBase.of(n[id(1)]!);
    b.fate.addAll(['unheard']);
    n.typed(id(1), to: 'chat:a', base: base, text: 'Tea');
    await wait(t);
    expect(n.unsaved(id(1)), isNotNull);
    n.typed(id(1), to: 'chat:a', base: base, text: 'Teapot');
    await wait(t);
    expect(
      [b.texts, b.merges, n.waiting],
      [
        ['Teapot'],
        0,
        null,
      ],
    );
  });

  run('a failed save is tried ever later, and at once when the link is back', (
    t,
  ) async {
    final b = NotesBox();
    final n = start(b);
    await wait(t);
    b.fate.addAll(List.filled(100, 'lost'));
    n.typed(id(1), to: 'chat:a', text: 'T');
    for (var i = 0; i < 400; i++) {
      await wait(t, 1000);
    }
    int posts() => b.calls.where((c) => c.startsWith('POST')).length;
    final tries = posts();
    expect(tries, inInclusiveRange(8, 12));
    b.isOnline = false;
    b.fate.clear();
    b.isOnline = true;
    await t.pump();
    expect(
      [posts(), b.texts],
      [
        tries + 1,
        ['T'],
      ],
    );
  });

  run('a note for another box is not sent to this one', (t) async {
    final b = NotesBox()..isOnline = false;
    final n = start(b);
    n.typed(id(1), to: 'chat:a', text: 'T');
    end(n);
    b.isOnline = true;
    final other = start(b, host: 'other.example', epoch: 9);
    await wait(t);
    expect(
      [b.texts, titles(other.all())],
      [
        <String>[],
        ['T'],
      ],
    );
    end(other);
    start(b);
    await wait(t);
    expect(b.texts, ['T']);
  });

  run('paired with another box the copy goes, unsent words stay and say so', (
    t,
  ) async {
    final b = NotesBox()..put(id(1), 'chat:a', 'T');
    final copy = Directory('${dir.path}/cache');
    Notes at(NotesBox b, String host, int epoch) {
      final n = Notes(
        b,
        dir: dir,
        copyDir: copy,
        host: () => host,
        epoch: () => epoch,
        linkState: b.line,
      );
      open.add(n);
      return n;
    }

    final n = at(b, 'box.example', 7);
    await wait(t, 1500);
    b.isOnline = false;
    n.typed(id(2), to: 'chat:a', text: 'süt');
    end(n);
    final file = File('${copy.path}/copy.json');
    expect(file.existsSync(), isTrue);
    expect(File('${dir.path}/copy.json').existsSync(), isFalse);
    // a box from before notes writes no copy of its own over it
    final other = at(NotesBox()..old = true, 'other.example', 9);
    await wait(t);
    expect(file.existsSync(), isFalse);
    expect(titles(other.all()), ['süt']);
    expect(other.waiting, contains('another box'));
    end(other);
    b.isOnline = true;
    at(b, 'box.example', 7);
    await wait(t);
    expect(b.texts, ['T', 'süt']);
  });

  run('deleted: at once, with its last words, and back again', (t) async {
    final b = NotesBox();
    final n = start(b);
    await wait(t);
    n
      ..typed(id(1), to: 'chat:a', text: 'abc')
      ..bin(id(1));
    expect(n.all(), isEmpty);
    await wait(t);
    expect([b.texts, b.text(id(1))], [<String>[], 'abc']);
    expect(await n.undoBin(), isTrue);
    expect(
      [b.texts, titles(n.all())],
      [
        ['abc'],
        ['abc'],
      ],
    );
  });

  run('deleted without a connection it goes at the next start', (t) async {
    final b = NotesBox()..isOnline = false;
    final n = start(b);
    n
      ..typed(id(1), to: 'chat:a', text: 'abc')
      ..bin(id(1));
    end(n);
    b.isOnline = true;
    final back = start(b);
    await wait(t);
    expect([b.texts, b.text(id(1)), back.all()], [<String>[], 'abc', isEmpty]);
  });

  run('brought back when another device had deleted it as well', (t) async {
    final b = NotesBox()..put(id(1), 'chat:a', 'T');
    final n = start(b)..watch();
    await wait(t);
    b.fate.add('unheard');
    n.typed(id(1), to: 'chat:a', base: NoteBase.of(n[id(1)]!), text: 'Tx');
    await wait(t);
    b.mark(id(1), true);
    await wait(t);
    n.bin(id(1));
    expect(await n.undoBin(), isTrue);
    await wait(t);
    expect(
      [b.texts, titles(n.all())],
      [
        ['Tx'],
        ['Tx'],
      ],
    );
    n.unwatch();
  });

  run('one with words nobody here has seen is not deleted', (t) async {
    final b = NotesBox()..put(id(1), 'chat:a', 'T');
    final n = start(b);
    await wait(t);
    final base = NoteBase.of(n[id(1)]!);
    b.put(id(1), 'chat:a', 'phone');
    n.bin(id(1), base: base);
    await wait(t);
    expect(
      [b.texts, titles(n.all()), n.gone],
      [
        ['phone'],
        ['phone'],
        null,
      ],
    );
    expect(n.notice, contains('changed on another device'));
  });

  run('a text the box does not take stays, is said, and can be deleted', (
    t,
  ) async {
    final b = NotesBox()..most = 3;
    final n = start(b);
    await wait(t);
    n.typed(id(1), to: 'chat:a', text: 'long');
    await wait(t);
    expect(n.all().single.refused, isTrue);
    n.bin(id(1));
    await wait(t);
    expect([n.all(), n.waiting], [isEmpty, null]);
    expect(await n.undoBin(), isTrue);
    expect(titles(n.all()), ['long']);
  });

  run('what the box took before it refused comes back whole', (t) async {
    final b = NotesBox()..put(id(1), 'chat:a', 'old');
    b.most = 3;
    final n = start(b);
    await wait(t);
    n.typed(id(1), to: 'chat:a', base: NoteBase.of(n[id(1)]!), text: 'older');
    await wait(t);
    n.bin(id(1));
    await wait(t);
    expect(b.texts, isEmpty);
    expect(await n.undoBin(), isTrue);
    expect(
      [b.texts, titles(n.all())],
      [
        ['old'],
        ['older'],
      ],
    );
  });

  run('an emptied note goes with the words it had, the longer ones', (t) async {
    const whole = 'Shopping\nmilk\nbread';
    final b = NotesBox()..put(id(1), 'chat:a', whole);
    final n = start(b);
    await wait(t);
    final base = NoteBase.of(n[id(1)]!);
    // one key held down: every step is a change
    for (var i = whole.length - 1; i >= 0; i--) {
      n.typed(id(1), to: 'chat:a', base: base, text: whole.substring(0, i));
    }
    await wait(t);
    expect(b.texts, [whole], reason: 'the empty text is never sent');
    n.bin(id(1), base: base);
    expect(n.gone!.title, 'Shopping');
    await wait(t);
    expect([b.texts, b.text(id(1))], [<String>[], whole]);
    expect(titles(n.deleted), ['Shopping']);
    expect(await n.bringBack(id(1)), isTrue);
    expect(
      [b.texts, n.deleted],
      [
        [whole],
        isEmpty,
      ],
    );
  });

  /// One key held down till nothing is left: every step is a change.
  void hold(Notes n, int i, String from, {NoteBase? base}) {
    for (var l = from.length - 1; l >= 0; l--) {
      n.typed(id(i), to: 'chat:a', base: base, text: from.substring(0, l));
    }
  }

  run('emptied letter by letter without a connection it keeps all its words', (
    t,
  ) async {
    final b = NotesBox()..put(id(1), 'chat:a', 'Old');
    final n = start(b);
    await wait(t);
    final base = NoteBase.of(n[id(1)]!);
    b.isOnline = false;
    // one the box never had, and more words in one it has
    n.typed(id(2), to: 'chat:a', text: 'Süt al');
    hold(n, 2, 'Süt al');
    n.typed(id(1), to: 'chat:a', base: base, text: 'New\nand Old');
    hold(n, 1, 'New\nand Old', base: base);
    n
      ..bin(id(2))
      ..bin(id(1), base: base);
    b.isOnline = true;
    await wait(t);
    expect(
      [b.texts, b.text(id(2)), b.text(id(1))],
      [<String>[], 'Süt al', 'New\nand Old'],
    );
    expect(titles(n.deleted), unorderedEquals(['Süt al', 'New']));
  });

  run('emptied, the longest it said since the last save counts', (t) async {
    final b = NotesBox()..isOnline = false;
    final n = start(b);
    n
      ..typed(id(1), to: 'chat:a', text: 'a long wrong text, pasted')
      ..typed(id(1), to: 'chat:a', text: 'M')
      ..typed(id(1), to: 'chat:a', text: 'Milk');
    hold(n, 1, 'Milk');
    n.bin(id(1));
    b.isOnline = true;
    await wait(t);
    expect(b.text(id(1)), 'a long wrong text, pasted');
  });

  run('emptied while a save is on its way: it goes with what was sent', (
    t,
  ) async {
    final b = NotesBox()..put(id(1), 'chat:a', 'Old');
    final n = start(b);
    await wait(t);
    final base = NoteBase.of(n[id(1)]!);
    b.slow = Completer();
    n.typed(id(1), to: 'chat:a', base: base, text: 'Old and longer');
    await wait(t);
    n.typed(id(1), to: 'chat:a', base: base, text: '');
    b.slow!.complete();
    b.slow = null;
    await wait(t);
    n.bin(id(1), base: base);
    await wait(t);
    expect([b.texts, b.text(id(1))], [<String>[], 'Old and longer']);
    expect(b.merges, 0);
  });

  run('through the saved text to nothing: what was added is kept', (t) async {
    final b = NotesBox()..put(id(1), 'chat:a', 'Old');
    final n = start(b);
    await wait(t);
    final base = NoteBase.of(n[id(1)]!);
    n.typed(id(1), to: 'chat:a', base: base, text: 'Old and new');
    hold(n, 1, 'Old and new', base: base);
    n.bin(id(1), base: base);
    await wait(t);
    expect(b.text(id(1)), 'Old and new');
  });

  run('a tick alone is no letter', (t) async {
    final b = NotesBox()..isOnline = false;
    final n = start(b);
    n
      ..typed(id(1), to: 'chat:a', text: '- [ ] ab')
      ..typed(id(1), to: 'chat:a', text: '')
      ..bin(id(1));
    expect([n.unsent, n.gone], [0, null]);
  });

  run('a refused note that was deleted is listed, and comes back whole', (
    t,
  ) async {
    final b = NotesBox()..put(id(1), 'chat:a', 'old');
    b.most = 3;
    final n = start(b);
    await wait(t);
    n.typed(id(1), to: 'chat:a', base: NoteBase.of(n[id(1)]!), text: 'older');
    await wait(t);
    n.bin(id(1));
    await wait(t);
    expect(titles(n.deleted), ['old']);
    expect(await n.bringBack(id(1)), isTrue);
    expect(
      [titles(n.all()), n.deleted],
      [
        ['older'],
        isEmpty,
      ],
    );
  });

  run('a new note of two letters goes without a trace when it is emptied', (
    t,
  ) async {
    final b = NotesBox()..isOnline = false;
    final n = start(b);
    n.typed(id(1), to: 'chat:a', text: 'ığ');
    hold(n, 1, 'ığ');
    n.bin(id(1));
    expect([n.gone, n.unsent, n.all()], [null, 0, isEmpty]);
    // the same where the app was ended over it
    n.typed(id(2), to: 'chat:a', text: '👨‍👩‍👧ı');
    n.typed(id(2), to: 'chat:a', text: '');
    // and one letter more is something
    n.typed(id(3), to: 'chat:a', text: 'çay');
    hold(n, 3, 'çay');
    end(n);
    b.isOnline = true;
    final back = start(b);
    await wait(t);
    expect(
      [b.notes.keys, b.text(id(3))],
      [
        [id(3)],
        'çay',
      ],
    );
    expect(titles(back.deleted), ['çay']);
    final left = Directory('${dir.path}/unsent').listSync();
    expect(left, isEmpty);
  });

  run('one the box has goes to the deleted ones, short as it is', (t) async {
    final b = NotesBox();
    final n = start(b);
    n.typed(id(1), to: 'chat:a', text: 'a');
    await wait(t);
    expect(b.texts, ['a']);
    n
      ..typed(id(1), to: 'chat:a', base: NoteBase.of(n[id(1)]!), text: '')
      ..bin(id(1));
    await wait(t);
    expect(
      [b.texts, titles(n.deleted)],
      [
        <String>[],
        ['a'],
      ],
    );
  });

  run('the app ended over an emptied note: it goes with its words', (t) async {
    final b = NotesBox()..put(id(1), 'chat:a', 'T');
    final n = start(b);
    await wait(t, 1100);
    b.isOnline = false;
    n.typed(id(1), to: 'chat:a', base: NoteBase.of(n[id(1)]!), text: 'Tea');
    n.typed(id(1), to: 'chat:a', base: NoteBase.of(n[id(1)]!), text: '');
    end(n);
    b.isOnline = true;
    start(b);
    await wait(t);
    expect([b.texts, b.text(id(1))], [<String>[], 'Tea']);
  });

  run('a delete whose answer is lost is not said to have failed', (t) async {
    final b = NotesBox()..put(id(1), 'chat:a', 'T');
    final n = start(b);
    await wait(t);
    b.fate.add('unheard');
    n.bin(id(1), base: NoteBase.of(n[id(1)]!));
    await wait(t);
    expect([b.texts, n.all(), n.notice], [isEmpty, isEmpty, null]);
  });

  run('what another device writes is told to the page that shows it', (
    t,
  ) async {
    final b = NotesBox()..put(id(1), 'chat:a', 'T');
    final n = start(b);
    await wait(t);
    final said = <String>[];
    n
      ..show(id(1), (v) => said.add(v.body))
      ..watch();
    await wait(t);
    b.put(id(1), 'chat:a', 'Tea');
    await wait(t);
    expect(said, ['Tea']);
    n.unwatch();
    b.put(id(2), 'chat:a', 'x');
    await wait(t);
  });

  run('a phone that takes no more says so', (t) async {
    final b = NotesBox();
    final n = start(b);
    // a file where the folder should be
    File('${dir.path}/unsent').writeAsStringSync('');
    n.typed(id(1), to: 'chat:a', text: 'T');
    expect(n.notKept(id(1)), isNotNull);
    await wait(t);
    expect(b.texts, ['T'], reason: 'it is sent all the same');
    File('${dir.path}/unsent').deleteSync();
  });

  test('letters are found without their dots and accents', () {
    const text = 'Değişiklik Listesi\nIŞIK, ılık İstanbul, café\nso\u0327n';
    for (final q in [
      'degisiklik',
      'DEĞİŞİKLİK',
      'ışık',
      'isik',
      'ILIK',
      'istanbul cafe',
      'şon',
      'liste ışı',
    ]) {
      expect(NoteWords(q).findIn(text), isNotNull, reason: q);
    }
    expect(NoteWords('istanbul ankara').findIn(text), isNull);
  });
}
