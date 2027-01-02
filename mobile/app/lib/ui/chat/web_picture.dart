/// A picture with an address on the web is never fetched by the app: text an agent only read can
/// make it write one, with what is not for others in the address. It stands as a link that says
/// where it goes; a tap opens it in the browser, holding it shows the whole address.
library;

import 'dart:async';

import 'package:flutter/cupertino.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:markdown/markdown.dart' as md;
import 'package:url_launcher/url_launcher.dart';

import '../../state/file_link.dart';
import '../../state/files.dart';
import '../../state/punycode.dart';
import '../desk.dart';
import 'look.dart';

/// Where [src] lies on the web (`http`, `https`, `//host/…`), or null when it is nothing there. A
/// host in foreign letters is in its `xn--` form, here and so wherever it is shown or opened.
Uri? webAddress(String src) {
  final s = src.trim();
  final uri = Uri.tryParse(s.startsWith('//') ? 'https:$s' : s);
  final isWeb = uri != null && (uri.isScheme('http') || uri.isScheme('https'));
  if (!isWeb || uri.host.isEmpty) return null;
  if (!uri.host.contains('%')) return uri; // foreign letters come as %XX
  try {
    final host = asciiHost(Uri.decodeComponent(uri.host));
    return host == null ? null : uri.replace(host: host);
  } on ArgumentError {
    return null; // no UTF-8
  } on FormatException {
    return null;
  }
}

/// Signs that are not seen: those that turn what follows, and those that only fill, of which many
/// at the end of the words swallowed the ' · ' before the host. The two that join letters and
/// emoji stay (U+200C, U+200D).
final _unseen = RegExp(
  r'(?![\u200C\u200D])[\p{Cc}\p{Cf}\u034F\u115F\u1160\u17B4\u17B5\u180B-\u180F'
  r'\u2028\u2029\u2065\u3164\uFFA0\uFFF0-\uFFF8\u{E0000}-\u{E0FFF}]',
  unicode: true,
);

/// What stands for a picture on the web: its words, then the host it lies on. The words are a
/// stranger's, and so is the line around them: signs or Hebrew letters there could draw the host
/// backwards or change its place with the words, so that it reads as another. Both together stand
/// between signs of their own (U+2066, U+2069), and the host once more: nothing outside turns them.
String pictureWords(String? alt, Uri address) {
  final words = (alt ?? '')
      .replaceAll(RegExp(r'\s+'), ' ')
      .replaceAll(_unseen, '')
      .trim();
  return '\u2066${words.isEmpty ? 'picture' : words} · '
      '\u2066${address.host}\u2069\u2069';
}

/// [source] without the signs that turn what follows them. The host stands apart from those before
/// it, but only 125 may be open at once: behind more of them its own are not counted any more, and
/// a line can hold any number, none of them to be seen. U+200E and U+200F stay, they open nothing
/// and Hebrew and Arabic need them.
String withoutTurning(String source) =>
    source.replaceAll(RegExp('[\u202A-\u202E\u2066-\u2069]'), '');

/// The same signs written as `&#x202E;`: they come to be only when the text is read.
class TurningSign extends md.InlineSyntax {
  TurningSign()
    : super(
        r'&#(?:x0*(?:202[a-e]|206[6-9])|0*(?:823[4-8]|829[4-7]));',
        caseSensitive: false,
      );

  @override
  bool onMatch(md.InlineParser parser, Match match) => true;
}

/// What every text is read with, before the package's own.
List<md.InlineSyntax> ownSyntaxes() => [PictureLink(), TurningSign()];

/// A picture that is itself a link: a tap follows the link, so it is the link's host that stands
/// behind its words, and the picture is left out.
class PictureLink extends md.LinkSyntax {
  PictureLink();

  @override
  md.Node createNode(
    String destination,
    String? title, {
    required List<md.Node> Function() getChildren,
  }) {
    final to = webAddress(destination);
    var isPicture = false;
    final children = [
      for (final n in getChildren())
        if (n is md.Element &&
            n.tag == 'img' &&
            webAddress(n.attributes['src'] ?? '') != null)
          () {
            isPicture = true;
            return md.Text(_linked(n.attributes['alt'], to, destination));
          }()
        else
          n,
    ];
    return super.createNode(
      // what is shown is what is opened
      isPicture && to != null ? '$to' : destination,
      title,
      getChildren: () => children,
    );
  }
}

