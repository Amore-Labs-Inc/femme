import 'dart:convert';

import 'package:flutter/cupertino.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import '../../state/files.dart';
import '../../state/file_link.dart';
import '../chat/markdown.dart';
import '../theme.dart';
import 'document.dart';
import 'hex.dart';
import 'highlight.dart';
import 'media.dart';
import 'pdf.dart';
import 'reader.dart';
import 'share.dart';
import 'text_view.dart';
import '../desk.dart';
import '../femme.dart';

/// A text file ready to draw: its lines and, for code, their highlighted runs.
typedef TextDoc = ({List<String> lines, List<List<Run>>? runs});

/// Decodes, splits and highlights; off the UI thread when the file is big.
Future<TextDoc> textDocOf(Uint8List bytes, String? language) =>
    bytes.length > (256 << 10)
    ? compute(_prepare, (bytes: bytes, language: language))
    : Future.value(_prepare((bytes: bytes, language: language)));

TextDoc _prepare(({Uint8List bytes, String? language}) a) {
  final lines = splitLines(utf8.decode(a.bytes, allowMalformed: true));
  return (lines: lines, runs: highlightLines(lines, a.language));
}

/// A file on its own page: size rules first, then the read, then the viewer its kind asks for.
/// Share in the bar once the bytes are in. Links of a document open on top of it.
class FileViewerPage extends StatefulWidget {
  const FileViewerPage({
    super.key,
    required this.tree,
    required this.path,
    this.len,
    this.cwd = '',
    this.at,
    this.written,
    this.onClose,
  });

  final FilesTree tree;
  final String path;

  /// The size as listed; null for a link, which says none.
  final int? len;

  /// The chat's folder, which a [path] that is not absolute starts from.
  final String cwd;

  /// The place to open it at.
  final FileLink? at;

  /// What a link in the chat says, when it may also be meant from the top of a repository.
  final String? written;

  /// Closes the reader this page stands in; null on the Files screen.
  final VoidCallback? onClose;

  @override
  State<FileViewerPage> createState() => _FileViewerPageState();
}

enum _Phase { asking, refused, loading, shown, failed }

class _FileViewerPageState extends State<FileViewerPage> {
  _Phase _phase = _Phase.loading;
  Uint8List? _bytes;
  ViewerKind? _kind;
  TextDoc? _text;
  Object? _error;

  /// Markdown shown as its raw text.
  bool _raw = false;

  final _doc = GlobalKey<MarkdownViewState>();

  /// Where the file is: where the link says, or where the box found it ([readLinked]).
  late String _path = widget.path;

  String get _name => baseName(_path);

  @override
  void initState() {
    super.initState();
    final len = widget.len;
    if (len == null) {
      _load();
      return;
    }
    final cached = widget.tree.cache.contains(widget.path);
    final reading = widget.tree.reading(widget.path);
    // Below the lowest threshold nothing depends on the network: plan now.
    if (cached || reading || len <= askAboveCellular || len > maxRead) {
      _plan(len, askAboveCellular);
    } else {
      askAboveNow().then((above) {
        if (mounted) _plan(len, above);
      });
    }
  }

  /// The size rules with the ask threshold of the network the phone is on.
  void _plan(int len, int askAbove) {
    final plan = planOpen(
      len,
      cached: widget.tree.cache.contains(widget.path),
      reading: widget.tree.reading(widget.path),
      askAbove: askAbove,
    );
    switch (plan) {
      case OpenPlan.refuse:
        setState(() => _phase = _Phase.refused);
      case OpenPlan.ask:
        setState(() => _phase = _Phase.asking);
        WidgetsBinding.instance.addPostFrameCallback((_) => _ask(len));
      case OpenPlan.show || OpenPlan.wait || OpenPlan.read:
        _load();
    }
  }

  Future<void> _ask(int len) async {
    if (!mounted) return;
    if (await askBig(context, len)) {
      _load();
    } else if (mounted) {
      Navigator.of(context).maybePop();
    }
  }

