/// The newest photos, in the place of the keyboard: a tap puts one into the message, a second
/// takes it out.
library;

import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/cupertino.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import '../chat/attachments.dart';
import '../chat/look.dart';
import '../home/shapes.dart';
import '../theme.dart';
import 'library.dart';

class PhotoTray extends StatefulWidget {
  const PhotoTray({
    super.key,
    required this.scroll,
    required this.shelf,
    required this.files,
    required this.access,
    required this.count,
    required this.rest,
    required this.isTall,
    required this.onClose,
    required this.onLower,
  });

  /// The sheet's: a drag makes the tray taller first and then moves the photos.
  final ScrollController scroll;
  final PhotoShelf shelf;
  final DraftFiles files;
  final PhotoAccess access;
  final int count;

  /// How high it stands when nobody drags it, and whether it is well above that now.
  final double rest;
  final ValueListenable<bool> isTall;
  final VoidCallback onClose, onLower;

  @override
  State<PhotoTray> createState() => _PhotoTrayState();
}

class _PhotoTrayState extends State<PhotoTray> {
  /// How many photos are asked for at once, and how many small pictures are kept.
  static const _page = 90, _kept = 240;
  static const _gap = 2.0, _side = 8.0, _button = 48.0, _radius = 38.0;

  late int _count = widget.count;
  var _pages = <int, List<ShelfPhoto>>{};
  final _asked = <int>{};
  final _pictures = <String, SmallPicture>{};
  late final StreamSubscription<int> _changes;
  int _turn = 0, _last = 0;

  @override
  void initState() {
    super.initState();
    _changes = widget.shelf.changed.listen(_anew);
  }

  @override
  void dispose() {
    _changes.cancel();
    super.dispose();
  }

  /// The photo at [i], or null while the phone looks it up.
  ShelfPhoto? _at(int i) {
    final n = _last = i ~/ _page;
    final page = _pages[n];
    if (page == null) {
      if (_asked.add(n)) _ask(n);
      return null;
    }
    return i % _page < page.length ? page[i % _page] : null;
  }

  Future<void> _ask(int n) async {
    final turn = _turn;
    try {
      final page = await widget.shelf.list(n * _page, _page);
      if (mounted && turn == _turn) setState(() => _pages[n] = page);
    } on Object {
      // asked again when it is next on the screen
    } finally {
      if (turn == _turn) _asked.remove(n);
    }
  }

  /// The library changed (a screenshot, a photo gone): what is on the screen is read again before
  /// it is swapped, so nothing blinks.
  Future<void> _anew(int count) async {
    final turn = ++_turn;
    _asked.clear();
    final pages = <int, List<ShelfPhoto>>{};
    for (final n in {math.max(0, _last - 1), _last, _last + 1}) {
      if (n * _page < count) {
        pages[n] = await widget.shelf.list(n * _page, _page);
      }
    }
    if (!mounted || turn != _turn) return;
    setState(() {
      _count = count;
      _pages = pages;
    });
  }

  void _keep(String id, SmallPicture picture) {
    _pictures.remove(id);
    _pictures[id] = picture;
    if (_pictures.length > _kept) _pictures.remove(_pictures.keys.first);
  }

  void _tap(ShelfPhoto photo) {
    HapticFeedback.selectionClick();
    final files = widget.files;
    for (final f in files.files) {
      if (f.source?.id == photo.id) return files.remove(f);
    }
    final why = files.addFrom(
      ShelfFile(widget.shelf, photo, _pictures[photo.id]?.bytes),
      photo.isVideo ? 'Video' : 'Photo',
    );
    if (why != null) toast(context, why);
  }

  Future<void> _from(String source) async {
    final notes = await pickInto(context, widget.files, from: source);
    if (mounted && notes.isNotEmpty) toast(context, notes.join('\n'));
  }

  Future<void> _choose() async {
    await widget.shelf.choose();
    final count = await widget.shelf.open();
    if (mounted) await _anew(count);
  }

