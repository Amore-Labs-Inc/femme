import 'package:flutter/cupertino.dart';
import 'package:flutter/rendering.dart';
import 'package:markdown/markdown.dart' as md;

import '../../state/file_link.dart';
import '../chat/markdown.dart';
import '../table/data.dart';

/// The headings of a document in order, as they are drawn: without their marks.
List<String> headingsOf(String text) {
  final out = <String>[];
  void walk(List<md.Node>? nodes) {
    for (final n in nodes ?? const <md.Node>[]) {
      if (n is! md.Element) continue;
      if (RegExp(r'^h[1-6]$').hasMatch(n.tag)) {
        out.add(n.textContent);
      } else {
        walk(n.children);
      }
    }
  }

  walk(
    md.Document(extensionSet: TableBlock.github, encodeHtml: false).parse(text),
  );
  return out;
}

/// A markdown file rendered with the chat's [Md], scrolling, selectable.
class MarkdownView extends StatefulWidget {
  const MarkdownView({super.key, required this.text, this.at});
  final String text;

  /// The place to open at: a heading, or a line of the source.
  final FileLink? at;

  @override
  State<MarkdownView> createState() => MarkdownViewState();
}

class MarkdownViewState extends State<MarkdownView> {
  final _copied = _ByLine();
  final _scroll = ScrollController();
  final _doc = GlobalKey();
  late final List<String> _headings = headingsOf(widget.text);

  /// The place asked for and where that was, until the reader scrolls on: pictures above it that
  /// come in later push it down, and it is gone to again.
  ({int heading, double offset})? _aim;

  @override
  void initState() {
    super.initState();
    final at = widget.at;
    if (at != null) {
      WidgetsBinding.instance.addPostFrameCallback((_) => go(at));
    }
  }

  @override
  void dispose() {
    _scroll.dispose();
    _copied.dispose();
    super.dispose();
  }

  /// Scrolls to the heading [at] names, or to the one its line stands under. None such: stays.
  void go(FileLink at) {
    final name = at.heading;
    final line = at.line;
    final i = name != null
        ? headingNamed(_headings, name)
        : line != null
        ? headingOver(widget.text, line)
        : null;
    if (i != null && i < _headings.length) _goTo(i);
  }

  void _goTo(int heading) {
    if (!mounted || !_scroll.hasClients) return;
    final box = _drawn(heading);
    if (box == null) return;
    final to = RenderAbstractViewport.of(box).getOffsetToReveal(box, 0).offset;
    _scroll.jumpTo((to - 12).clamp(0, _scroll.position.maxScrollExtent));
    _aim = (heading: heading, offset: _scroll.offset);
  }

  bool _grown(SizeChangedLayoutNotification _) {
    final aim = _aim;
    if (aim != null) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted || !_scroll.hasClients) return;
        if (_scroll.offset == aim.offset) _goTo(aim.heading);
      });
    }
    return true;
  }

  /// The [heading]th heading on the page. The package draws the text without naming its parts,
  /// so it is found by its words: bold, and as many of the same before it as in [_headings].
  RenderObject? _drawn(int heading) {
    final words = _headings[heading];
    var before = _headings.take(heading).where((h) => h == words).length;
    RenderObject? found;
    void walk(Element e) {
      if (found != null) return;
      final w = e.widget;
      if (w is RichText &&
          w.text.toPlainText() == words &&
          _weight(w.text, null) == FontWeight.w700 &&
          before-- == 0) {
        found = e.renderObject;
        return;
      }
      e.visitChildren(walk);
    }

    _doc.currentContext?.visitChildElements(walk);
    return found;
  }

  /// The weight [span]'s first words are drawn in.
  static FontWeight? _weight(InlineSpan span, FontWeight? over) {
    final own = span.style?.fontWeight ?? over;
    if (span is! TextSpan) return null;
    if (span.text?.isNotEmpty ?? false) return own;
    for (final c in span.children ?? const <InlineSpan>[]) {
      final w = _weight(c, own);
      if (w != null) return w;
    }
    return null;
  }

  @override
  Widget build(BuildContext context) => SelectableRegion(
    selectionControls: cupertinoTextSelectionHandleControls,
    contextMenuBuilder: (context, state) =>
        CupertinoAdaptiveTextSelectionToolbar.buttonItems(
          anchors: state.contextMenuAnchors,
          buttonItems: state.contextMenuButtonItems,
        ),
    // the paper reaches the bottom under a short text too
    child: SizedBox.expand(
      child: SingleChildScrollView(
        controller: _scroll,
        padding: EdgeInsets.fromLTRB(
          16,
          12,
          16,
          16 + MediaQuery.paddingOf(context).bottom,
        ),
        child: NotificationListener<SizeChangedLayoutNotification>(
          onNotification: _grown,
          child: SizeChangedLayoutNotifier(
            // scrolling moves what is drawn; without this it drew a long document anew each frame
            child: RepaintBoundary(
              key: _doc,
              child: SelectionContainer(
                delegate: _copied,
                child: Md(widget.text),
              ),
            ),
          ),
        ),
      ),
    ),
  );
}

/// Copies each paragraph to a line of its own: left to itself Flutter runs the texts of a page
/// together without a space.
class _ByLine extends StaticSelectionContainerDelegate {
  @override
  SelectedContent? getSelectedContent() {
    final text = StringBuffer();
    double? bottom;
    for (final s in selectables) {
      final part = s.getSelectedContent()?.plainText ?? '';
      if (part.isEmpty || s.boundingBoxes.isEmpty) continue;
      final box = MatrixUtils.transformRect(
        s.getTransformTo(null),
        s.boundingBoxes.reduce((a, b) => a.expandToInclude(b)),
      );
      // a bullet and its words stand on one line
      if (bottom != null) text.write(box.top < bottom - 1 ? ' ' : '\n');
      text.write(part);
      bottom = box.bottom;
    }
    return text.isEmpty ? null : SelectedContent(plainText: '$text');
  }
}
