// The outbox against a made-up box: the desktop's tests (`desktop/src/notes/outbox_tests.rs`) and
// what is the phone's own (a file for each note, the box a note was typed for).
import 'dart:io';
import 'dart:math';

import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/notes/api.dart';
import 'package:femme_mobile/state/notes/outbox.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';

const box = NoteBox(host: 'box.example', epoch: 7);
const id = '01JD3Q8Z9X4K2M7N5P6R8S0001';

class Fake {
  (String, int)? note;
  int rev = 0, merges = 0;

  void store(String text) => note = (text, ++rev);

  Note answer(NoteCall c) {
    final body = c.body as Map<String, Object?>?;
    final text = body?['body'] as String?;
    final now = note;
    if (c.method == 'POST') {
      if (now == null) store(text!);
    } else if (now == null) {
      throw const NoteRefused(404, 'no such note');
    } else if (c.method == 'PATCH' && now.$1 != text) {
      if (body!['base_rev'] == now.$2) {
        store(text!);
      } else {
        merges++;
        store('${now.$1}\n$text');
      }
    }
    return Note(id: id, scope: 'org:x', body: note!.$1, rev: note!.$2);
  }
}

void main() {
  late Directory dir;
  setUp(() => dir = Directory.systemTemp.createTempSync('femme-notes'));
  tearDown(() => dir.deleteSync(recursive: true));

  void write(NoteOutbox out, String text, [NoteBase? base]) =>
      out.write(id, to: 'org:x', box: box, base: base, text: text);
  Came go(NoteOutbox out, Fake b) {
    final call = out.next(id)!;
    try {
      return out.answered(id, b.answer(call));
    } on NoteTrouble catch (e) {
      return out.failed(id, e);
    }
  }

  test('a new note is made once and saved after', () {
    final (out, b) = (NoteOutbox(null), Fake());
    write(out, '  ');
    expect(out[id], isNull, reason: 'nobody wrote anything');
    write(out, 'T');
    final sent = out.next(id)!;
    expect(out.next(id), isNull, reason: 'one at a time');
    write(out, 'Title');
    expect(out.answered(id, b.answer(sent)), isA<CameMore>());
    final came = go(out, b) as CameSaved;
    expect((came.note.body, came.note.rev), ('Title', 2));
    expect((out[id], b.merges), (null, 0));
  });

  test('going back to the saved text leaves nothing to send', () {
    final out = NoteOutbox(null);
    const base = NoteBase('a', 1);
    write(out, 'ab', base);
    write(out, 'a', base);
    expect(out.ids, isEmpty);
  });

  test('words merged in at the box come back and are not undone', () {
    final (out, b) = (NoteOutbox(null), Fake()..store('a'));
    const base = NoteBase('a', 1);
    b.store('a phone');
    write(out, 'a desk', base);
    expect((go(out, b) as CameSaved).note.body, 'a phone\na desk');
    // typed on while the merge was on its way: the next save is merged as well
    write(out, 'a desk', base);
    final sent = out.next(id)!;
    write(out, 'a desk!', base);
    expect(out.answered(id, b.answer(sent)), isA<CameMore>());
    expect(out[id]!.base, const NoteBase('a desk', 1));
  });

  test('an answer older than what was typed over is not typed over', () {
    final out = NoteOutbox(null);
    write(out, 'ab', const NoteBase('a', 5));
    out.next(id);
    out.failed(id, const NoteLost('no answer'));
    out.next(id);
    const late = Note(id: id, scope: 'org:x', body: 'ab', rev: 3, updated: 0);
    expect(out.answered(id, late), isA<CameMore>());
    expect(out[id]!.base, const NoteBase('a', 5));
  });

  test('a line may end in two characters at the box: the same text', () {
    final o = NoteOutbox(null);
    const theirs = 'T\r\none', mine = 'T\none';
    Note at(int rev) => Note(id: 'n', scope: 's', body: theirs, rev: rev);
    void write(String text, NoteBase base) =>
        o.write('n', to: 's', box: const NoteBox(), base: base, text: text);
    write(mine, const NoteBase(theirs, 3));
    o
      ..bin('n')
      ..next('n');
    expect(o.answered('n', at(3)), isA<CameBin>());
    // a text typed over, made by a try whose answer was lost, at an older box
    write('x', const NoteBase(theirs, 3));
    o
      ..typedOver(
        'n',
        theirs,
        away: 'a',
        to: 's',
        box: const NoteBox(),
        text: 'x',
      )
      ..left('n')
      ..next('a');
    const usual = Note(id: 'a', scope: 's', body: mine, rev: 9);
    expect(o.answered('a', usual), isA<CameBin>());
  });

  test('typed on before a merged answer: typed over what was sent', () {
    final (out, b) = (NoteOutbox(null), Fake()..store('T\nab'));
    write(out, 'T\nabc', const NoteBase('T\nab', 1));
    final sent = out.next(id)!;
    write(out, 'T\nabcde', const NoteBase('T\nab', 1));
    b.store('T\nab\nphone');
    expect(out.answered(id, b.answer(sent)), isA<CameMore>());
    // the next change is in another line
    write(out, 'T!\nabcde', const NoteBase('T\nab', 1));
    expect(out.next(id)!.body, {
      'body': 'T!\nabcde',
      'base': 'T\nabc',
      'base_rev': 1,
    });
  });

  test('where the box is to merge, an old answer is known by its rev', () {
    final out = NoteOutbox(null);
    write(out, 'ab', const NoteBase('a', 0));
    out.next(id);
    out.failed(id, const NoteLost('no answer'));
    out.next(id);
    const late = Note(id: id, scope: 'org:x', body: 'ab', rev: 3, updated: 0);
    expect(out.answered(id, late, seen: 5), isA<CameMore>());
    expect(out[id]!.base, const NoteBase('a', 0));
  });

  test('a refused text waits for the next change', () {
    final out = NoteOutbox(null);
    write(out, 'long');
    out.next(id);
    final came = out.failed(id, const NoteRefused(413, 'too long')) as CameNot;
    expect((came.why, came.again, out.next(id)), ('too long', false, null));
    write(out, 'short');
    expect(out.next(id), isNotNull);
  });

  test('a bad line neither loses nor doubles a word, with the app ended', () {
    // Calls and answers get lost, and the app is ended at any moment: the box ends with the text
    // as typed, and nothing was merged.
    final r = Random(99);
    for (var round = 0; round < 100; round++) {
      dir.listSync().forEach((f) => f.deleteSync());
      var out = NoteOutbox(dir);
      final b = Fake();
      var text = '';
      NoteBase? base;
      void type() {
        text = text.isNotEmpty && r.nextInt(4) == 0
            ? text.substring(0, text.length - 1)
            : text + String.fromCharCode(97 + r.nextInt(26));
        write(out, text, base);
        out.keep(id);
      }

      for (var step = 0; step < 60; step++) {
        final calm = step >= 45;
        if (!calm && r.nextBool()) type();
        final call = out.next(id);
        if (call == null) continue;
        out.keep(id);
        if (!calm && r.nextInt(8) == 0) {
          // ended with the call on its way; it may have got there
          if (r.nextBool()) b.answer(call);
          out = NoteOutbox(dir);
          expect(out[id]!.text, text, reason: '$round');
          base = out[id]!.base;
          continue;
        }
        final fate = calm ? 3 : r.nextInt(4);
        Note? note;
        if (fate > 0) note = b.answer(call);
        if (!calm && r.nextInt(3) == 0) type();
        final came = fate < 2
            ? out.failed(id, const NoteLost('timeout'))
            : out.answered(id, note!);
        out.keep(id);
        if (came is CameSaved) {
          expect(came.note.body, text, reason: '$round');
          base = NoteBase.of(came.note);
        }
      }
      expect(out.ids, isEmpty, reason: '$round');
      expect((b.note?.$1 ?? '', b.merges), (text, 0), reason: '$round');
      expect(dir.listSync(), isEmpty);
    }
  });

  test('only a box that lets no such path through is from before notes', () {
    for (final (code, msg, old) in [
      ('Bad', 'path must be under /api/accounts, /api/keys', true),
      ('Bad', 'method must be GET, POST or DELETE', true),
      ('Unsupported', '', true),
      ('Bad', 'body is too long', false),
      ('Internal', 'path must be under', false),
    ]) {
      expect(isOlderBox(FemmeError(code, msg)), old, reason: '$code: $msg');
    }
  });

  test('no word of a note gets into the log', () {
    final said = <String?>[];
    final print = debugPrint;
    debugPrint = (m, {wrapWidth}) => said.add(m);
    try {
      File('${dir.path}/torn.json').writeAsStringSync('{"text": "secret');
      expect(NoteOutbox(dir).bad, 1);
    } finally {
      debugPrint = print;
    }
    expect(said.single, isNot(contains('secret')));
  });

  test('what does not read is put aside and the others go on', () {
    final out = NoteOutbox(dir);
    write(out, 'değişiklik 😀');
    out.keep(id);
    File('${dir.path}/torn.json').writeAsStringSync('{"to": "or');
    final back = NoteOutbox(dir);
    expect(
      [back.ids.toList(), back.bad],
      [
        [id],
        1,
      ],
    );
    expect(back[id]!.text, 'değişiklik 😀');
    final left = dir.listSync().map((f) => f.uri.pathSegments.last);
    expect(left.where((n) => n.startsWith('torn.json.bad-')), hasLength(1));
    // the app ended before the first file had its name
    File('${dir.path}/$id.json').renameSync('${dir.path}/$id.json.tmp');
    expect(NoteOutbox(dir)[id]!.text, 'değişiklik 😀');
  });

  test('half a write of the app’s end is no old text to send later', () {
    final file = File('${dir.path}/$id.json'), half = File('${file.path}.tmp');
    var out = NoteOutbox(dir);
    write(out, 'old');
    out.keep(id);
    file.copySync(half.path);
    // beside the whole one it goes at the start
    out = NoteOutbox(dir);
    expect([out[id]!.text, half.existsSync()], ['old', false]);
    // and alone it goes with the note, once the box has that
    file.renameSync(half.path);
    out = NoteOutbox(dir);
    expect(go(out, Fake()), isA<CameSaved>());
    out.keep(id);
    expect(NoteOutbox(dir).ids, isEmpty);
  });

  test(
    'a deleted note goes once its words are there, and only if they are all',
    () {
      var out = NoteOutbox(dir);
      expect(out.bin(id), isFalse, reason: 'nothing waits');
      write(out, 'T');
      out
        ..bin(id)
        ..keep(id);
      out = NoteOutbox(dir);
      final b = Fake();
      expect(go(out, b), isA<CameBin>());
      // another device wrote in it meanwhile: nobody here has seen that
      b.store('T and more');
      write(out, 'Tea', const NoteBase('T', 1));
      out.bin(id);
      expect((go(out, b) as CameKept).note.body, 'T and more\nTea');
      // a letter takes it out of the bin
      write(out, 'T');
      out.bin(id);
      write(out, 'To');
      expect(out[id]!.bin, isFalse);
    },
  );

  test('another database at the same box: every save is merged there', () {
    final out = NoteOutbox(null);
    write(out, 'Tea', const NoteBase('T', 5));
    out.newDatabase(const NoteBox(host: 'other.example', epoch: 8));
    expect(out[id]!.base!.rev, 5, reason: 'not its box');
    out.newDatabase(const NoteBox(host: 'box.example', epoch: 8));
    expect(out[id]!.base, const NoteBase('T', 0));
  });
}
