/// A table of a message, and how wide its columns are to be.
library;

import 'dart:math' as math;

import 'package:flutter/cupertino.dart';
import 'package:flutter/gestures.dart';
import 'package:markdown/markdown.dart' as md;

import '../chat/web_picture.dart';

/// The head and the rows, each cell the marks of its words. Every row has as many cells as the
/// head.
class TableText {
  TableText(this.source, this.head, this.rows, this.aligns, this.isRowOpen);

  /// As it stands in the message.
  final String source;
  final List<List<md.Node>> head;
  final List<List<List<md.Node>>> rows;
  final List<TextAlign> aligns;

  /// No line end after the last row: while a message is written, more of it may come.
  final bool isRowOpen;

  int get columns => head.length;

  static TableText? of(String source) {
    final nodes = md.Document(
      extensionSet: md.ExtensionSet.gitHubFlavored,
      inlineSyntaxes: ownSyntaxes(),
      encodeHtml: false,
    ).parse(withoutTurning(source));
    final table = nodes.whereType<md.Element>().firstOrNull;
    if (table == null || table.tag != 'table') return null;
    final lines = [
      for (final part in table.children!.whereType<md.Element>())
        for (final row in part.children!.whereType<md.Element>())
          row.children!.whereType<md.Element>().toList(),
    ];
    if (lines.isEmpty || lines.first.isEmpty) return null;
    final n = lines.first.length;
    List<List<md.Node>> cells(List<md.Element> row) => [
      for (var i = 0; i < n; i++)
        i < row.length ? row[i].children ?? const [] : const [],
    ];
    return TableText(
      source,
      cells(lines.first),
      [for (final row in lines.skip(1)) cells(row)],
      [
        for (final c in lines.first)
          switch (c.attributes['align']) {
            'right' => TextAlign.right,
            'center' => TextAlign.center,
            _ => TextAlign.left,
          },
      ],
      !source.endsWith('\n'),
    );
  }
}

/// Finds the tables of a message and leaves each as it stands, for [TableText.of].
class TableBlock extends md.TableSyntax {
  const TableBlock();
  static const tag = 'femme-table';

  /// GitHub's Markdown with this in the place of the package's own table. Beside it there would
  /// be two that refuse a table whose second line is still being written, each handing it to the
  /// other until the parser gives up with an error.
  static final github = md.ExtensionSet(
    [
      for (final s in md.ExtensionSet.gitHubFlavored.blockSyntaxes)
        s is md.TableSyntax ? const TableBlock() : s,
    ],
    [...ownSyntaxes(), ...md.ExtensionSet.gitHubFlavored.inlineSyntaxes],
  );

  @override
  md.Node? parse(md.BlockParser parser) {
    final lines = <String>[
      parser.current.content,
      for (var i = 1; parser.peek(i) != null; i++) parser.peek(i)!.content,
    ];
    final before = lines.length;
    final table = super.parse(parser);
    if (table == null) return null;
    var left = 0;
    if (!parser.isDone) {
      for (left = 1; parser.peek(left) != null; left++) {}
    }
    final source = lines.take(before - left).join('\n');
    return md.Element(tag, [md.Text(left > 0 ? '$source\n' : source)]);
  }
}

/// What the words of a table look like.
class TableLook {
  const TableLook({
    required this.cell,
    required this.head,
    required this.code,
    required this.link,
    required this.scaler,
  });
  final TextStyle cell, head, code, link;
  final TextScaler scaler;

  /// Every line stands as the words' own do: one that is all code would stand higher.
  StrutStyle get strut => StrutStyle.fromTextStyle(cell);

  @override
  bool operator ==(Object other) =>
      other is TableLook &&
      other.cell == cell &&
      other.head == head &&
      other.code == code &&
      other.link == link &&
      other.scaler == scaler;
  @override
  int get hashCode => Object.hash(cell, head, code, link, scaler);

  /// A cell's words. [links] are made here, for the one who draws them to let go of.
  TextSpan span(
    List<md.Node> nodes, {
    bool isHead = false,
    void Function(String href)? onLink,
    void Function(Uri address)? onHold,
    List<GestureRecognizer>? links,
  }) {
    InlineSpan of(md.Node n, TextStyle style, GestureRecognizer? tap) {
      if (n is! md.Element) {
        return TextSpan(
          text: n.textContent.replaceAll(_break, '\n'),
          style: style,
          recognizer: tap,
        );
      }
      if (n.tag == 'br') return const TextSpan(text: '\n');
      if (n.tag == 'img') {
        final alt = n.attributes['alt'];
        final web = webAddress(n.attributes['src'] ?? '');
        if (web == null) return TextSpan(text: alt ?? '', style: style);
        if (onLink != null && onHold != null && links != null) {
          tap = TapOrHold(
            onTap: () => onLink('$web'),
            onHold: () => onHold(web),
          );
          links.add(tap);
        }
        return TextSpan(
          text: pictureWords(alt, web),
          style: style.merge(link),
          recognizer: tap,
        );
      }
      final href = n.attributes['href'];
      if (n.tag == 'a' && href != null && onLink != null && links != null) {
        tap = TapGestureRecognizer()..onTap = () => onLink(href);
        links.add(tap);
      }
      final next = switch (n.tag) {
        'strong' => style.copyWith(fontWeight: FontWeight.w700),
        'em' => style.copyWith(fontStyle: FontStyle.italic),
        'del' => style.copyWith(decoration: TextDecoration.lineThrough),
        'code' => style.merge(code),
        'a' => style.merge(link),
        _ => style,
      };
      return TextSpan(
        children: [
          for (final c in n.children ?? const <md.Node>[]) of(c, next, tap),
        ],
      );
    }

    final style = isHead ? head : cell;
    return TextSpan(
      style: style,
      children: [for (final n in nodes) of(n, style, null)],
    );
  }
}

