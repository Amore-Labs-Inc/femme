import 'dart:async';
import 'dart:convert';

import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/org.dart';
import 'package:femme_mobile/state/store.dart';

import 'fixtures.dart';

/// A made-up box for tests and stills: managers, their chats, what waits, one long answer.
/// Nothing here comes from a real box.

S2C _msg(Object json) => S2C.fromJson(jsonDecode(jsonEncode(json)) as Object);

/// The box says that the chat [sid] is over.
void closeChat(Store store, String sid) => store.apply(
  _msg(
    changes('Global', 600, [
      {
        'Tombstone': {'entity': 'Session', 'id': sid, 'rev': 600},
      },
    ]),
  ),
);

/// What the box says of Desk's one seat (the roster below names it by its key).
const _deskNeon = {
  'name': 'Neon',
  'look': 'desk-neon',
  // as a seat with a chat says it: the chat's own model, whose name carries the effort
  'model': 'gemini-4-neon-xhigh',
  'effort': 'xhigh',
  'color': '#8e75f0',
};

/// A chat id for the [n]th made-up chat.
String chatId(int n) => '01JD3Q8Z9X4K2M7N5P6R8S${n.toString().padLeft(4, '0')}';

/// (id, title, seats as (key, name)), in the box's order. The first seven have a drawn head;
/// the rest the art has never seen.
const roster = <(String, String, List<(String, String)>)>[
  ('desk', 'Desk', [('opus', 'Opus')]),
  ('femme', 'FEMME', [('opus', 'Opus'), ('astra', 'Astra')]),
  ('inference', 'Inference', [('deepseek', 'DeepSeek'), ('neon', 'Neon')]),
  ('academy', 'Academy', [('fable', 'Fable')]),
  ('accountant', 'Accountant', [('qwen', 'Qwen')]),
  ('cola', 'Lemonade stand', [('opus', 'Opus')]),
  ('exposure', 'Posters & art', [('astra', 'Astra')]),
  ('legal', 'Legal', [('opus', 'Opus')]),
  ('garden', 'Garden and grounds', [('pi', 'Pi')]),
  ('press', 'Press', [('opus', 'Opus'), ('astra', 'Astra')]),
  ('lab', 'Lab', [('qwen', 'Qwen')]),
  ('travel', 'Travel', [('fable', 'Fable')]),
];

/// What each manager's first seat does, in the box's order, and its newest line.
const _doing = <(String, int, String)>[
  ('waiting', 2, 'printer slots for the posters'),
  ('waiting', 8, 'git push origin main'),
  ('working', 14, 'benchmark, run 12 of 70'),
  ('working', 6, 'grading homework 3, 9 of 24'),
  ('working', 31, 'matching the bank lines against the invoices'),
  ('done', 28, 'storyboard v3 exported, 12 frames'),
  ('done', 53, 'three posters for the winter show are ready'),
  ('idle', 190, ''),
  ('asleep', 600, ''),
  ('failed', 12, 'the build stopped: out of disk'),
  ('none', 0, ''),
  ('paused', 75, 'waiting for the night rate'),
];

/// What the command that asks leave is for, in the agent's words.
const _leaveFor = 'Publish the new prices on the site';

const question =
    'The printer can deliver the posters on Monday at 10:00 or Tuesday at '
    '14:00. Which slot do I take?';

/// A long answer: words, a table, a list.
const answer = '''
The market took **4,180** over its three days, which is 620 more than last year. Nearly all of the rise is the poster stall: it sold out on Saturday and the reprint arrived in time for Sunday.

| Stall | This year | vs last |
|---|---:|---:|
| Posters | 1,640 | +510 |
| Hot drinks | 1,120 | +90 |
| Cards | 780 | +45 |
| Toys | 640 | -25 |
| **Total** | **4,180** | **+620** |

Toys are down because the wooden trains came a day late; they sold well once they were there.

Three things for next year:

1. Print twice as many posters before the first day.
2. Put the hot drinks next to the door, where the queue forms anyway.
3. Order the trains two weeks earlier.

The stall holders have their shares. Nothing is waiting on you here.
''';

/// An answer with a table wider than a phone: long words, code, a link, one long cell.
const wideTable = '''
Here is the comparison of the four recordings. The third one is the only one with a control group.

| Recording | Setting | Licence | What it is good for |
| --- | --- | --- | --- |
| Harbour, morning | Naturalistic conversation, two microphones | Attribution | Overlapping speech and [background noise](https://example.org/noise) |
| Library | Reading aloud | `CC0-1.0` | Pronunciation |
| Kitchen table | Semi-structured interviews | Non-commercial | Interruptions, laughter, and the **long pauses** that the other sets leave out |
| Train | Announcements | Attribution | Station names |

I would start with the library: it is small and free of conditions.
''';