  Future<void> _load() async {
    setState(() {
      _phase = _Phase.loading;
      _error = null;
    });
    try {
      final (:path, :bytes) = await readLinked(
        widget.tree,
        widget.path,
        cwd: widget.cwd,
        written: widget.written,
      );
      final name = baseName(path);
      final kind = shownKind(name, bytes);
      final text = kind == ViewerKind.text
          ? await textDocOf(bytes, languageFor(name))
          : null;
      if (!mounted) return;
      setState(() {
        _path = path;
        _bytes = bytes;
        _kind = kind;
        _text = text;
        _phase = _Phase.shown;
      });
    } catch (e) {
      if (mounted) {
        setState(() {
          _error = e;
          _phase = _Phase.failed;
        });
      }
    }
  }

  /// Opens a file this document links to, or goes to a place in it.
  void _follow(BuildContext context, FileLink link) {
    if (link.path.isEmpty) return _doc.currentState?.go(link);
    openFile(
      context,
      tree: widget.tree,
      cwd: widget.cwd,
      from: _folder,
      link: link,
      isInside: true,
      onClose: widget.onClose,
    );
  }

  /// The folder this file is in, absolute.
  String get _folder =>
      parentPath(_path.startsWith('/') ? _path : fullPath(widget.cwd, _path));

  /// A markdown file shown as text: rendered, with the switch to raw.
  bool get _markdown =>
      _phase == _Phase.shown && _kind == ViewerKind.text && isMarkdown(_name);

  bool get _dark =>
      _phase == _Phase.shown &&
      (_kind == ViewerKind.image ||
          _kind == ViewerKind.video ||
          _kind == ViewerKind.audio);

  @override
  Widget build(BuildContext context) {
    final bytes = _bytes;
    final onClose = widget.onClose;
    return CupertinoPageScaffold(
      backgroundColor: _dark ? backdrop : null,
      navigationBar: CupertinoNavigationBar(
        // keep the bar's own ground over a picture: its title is not read on black
        automaticBackgroundVisibility: !_dark,
        transitionBetweenRoutes: onClose == null,
        leading: onClose == null
            ? null
            : Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  if (Navigator.of(context).canPop())
                    _BarButton(
                      icon: CupertinoIcons.back,
                      label: 'Back',
                      onPressed: () => Navigator.of(context).pop(),
                    ),
                  _BarButton(
                    icon: CupertinoIcons.xmark,
                    label: 'Close',
                    onPressed: onClose,
                  ),
                ],
              ),
        middle: Text(_name, overflow: TextOverflow.ellipsis),
        trailing: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (_markdown)
              CupertinoButton(
                key: const Key('md-toggle'),
                padding: EdgeInsets.zero,
                minimumSize: const Size(44, 44),
                onPressed: () {
                  HapticFeedback.selectionClick();
                  setState(() => _raw = !_raw);
                },
                child: Icon(
                  _raw
                      ? CupertinoIcons.doc_richtext
                      : CupertinoIcons.doc_plaintext,
                  semanticLabel: _raw ? 'Rendered' : 'Raw text',
                ),
              ),
            Builder(
              builder: (bctx) => CupertinoButton(
                padding: EdgeInsets.zero,
                minimumSize: const Size(44, 44),
                onPressed: bytes == null
                    ? null
                    : () {
                        HapticFeedback.selectionClick();
                        markUsed(bctx, 'files: share');
                        shareBytes(bctx, _name, bytes);
                      },
                child: const Icon(CupertinoIcons.share, semanticLabel: 'share'),
              ),
            ),
          ],
        ),
      ),
      // a picture and a film fill the screen; all else is read on paper
      child: _dark
          ? SafeArea(bottom: false, child: _body(context))
          : DeskBody(child: _body(context)),
    );
  }

  Widget _body(BuildContext context) {
    switch (_phase) {
      case _Phase.asking:
        return _Note(
          text: 'This file is ${humanSize(widget.len!)}.',
          action: 'Open',
          onAction: _load,
        );
      case _Phase.refused:
        return _Note(text: refuseText(widget.len!));
      case _Phase.loading:
        return const Center(child: CupertinoActivityIndicator());
      case _Phase.failed:
        final why = whyNot(_name, _error!);
        return _Note(
          text: why.text,
          action: why.again ? 'Try again' : null,
          onAction: _load,
        );
      case _Phase.shown:
        break;
    }
    final body = fileBody(
      name: _name,
      kind: _kind!,
      bytes: _bytes!,
      text: _text,
      raw: _raw,
      at: widget.at,
      doc: _doc,
    );
    if (!_markdown) return body;
    return FileLinks(
      open: _follow,
      picture: (link, alt) => DocPicture(
        tree: widget.tree,
        path: boxPath(link.path, from: _folder, cwd: widget.cwd),
        alt: alt,
      ),
      child: body,
    );
  }
}