  @override
  Widget build(BuildContext context) {
    final media = MediaQuery.of(context);
    final sides = EdgeInsets.fromLTRB(
      math.max(_side, media.viewPadding.left),
      0,
      math.max(_side, media.viewPadding.right),
      _side,
    );
    return LayoutBuilder(
      builder: (context, room) {
        // lower than its rest it is on its way down (or up): it moves as a whole then
        final height = math.max(room.maxHeight, widget.rest);
        final width = room.maxWidth - sides.horizontal;
        final across = math.max(3, (width / 120).floor());
        final tile = (width - _gap * (across - 1)) / across;
        final side = (tile * media.devicePixelRatio).ceil();
        return ClipRect(
          child: OverflowBox(
            alignment: Alignment.topCenter,
            minHeight: height,
            maxHeight: height,
            child: Stack(
              fit: StackFit.expand,
              children: [
                // over the message box it hides the page beside it too
                ValueListenableBuilder(
                  valueListenable: widget.isTall,
                  builder: (context, isTall, _) => IgnorePointer(
                    child: AnimatedOpacity(
                      opacity: isTall ? 1 : 0,
                      duration: const Duration(milliseconds: 160),
                      child: DecoratedBox(
                        decoration: BoxDecoration(
                          color: FemmeColors.deskC.resolveFrom(context),
                          borderRadius: const BorderRadius.vertical(
                            top: Radius.circular(_radius + _side),
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
                Padding(
                  padding: sides,
                  child: DecoratedBox(
                    key: const ValueKey('photo-tray'),
                    decoration: softBox(context, radius: _radius),
                    child: ClipRRect(
                      borderRadius: BorderRadius.circular(_radius),
                      child: Stack(
                        fit: StackFit.expand,
                        children: [
                          _photos(context, across, side),
                          const Positioned(
                            top: 7,
                            left: 0,
                            right: 0,
                            child: IgnorePointer(child: Center(child: _Grip())),
                          ),
                          Positioned(
                            top: 10,
                            left: 10,
                            child: RoundButton(
                              key: const ValueKey('photos-close'),
                              icon: CupertinoIcons.xmark,
                              label: 'Close photos',
                              size: 40,
                              onPressed: widget.onClose,
                            ),
                          ),
                          Positioned(
                            left: 14,
                            bottom: 14,
                            child: RoundButton(
                              key: const ValueKey('photos-camera'),
                              icon: CupertinoIcons.camera,
                              label: 'Camera',
                              size: _button,
                              onPressed: () => _from('camera'),
                            ),
                          ),
                          Positioned(
                            right: 14,
                            bottom: 14,
                            child: RoundButton(
                              key: const ValueKey('photos-library'),
                              icon: CupertinoIcons.search,
                              label: 'Search all photos',
                              size: _button,
                              onPressed: () => _from('photos'),
                            ),
                          ),
                          Positioned(
                            left: 14 + _button + 8,
                            right: 14 + _button + 8,
                            bottom: 14,
                            child: ValueListenableBuilder(
                              valueListenable: widget.isTall,
                              builder: (context, isTall, _) => isTall
                                  ? Center(
                                      child: _Done(onPressed: widget.onLower),
                                    )
                                  : const SizedBox.shrink(),
                            ),
                          ),
                        ],
                      ),
                    ),
                  ),
                ),
              ],
            ),
          ),
        );
      },
    );
  }

  Widget _photos(BuildContext context, int across, int side) =>
      ListenableBuilder(
        listenable: widget.files,
        builder: (context, _) => CustomScrollView(
          controller: widget.scroll,
          slivers: [
            if (widget.access == PhotoAccess.some)
              SliverToBoxAdapter(child: _Some(onChoose: _choose)),
            SliverGrid.builder(
              gridDelegate: SliverGridDelegateWithFixedCrossAxisCount(
                crossAxisCount: across,
                mainAxisSpacing: _gap,
                crossAxisSpacing: _gap,
              ),
              itemCount: _count,
              itemBuilder: (context, i) {
                final photo = _at(i);
                if (photo == null) return const _Empty();
                return _Tile(
                  key: ValueKey(photo.id),
                  shelf: widget.shelf,
                  photo: photo,
                  side: side,
                  known: _pictures[photo.id],
                  onPicture: (p) => _keep(photo.id, p),
                  place: widget.files.placeOf(photo.id),
                  onTap: () => _tap(photo),
                );
              },
            ),
            if (_count == 0 && widget.access == PhotoAccess.all)
              const SliverToBoxAdapter(child: _None()),
            // the last row can be moved out from under the buttons
            const SliverToBoxAdapter(child: SizedBox(height: _button + 28)),
          ],
        ),
      );
}

class _Empty extends StatelessWidget {
  const _Empty();
  @override
  Widget build(BuildContext context) =>
      ColoredBox(color: FemmeColors.washC.resolveFrom(context));
}

/// White with an edge of its own, dark or light: it lies on the photos.
class _Grip extends StatelessWidget {
  const _Grip();
  @override
  Widget build(BuildContext context) => Container(
    key: const ValueKey('photos-grip'),
    width: 44,
    height: 5,
    decoration: BoxDecoration(
      color: FemmeColors.paper,
      borderRadius: BorderRadius.circular(3),
      boxShadow: const [BoxShadow(color: Color(0x66000000), blurRadius: 4)],
    ),
  );
}

/// Back to the message, from a tray drawn up over it.
class _Done extends StatelessWidget {
  const _Done({required this.onPressed});
  final VoidCallback onPressed;
  @override
  Widget build(BuildContext context) => CupertinoButton(
    key: const ValueKey('photos-done'),
    padding: const EdgeInsets.symmetric(horizontal: 22),
    minimumSize: const Size(44, _PhotoTrayState._button),
    borderRadius: BorderRadius.circular(_PhotoTrayState._button / 2),
    color: FemmeColors.deepC,
    onPressed: onPressed,
    child: Text(
      'Done',
      maxLines: 1,
      style: TextStyle(
        fontSize: 17,
        color: FemmeColors.onDeepC.resolveFrom(context),
      ),
    ),
  );
}

/// Over the photos, beside the X: FEMME was given only some of them.
class _Some extends StatelessWidget {
  const _Some({required this.onChoose});
  final VoidCallback onChoose;
  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(66, 20, 24, 2),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          'FEMME sees only the photos you chose for it.',
          style: TextStyle(
            fontSize: 15,
            color: FemmeColors.mutedC.resolveFrom(context),
          ),
        ),
        CupertinoButton(
          key: const ValueKey('photos-choose'),
          padding: EdgeInsets.zero,
          minimumSize: const Size(44, 44),
          onPressed: onChoose,
          child: Text(
            'Choose more',
            style: TextStyle(
              fontSize: 15,
              color: FemmeColors.linkC.resolveFrom(context),
            ),
          ),
        ),
      ],
    ),
  );
}

class _None extends StatelessWidget {
  const _None();
  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(24, 72, 24, 0),
    child: Text(
      'No photos on this phone yet.',
      textAlign: TextAlign.center,
      style: TextStyle(
        fontSize: 15,
        color: FemmeColors.mutedC.resolveFrom(context),
      ),
    ),
  );
}

class _Tile extends StatefulWidget {
  const _Tile({
    super.key,
    required this.shelf,
    required this.photo,
    required this.side,
    required this.known,
    required this.onPicture,
    required this.place,
    required this.onTap,
  });
  final PhotoShelf shelf;
  final ShelfPhoto photo;
  final int side;
  final SmallPicture? known;
  final void Function(SmallPicture) onPicture;