/// Twelve narrow columns of numbers and many rows, as a measurement comes out.
String manyRows(int rows) {
  const months = 'Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov';
  final names = ['Station', ...months.split(' ')];
  return [
    'All the readings, month by month:',
    '',
    '| ${names.join(' | ')} |',
    '| --- |${' ---: |' * 11}',
    for (var r = 1; r <= rows; r++)
      '| Station $r | ${[for (var c = 1; c < 12; c++) (r * 37 + c * 113) % 997 / 10].join(' | ')} |',
    '',
    'Station 7 is the outlier.',
  ].join('\n');
}

/// An answer with code, a link and a quoted line, to see what those look like.
const codeAnswer = '''
The price list is a small table now, so one line changes a price:

```python
PRICES = {
    "poster": 4.0,
    "card": 1.5,  # was 1.0
}

def total(basket):
    return sum(PRICES[k] * n for k, n in basket.items())
```

`total({"card": 3})` gives 4.5. The rules are in [the stall handbook](https://example.org/stalls).

> Cards go up on Monday, not before.
''';

const longQuestion =
    'The landlord sent two versions of the lease. Version A keeps the rent for '
    'three years and lets us sublet one room, but the notice period grows to '
    'six months. Version B has a yearly rise of four percent, no subletting, '
    'and three months of notice. The lawyer reads A as the safer one if we '
    'stay, B if we may move within two years. Which one do I sign, or do I '
    'ask for A with the shorter notice first?';

Map<String, dynamic> _chat(
  int n,
  String title, {
  String status = 'Idle',
  String attention = 'None',
}) => {
  ...sessionJson(
    id: chatId(n),
    rev: 100 + n,
    status: status,
    attention: attention,
    label: title,
    cwd: '/srv/work/${title.toLowerCase().replaceAll(RegExp('[^a-z]+'), '-')}',
  ),
  'goal': null,
};

String _question(
  String id,
  String prompt,
  List<String> options, {
  bool free = true,
}) => jsonEncode({
  'request_id': id,
  'prompt': prompt,
  'options': options,
  'multi': false,
  'free_text': free,
  'answered': null,
});

/// A link that never dials: it says it is up, and a question put to it is never answered.
class QuietLink extends Link {
  QuietLink({bool online = true}) : super(clientInstance: 1) {
    if (online) {
      state.value = const LinkState(LinkPhase.online, serverVersion: '0.9.0');
    }
  }

  /// What was asked, in order.
  final sent = <Object>[];

  /// What it answers after all, by the name of the request.
  final answers = <String, Resp>{};

  /// What it answers later, by the path of a call of the box's.
  final later = <String, Completer<Resp>>{};

  @override
  bool get isOnline => state.value.online;

  @override
  Future<Resp> req(
    Object req, {
    String? op,
    Duration? timeout,
    bool resend = true,
    bool track = true,
  }) {
    sent.add(req);
    if (req case {'BoardApi': {'path': final String path}}) {
      if (later[path] case final it?) return it.future;
    }
    final answer = answers[req is Map ? req.keys.first : req];
    return answer == null ? Completer<Resp>().future : Future.value(answer);
  }
}

typedef Made = ({Store store, OrgWatch org, QuietLink link});

