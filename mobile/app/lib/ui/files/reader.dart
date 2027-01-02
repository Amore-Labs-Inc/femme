/// The reader: a file a link points at, over the chat, opened and closed the way a picture is.
library;

import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/cupertino.dart';
import 'package:flutter_svg/flutter_svg.dart';

import '../../net/rpc.dart';
import '../../state/box.dart';
import '../../state/chat.dart';
import '../../state/files.dart';
import '../../state/file_link.dart';
import '../femme.dart';
import '../media/lightbox.dart';
import '../theme.dart';
import 'viewer.dart';

bool _isMissing(Object e) =>
    e is FemmeError &&
    (e.msg.startsWith('no such file') || e.msg == 'not a folder');

/// Reads the file at [path]. Agents write paths from the top of a repository too, wherever the
/// chat's folder is: when nothing is at [path], the box looks for [written] in the chat's
/// repositories. Says where the file was.
Future<({String path, Uint8List bytes})> readLinked(
  FilesTree tree,
  String path, {
  required String cwd,
  String? written,
}) async {
  try {
    return (path: path, bytes: await tree.read(path));
  } on FemmeError catch (e) {
    if (written == null || !_isMissing(e)) rethrow;
    final there = await _find(tree, written);
    if (there == null) rethrow;
    final found = boxPath(there, from: cwd, cwd: cwd);
    if (found == path) rethrow;
    return (path: found, bytes: await tree.read(found));
  }
}

/// Where the chat's repositories have [written], or null: also from a box that cannot look.
Future<String?> _find(FilesTree tree, String written) async {
  try {
    final text = Uri.encodeComponent(written);
    final said = await boardCall(
      tree.requester.req,
      'GET',
      '/api/code/find?sid=${tree.sid}&text=$text',
    );
    return switch (jsonDecode(said)) {
      {'kind': 'file', 'root': final String root, 'path': final String path} =>
        '$root/$path',
      _ => null,
    };
  } on Exception {
    return null;
  }
}

/// Why `name` cannot be shown, in one sentence, and whether another try may help.
({String text, bool again}) whyNot(String name, Object e) {
  if (e is! FemmeError) {
    return (text: 'No answer from the box (${errorText(e)}).', again: true);
  }
  final m = e.msg;
  // the box's own words: `crates/femmed/src/front/fs.rs`
  if (_isMissing(e)) {
    return (
      text: '$name is not there. It may have been moved or deleted.',
      again: false,
    );
  }
  if (m == 'a folder, not a file') {
    return (text: '$name is a folder, not a file.', again: false);
  }
  if (m == 'that path is outside the home folder') {
    return (
      text: '$name lies outside the home folder, where FEMME reads nothing.',
      again: false,
    );
  }
  if (m == 'permission denied') {
    return (text: '$name cannot be read: permission denied.', again: false);
  }
  if (m.startsWith('files over')) {
    return (
      text:
          '$name is too big: the box sends at most ${humanSize(maxRead)} at once.',
      again: false,
    );
  }
  return (text: 'Could not read $name: ${errorText(e)}.', again: true);
}

/// Opens the file [link] points at, which stands in the folder [from] of the chat whose folder is
/// [cwd]. A picture or a film opens as an attached one does; all else in the reader, or, from
/// within it ([onClose] closes it), on top of the document that is open.
void openFile(
  BuildContext context, {
  required FilesTree tree,
  required String cwd,
  required String from,
  required FileLink link,
  bool isInside = false,
  VoidCallback? onClose,
}) {
  final path = boxPath(link.path, from: from, cwd: cwd);
  final name = baseName(path);
  final written = isInside || link.path.startsWith(RegExp('[/~]'))
      ? null
      : link.path;
  markUsed(context, 'reader');
  final kind = viewerKind(name);
  if (kind case ViewerKind.image || ViewerKind.svg || ViewerKind.video) {
    showLightboxOf(
      context,
      bytes: readLinked(
        tree,
        path,
        cwd: cwd,
        written: written,
      ).then((r) => r.bytes),
      name: name,
      why: (e) => whyNot(name, e).text,
      video: kind == ViewerKind.video,
    );
  } else if (isInside) {
    Navigator.of(context).push(
      CupertinoPageRoute<void>(
        builder: (_) => FileViewerPage(
          tree: tree,
          path: path,
          cwd: cwd,
          at: link,
          onClose: onClose,
        ),
      ),
    );
  } else {
    openOver(
      context,
      _Reader(tree: tree, path: path, cwd: cwd, at: link, written: written),
    );
  }
}