/// The view for a file's bytes once read: [kind] from [shownKind], [text] from [textDocOf] for
/// text. Markdown renders unless [raw]. [at] is the place to open it at, [doc] the key of the
/// rendered document.
Widget fileBody({
  required String name,
  required ViewerKind kind,
  required Uint8List bytes,
  TextDoc? text,
  bool raw = false,
  FileLink? at,
  GlobalKey<MarkdownViewState>? doc,
}) => switch (kind) {
  ViewerKind.image => ImageView(bytes: bytes),
  ViewerKind.svg => SvgView(bytes: bytes),
  ViewerKind.text when isMarkdown(name) && !raw => MarkdownView(
    key: doc,
    at: at,
    text: utf8.decode(bytes, allowMalformed: true),
  ),
  ViewerKind.text => LinesView(
    lines: text!.lines,
    runs: text.runs,
    line: at?.line,
  ),
  ViewerKind.video => MediaView(name: name, bytes: bytes),
  ViewerKind.audio => MediaView(name: name, bytes: bytes, audio: true),
  ViewerKind.pdf => PdfPages(name: name, bytes: bytes),
  ViewerKind.binary => HexView(
    bytes: bytes,
    note: viewerKind(name) == ViewerKind.text && bytes.length > textMax
        ? 'Text over ${humanSize(textMax)}: first ${humanSize(headBytes)} as hex.'
        : null,
  ),
};

/// A centred line, with a button under it.
class _Note extends StatelessWidget {
  const _Note({required this.text, this.action, this.onAction});
  final String text;
  final String? action;
  final VoidCallback? onAction;

  @override
  Widget build(BuildContext context) => Center(
    child: Padding(
      padding: const EdgeInsets.all(24),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(
            text,
            textAlign: TextAlign.center,
            style: TextStyle(color: FemmeColors.mutedC.resolveFrom(context)),
          ),
          if (action != null) ...[
            const SizedBox(height: 16),
            _FlatButton(label: action!, onPressed: onAction),
          ],
        ],
      ),
    ),
  );
}

/// A button of the bar, 44 pt.
class _BarButton extends StatelessWidget {
  const _BarButton({
    required this.icon,
    required this.label,
    required this.onPressed,
  });
  final IconData icon;
  final String label;
  final VoidCallback onPressed;

  @override
  Widget build(BuildContext context) => CupertinoButton(
    padding: EdgeInsets.zero,
    minimumSize: const Size(44, 44),
    onPressed: onPressed,
    child: Icon(icon, semanticLabel: label),
  );
}

/// The page's action: a filled accent button with 12 pt corners, 44 pt tall.
class _FlatButton extends StatelessWidget {
  const _FlatButton({required this.label, this.onPressed});
  final String label;
  final VoidCallback? onPressed;

  @override
  Widget build(BuildContext context) => CupertinoButton.filled(
    minimumSize: const Size(120, 44),
    borderRadius: const BorderRadius.all(Radius.circular(12)),
    onPressed: onPressed == null
        ? null
        : () {
            HapticFeedback.selectionClick();
            onPressed!();
          },
    child: Text(label),
  );
}