  /// Its number among the picked ones; null: not picked.
  final int? place;
  final VoidCallback onTap;

  @override
  State<_Tile> createState() => _TileState();
}

class _TileState extends State<_Tile> {
  late Uint8List? _picture = widget.known?.bytes;
  late bool _isSharp = widget.known?.isSharp ?? false;
  StreamSubscription<(String, Uint8List)>? _sharper;

  @override
  void initState() {
    super.initState();
    if (!_isSharp) _load();
  }

  Future<void> _load() async {
    _sharper = widget.shelf.sharper.listen((it) {
      if (it.$1 != widget.photo.id) return;
      _show((bytes: it.$2, isSharp: true));
    });
    try {
      final p = await widget.shelf.small(widget.photo.id, widget.side);
      // a rough one takes no other's place
      if (p != null && (p.isSharp || _picture == null)) _show(p);
    } on Object {
      // it stays an empty square; the photo can be picked all the same
    }
  }

  void _show(SmallPicture it) {
    if (!mounted) return;
    widget.onPicture(it);
    setState(() {
      _picture = it.bytes;
      _isSharp = it.isSharp;
    });
  }

  @override
  void dispose() {
    _sharper?.cancel();
    // the sharp one may still be coming, from iCloud too
    if (!_isSharp) widget.shelf.stopSmall(widget.photo.id);
    super.dispose();
  }