class _Reader extends StatefulWidget {
  const _Reader({
    required this.tree,
    required this.path,
    required this.cwd,
    required this.at,
    this.written,
  });
  final FilesTree tree;
  final String path;
  final String cwd;
  final FileLink at;
  final String? written;

  @override
  State<_Reader> createState() => _ReaderState();
}

class _ReaderState extends State<_Reader> {
  final _pages = GlobalKey<NavigatorState>();

  /// How far the finger has moved the whole page down.
  double _dy = 0;
  bool _isHeld = false;

  /// How far the text is pulled down beyond its start.
  double _pull = 0;

  void _close() => Navigator.of(context).pop();

  @override
  void dispose() {
    widget.tree.dispose();
    super.dispose();
  }

  void _letGo(double velocity) {
    if (_dy > 120 || (velocity > 900 && _dy > 0)) return _close();
    setState(() {
      _isHeld = false;
      _dy = 0;
    });
  }

  /// A text at its start that is pulled down and let go closes the reader.
  bool _onScroll(ScrollNotification n) {
    if (n.metrics.axis != Axis.vertical) return false;
    final isDragged = switch (n) {
      ScrollUpdateNotification(:final dragDetails) => dragDetails != null,
      _ => false,
    };
    if (isDragged) {
      _pull = n.metrics.minScrollExtent - n.metrics.pixels;
    } else if (n is ScrollUpdateNotification || n is ScrollEndNotification) {
      final far = _pull > 90;
      _pull = 0;
      if (far) _close();
    }
    return false;
  }

  @override
  Widget build(BuildContext context) => NavigatorPopHandler<void>(
    onPopWithResult: (_) => _pages.currentState?.maybePop(),
    child: GestureDetector(
      onVerticalDragStart: (_) => setState(() => _isHeld = true),
      onVerticalDragUpdate: (d) =>
          setState(() => _dy = (_dy + d.delta.dy).clamp(0, double.infinity)),
      onVerticalDragEnd: (d) => _letGo(d.velocity.pixelsPerSecond.dy),
      onVerticalDragCancel: () => _letGo(0),
      child: AnimatedContainer(
        duration: _isHeld ? Duration.zero : const Duration(milliseconds: 180),
        curve: Curves.easeOut,
        transform: Matrix4.translationValues(0, _dy, 0),
        child: NotificationListener<ScrollNotification>(
          onNotification: _onScroll,
          child: Navigator(
            key: _pages,
            onGenerateRoute: (_) => CupertinoPageRoute<void>(
              builder: (_) => FileViewerPage(
                tree: widget.tree,
                path: widget.path,
                cwd: widget.cwd,
                at: widget.at,
                written: widget.written,
                onClose: _close,
              ),
            ),
          ),
        ),
      ),
    ),
  );
}

/// A picture of a document, read from the box; a tap enlarges it.
class DocPicture extends StatefulWidget {
  const DocPicture({
    super.key,
    required this.tree,
    required this.path,
    this.alt,
  });
  final FilesTree tree;
  final String path;
  final String? alt;

  @override
  State<DocPicture> createState() => _DocPictureState();
}

class _DocPictureState extends State<DocPicture> {
  late final Future<Uint8List> _bytes = widget.tree.read(widget.path);

  @override
  Widget build(BuildContext context) => FutureBuilder(
    future: _bytes,
    builder: (context, got) {
      final name = baseName(widget.path);
      final bytes = got.data;
      if (got.hasError) return _said(context, whyNot(name, got.error!).text);
      if (bytes == null) {
        return const SizedBox(
          height: 120,
          child: Center(child: CupertinoActivityIndicator()),
        );
      }
      final broken = _said(context, '$name cannot be drawn.');
      return GestureDetector(
        onTap: () => showLightbox(context, bytes: bytes, name: name),
        child: Semantics(
          image: true,
          label: widget.alt ?? name,
          child: viewerKind(name) == ViewerKind.svg
              ? SvgPicture.memory(bytes, errorBuilder: (_, _, _) => broken)
              : Image(
                  // no bigger in memory than it can be drawn
                  image: ResizeImage(
                    MemoryImage(bytes),
                    width:
                        (MediaQuery.sizeOf(context).width *
                                MediaQuery.devicePixelRatioOf(context))
                            .ceil(),
                    policy: ResizeImagePolicy.fit,
                  ),
                  errorBuilder: (_, _, _) => broken,
                ),
        ),
      );
    },
  );

  Widget _said(BuildContext context, String text) => Text(
    text,
    style: TextStyle(
      fontSize: 14,
      color: FemmeColors.mutedC.resolveFrom(context),
    ),
  );
}
