import 'dart:convert';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/chat.dart';
import 'package:femme_mobile/state/prefs.dart';
import 'package:femme_mobile/state/store.dart';
import 'package:femme_mobile/ui/chat/markdown.dart';
import 'package:femme_mobile/ui/chat/media.dart';
import 'package:femme_mobile/ui/femme.dart';
import 'package:femme_mobile/ui/files/document.dart';
import 'package:femme_mobile/ui/files/reader.dart';
import 'package:femme_mobile/ui/files/text_view.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'chat_file_chips_test.dart' show png;
import 'files_fake.dart';
import 'fixtures.dart';

/// Answers as the box does when a file cannot be had.
class SayingBox extends FakeBox {
  SayingBox(this.says, {super.files});
  final Map<String, Object> says;

  /// What the chat's repositories have: a path from a top to its place.
  final repos = <String, Map<String, Object>>{};

  @override
  Future<Resp> req(
    Object req, {
    String? op,
    Duration? timeout,
    bool resend = true,
  }) {
    if ((req as Map)['BoardApi'] case {'path': final String url}) {
      final hit = repos[Uri.parse(url).queryParameters['text']];
      return Future.value(
        Resp('BoardApi', {
          'status': hit == null ? 404 : 200,
          'body': jsonEncode(hit ?? {'error': 'nothing by that name'}),
        }),
      );
    }
    final path = (req['FsRead'] as Map?)?['path'];
    final e = says[path];
    if (e != null) {
      sent.add(req);
      return Future.error(e);
    }
    return super.req(req, op: op, timeout: timeout, resend: resend);
  }
}

final _words = 'Some words to fill the page with. ' * 12;

Map<String, List<int>> _files() => {
  '/home/u/other/REPORT.md': utf8.encode(
    '# Report\n\nSee [the plan](plan.md#costs), [down](#last-part) or '
    '[the web](https://example.com).\n\n![chart](img/chart.png)\n\n'
    '${List.filled(12, _words).join('\n\n')}\n\n## Last part\n\n$_words\n',
  ),
  '/home/u/other/plan.md': utf8.encode(
    '# Plan\n\nCosts\n\n${List.filled(12, _words).join('\n\n')}\n\n'
    '## Costs\n\n${List.filled(12, _words).join('\n\n')}\n',
  ),
  '/home/u/other/img/chart.png': png,
  'run.log': utf8.encode([for (var i = 1; i < 300; i++) 'row $i'].join('\n')),
};

Future<void> chat(WidgetTester t, FakeBox box, String text) async {
  SharedPreferences.setMockInitialValues({});
  ChatController.resetCaches();
  final link = Link(clientInstance: 1);
  addTearDown(link.close);
  final store = Store()
    ..apply(
      S2C.fromJson(
        jsonDecode(
          jsonEncode(
            changes('Global', 10, [
              {
                'Session': {...sessionJson(), 'cwd': '/home/u/shop'},
              },
            ]),
          ),
        ) as Object,
      ),
    );
  await t.pumpWidget(
    Femme(
      store: store,
      link: link,
      prefs: await Prefs.load(),
      child: CupertinoApp(
        home: CupertinoPageScaffold(
          child: ChatScope(
            controller: ChatController(sid, box),
            child: SafeArea(child: Md(text)),
          ),
        ),
      ),
    ),
  );
}

/// Taps the link [words] in a text.
Future<void> follow(WidgetTester t, String words) async {
  await t.tapOnText(find.textRange.ofSubstring(words));
  await t.pumpAndSettle();
}