  static String _clock(int s) {
    final rest = '${s % 60}'.padLeft(2, '0');
    final minutes = s ~/ 60 % 60;
    return s < 3600
        ? '$minutes:$rest'
        : '${s ~/ 3600}:${'$minutes'.padLeft(2, '0')}:$rest';
  }

  static const _months = [
    'January', 'February', 'March', 'April', 'May', 'June', //
    'July', 'August', 'September', 'October', 'November', 'December',
  ];

  String get _said {
    final p = widget.photo;
    final at = p.at;
    return [
      p.isVideo ? 'Video, ${_clock(p.seconds!)}' : 'Photo',
      if (at != null)
        '${at.day} ${_months[at.month - 1]}, '
            '${at.hour}:${'${at.minute}'.padLeft(2, '0')}',
    ].join(', ');
  }

  @override
  Widget build(BuildContext context) {
    final picture = _picture;
    final place = widget.place;
    final deep = FemmeColors.deepC.resolveFrom(context);
    return Semantics(
      button: true,
      selected: place != null,
      label: _said,
      excludeSemantics: true,
      onTap: widget.onTap,
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: widget.onTap,
        child: Stack(
          fit: StackFit.expand,
          children: [
            if (picture == null)
              const _Empty()
            else
              Image.memory(
                picture,
                fit: BoxFit.cover,
                gaplessPlayback: true,
                errorBuilder: (_, _, _) => const _Empty(),
              ),
            if (widget.photo.isVideo)
              Positioned(
                left: 6,
                bottom: 6,
                child: _Length(_clock(widget.photo.seconds!)),
              ),
            if (place != null) ...[
              DecoratedBox(
                decoration: BoxDecoration(
                  color: const Color(0x33000000),
                  border: Border.all(color: deep, width: 3),
                ),
              ),
              Positioned(
                right: 8,
                bottom: 8,
                child: Container(
                  width: 26,
                  height: 26,
                  alignment: Alignment.center,
                  decoration: BoxDecoration(
                    color: deep,
                    shape: BoxShape.circle,
                  ),
                  child: Text(
                    '$place',
                    textScaler: TextScaler.noScaling,
                    style: TextStyle(
                      fontSize: 14,
                      fontWeight: FontWeight.w600,
                      color: FemmeColors.onDeepC.resolveFrom(context),
                    ),
                  ),
                ),
              ),
            ],
          ],
        ),
      ),
    );
  }
}

/// How long a video is, white on a dark ground: it lies on any picture.
class _Length extends StatelessWidget {
  const _Length(this.text);
  final String text;
  @override
  Widget build(BuildContext context) => DecoratedBox(
    decoration: BoxDecoration(
      color: FemmeColors.night.withValues(alpha: 0.7),
      borderRadius: BorderRadius.circular(6),
    ),
    child: Padding(
      padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 2),
      child: Text(
        text,
        textScaler: TextScaler.noScaling,
        style: const TextStyle(fontSize: 12, color: FemmeColors.paper),
      ),
    ),
  );
}
