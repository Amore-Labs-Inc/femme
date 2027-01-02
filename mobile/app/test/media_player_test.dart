// A playlist that calls itself a film sends the player to an address on the web, and the chat opens
// a film by itself for its first picture: it must not reach the player, wherever one is made.
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:femme_mobile/ui/files/media.dart';
import 'package:femme_mobile/ui/media/lightbox.dart';
import 'package:femme_mobile/ui/media/player.dart';
import 'package:femme_mobile/ui/media/poster.dart';
import 'package:femme_mobile/ui/media/sniff.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';

import 'media_lightbox_test.dart' show FakePlayer;

Uint8List _b(Iterable<int> b) => Uint8List.fromList([...b]);

const _list =
    '#EXTM3U\n#EXTINF:4,\nhttps://evil.example/a.ts\n#EXT-X-ENDLIST\n';

final playlists = <String, Uint8List>{
  'plain': _b(utf8.encode(_list)),
  'with a BOM': _b([0xEF, 0xBB, 0xBF, ...utf8.encode(_list)]),
  'after empty lines': _b(utf8.encode('\n\r\n \n$_list')),
  'in UTF-16': _b([
    0xFF,
    0xFE,
    for (final c in _list.codeUnits) ...[c, 0],
  ]),
  'of another kind': _b(utf8.encode('[playlist]\nFile1=https://evil.example')),
  'in XML': _b(utf8.encode('<?xml version="1.0"?><MPD></MPD>')),
  'a DASH list': _b(
    utf8.encode('<MPD><BaseURL>https://evil.example/</BaseURL></MPD>'),
  ),
  'empty': _b(const []),
};

final film = _b([0, 0, 0, 24, ...'ftypmp42'.codeUnits, 0, 0, 0, 0]);

