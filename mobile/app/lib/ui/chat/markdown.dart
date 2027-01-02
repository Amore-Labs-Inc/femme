/// Assistant markdown: body 16 px, code in monospace in a rounded grey box with its language at
/// the top right, links open in the browser or, to a file, in the app. Text still streaming is closed for drawing only:
/// an open fence is a code block to the end, a lone `**` is literal (desktop markdown.rs:1-8).
library;

import 'package:flutter/cupertino.dart';
import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';
import 'package:url_launcher/url_launcher.dart';

import '../../state/file_link.dart';
import '../table/data.dart';
import '../table/in_chat.dart';
import 'look.dart';

/// Opens the files that links under it point at, and reads the pictures of a document. Without
/// it above, a link to a file does nothing.
class FileLinks extends InheritedWidget {
  const FileLinks({
    super.key,
    required this.open,
    this.picture,
    required super.child,
  });

  /// Opens a file, from the place the link stands in.
  final void Function(BuildContext context, FileLink link) open;

  /// The view of a picture that lies on the box; null where none is drawn in the text.
  final Widget Function(FileLink link, String? alt)? picture;

  static FileLinks? of(BuildContext context) =>
      context.getInheritedWidgetOfExactType<FileLinks>();

  @override
  bool updateShouldNotify(FileLinks old) => false;
}

/// Opens [href]: a file in the app ([FileLinks]), all else outside it.
Future<void> openLink(BuildContext context, String? href) async {
  if (href == null || !context.mounted) return;
  final file = fileLink(href);
  if (file != null) return FileLinks.of(context)?.open(context, file);
  final u = Uri.tryParse(href);
  if (u == null || !u.hasScheme) return;
  await launchUrl(u, mode: LaunchMode.externalApplication);
}

final _fenceOpen = RegExp(r'^ {0,3}(`{3,}|~{3,})(.*)$');

/// [text] as it should be drawn while it streams: an unclosed code fence is closed at the end
/// (a code block to the end, not a swallowed message), and a `**` left open in the last
/// paragraph is escaped so it shows as it is. Finished text comes back unchanged in effect.
String closeOpen(String text) {
  String? fence;
  var paraStart = 0;
  var offset = 0;
  final lines = text.split('\n');
  for (final line in lines) {
    if (fence == null) {
      final m = _fenceOpen.firstMatch(line);
      // a backtick fence's info string may not hold a backtick
      if (m != null && !(m[1]![0] == '`' && m[2]!.contains('`'))) {
        fence = m[1];
      } else if (line.trim().isEmpty) {
        paraStart = offset + line.length + 1;
      }
    } else {
      final t = line.trimLeft();
      if (line.length - t.length <= 3 &&
          t.startsWith(fence) &&
          t.replaceAll(fence[0], '').trim().isEmpty) {
        fence = null;
        paraStart = offset + line.length + 1;
      }
    }
    offset += line.length + 1;
  }
  if (fence != null) {
    return text.endsWith('\n') ? '$text$fence' : '$text\n$fence';
  }
  if (paraStart >= text.length) return text;
  final tail = text.substring(paraStart);
  // `**` outside inline code
  final marks = <int>[];
  var inCode = false;
  for (var i = 0; i < tail.length; i++) {
    final ch = tail[i];
    if (ch == '\\') {
      i++;
    } else if (ch == '`') {
      inCode = !inCode;
    } else if (!inCode && tail.startsWith('**', i)) {
      marks.add(i);
      i++;
    }
  }
  if (marks.length.isEven) return text;
  final at = paraStart + marks.last;
  return '${text.substring(0, at)}\\*\\*${text.substring(at + 2)}';
}

/// The language a fenced block names (`language-rust` on its `code` element), if any.
String? _langOf(Object? node) {
  try {
    final cls = (node as dynamic).attributes['class'];
    if (cls is String && cls.startsWith('language-')) {
      final l = cls.substring(9).trim();
      return l.isEmpty ? null : l;
    }
  } on NoSuchMethodError {
    // a text node: an indented block has no language
  }
  return null;
}

/// A code block's box: rounded 10 pt, the grouped secondary background, no border.
BoxDecoration codeBlockDecoration(BuildContext context) => BoxDecoration(
  color: wash(context),
  borderRadius: BorderRadius.circular(codeRadius),
);

/// A code block: its language small at the top right, the code scrolling sideways.
class _CodeBlock extends MarkdownElementBuilder {
  @override
  bool isBlockElement() => true;

