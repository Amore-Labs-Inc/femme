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
      for (final t in ['ftyp', 'moov', 'mdat', 'wide', 'free', 'skip'])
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