/// A box with [managers] managers at [now]. [questions] chats ask something (the first is the
/// first manager's; more come from linked and nobody's chats), [permission] adds one that asks to
/// run a command, [long] makes the first question a very long one with four answers, [meant]
/// gives its answers a description each (as an agent's own question has them), [others]
/// adds chats that are nobody's, [quiet] makes every manager idle with nothing waiting, and
/// [talk] puts a long answer with a table into the first manager's chat ([say] in its place).
/// [watches] is what the first manager's chat keeps an eye on, at most five.
/// [archived] adds chats the box has put away: of three managers and of nobody.
Made made({
  int managers = 7,
  int questions = 1,
  bool permission = true,
  bool long = false,
  bool meant = false,
  int others = 0,
  int archived = 0,
  int watches = 0,
  bool quiet = false,
  bool talk = false,
  String say = answer,
  bool online = true,
  DateTime? now,
}) {
  final at = (now ?? DateTime.now()).millisecondsSinceEpoch;
  final rows = <Object>[];
  final people = <Object>[];
  final filed = <String, String>{};
  final away = <String>[];
  final items = <String, List<Object>>{};
  var n = 0;

  void ask(String sid, String prompt, List<String> options, int minutes) {
    items[sid] = [
      {
        'Item': {
          ...itemJson(
            sidV: sid,
            id: 'q-$sid',
            seq: 5,
            kind: 'Question',
            status: 'Pending',
            body: _question('toolu_$sid', prompt, options),
          ),
          'ts': at - minutes * 60000,
        },
      },
    ];
  }

  for (final (i, (id, title, seats)) in roster.take(managers).indexed) {
    final (said, minutes, line) = quiet ? ('idle', 40 + i * 7, '') : _doing[i];
    final shown = <Object>[];
    for (final (k, (key, name)) in seats.indexed) {
      // The second lead of a pair sleeps: the first one speaks for the floor.
      var state = k == 0 ? said : 'asleep';
      final isPermission = state == 'waiting' && i == 1 && permission;
      final isQuestion = state == 'waiting' && i == 0 && questions > 0;
      if (state == 'waiting' && !isPermission && !isQuestion) state = 'idle';
      final has = state != 'none';
      final sid = chatId(++n);
      if (has) {
        rows.add({
          'Session': _chat(
            n,
            seats.length > 1 ? '$title · $name' : title,
            status: state == 'working'
                ? 'Working'
                : isPermission || isQuestion
                ? 'Blocked'
                : const {'failed': 'Failed', 'paused': 'Paused'}[state] ??
                      'Idle',
            attention: state == 'done' ? 'Done' : 'None',
          ),
        });
        filed[sid] = id;
        if (isQuestion) {
          ask(
            sid,
            long ? longQuestion : question,
            long
                ? const [
                    'Sign A as it is',
                    'Sign B',
                    'Ask for A with three months of notice',
                    'Wait for the lawyer',
                  ]
                : meant
                ? const [
                    'Monday 10:00 — the hall is free all day',
                    'Tuesday 14:00 — after the choir; the printer is back by then, '
                        'so the posters can still be changed',
                  ]
                : const ['Monday 10:00', 'Tuesday 14:00'],
            minutes,
          );
        } else if (isPermission) {
          items[sid] = [
            {
              'Item': {
                ...itemJson(
                  sidV: sid,
                  id: 'call-$sid',
                  seq: 4,
                  kind: 'ToolCall',
                  status: 'Pending',
                  body: jsonEncode({
                    'name': 'Bash',
                    'input': {'command': line, 'description': _leaveFor},
                  }),
                ),
                'preview': 'Bash $line',
              },
            },
            {
              'Item': {
                ...itemJson(
                  sidV: sid,
                  id: 'call-$sid:ask',
                  seq: 5,
                  kind: 'Question',
                  status: 'Pending',
                  // worded as Claude does it: from the call's description
                  body: _question('toolu_$sid', 'Allow $_leaveFor?', const [
                    'Allow',
                    'Deny',
                  ], free: true),
                ),
                'ts': at - minutes * 60000,
              },
            },
          ];
        }
      }
      shown.add({
        'key': key,
        'name': name,
        'look': '$id-$key',
        'model':
            const {
              'opus': 'claude-opus-5-6',
              'fable': 'claude-fable-5-2',
              'astra': 'gpt-6.3-astra',
            }[key] ??
            key,
        'effort': key == 'qwen' || key == 'deepseek' ? '' : 'medium',
        'color': const ['#d97757', '#10a37f', '#6a5cf0', '#4d6bfe'][k + i & 3],
        'sid': has ? sid : null,
        // "done" is the chat's own mark, not a seat's state
        'state': state == 'done' ? 'idle' : state,
        'since': has ? at - minutes * 60000 : null,
        'line': line,
        // Desk's seat as the box has it now: its key is still `opus`, Neon sits there
        if (id == 'desk') ..._deskNeon,
      });
    }
    people.add({
      'id': id,
      'title': title,
      'area': 'made up',
      'top': i == 0,
      'seats': shown,
      if (seats.length > 1) 'to': seats.first.$1,
    });
  }

  // Linked chats: workers of the first two managers.
  for (final (owner, title, status) in const [
    ('desk', 'Poster quotes', 'Working'),
    ('desk', 'Winter market stalls', 'Idle'),
    ('femme', 'Release notes', 'Working'),
  ]) {
    if (!roster.take(managers).any((r) => r.$1 == owner)) continue;
    rows.add({'Session': _chat(++n, title, status: quiet ? 'Idle' : status)});
    filed[chatId(n)] = owner;
  }
  // More that wait: questions from linked chats.
  for (var q = 2; q <= questions && !quiet; q++) {
    rows.add({'Session': _chat(++n, 'Question $q', status: 'Blocked')});
    filed[chatId(n)] = 'desk';
    ask(chatId(n), 'Stall $q is free on both days. Book it?', const [
      'Yes',
      'No',
    ], q * 3);
  }
  for (var o = 0; o < others; o++) {
    rows.add({
      'Session': _chat(
        ++n,
        const ['scratch', 'try the new parser', 'old notes'][o % 3],
        status: o == 0 ? 'Working' : 'Idle',
        attention: o == 1 ? 'Done' : 'None',
      ),
    });
  }

  for (var a = 0; a < archived; a++) {
    final (title, owner) = const [
      ('Tent hire prices', 'desk'),
      ('Opening hours of the hall', 'desk'),
      ('Icon sizes', 'femme'),
      ('Who has the key', null),
      ('Lamp test', 'inference'),
      ('Parking for the vans', 'desk'),
      ('Old price list', null),
      ('Chairs, how many', 'desk'),
      ('Colours of the flyer', 'femme'),
      ('Bus times', 'desk'),
      ('Soup for forty', null),
      ('Microphone hum', 'inference'),
      ('Names for the choir', 'desk'),
      ('Login page words', 'femme'),
      ('Rain plan', 'desk'),
      ('Bread order', null),
      ('Crash on start', 'femme'),
      ('Thank-you letters', 'desk'),
    ][a % 18];
    rows.add({'Session': _chat(++n, title)});
    away.add(chatId(n));
    if (owner != null) filed[chatId(n)] = owner;
  }

  if (talk) {
    final sid = chatId(1);
    Map<String, dynamic> item(String id, int seq, String kind, Object body) => {
      ...itemJson(
        sidV: sid,
        id: id,
        seq: seq,
        kind: kind,
        body: jsonEncode(body),
      ),
      'preview': '',
      'ts': at - (40 - seq) * 60000,
    };
    items[sid] = [
      {
        'Item': item('u1', 1, 'UserMessage', {
          'op': '01JC9W6K7Q2R3S4T5V6W7X8Y9Z',
          'read_at': at - 39 * 60000,
          'text': 'How did the winter market go, in numbers?',
        }),
      },
      {'Item': item('s1', 2, 'TurnStart', <String, Object>{})},
      {
        'Item': {
          ...item('t1', 3, 'ToolCall', {
            'name': 'Read',
            'input': {'file_path': 'market/takings.csv'},
          }),
          'preview': 'market/takings.csv',
        },
      },
      {
        'Item': {
          ...item('t2', 4, 'ToolCall', {
            'name': 'Bash',
            'input': {'command': 'python3 sum.py market/takings.csv'},
          }),
          'preview': 'python3 sum.py market/takings.csv',
        },
      },
      {
        'Item': item('a1', 5, 'AssistantMessage', {'text': say}),
      },
      // the turn is over, as it is when he reads it: its tool lines fold into one
      {
        'Item': item('e1', 6, 'TurnEnd', {
          'stop': 'EndTurn',
          'duration_ms': 12000,
        }),
      },
    ];
  }

  final store = Store()..apply(_msg(changes('Global', 500, rows)));
  for (final e in items.entries) {
    store.apply(_msg(changes({'Session': e.key}, 510, e.value)));
  }
  final link = QuietLink(online: online);
  final org = OrgWatch(link)
    ..org = parseOrg(
      jsonEncode({
        'rev': 3,
        'people': people,
        'filed': filed,
        'archive': away,
        if (watches > 0)
          'watch': {
            chatId(1): [
              // as the box orders them: trouble first, in each half as they were set
              for (final isTrouble in const [true, false])
                for (final (i, (name, state, note, wait)) in const [
                  (
                    'FEMME · Astra',
                    'working',
                    'Take over when it runs out of tokens on every account.',
                    false,
                  ),
                  ('Poster quotes from four printers', 'idle', '', true),
                  (
                    'Release notes',
                    'asks',
                    'Say so when it needs a word.',
                    false,
                  ),
                  ('Lamp test', 'out', 'The long run of tonight.', false),
                  ('k3x9ab', 'stopped', '', false),
                ].take(watches).indexed)
                  if (const {'asks', 'stopped', 'out'}.contains(state) ==
                      isTrouble)
                    {
                      'id': 'w$i',
                      'chat': chatId(i + 2),
                      'name': name,
                      'state': state,
                      'note': note,
                      if (wait) 'wait': true,
                    },
            ],
          },
        'offers': [],
      }),
    );
  return (store: store, org: org, link: link);
}

/// Puts [rows] at the end of the first manager's chat: kind, minute after 1 PM today, body.
void tell(
  Made m,
  List<(String, int, Map<String, Object?>)> rows, {
  String status = 'Completed',
}) {
  final now = DateTime.now();
  final at = DateTime(now.year, now.month, now.day, 13).millisecondsSinceEpoch;
  final sid = chatId(1);
  var seq = 900;
  for (final (kind, min, body) in rows) {
    seq++;
    m.store.apply(
      _msg(
        changes(
          {'Session': sid},
          600 + seq,
          [
            {
              'Item': {
                ...itemJson(
                  sidV: sid,
                  id: 'o$seq',
                  seq: seq,
                  rev: 600 + seq,
                  kind: kind,
                  body: jsonEncode(body),
                ),
                'status': status,
                'preview': body['text'] ?? '',
                'ts': at + min * 60000 + seq,
              },
            },
          ],
        ),
      ),
    );
  }
}
