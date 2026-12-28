/// Files picked for the next prompt: picked from the camera, Photos or Files, uploaded at once
/// with `BlobPut`, shown as chips (uploading / size / failed · retry / remove).
library;

import 'dart:io';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter_svg/flutter_svg.dart';
import 'package:image_picker/image_picker.dart';
import 'package:pasteboard/pasteboard.dart';

import '../../net/link.dart';
import '../../net/rpc.dart';
import '../../state/chat.dart';
import '../../state/store.dart';
import '../keyboard.dart';
import '../media/actions.dart';
import '../media/lightbox.dart';
import '../media/sniff.dart';
import '../theme.dart';
import 'attached.dart';
import 'look.dart';
import '../femme.dart';
import '../desk.dart';

/// `MAX_BLOB_PUT`. It goes as a JSON array (~4x), so a full-size file briefly costs a few hundred MB.
const maxFileBytes = 64 * 1024 * 1024;
const maxFiles = 16;

enum UploadState { uploading, ready, failed }

class DraftFile {
  DraftFile(this.name, this.bytes);
  final String name;
  final Uint8List bytes;
  UploadState state = UploadState.uploading;
  List<int>? hash;
  String? error;

  /// A picture's pixel size from its header (null for SVG and non-pictures).
  late final ({int w, int h})? pixels = pixelSize(bytes);
}

/// `1.5 KB`, or `1.5 KB · 640x480` for a picture whose header says (the desktop's chip line).
String sizeLine(DraftFile f) {
  final p = f.pixels;
  final size = byteSize(f.bytes.length);
  return p == null ? size : '$size · ${p.w}x${p.h}';
}

/// The files of the prompt being written.
class DraftFiles extends ChangeNotifier {
  DraftFiles(this.link);
  final Requester link;
  final files = <DraftFile>[];
  bool _disposed = false;

  /// Pictures pasted so far, for their names (`paste-1.png`, `paste-2.png`, ...).
  int _pasted = 0;
  String pasteName(String ext) => 'paste-${++_pasted}.$ext';

  @override
  void dispose() {
    _disposed = true;
    super.dispose();
  }

  bool get uploading => files.any((f) => f.state == UploadState.uploading);
  bool get failed => files.any((f) => f.state == UploadState.failed);
  bool get isEmpty => files.isEmpty;

  List<Attachment> get ready => [
    for (final f in files)
      if (f.state == UploadState.ready) Attachment(f.name, f.hash!),
  ];

  /// `name`, else `name (2).ext`, … when taken.
  String _unique(String name) {
    final taken = {for (final f in files) f.name};
    if (!taken.contains(name)) return name;
    final dot = name.lastIndexOf('.');
    final stem = dot <= 0 ? name : name.substring(0, dot);
    final ext = dot <= 0 ? '' : name.substring(dot);
    for (var n = 2; ; n++) {
      final c = '$stem ($n)$ext';
      if (!taken.contains(c)) return c;
    }
  }

  /// Adds a file and uploads it. Returns why it was refused, or null.
  String? add(String name, Uint8List bytes) {
    if (files.length >= maxFiles) return 'at most $maxFiles files per message';
    if (bytes.isEmpty) return '$name is empty';
    if (bytes.length > maxFileBytes) {
      return '$name is ${byteSize(bytes.length)}: the limit is ${maxFileBytes ~/ (1024 * 1024)} MB';
    }
    final f = DraftFile(_unique(name), bytes);
    files.add(f);
    _changed();
    _upload(f);
    return null;
  }

  void remove(DraftFile f) {
    files.remove(f);
    _changed();
  }

  void retry(DraftFile f) {
    f
      ..state = UploadState.uploading
      ..error = null;
    _changed();
    _upload(f);
  }

  void clear() {
    files.clear();
    _changed();
  }

  Future<void> _upload(DraftFile f) async {
    try {
      final r = await link.req(
        Req.blobPut(f.name, f.bytes),
        timeout: const Duration(minutes: 2),
      );
      f
        ..hash = r.blobHash
        ..state = UploadState.ready;
    } catch (e) {
      f
        ..state = UploadState.failed
        ..error = errorText(e);
    }
    _changed();
  }

  void _changed() {
    if (!_disposed) notifyListeners();
  }
}

/// What the box says when a prompt names an upload it has swept since (`femmed`'s uploads.rs:
/// blobs no item refers to go at start and daily).
const uploadGone = 'its upload is gone';

bool isUploadGone(Object e) => errorText(e).contains(uploadGone);