String _linked(String? alt, Uri? to, String destination) => to != null
    ? pictureWords(alt, to)
    : alt?.trim().isNotEmpty ?? false
    ? alt!
    : destination;

/// Opens [address] in the browser.
Future<void> openWeb(Uri address) =>
    launchUrl(address, mode: LaunchMode.externalApplication);

/// The whole address, before anything goes there.
Future<void> showAddress(BuildContext context, Uri address) async {
  HapticFeedback.mediumImpact();
  final pick = await showCupertinoModalPopup<String>(
    context: context,
    builder: (ctx) => MenuSheet(
      title: Text('$address'),
      actions: [
        for (final a in const ['Open in the browser', 'Copy the address'])
          MenuAction(onPressed: () => Navigator.pop(ctx, a), child: Text(a)),
      ],
      cancelButton: MenuAction(
        onPressed: () => Navigator.pop(ctx),
        child: const Text('Cancel'),
      ),
    ),
  );
  if (pick == null) return;
  if (pick.startsWith('Open')) return openWeb(address);
  await Clipboard.setData(ClipboardData(text: '$address'));
}

/// A tap and a hold on the same words: a span takes only one recognizer, and only of a kind that
/// Flutter can name to VoiceOver, hence a tap that counts on.
class TapOrHold extends TapGestureRecognizer {
  TapOrHold({required VoidCallback onTap, required this.onHold}) {
    this.onTap = onTap;
  }
  final VoidCallback onHold;
  Timer? _hold;
  bool _isHeld = false;

  @override
  void addAllowedPointer(PointerDownEvent event) {
    super.addAllowedPointer(event);
    _isHeld = false;
    _hold?.cancel();
    _hold = Timer(kLongPressTimeout, () {
      _isHeld = true;
      resolve(GestureDisposition.accepted);
      invokeCallback('onHold', onHold);
    });
  }

  @override
  void handleTapUp({
    required PointerDownEvent down,
    required PointerUpEvent up,
  }) {
    if (!_isHeld) super.handleTapUp(down: down, up: up);
  }

  @override
  void rejectGesture(int pointer) {
    _hold?.cancel();
    super.rejectGesture(pointer);
  }

  @override
  void didStopTrackingLastPointer(int pointer) {
    _hold?.cancel();
    super.didStopTrackingLastPointer(pointer);
  }

  @override
  void dispose() {
    _hold?.cancel();
    super.dispose();
  }
}

/// A picture of a text, by where it lies. Nothing here asks the network.
class TextPicture extends StatelessWidget {
  const TextPicture({
    super.key,
    required this.src,
    required this.alt,
    required this.style,
    required this.onFile,
    this.fromBox,
  });
  final String src;
  final String? alt;

  /// The look of a link in this text.
  final TextStyle? style;

  /// Opens a file of the box.
  final VoidCallback onFile;

  /// Draws a picture that lies on the box; null where a text only links to it.
  final Widget Function(FileLink file, String? alt)? fromBox;

  Widget _link(String words, VoidCallback onTap, [VoidCallback? onHold]) =>
      Semantics(
        link: true,
        child: GestureDetector(
          onTap: onTap,
          onLongPress: onHold,
          child: Text(words, style: style),
        ),
      );

  @override
  Widget build(BuildContext context) {
    final web = webAddress(src);
    if (web != null) {
      return _link(
        pictureWords(alt, web),
        () => openWeb(web),
        () => showAddress(context, web),
      );
    }
    final file = fileLink(src);
    if (file != null) {
      return fromBox?.call(file, alt) ??
          _link(
            alt?.trim().isNotEmpty ?? false ? alt! : baseName(file.path),
            onFile,
          );
    }
    final words = Text(alt ?? '', style: TextStyle(color: muted(context)));
    final data = Uri.tryParse(src)?.data;
    if (data == null || !data.mimeType.startsWith('image/')) return words;
    try {
      return Image.memory(
        data.contentAsBytes(),
        errorBuilder: (_, _, _) => words,
      );
    } on FormatException {
      return words;
    }
  }
}
