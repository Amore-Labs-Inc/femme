/// The one way to a player. A file that calls itself a film may be a playlist, a text that sends
/// the player to an address on the web; and the chat opens a film by itself, for its first picture.
/// So only what begins like a film or a sound reaches the disk and the player.
library;

import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:video_player/video_player.dart';

import 'sniff.dart';

/// Makes the player for a file; tests hand a fake.
@visibleForTesting
VideoPlayerController Function(File file) playerOf = VideoPlayerController.file;

/// Writes [bytes] to [file] and hands a player on it, not yet opened. Throws [NotPlayable], with
/// nothing written, when they are neither film nor sound.
Future<VideoPlayerController> playerOn(File file, Uint8List bytes) async {
  if (!isPlayable(bytes)) throw const NotPlayable();
  await file.writeAsBytes(bytes, flush: true);
  return playerOf(file);
}

class NotPlayable implements Exception {
  const NotPlayable();
  @override
  String toString() => 'the file holds no film or sound';
}