/// Sends a prompt with the [sent] files' attachments. When the box answers that an upload is
/// gone, the files go up again (`BlobPut`) and the prompt is sent once more in place of the
/// failed bubble. Throws what the last send threw (the bubble then shows it).
Future<void> sendWithFiles(
  Store store,
  Requester link,
  String sid,
  String text, {
  PromptHow how = PromptHow.queue,
  List<DraftFile> sent = const [],
}) async {
  final attachments = [for (final f in sent) Attachment(f.name, f.hash!)];
  try {
    await store.send(sid, text, how: how, attachments: attachments);
  } catch (e) {
    if (sent.isEmpty || !isUploadGone(e)) rethrow;
    final again = <Attachment>[];
    for (final f in sent) {
      final r = await link.req(
        Req.blobPut(f.name, f.bytes),
        timeout: const Duration(minutes: 2),
      );
      f.hash = r.blobHash;
      again.add(Attachment(f.name, f.hash!));
    }
    for (final o in store.outbox) {
      if (o.sid == sid && identical(o.attachments, attachments)) {
        store.discard(o.op);
      }
    }
    await store.send(sid, text, how: how, attachments: again);
  }
}

/// The clipboard can be read where pasteboard has a plugin (not the web).
bool get canPaste => !kIsWeb;

/// Adds what the clipboard holds: a picture (`paste-<n>.<ext>`), else the copied files that are
/// paths on this device. Returns notes for the user (refusals, or that there was nothing).
Future<List<String>> pasteInto(
  DraftFiles into, {
  Future<Uint8List?> Function()? image,
  Future<List<String>> Function()? files,
}) async {
  final notes = <String>[];
  final picked = <(String, Uint8List)>[];
  try {
    final img = await (image ?? () => Pasteboard.image)();
    if (img != null && img.isNotEmpty) {
      picked.add((into.pasteName(pictureFormat(img) ?? 'png'), img));
    } else {
      for (var p in await (files ?? Pasteboard.files)()) {
        if (p.startsWith('file://')) p = Uri.parse(p).toFilePath();
        // Android hands content:// URIs, which are not files we can open.
        if (!p.startsWith('/')) continue;
        final f = File(p);
        if (!await f.exists()) continue;
        picked.add((fileName(p), await f.readAsBytes()));
      }
    }
  } on MissingPluginException {
    return ["can't read the clipboard on this device"];
  } catch (e) {
    return ["couldn't paste: $e"];
  }
  if (picked.isEmpty) {
    return ['nothing to paste: copy a picture or a file first'];
  }
  for (final (name, bytes) in picked) {
    final why = into.add(name, bytes);
    if (why != null) notes.add(why);
  }
  return notes;
}

/// Asks where to pick from (unless [from] says it: `camera`, `photos`, `files`, `paste`), then
/// adds what was picked. Returns refusal notes.
Future<List<String>> pickInto(
  BuildContext context,
  DraftFiles into, {
  String? from,
}) async {
  final source =
      from ??
      await showCupertinoModalPopup<String>(
        context: context,
        builder: (ctx) => MenuSheet(
          actions: [
            MenuAction(
              onPressed: () => Navigator.pop(ctx, 'camera'),
              child: const Text('Take Photo'),
            ),
            MenuAction(
              onPressed: () => Navigator.pop(ctx, 'photos'),
              child: const Text('Photo Library'),
            ),
            MenuAction(
              onPressed: () => Navigator.pop(ctx, 'files'),
              child: const Text('Files'),
            ),
            if (canPaste)
              MenuAction(
                onPressed: () => Navigator.pop(ctx, 'paste'),
                child: const Text('Paste'),
              ),
          ],
          cancelButton: MenuAction(
            onPressed: () => Navigator.pop(ctx),
            child: const Text('Cancel'),
          ),
        ),
      );
  if (source != null && context.mounted) {
    markUsed(context, 'attach from: $source');
  }
  final notes = <String>[];
  KeepsKeyboard.isCovered.value = true;
  try {
    final picked = <(String, Uint8List)>[];
    switch (source) {
      case 'camera':
        final x = await ImagePicker().pickImage(source: ImageSource.camera);
        if (x != null) picked.add((x.name, await x.readAsBytes()));
      case 'photos':
        // image_picker_ios 0.8.13+15's pickMultipleMedia came back empty on the owner's
        // iPhone (picker opened, nothing attached, no error); file_picker's own PHPicker
        // copies the originals and works.
        for (final f in await FilePicker.pickFiles(type: FileType.media)) {
          picked.add((f.name, await f.readAsBytes()));
        }
      case 'files':
        for (final f in await FilePicker.pickFiles()) {
          picked.add((f.name, await f.readAsBytes()));
        }
      case 'paste':
        return await pasteInto(into);
      default:
        return notes;
    }
    for (final (name, bytes) in picked) {
      final why = into.add(name, bytes);
      if (why != null) notes.add(why);
    }
  } catch (e) {
    notes.add('could not pick: $e');
  } finally {
    KeepsKeyboard.isCovered.value = false;
  }
  return notes;
}