void main() {
  /// The files a player was made for.
  final played = <File>[];
  setUp(() {
    played.clear();
    playerOf = (f) {
      played.add(f);
      return FakePlayer(f, []);
    };
  });

  Future<void> wait(WidgetTester t, bool Function() until) async {
    for (var i = 0; i < 20 && !until(); i++) {
      await t.runAsync(() => Future.delayed(const Duration(milliseconds: 20)));
      await t.pump(const Duration(milliseconds: 100));
    }
  }

  test('what begins like a film or a sound', () {
    for (final MapEntry(key: what, value: b) in playlists.entries) {
      expect(isPlayable(b), isFalse, reason: what);
    }
    final real = {
      for (final t in ['ftyp', 'moov', 'mdat', 'wide', 'free', 'skip', 'pnot'])
        t: [0, 0, 0, 8, ...t.codeUnits],
      'webm': [0x1A, 0x45, 0xDF, 0xA3],
      'avi': [...'RIFF'.codeUnits, 1, 2, 3, 4, ...'AVI '.codeUnits],
      'wav': [...'RIFF'.codeUnits, 1, 2, 3, 4, ...'WAVE'.codeUnits],
      'mp3': 'ID3'.codeUnits,
      'mp3 without a tag': [0xFF, 0xFB, 0x90],
      'aac': [0xFF, 0xF1, 0x50],
      'ogg': 'OggS'.codeUnits,
      'flac': 'fLaC'.codeUnits,
    };
    for (final MapEntry(key: what, value: b) in real.entries) {
      expect(isPlayable(_b(b)), isTrue, reason: what);
    }
  });

  test('the first bytes of real films', () {
    Uint8List hex(String s) =>
        _b([for (final b in s.split(' ')) int.parse(b, radix: 16)]);
    final films = {
      'a .mov of kind qt, as an iPhone records':
          '00 00 00 14 66 74 79 70 71 74 20 20 00 00 00 00 71 74 20 20 '
          '00 00 00 08 77 69 64 65',
      'an .mp4 of kind mp42':
          '00 00 00 1c 66 74 79 70 6d 70 34 32 00 00 00 01 69 73 6f 6d '
          '6d 70 34 31 6d 70 34 32',
      'an .m4v':
          '00 00 00 20 66 74 79 70 4d 34 56 20 00 00 00 01 4d 34 56 20 '
          '6d 70 34 32 69 73 6f 6d',
      'an old .mov, its pictures first':
          '00 00 00 08 77 69 64 65 00 2a 10 08 6d 64 61 74 00 00 00 00',
      'an old .mov, its table first':
          '00 00 0b 5c 6d 6f 6f 76 00 00 00 6c 6d 76 68 64 00 00 00 00',
      'an old .mov, over 4 GB allowed':
          '00 00 00 01 6d 64 61 74 00 00 00 00 00 2a 10 10 00 00 00 00',
      'an old .mov with a preview':
          '00 00 00 14 70 6e 6f 74 b5 8a 1c 2e 00 00 50 49 43 54 00 01',
      'an .mp4 of ffmpeg, as `femmed show` sends':
          '00 00 00 20 66 74 79 70 69 73 6f 6d 00 00 02 00 69 73 6f 6d '
          '69 73 6f 32 61 76 63 31 6d 70 34 31',
      'a .webm':
          '1a 45 df a3 9f 42 86 81 01 42 f7 81 01 42 f2 81 04 42 f3 81 '
          '08 42 82 84 77 65 62 6d',
    };
    for (final MapEntry(key: what, value: head) in films.entries) {
      expect(isPlayable(hex(head)), isTrue, reason: what);
    }
  });

  test('refused, it is not written down either', () async {
    final dir = Directory.systemTemp.createTempSync('femme-player');
    addTearDown(() => dir.deleteSync(recursive: true));
    final f = File('${dir.path}/a.mp4');
    for (final b in playlists.values) {
      await expectLater(playerOn(f, b), throwsA(isA<NotPlayable>()));
    }
    expect(f.existsSync(), isFalse);
    expect(played, isEmpty);
    await playerOn(f, film);
    expect(f.readAsBytesSync(), film);
    expect(played, hasLength(1));
  });

  test(
    'the first picture in the chat: a film has one, a playlist none',
    () async {
      for (final MapEntry(key: what, value: b) in playlists.entries) {
        final c = await PosterCache(supported: true).acquire('k', b, 'a.mp4');
        expect(c, isNull, reason: what);
      }
      expect(played, isEmpty);
      final c = await PosterCache(supported: true).acquire('k', film, 'a.mp4');
      expect(c, isNotNull);
      expect(played, hasLength(1));
      played.single.deleteSync();
    },
  );

  for (final MapEntry(key: what, value: b) in playlists.entries) {
    testWidgets('over the chat: a playlist $what', (t) async {
      await t.pumpWidget(
        CupertinoApp(
          home: Builder(
            builder: (context) => CupertinoButton(
              onPressed: () =>
                  showLightbox(context, bytes: b, name: 'a.mp4', video: true),
              child: const Text('open'),
            ),
          ),
        ),
      );
      await t.tap(find.text('open'));
      final said = find.textContaining("can't play this video");
      await wait(t, () => said.evaluate().isNotEmpty);
      expect(said, findsOneWidget);
      expect(played, isEmpty);
    });

    for (final audio in [false, true]) {
      testWidgets('in Files${audio ? ', as a sound' : ''}: a playlist $what', (
        t,
      ) async {
        await t.pumpWidget(
          CupertinoApp(
            home: MediaView(
              name: audio ? 'a.mp3' : 'a.mp4',
              bytes: b,
              audio: audio,
            ),
          ),
        );
        final said = find.textContaining('Could not play it');
        await wait(t, () => said.evaluate().isNotEmpty);
        expect(said, findsOneWidget);
        expect(played, isEmpty);
      });
    }
  }

  testWidgets('in Files: a film plays', (t) async {
    await t.pumpWidget(
      CupertinoApp(
        home: MediaView(name: 'a.mp4', bytes: film),
      ),
    );
    await wait(t, () => played.isNotEmpty);
    await t.pump();
    expect(played, hasLength(1));
    expect(find.textContaining('Could not play it'), findsNothing);
    await t.pumpWidget(const SizedBox());
  });
}
