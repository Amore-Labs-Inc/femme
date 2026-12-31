/// The phone's own photos, newest first, for the tray under the message box.
library;

import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import '../../net/rpc.dart';
import '../chat/attachments.dart';

/// What the owner answered to iOS's question for the photos.
enum PhotoAccess { unasked, all, some, none }

/// One photo or video, without its picture.
@immutable
class ShelfPhoto {
  const ShelfPhoto(this.id, {this.at, this.seconds});
  final String id;
  final DateTime? at;

  /// How long a video is; null: a photo.
  final int? seconds;
  bool get isVideo => seconds != null;
}

/// A photo as the grid shows it; a rough one may be followed by a sharp one.
typedef SmallPicture = ({Uint8List bytes, bool isSharp});

/// What the tray asks the phone.
abstract interface class PhotoShelf {
  Future<PhotoAccess> access();

  /// Puts iOS's question; it does so once in an app's life, after that this is [access].
  Future<PhotoAccess> ask();

  /// iOS's sheet to give the app more photos, where it was given [PhotoAccess.some].
  Future<void> choose();

  /// Looks at the library anew: how many photos there are.
  Future<int> open();
  Future<List<ShelfPhoto>> list(int from, int count);

  /// A picture that covers a square of [side] pixels; null: there is none.
  Future<SmallPicture?> small(String id, int side);
  void stopSmall(String id);

  /// The whole file, as it looks in Photos. [pick] names this try, for [stopWhole].
  Future<(String, Uint8List)> whole(
    String id,
    String pick,
    void Function(double part) onPart,
  );
  void stopWhole(String pick);

  /// The library changed: how many photos there are now.
  Stream<int> get changed;

  /// A better picture than the one [small] answered with.
  Stream<(String, Uint8List)> get sharper;

  /// This phone's, or null where there is none (Android): the system's picker does it there.
  static PhotoShelf? get current =>
      forTest ??
      (defaultTargetPlatform == TargetPlatform.iOS && !kIsWeb
          ? _shelf ??= _ChannelShelf()
          : null);
  static PhotoShelf? _shelf;
  @visibleForTesting
  static PhotoShelf? forTest;
}

/// `ios/Runner/PhotoShelf.swift`.
class _ChannelShelf implements PhotoShelf {
  _ChannelShelf() {
    _channel.setMethodCallHandler(_heard);
  }
  static const _channel = MethodChannel('femme/photos');
  final _changed = StreamController<int>.broadcast();
  final _sharper = StreamController<(String, Uint8List)>.broadcast();
  final _parts = <String, void Function(double)>{};

  Future<void> _heard(MethodCall call) async {
    final a = call.arguments;
    switch (call.method) {
      case 'changed':
        _changed.add(a as int);
      case 'sharper':
        _sharper.add(((a as Map)['id'] as String, a['bytes'] as Uint8List));
      case 'part':
        _parts[(a as Map)['pick']]?.call((a['part'] as num).toDouble());
    }
  }

  static PhotoAccess _access(String? word) => switch (word) {
    'all' => PhotoAccess.all,
    'some' => PhotoAccess.some,
    'unasked' => PhotoAccess.unasked,
    _ => PhotoAccess.none,
  };

  @override
  Future<PhotoAccess> access() async =>
      _access(await _channel.invokeMethod<String>('access'));
  @override
  Future<PhotoAccess> ask() async =>
      _access(await _channel.invokeMethod<String>('ask'));
  @override
  Future<void> choose() => _channel.invokeMethod<void>('choose');
  @override
  Future<int> open() async => await _channel.invokeMethod<int>('open') ?? 0;

  @override
  Future<List<ShelfPhoto>> list(int from, int count) async => [
    for (final p
        in await _channel.invokeListMethod<Map<Object?, Object?>>('list', {
              'from': from,
              'count': count,
            }) ??
            const <Map<Object?, Object?>>[])
      ShelfPhoto(
        p['id']! as String,
        seconds: p['seconds'] as int?,
        at: switch (p['at']) {
          final int ms => DateTime.fromMillisecondsSinceEpoch(ms),
          _ => null,
        },
      ),
  ];

  @override
  Future<SmallPicture?> small(String id, int side) async {
    final a = await _channel.invokeMethod<Map<Object?, Object?>>('small', {
      'id': id,
      'side': side,
    });
    if (a == null) return null;
    return (bytes: a['bytes'] as Uint8List, isSharp: a['sharp'] == true);
  }

  @override
  void stopSmall(String id) =>
      _channel.invokeMethod<void>('stopSmall', {'id': id}).ignore();

  @override
  Future<(String, Uint8List)> whole(
    String id,
    String pick,
    void Function(double part) onPart,
  ) async {
    _parts[pick] = onPart;
    File? file;
    try {
      final r = (await _channel.invokeMapMethod<String, String>('whole', {
        'id': id,
        'pick': pick,
      }))!;
      file = File(r['path']!);
      return (r['name']!, await file.readAsBytes());
    } on PlatformException catch (e) {
      throw FemmeError('Photos', e.message ?? 'Photos did not hand it over');
    } finally {
      _parts.remove(pick);
      file?.delete().ignore();
    }
  }

  @override
  void stopWhole(String pick) =>
      _channel.invokeMethod<void>('stopWhole', {'pick': pick}).ignore();

  @override
  Stream<int> get changed => _changed.stream;
  @override
  Stream<(String, Uint8List)> get sharper => _sharper.stream;
}

/// A photo ticked in the tray, on its way into a message.
class ShelfFile implements FileSource {
  ShelfFile(this.shelf, this.photo, this.small) : _pick = 'pick-${_picks++}';
  final PhotoShelf shelf;
  final ShelfPhoto photo;
  final String _pick;
  static int _picks = 0;

  @override
  final Uint8List? small;
  @override
  String get id => photo.id;
  @override
  Future<(String, Uint8List)> read(void Function(double part) onPart) =>
      shelf.whole(id, _pick, onPart);
  @override
  void stop() => shelf.stopWhole(_pick);
}