/// The chips of the files picked so far.
class FileChips extends StatelessWidget {
  const FileChips(this.files, {super.key});
  final DraftFiles files;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: files,
    builder: (context, _) {
      if (files.isEmpty) return const SizedBox.shrink();
      return SizedBox(
        height: 64,
        child: ListView(
          scrollDirection: Axis.horizontal,
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
          children: [for (final f in files.files) _FileChip(f, files)],
        ),
      );
    },
  );
}

/// A chip's menu: Preview (a picture or video, in the lightbox), Copy image (a raster picture,
/// where the platform can), Remove.
Future<void> chipMenu(
  BuildContext context,
  DraftFile f,
  DraftFiles files,
) async {
  HapticFeedback.selectionClick();
  final raster = isPicture(f.name) && !isSvg(f.name);
  final viewable = isPicture(f.name) || isVideo(f.name);
  final pick = await showCupertinoModalPopup<String>(
    context: context,
    builder: (ctx) => MenuSheet(
      title: Text(f.name),
      actions: [
        if (viewable)
          MenuAction(
            onPressed: () => Navigator.pop(ctx, 'preview'),
            child: const Text('Preview'),
          ),
        if (raster && canCopyImage)
          MenuAction(
            onPressed: () => Navigator.pop(ctx, 'copy'),
            child: const Text('Copy image'),
          ),
        MenuAction(
          isDestructiveAction: true,
          onPressed: () => Navigator.pop(ctx, 'remove'),
          child: const Text('Remove'),
        ),
      ],
      cancelButton: MenuAction(
        onPressed: () => Navigator.pop(ctx),
        child: const Text('Cancel'),
      ),
    ),
  );
  if (!context.mounted) return;
  if (pick == 'preview') markUsed(context, 'media viewer');
  if (pick == 'copy') markUsed(context, 'media: copy image');
  switch (pick) {
    case 'preview':
      await showLightbox(
        context,
        bytes: f.bytes,
        name: f.name,
        video: isVideo(f.name),
      );
    case 'copy':
      final why = await copyImage(f.bytes);
      if (context.mounted) toast(context, why ?? 'copied');
    case 'remove':
      files.remove(f);
  }
}

class _FileChip extends StatelessWidget {
  const _FileChip(this.f, this.files);
  final DraftFile f;
  final DraftFiles files;

  static const _doc = Icon(CupertinoIcons.doc, size: 28);

  /// A small picture of what is attached; a document glyph for anything else.
  Widget _thumb() {
    if (isSvg(f.name)) {
      return SvgPicture.memory(
        f.bytes,
        width: 40,
        height: 40,
        fit: BoxFit.cover,
        errorBuilder: (_, _, _) => _doc,
      );
    }
    if (isPicture(f.name)) {
      return Image.memory(
        f.bytes,
        width: 40,
        height: 40,
        fit: BoxFit.cover,
        cacheWidth: 120,
        errorBuilder: (_, _, _) => _doc,
      );
    }
    return _doc;
  }

  @override
  Widget build(BuildContext context) {
    final failed = f.state == UploadState.failed;
    final status = switch (f.state) {
      UploadState.uploading => 'uploading…',
      UploadState.ready => sizeLine(f),
      UploadState.failed => 'failed · retry',
    };
    return GestureDetector(
      onTap: failed ? () => files.retry(f) : () => chipMenu(context, f, files),
      child: Container(
        margin: const EdgeInsets.only(right: 8),
        padding: const EdgeInsets.only(left: 4),
        clipBehavior: Clip.antiAlias,
        decoration: BoxDecoration(
          // a ground of its own: over a chat's message box it lies on the desk
          color: FemmeColors.placeC.resolveFrom(context),
          borderRadius: BorderRadius.circular(codeRadius),
          border: failed ? Border.all(color: FemmeColors.bad, width: 1) : null,
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            _thumb(),
            const SizedBox(width: 6),
            ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 140),
              child: Column(
                mainAxisAlignment: MainAxisAlignment.center,
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    f.name,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: mono(context, size: 12),
                  ),
                  Row(
                    children: [
                      if (f.state == UploadState.uploading)
                        const Padding(
                          padding: EdgeInsets.only(right: 4),
                          child: CupertinoActivityIndicator(radius: 6),
                        ),
                      Flexible(
                        child: Text(
                          failed && f.error != null
                              ? '${f.error} · retry'
                              : status,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: mono(
                            context,
                            size: 11,
                            color: failed ? badText(context) : muted(context),
                          ),
                        ),
                      ),
                    ],
                  ),
                ],
              ),
            ),
            CupertinoButton(
              padding: EdgeInsets.zero,
              minimumSize: const Size(44, 44),
              onPressed: () => files.remove(f),
              child: Icon(
                CupertinoIcons.xmark,
                size: 16,
                color: muted(context),
                semanticLabel: 'remove',
              ),
            ),
          ],
        ),
      ),
    );
  }
}
