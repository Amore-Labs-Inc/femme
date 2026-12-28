/// Two phones on one note against a real daemon: words typed while the link comes and goes and the
/// app is ended, counted at the end. Runs only when told where a THROWAWAY daemon is, never the
/// live one:
///
///     NOTES_LIVE='<femme://pair link> <another one>' NOTES_LIVE_CHAT=<a chat's id> \
///       flutter test test/notes_live_test.dart
library;

import 'dart:io';
import 'dart:math';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/state/notes/api.dart';
import 'package:femme_mobile/state/notes/notes.dart';
import 'package:femme_mobile/state/notes/outbox.dart';
import 'package:femme_mobile/state/pairing.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

/// A phone with note [id] open, as its page has it.
class Phone {
  Phone(this.pair, this.to, this.id)
    : dir = Directory.systemTemp.createTempSync('notes-live') {
    start();
  }
  final PairLink pair;
  final String to, id;
  final Directory dir;
  late Link link;
  late Notes notes;
  int? epoch;
  String text = '';
  NoteBase? base;

  void start() {
    link = Link(clientInstance: 1, minBackoff: const Duration(milliseconds: 50))
      ..onWelcome = ((e) => epoch = e)
      ..connect(pair.address, pair.token);
    notes = Notes(
      link,
      dir: dir,
      host: () => pair.address,
      epoch: () => epoch,
      linkState: link.state,
    )..watch();
    final (d, n) = (notes.draft(id), notes[id]);
    text = d?.text ?? n?.body ?? '';
    base = d != null
        ? d.base
        : n == null
        ? null
        : NoteBase.of(n);
    notes.show(id, (n) {
      if (notes.draft(id) != null || n.rev < (base?.rev ?? 0)) return;
      text = n.body;
      base = NoteBase.of(n);
    });
  }

  void type(String now) {
    text = now;
    notes.typed(id, to: to, base: base, text: now);
  }

  /// The app is gone between two letters: nothing is said to it, only its files are left.
  Future<void> end() async {
    notes.dispose();
    await link.close();
  }
}

Future<void> sleep(int ms) => Future<void>.delayed(Duration(milliseconds: ms));

void main() {
  final where = Platform.environment['NOTES_LIVE'];
  final chat = Platform.environment['NOTES_LIVE_CHAT'];
  final seed =
      int.tryParse(Platform.environment['NOTES_LIVE_SEED'] ?? '') ??
      DateTime.now().millisecondsSinceEpoch;

  test('letters typed between a save and its merged answer stay', () async {
    WidgetsFlutterBinding.ensureInitialized();
    final pair = PairLink.parse(where!.split(' ').first)!;
    final link = Link(clientInstance: 1)..connect(pair.address, pair.token);
    addTearDown(link.close);
    while (!link.isOnline) {
      await sleep(20);
    }
    final id = Notes.newId(), to = 'chat:$chat';
    final first = await askNote(link, makeNote(id, to, 'Başlık\nab\nson'));
    final out = NoteOutbox(null);
    void write(String text) => out.write(
      id,
      to: to,
      box: const NoteBox(),
      base: NoteBase.of(first),
      text: text,
    );
    write('Başlık\nabc\nson');
    final sent = out.next(id)!;
    write('Başlık\nabcde\nson');
    // another device puts a line in meanwhile
    await askNote(
      link,
      saveNote(id, 'Başlık\nab\nson\ntelefon', first.body, first.rev),
    );
    expect(out.answered(id, await askNote(link, sent)), isA<CameMore>());
    write('Başlık!\nabcde\nson');
    final now = await askNote(link, out.next(id)!);
    expect(out.answered(id, now), isA<CameSaved>());
    expect(now.body, 'Başlık!\nabcde\nson\ntelefon');
  }, skip: where == null || chat == null ? 'no throwaway daemon given' : null);

  for (final sameLine in [false, true]) {
    test(
      'two phones, ${sameLine ? 'in the same lines: no word is lost' : 'line by line: each word stands once'}',
      () async {
        WidgetsFlutterBinding.ensureInitialized();
        final r = Random(seed);
        printOnFailure('NOTES_LIVE_SEED=$seed');
        final pairs = where!.split(' ').map((l) => PairLink.parse(l)!).toList();
        final id = Notes.newId();
        final phones = [for (final p in pairs) Phone(p, 'chat:$chat', id)];
        addTearDown(() async {
          for (final p in phones) {
            await p.end();
            p.dir.deleteSync(recursive: true);
          }
        });

        Future<void> settled() async {
          for (final p in phones) {
            p.link.resume();
          }
          final until = DateTime.now().add(const Duration(seconds: 30));
          while (phones.any((p) => p.notes.unsent > 0 || !p.link.isOnline) ||
              phones.map((p) => p.text).toSet().length > 1) {
            if (DateTime.now().isAfter(until)) {
              fail(
                'not settled: ${[for (final p in phones) (p.link.isOnline, p.notes.unsent, p.notes.unsaved(id), p.text.length)]}',
              );
            }
            await sleep(50);
          }
        }

        phones.first.type('Başlık');
        await settled();
        final words = <String>[];
        var ends = 0, drops = 0;
        for (var i = 0; i < 150; i++) {
          final p = phones[r.nextInt(phones.length)];
          switch (r.nextInt(12)) {
            case 0:
              drops++;
              p.link.pause();
            case 1 || 2:
              p.link.resume();
            case 3:
              ends++;
              await p.end();
              p.start();
            default:
              final word = 'ğüş${words.length}İı';
              words.add(word);
              final lines = p.text.split('\n');
              final at = 1 + r.nextInt(lines.length);
              if (sameLine && at < lines.length) {
                lines[at] = '${lines[at]} $word';
              } else {
                lines.insert(at, r.nextBool() ? '- [ ] $word' : word);
              }
              p.type(lines.join('\n'));
          }
          // now and then long enough for a save, or for half of one
          await sleep(r.nextInt(4) == 0 ? 380 + r.nextInt(120) : r.nextInt(40));
        }
        await settled();
        final n = await askNote(phones.first.link, readNote(id));
        expect(phones.map((p) => p.text), everyElement(n.body));
        final counts = {for (final w in words) w: w.allMatches(n.body).length};
        debugPrint(
          'notes live: ${words.length} words, $drops drops, $ends ends, rev ${n.rev}, '
          'most ${counts.values.reduce(max)} times',
        );
        expect({
          for (final e in counts.entries)
            if (e.value < 1 || (!sameLine && e.value > 1)) e.key: e.value,
        }, isEmpty);
      },
      skip: where == null || chat == null ? 'no throwaway daemon given' : null,
      timeout: const Timeout(Duration(minutes: 3)),
    );
  }
}
