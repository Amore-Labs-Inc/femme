/// A made-up photo library for tests and stills: no photo of anybody, only coloured squares.
library;

import 'dart:async';
import 'dart:math' as math;
import 'dart:typed_data';

import 'package:femme_mobile/ui/photos/library.dart';

class FakeShelf implements PhotoShelf {
  FakeShelf({this.count = 20000, this.answer = PhotoAccess.all, this.now});
  int count;

  /// What the owner says when iOS asks; [now] what was said before.
  PhotoAccess answer;
  PhotoAccess? now;

  /// What the tray asked for: pages, small pictures, those stopped, whole files.
  final pages = <int>[], small_ = <String>[], stopped = <String>[];
  final wholes = <String>[], stoppedWholes = <String>[];
  int asks = 0, opens = 0, chooses = 0;

  /// Files that wait until they are told to come (as from iCloud), and how they tell of it.
  final held = <String, Completer<(String, Uint8List)>>{};
  final parts = <String, void Function(double)>{};
  bool isHeld = false;

  /// The small pictures are rough at first; [sharpen] sends the sharp one after.
  bool isRough = false;

  void sharpen(int n) => _sharper.add(('p$n', square(n + 1)));

  /// Moves all photos on by so many: a new one is the first.
  int fresh = 0;

  final _changed = StreamController<int>.broadcast();
  final _sharper = StreamController<(String, Uint8List)>.broadcast();

  void addOne() {
    fresh++;
    count++;
    _changed.add(count);
  }

  @override
  Future<PhotoAccess> access() async => now ?? PhotoAccess.unasked;
  @override
  Future<PhotoAccess> ask() async {
    asks++;
    return now = answer;
  }

  @override
  Future<void> choose() async {
    chooses++;
    count += 3;
  }

  @override
  Future<int> open() async {
    opens++;
    return count;
  }

  @override
  Future<List<ShelfPhoto>> list(int from, int n) async {
    pages.add(from);
    return [
      for (var i = from; i < math.min(count, from + n); i++)
        ShelfPhoto(
          'p${i - fresh}',
          at: DateTime(2026, 12, 30, 14, 5).subtract(Duration(hours: 7 * i)),
          seconds: (i - fresh) % 7 == 4 ? 12 + (i - fresh) * 9 : null,
        ),
    ];
  }

  @override
  Future<SmallPicture?> small(String id, int side) async {
    small_.add(id);
    return (bytes: square(int.parse(id.substring(1))), isSharp: !isRough);
  }

  @override
  void stopSmall(String id) => stopped.add(id);

  @override
  Future<(String, Uint8List)> whole(
    String id,
    String pick,
    void Function(double part) onPart,
  ) {
    wholes.add(id);
    parts[id] = onPart;
    final file = ('IMG_${id.substring(1)}.HEIC', Uint8List.fromList([1, 2, 3]));
    if (!isHeld) return Future.value(file);
    return (held[id] = Completer()).future;
  }

  @override
  void stopWhole(String pick) => stoppedWholes.add(pick);
  @override
  Stream<int> get changed => _changed.stream;
  @override
  Stream<(String, Uint8List)> get sharper => _sharper.stream;
}

/// A soft made-up picture as a BMP: a sky, a hill and a sun in colours of its own for every [n].
Uint8List square(int n) => _squares[n] ??= _square(n);
final _squares = <int, Uint8List>{};

Uint8List _square(int n) {
  const side = 48;
  final b = ByteData(54 + side * side * 4);
  b
    ..setUint8(0, 0x42)
    ..setUint8(1, 0x4D)
    ..setUint32(2, b.lengthInBytes, Endian.little)
    ..setUint32(10, 54, Endian.little)
    ..setUint32(14, 40, Endian.little)
    ..setInt32(18, side, Endian.little)
    ..setInt32(22, -side, Endian.little)
    ..setUint16(26, 1, Endian.little)
    ..setUint16(28, 32, Endian.little);
  final hue = n * 47 % 360 / 57.3;
  final sun = (12 + n * 7 % 24, 10 + n * 5 % 10);
  for (var y = 0; y < side; y++) {
    for (var x = 0; x < side; x++) {
      final hill = y > 30 + 6 * math.sin(x / 8 + n);
      final isSun = math.pow(x - sun.$1, 2) + math.pow(y - sun.$2, 2) < 22;
      final light = hill ? 90.0 : 150.0 + y;
      int part(double turn) =>
          (light + 55 * math.cos(hue + turn + (hill ? 1.2 : 0)))
              .clamp(0, 255)
              .toInt();
      final at = 54 + (y * side + x) * 4;
      b
        ..setUint8(at, isSun ? 215 : part(4.2))
        ..setUint8(at + 1, isSun ? 240 : part(2.1))
        ..setUint8(at + 2, isSun ? 255 : part(0))
        ..setUint8(at + 3, 255);
    }
  }
  return b.buffer.asUint8List();
}