  @override
  Widget? visitElementAfterWithContext(
    BuildContext context,
    element,
    TextStyle? preferredStyle,
    TextStyle? parentStyle,
  ) {
    final kids = element.children;
    final lang = kids == null || kids.isEmpty ? null : _langOf(kids.first);
    var code = element.textContent;
    if (code.endsWith('\n')) code = code.substring(0, code.length - 1);
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (lang != null)
          Container(
            padding: const EdgeInsets.fromLTRB(10, 4, 8, 4),
            decoration: BoxDecoration(
              border: Border(
                bottom: BorderSide(
                  color: separator(context),
                  width: hairline(context),
                ),
              ),
            ),
            child: Text(
              lang,
              textAlign: TextAlign.right,
              style: mono(context, size: 11, color: muted(context)),
            ),
          ),
        SingleChildScrollView(
          scrollDirection: Axis.horizontal,
          padding: lang == null
              ? const EdgeInsets.all(10)
              : const EdgeInsets.fromLTRB(10, 8, 10, 10),
          child: Text(code, style: mono(context, size: 13)),
        ),
      ],
    );
  }
}

/// A table: [ChatTable].
class _Table extends MarkdownElementBuilder {
  _Table(this.look, {required this.isLive});
  final TableLook look;
  final bool isLive;

  @override
  bool isBlockElement() => true;

  @override
  Widget? visitElementAfterWithContext(
    BuildContext context,
    element,
    TextStyle? preferredStyle,
    TextStyle? parentStyle,
  ) => ChatTable(
    element.textContent,
    look: look,
    onLink: (href) => openLink(context, href),
    isLive: isLive,
  );
}

class Md extends StatelessWidget {
  const Md(this.text, {super.key, this.size = 16, this.streaming = false});
  final String text;
  final double size;

  /// The text is still being written: open fences and `**` are closed for drawing.
  final bool streaming;

  @override
  Widget build(BuildContext context) {
    final picture = FileLinks.of(context)?.picture;
    final theme = CupertinoTheme.of(context);
    final base = MarkdownStyleSheet.fromCupertinoTheme(theme);
    // The page's own text style (the phone's font at its own spacing), not a bare one: a bare
    // style has no letter spacing, and the long text then stands wider than all other text.
    final body = theme.textTheme.textStyle.copyWith(
      fontSize: size,
      height: 1.4,
      color: ink(context),
    );
    final code = mono(context, size: 13);
    final sheet = base.copyWith(
      p: body,
      listBullet: body,
      // the number's room grows with the text: at a fixed 24 pt a large `2.` broke in two
      listIndent: MediaQuery.textScalerOf(context).scale(size) * 1.6,
      a: body.copyWith(
        color: linkText(context),
        decoration: TextDecoration.underline,
      ),
      code: code.copyWith(backgroundColor: fill(context)),
      codeblockDecoration: codeBlockDecoration(context),
      codeblockPadding: const EdgeInsets.all(10),
      blockquoteDecoration: BoxDecoration(
        border: Border(left: BorderSide(color: muted(context), width: 3)),
      ),
      blockquote: body.copyWith(color: muted(context)),
      h1: body.copyWith(fontSize: size + 6, fontWeight: FontWeight.w700),
      h2: body.copyWith(fontSize: size + 4, fontWeight: FontWeight.w700),
      h3: body.copyWith(fontSize: size + 2, fontWeight: FontWeight.w700),
      h4: body.copyWith(fontWeight: FontWeight.w700),
      h5: body.copyWith(fontWeight: FontWeight.w700),
      h6: body.copyWith(fontWeight: FontWeight.w700),
      horizontalRuleDecoration: BoxDecoration(
        border: Border(
          top: BorderSide(color: separator(context), width: hairline(context)),
        ),
      ),
    );
    final cell = body.copyWith(fontSize: size - 2);
    final table = TableLook(
      cell: cell,
      head: cell.copyWith(fontWeight: FontWeight.w700),
      code: mono(context, size: 12).copyWith(backgroundColor: fill(context)),
      link: TextStyle(
        color: linkText(context),
        decoration: TextDecoration.underline,
      ),
      scaler: MediaQuery.textScalerOf(context),
    );
    return MarkdownBody(
      data: streaming ? closeOpen(text) : text,
      styleSheet: sheet,
      extensionSet: TableBlock.github,
      builders: {
        'pre': _CodeBlock(),
        TableBlock.tag: _Table(table, isLive: streaming),
      },
      onTapLink: (_, href, _) => openLink(context, href),
      imageBuilder: picture == null
          ? null
          : (uri, _, alt) => _image(uri, alt, picture),
      softLineBreak: true,
    );
  }
}

/// A picture of a document: from the box, from the web, or written into the document itself.
Widget _image(
  Uri uri,
  String? alt,
  Widget Function(FileLink link, String? alt) picture,
) {
  final file = fileLink(uri.toString());
  if (file != null) return picture(file, alt);
  Widget missing(BuildContext _, Object _, StackTrace? _) => Text(alt ?? '');
  final data = uri.data;
  return data != null
      ? Image.memory(data.contentAsBytes(), errorBuilder: missing)
      : Image.network('$uri', errorBuilder: missing);
}