final _break = RegExp(r'<br\s*/?>', caseSensitive: false);

/// Room at each side of a cell.
const cellSide = 8.0, cellTop = 7.0;

/// How wide a cell's words are on one line, and at least, with no word broken.
typedef CellWidth = ({double natural, double least});

/// Words of letters are never broken; an address or code longer than [most] may be.
CellWidth cellWidth(TextSpan words, TextScaler scaler, double most) {
  final p = TextPainter(
    text: words,
    textDirection: TextDirection.ltr,
    textScaler: scaler,
  )..layout();
  // a hair more: a line as wide as its room would wrap by a rounding
  final natural = p.maxIntrinsicWidth.ceilToDouble() + 1;
  var least = p.minIntrinsicWidth.ceilToDouble() + 1;
  p.dispose();
  if (least > most) {
    var plain = 0.0;
    final style = words.style!.copyWith(fontWeight: FontWeight.w700);
    for (final w in _letters.allMatches(words.toPlainText())) {
      final p = TextPainter(
        text: TextSpan(text: w[0], style: style),
        textDirection: TextDirection.ltr,
        textScaler: scaler,
      )..layout();
      plain = math.max(plain, p.maxIntrinsicWidth.ceilToDouble() + 1);
      p.dispose();
    }
    least = math.max(most, plain);
  }
  return (natural: natural, least: math.min(least, natural));
}

/// Words between spaces that are only letters.
final _letters = RegExp(
  r"(?<=^|\s)[\p{L}\p{M}'’]+(?=$|[\s.,;:!?)])",
  unicode: true,
);

/// The widths of columns that need [need], in [room]; all without the cells' sides.
///
/// What fits stands as wide as it is. Else long cells wrap, as long as each column keeps its
/// longest word and [easy]; and when that is still too wide, few are wider than [most] and the
/// table [scrolls], and the edge of the room cuts into a column (else nothing says that there is
/// more). One that [scrolls] already goes on so.
({List<double> widths, bool scrolls}) columnWidths(
  List<CellWidth> need,
  double room, {
  required double easy,
  required double most,
  bool scrolls = false,
}) {
  final natural = [for (final c in need) c.natural];
  if (!scrolls) {
    if (_sum(natural) <= room) return (widths: natural, scrolls: false);
    final floor = [
      for (final c in need) math.max(c.least, math.min(c.natural, easy)),
    ];
    if (_sum(floor) <= room) {
      List<double> upTo(double cap) => [
        for (final (i, c) in need.indexed)
          math.max(floor[i], math.min(c.natural, cap)),
      ];
      var (low, high) = (0.0, room);
      for (var i = 0; i < 24; i++) {
        final mid = (low + high) / 2;
        _sum(upTo(mid)) <= room ? low = mid : high = mid;
      }
      return (
        widths: [for (final w in upTo(low)) w.floorToDouble()],
        scrolls: false,
      );
    }
  }
  // no column wider than what is seen at once; one that would take three lines gets more room
  final seen = room * 0.92;
  double widest(CellWidth c) {
    final usual = math.min(most, seen);
    final needs = c.natural > usual * 2 ? c.natural * 0.55 : usual;
    return math.max(c.least, math.min(needs, math.min(most * 1.6, seen)));
  }

  final widths = [
    for (final c in need) math.min(c.natural, math.max(widest(c), c.least)),
  ];
  _showNext(widths, need, room + _between * (need.length - 1), easy * 0.4);
  return (widths: widths, scrolls: true);
}

const _between = cellSide * 2;

/// Makes the columns before the one at the edge of [view] narrower, the widest first, until at
/// least [part] of it is seen. One that lacks less than that looks whole: the edge is the next's. Leaves [widths] alone when their longest words do not allow it.
void _showNext(
  List<double> widths,
  List<CellWidth> need,
  double view,
  double part,
) {
  var start = 0.0, at = 0;
  while (at < widths.length && start + widths[at] <= view + part) {
    start += widths[at++] + _between;
  }
  if (at == 0 || at == widths.length) return;
  var over = math.min(part, widths[at]) - (view - start);
  final spare = [for (var i = 0; i < at; i++) widths[i] - need[i].least];
  if (over <= 0 || _sum(spare) < over) return;
  final order = [for (var i = 0; i < at; i++) i]
    ..sort((a, b) => spare[b].compareTo(spare[a]));
  for (final i in order) {
    final less = math.min(over, spare[i]);
    widths[i] -= less;
    over -= less;
  }
}

double _sum(List<double> l) => l.fold(0, (a, b) => a + b);
