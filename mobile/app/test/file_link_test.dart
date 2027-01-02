import 'package:femme_mobile/state/file_link.dart';
import 'package:femme_mobile/ui/files/document.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  const cwd = '/home/u/shop';
  String? box(String href, {String from = cwd}) {
    final l = fileLink(href);
    return l == null ? null : boxPath(l.path, from: from, cwd: cwd);
  }

  group('which link is a file', () {
    test('file://, absolute, ~/, relative', () {
      final cases = {
        'file:///home/u/other/REPORT.md': '/home/u/other/REPORT.md',
        'file://localhost/home/u/a.md': '/home/u/a.md',
        'FILE:///home/u/a.md': '/home/u/a.md',
        'file:/home/u/a.md': '/home/u/a.md',
        'file://~/a.md': '/home/u/a.md',
        'file:///~/a.md': '/home/u/a.md',
        '/home/u/a.md': '/home/u/a.md',
        '~/notes/a.md': '/home/u/notes/a.md',
        'docs/a.md': 'docs/a.md',
        './docs/./a.md': 'docs/a.md',
        '../other/a.md': '/home/u/other/a.md',
        '/home/u/shop/docs/a.md': 'docs/a.md',
        '/home/u/shopping/a.md': '/home/u/shopping/a.md',
        'docs/': 'docs',
      };
      cases.forEach((href, path) => expect(box(href), path, reason: href));
    });
    test('the rest goes to the browser', () {
      for (final h in [
        'https://example.com/a.md',
        'http://localhost:3000/',
        'mailto:a@example.com',
        'tel:112',
        'sms:12345',
        'femme://pair',
        '//example.com/a.md',
        '',
        ' ',
        '#',
      ]) {
        expect(fileLink(h), isNull, reason: h);
      }
    });
    test('escapes: what is none stays as it is', () {
      expect(box('my%20plan.md'), 'my plan.md');
      expect(box('%C3%BCber%20uns.md'), 'über uns.md');
      expect(box('100%.md'), '100%.md');
      expect(box('a%FF.md'), 'a%FF.md');
      // an escaped `#` belongs to the name
      expect(box('c%23.md'), 'c#.md');
    });
    test('from within a document: from its folder', () {
      expect(box('b.md', from: '/home/u/shop/docs'), 'docs/b.md');
      expect(box('../b.md', from: '/home/u/shop/docs'), 'b.md');
      expect(box('b.md', from: '/home/u/other'), '/home/u/other/b.md');
      expect(box('../../../../../etc/b.md'), '/etc/b.md');
    });
    test('a chat whose folder is not known', () {
      expect(boxPath('docs/a.md', from: '', cwd: ''), 'docs/a.md');
      expect(boxPath('/home/u/a.md', from: '', cwd: ''), '/home/u/a.md');
    });
  });

  group('the place in it', () {
    test('a heading or a line', () {
      (String, String?, int?) of(String h) {
        final l = fileLink(h)!;
        return (l.path, l.heading, l.line);
      }

      expect(of('a.md#the-plan'), ('a.md', 'the-plan', null));
      expect(of('#the-plan'), ('', 'the-plan', null));
      expect(of('a.md#%C3%BCber'), ('a.md', 'über', null));
      expect(of('a.md:12'), ('a.md', null, 12));
      expect(of('a.md:12:5'), ('a.md', null, 12));
      expect(of('a.md:12-20'), ('a.md', null, 12));
      expect(of('a.md#L12'), ('a.md', null, 12));
      expect(of('a.md#L12-L20'), ('a.md', null, 12));
      expect(of('Makefile:12'), ('Makefile', null, 12));
      expect(of('file:///home/u/a.md:7'), ('/home/u/a.md', null, 7));
    });
    test('names by GitHub\'s rule, the second of the same with -1', () {
      expect(slugOf('What it costs: 3 €/day!'), 'what-it-costs-3-day');
      expect(slugOf('Über `snake_case` & co'), 'über-snake_case--co');
      const h = ['Plan', 'Costs', 'Plan', 'Plan'];
      expect(headingNamed(h, 'plan'), 0);
      expect(headingNamed(h, 'Plan-1'), 2);
      expect(headingNamed(h, 'plan-2'), 3);
      expect(headingNamed(h, 'plan-3'), isNull);
    });
    test('headings as they are drawn', () {
      expect(
        headingsOf('# A *b* `c`\n\n```\n# no\n```\n\nTwo\n---\n\n> ## In\n'),
        ['A b c', 'Two', 'In'],
      );
    });
    test('a line stands under the last heading at or above it', () {
      const t = 'intro\n\n# A\n\n```sh\n# no\n```\n\nTwo\n===\nend\n';
      expect(headingOver(t, 1), isNull);
      expect(headingOver(t, 3), 0);
      expect(headingOver(t, 6), 0);
      expect(headingOver(t, 9), 1);
      expect(headingOver(t, 11), 1);
      expect(headingOver(t, 999), 1);
    });
  });
}