void main() {
  const report = '[REPORT.md](file:///home/u/other/REPORT.md)';

  testWidgets('a link to a document opens it rendered, ✕ leads back', (
    t,
  ) async {
    final box = FakeBox(files: _files());
    await chat(t, box, 'Done: $report');
    await follow(t, 'REPORT.md');
    expect(box.read.first, '/home/u/other/REPORT.md');
    expect(find.byType(MarkdownView), findsOneWidget);
    expect(find.text('Report'), findsOneWidget);
    expect(find.byType(DocPicture), findsOneWidget);
    expect(box.read, contains('/home/u/other/img/chart.png'));
    expect(find.bySemanticsLabel('Back'), findsNothing);

    await t.tap(find.bySemanticsLabel('Close'));
    await t.pumpAndSettle();
    expect(find.byType(MarkdownView), findsNothing);

    // read anew each time: it may have changed
    box.files['/home/u/other/REPORT.md'] = utf8.encode('# Changed');
    await follow(t, 'REPORT.md');
    expect(find.text('Changed'), findsOneWidget);
  });

  testWidgets('a document leads to another and back to the same place', (
    t,
  ) async {
    await chat(t, FakeBox(files: _files()), report);
    await follow(t, 'REPORT.md');
    await follow(t, 'the plan');
    // at the heading, not at the paragraph of the same words
    final costs = find.text('Costs').hitTestable();
    expect(costs, findsOneWidget);
    expect(t.getTopLeft(costs).dy, lessThan(160));
    expect(find.text('Plan').hitTestable(), findsNothing);

    await t.tap(find.bySemanticsLabel('Back'));
    await t.pumpAndSettle();
    expect(find.text('Report').hitTestable(), findsOneWidget);

    await follow(t, 'the plan');
    await t.tap(find.bySemanticsLabel('Close').hitTestable());
    await t.pumpAndSettle();
    expect(find.byType(MarkdownView), findsNothing);
  });

  testWidgets('a place in the same document', (t) async {
    await chat(t, FakeBox(files: _files()), report);
    await follow(t, 'REPORT.md');
    expect(find.text('Last part').hitTestable(), findsNothing);
    await follow(t, 'down');
    expect(find.text('Last part').hitTestable(), findsOneWidget);
  });

  testWidgets('a picture in a document enlarges; one in the chat opens so', (
    t,
  ) async {
    await chat(
      t,
      FakeBox(files: _files()),
      '$report and [chart](/home/u/other/img/chart.png)',
    );
    await follow(t, 'chart');
    expect(find.byType(InteractiveViewer), findsOneWidget);
    await t.tap(find.bySemanticsLabel('Close'));
    await t.pumpAndSettle();
    await follow(t, 'REPORT.md');
    // no picture is decoded in a test, so it has no size to hit
    t
        .widget<GestureDetector>(
          find.descendant(
            of: find.byType(DocPicture),
            matching: find.byType(GestureDetector),
          ),
        )
        .onTap!();
    await t.pumpAndSettle();
    expect(find.byType(InteractiveViewer), findsOneWidget);
  });

  testWidgets('a text opens at its line', (t) async {
    await chat(t, FakeBox(files: _files()), '[run.log:200](run.log:200)');
    await follow(t, 'run.log:200');
    expect(find.byType(LinesView), findsOneWidget);
    expect(find.text('row 200').hitTestable(), findsOneWidget);
  });

  testWidgets('pulled down at its start and let go: closed', (t) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    await chat(t, FakeBox(files: _files()), report);
    await follow(t, 'REPORT.md');
    await t.drag(find.byType(MarkdownView), const Offset(0, 60));
    await t.pumpAndSettle();
    expect(find.byType(MarkdownView), findsOneWidget);
    await t.drag(find.byType(MarkdownView), const Offset(0, 400));
    await t.pumpAndSettle();
    expect(find.byType(MarkdownView), findsNothing);
    // and by its bar
    await follow(t, 'REPORT.md');
    await t.drag(find.text('REPORT.md').last, const Offset(0, 300));
    await t.pumpAndSettle();
    expect(find.byType(MarkdownView), findsNothing);
    debugDefaultTargetPlatformOverride = null;
  });

  testWidgets('a path from the top of a repository is found there', (t) async {
    const gone = FemmeError('NotFound', 'no such file or folder');
    final box = SayingBox(
      {'docs/a.md': gone, '/home/u/b.md': gone},
      files: {
        '/home/u/repo/docs/a.md': utf8.encode('# Found\n\n[next](c.md)'),
        '/home/u/repo/docs/c.md': utf8.encode('# Beside it'),
      },
    );
    const at = {'kind': 'file', 'root': '/home/u/repo', 'path': 'docs/a.md'};
    box.repos.addAll({'docs/a.md': at, '/home/u/b.md': at});
    await chat(t, box, '[to a](docs/a.md#found) [to b](/home/u/b.md)');
    await follow(t, 'to a');
    expect(find.text('Found'), findsOneWidget);
    // its links start from where it was found
    await follow(t, 'next');
    expect(find.text('Beside it'), findsOneWidget);
    await t.tap(find.bySemanticsLabel('Close').hitTestable());
    await t.pumpAndSettle();
    // a whole path means that place and no other
    await follow(t, 'to b');
    expect(find.textContaining('b.md is not there'), findsOneWidget);
  });

  testWidgets('copied paragraphs stand on lines of their own', (t) async {
    var copied = '';
    t.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.platform,
      (c) async {
        if (c.method == 'Clipboard.setData') {
          copied = (c.arguments as Map)['text'] as String;
        }
        return null;
      },
    );
    await t.pumpWidget(
      const CupertinoApp(
        home: MarkdownView(
          text:
              '# Head\n\nOne **bold** word.\n\nTwo.\n\n- first\n- second\n\n'
              '```\na\nb\n```\n\nLast.',
        ),
      ),
    );
    await t.longPressAt(t.getCenter(find.text('Two.')));
    await t.pumpAndSettle();
    final region = t.state<SelectableRegionState>(find.byType(SelectableRegion))
      ..selectAll(SelectionChangedCause.toolbar);
    await t.pumpAndSettle();
    region.contextMenuButtonItems
        .firstWhere((b) => b.type == ContextMenuButtonType.copy)
        .onPressed!();
    await t.pumpAndSettle();
    expect(
      copied.trim(),
      'Head\nOne bold word.\nTwo.\n• first\n• second\na\nb\nLast.',
    );
  });

  testWidgets('what cannot be shown is said', (t) async {
    FemmeError bad(String m) => FemmeError('Bad', m);
    final box = SayingBox({
      'gone.md': const FemmeError('NotFound', 'no such file or folder'),
      'docs': bad('a folder, not a file'),
      '/etc/a.md': bad('that path is outside the home folder'),
      'big.md': bad('files over 75493376 bytes are not sent (this one is)'),
      'gone.png': const FemmeError('NotFound', 'no such file or folder'),
      'shut.md': bad('permission denied'),
      'off.md': const LinkLost('closed'),
    });
    const said = {
      'gone.md': 'gone.md is not there. It may have been moved or deleted.',
      'docs/': 'docs is a folder, not a file.',
      '/etc/a.md':
          'a.md lies outside the home folder, where FEMME reads nothing.',
      'big.md': 'big.md is too big: the box sends at most 72.0 MiB at once.',
      'gone.png': 'gone.png is not there. It may have been moved or deleted.',
      'shut.md': 'shut.md cannot be read: permission denied.',
    };
    await chat(
      t,
      box,
      [
        for (final h in [...said.keys, 'off.md']) '[to $h]($h)',
      ].join('\n\n'),
    );
    for (final MapEntry(key: h, value: text) in said.entries) {
      await follow(t, 'to $h');
      expect(find.text(text), findsOneWidget, reason: h);
      expect(find.text('Try again'), findsNothing);
      await t.tap(find.bySemanticsLabel('Close'));
      await t.pumpAndSettle();
    }
    await follow(t, 'to off.md');
    expect(find.text('No answer from the box.'), findsOneWidget);
    box.says.remove('off.md');
    box.files = {'off.md': utf8.encode('# Here')};
    await t.tap(find.text('Try again'));
    await t.pumpAndSettle();
    expect(find.text('Here'), findsOneWidget);
  });
}
