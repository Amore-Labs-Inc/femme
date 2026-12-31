import 'package:flutter/cupertino.dart';

import '../net/models.dart';
import '../net/rpc.dart';
import '../state/box.dart';
import '../state/chat.dart';
import 'chat.dart';
import 'femme.dart';
import 'theme.dart';
import 'widgets.dart';
import 'desk.dart';

/// The models the picker offers: name → id. A Claude model's id is its family (the daemon picks
/// the family's newest model) and it is shown by [familyLabel] (`opus 5.6`).
const chatModels = [
  ('opus', 'opus'),
  ('sonnet', 'sonnet'),
  ('haiku', 'haiku'),
  ('fable', 'fable'),
  ('deepseek', 'deepseek/deepseek-v4.1-flash-ultrafast'),
];

/// The folder to list for the typed [text] and the start of a name to filter its folders by:
/// `~/fe` is `~/` and `fe`, `~` is `~` and nothing (the desktop's `projects.rs` `split`).
(String, String) splitFolderPath(String text) {
  final i = text.lastIndexOf('/');
  if (i >= 0) return (text.substring(0, i + 1), text.substring(i + 1));
  if (text == '~') return (text, '');
  return ('', text);
}

/// The folders of a listing that start with [filter], case aside; hidden ones only once the
/// filter starts with a dot (the desktop's `projects.rs` `matching`).
List<String> matchingFolders(Iterable<String> names, String filter) {
  final f = filter.toLowerCase();
  return [
    for (final n in names)
      if ((f.startsWith('.') || !n.startsWith('.')) &&
          n.toLowerCase().startsWith(f))
        n,
  ];
}

/// The `+`: `New chat` starts a Claude chat at once (in [cwd], else the box's home) and opens it,
/// its model then picked in the chat with `/model`; `New chat in a folder…` is the sheet below;
/// `Previous chat…` lists the box's past conversations.
Future<void> openNewChat(BuildContext context, {String? cwd}) async {
  final pick = await showCupertinoModalPopup<int>(
    context: context,
    builder: (c) => MenuSheet(
      actions: [
        MenuAction(
          isDefaultAction: true,
          onPressed: () => Navigator.of(c).pop(0),
          child: const Text('New chat'),
        ),
        MenuAction(
          onPressed: () => Navigator.of(c).pop(1),
          child: const Text('New chat in a folder…'),
        ),
        MenuAction(
          onPressed: () => Navigator.of(c).pop(2),
          child: const Text('Previous chat…'),
        ),
      ],
      cancelButton: MenuAction(
        onPressed: () => Navigator.of(c).pop(),
        child: const Text('Cancel'),
      ),
    ),
  );
  if (!context.mounted) return;
  switch (pick) {
    case 0:
      await startChat(
        context,
        Req.sessionCreate(cwd: cwd ?? '', model: chatModels.first.$2),
      );
    case 1:
      await openFolderChat(context, cwd: cwd);
    case 2:
      await Navigator.of(
        context,
      ).push(CupertinoPageRoute<void>(builder: (_) => const PreviousChats()));
  }
}

/// Sends [create] and opens the chat it made on this tab.
Future<void> startChat(BuildContext context, Object create) async {
  final link = Femme.of(context).link;
  final nav = Navigator.of(context);
  try {
    final sid = (await link.req(create)).session;
    await nav.push(
      CupertinoPageRoute<void>(builder: (_) => ChatScreen(sid: sid)),
    );
  } catch (e) {
    if (context.mounted) await showProblem(context, 'Could not start', e);
  }
}

/// The past chat [c] goes on as a chat in its folder: a Claude conversation (a copy while a
/// terminal has it open), or a pi session ([pi]).
Object resumeOf(Conversation c, {required bool pi}) => Req.sessionCreate(
  cwd: c.cwd,
  agent: pi ? Agent.pi : Agent.claude,
  resume: c.uuid,
  fork: !pi && c.open,
);

/// The box's past chats no chat holds, Claude's and pi's, newest first; a tap opens one.
class PreviousChats extends StatefulWidget {
  const PreviousChats({super.key});
  @override
  State<PreviousChats> createState() => _PreviousChatsState();
}

class _PreviousChatsState extends State<PreviousChats> {
  List<(Conversation, bool)>? _list;
  String? _error;
  final _search = TextEditingController();

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_list == null && _error == null) _load();
  }

  @override
  void dispose() {
    _search.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    final link = Femme.of(context).link;
    Future<List<Conversation>> ask(Object r) async {
      try {
        return (await link.req(r)).conversations;
      } catch (_) {
        return const [];
      }
    }

    final got = await Future.wait([
      ask(Req.conversations()),
      ask(Req.piConversations()),
    ]);
    if (!mounted) return;
    setState(() {
      _list = [
        for (final c in got[0]) (c, false),
        for (final c in got[1]) (c, true),
      ]..sort((a, b) => b.$1.modified.compareTo(a.$1.modified));
    });
  }

  @override
  Widget build(BuildContext context) {
    final q = _search.text.trim().toLowerCase();
    final list = [
      for (final e in _list ?? const <(Conversation, bool)>[])
        if (q.isEmpty ||
            e.$1.title.toLowerCase().contains(q) ||
            e.$1.cwd.toLowerCase().contains(q))
          e,
    ];
    return CupertinoPageScaffold(
      navigationBar: const CupertinoNavigationBar(
        middle: Text('Previous chat'),
      ),
      child: DeskBody(
        child: Column(
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 8, 16, 4),
              child: CupertinoSearchTextField(
                controller: _search,
                placeholder: 'Search by title or folder',
                placeholderStyle: fieldHint(context),
                itemColor: FemmeColors.mutedC,
                backgroundColor: FemmeColors.washC.resolveFrom(context),
                onChanged: (_) => setState(() {}),
              ),
            ),
            Expanded(
              child: _list == null
                  ? const Center(child: CupertinoActivityIndicator())
                  : list.isEmpty
                  ? const Center(child: Text('no past chats here'))
                  : ListView.builder(
                      itemCount: list.length,
                      itemBuilder: (c, i) {
                        final (conv, pi) = list[i];
                        final when = ago(
                          DateTime.fromMillisecondsSinceEpoch(conv.modified),
                        );
                        return ListRow(
                          title: Text(
                            conv.title.trim().isEmpty ? 'untitled' : conv.title,
                          ),
                          subtitle: Text(
                            '$when${pi ? ' · pi' : ''}${conv.open ? ' · opens a copy' : ''} · ${homeShort(conv.cwd)}',
                          ),
                          onTap: () async {
                            final nav = Navigator.of(context);
                            final link = Femme.of(context).link;
                            try {
                              final sid = (await link.req(
                                resumeOf(conv, pi: pi),
                              )).session;
                              await nav.pushReplacement(
                                CupertinoPageRoute<void>(
                                  builder: (_) => ChatScreen(sid: sid),
                                ),
                              );
                            } catch (e) {
                              if (context.mounted) {
                                await showProblem(context, 'Could not open', e);
                              }
                            }
                          },
                        );
                      },
                    ),
            ),
          ],
        ),
      ),
    );
  }
}

/// Opens the New chat sheet; on Start pushes the new session's chat on this tab.
Future<void> openFolderChat(BuildContext context, {String? cwd}) async {
  final nav = Navigator.of(context);
  final sid = await showCupertinoSheet<String>(
    context: context,
    scrollableBuilder: (_, _) => NewChatSheet(cwd: cwd),
  );
  if (sid != null) {
    await nav.push(
      CupertinoPageRoute<void>(builder: (_) => ChatScreen(sid: sid)),
    );
  }
}

class NewChatSheet extends StatefulWidget {
  const NewChatSheet({super.key, this.cwd});
  final String? cwd;

  @override
  State<NewChatSheet> createState() => _NewChatSheetState();
}

class _NewChatSheetState extends State<NewChatSheet> {
  final _path = TextEditingController();
  final _label = TextEditingController();
  final _prompt = TextEditingController();
  Agent _agent = Agent.claude;
  Mode _mode = Mode.headless;
  String _model = chatModels.first.$2;

  /// The folder shown (absolute, as the box answered), its subfolders, and home.
  String? _dir;
  String? _home;
  List<String> _names = const [];
  String? _error;
  bool _missing = false;
  bool _loading = false;
  bool _starting = false;
  bool _started = false;

  /// Counts listings asked for: only the newest one's answer is shown.
  int _asked = 0;

  /// What follows the last `/` of the field: the folders shown start with it.
  String _filter = '';

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (!_started) {
      _started = true;
      _open(widget.cwd ?? '~');
    }
  }

  @override
  void dispose() {
    _path.dispose();
    _label.dispose();
    _prompt.dispose();
    super.dispose();
  }

  /// Lists [path]. [keepText]: the user is typing, so the field keeps what they typed instead of
  /// becoming the folder's path.
  Future<void> _open(
    String path, {
    bool make = false,
    bool keepText = false,
  }) async {
    final link = Femme.of(context).link;
    final asked = ++_asked;
    setState(() {
      _loading = true;
      _error = null;
      _missing = false;
    });
    try {
      final r = (await link.req(Req.folders(path, make: make))).folders;
      if (!mounted || asked != _asked) return;
      setState(() {
        _home ??= path == '~' ? r.path : null;
        _dir = r.path;
        _names = [...r.names]
          ..sort((a, b) => a.toLowerCase().compareTo(b.toLowerCase()));
        if (!keepText) {
          _path.text = _shown(r.path);
          _filter = '';
        }
      });
    } catch (e) {
      if (!mounted || asked != _asked) return;
      setState(() {
        _error = describeError(e);
        _missing = e is FemmeError && e.code == 'NotFound';
      });
    } finally {
      if (mounted && asked == _asked) setState(() => _loading = false);
    }
  }

  /// The field for folder [abs]: its path ending in `/`, so what is typed next filters it.
  String _shown(String abs) {
    final d = _display(abs);
    return d.endsWith('/') ? d : '$d/';
  }

  /// The field changed: filter by what follows the last `/`, and list the folder before it when
  /// that is another one.
  void _typed(String text) {
    final (dir, filter) = splitFolderPath(text);
    setState(() => _filter = filter);
    final shownDir = _dir == null ? null : _shown(_dir!);
    if (dir.isNotEmpty && dir != shownDir && dir != '~') {
      _open(dir, keepText: true);
    } else if (dir == '~' && shownDir != '~/') {
      _open('~', keepText: true);
    }
  }

  String _display(String abs) {
    final h = _home;
    if (h != null && (abs == h || abs.startsWith('$h/'))) {
      return '~${abs.substring(h.length)}';
    }
    return homeShort(abs);
  }

  /// The breadcrumb: (name, absolute path) from home down to [_dir].
  List<(String, String)> _crumbs() {
    final dir = _dir;
    if (dir == null) return const [];
    final h = _home;
    final base = h != null && (dir == h || dir.startsWith('$h/')) ? h : '';
    final rest = dir
        .substring(base.length)
        .split('/')
        .where((p) => p.isNotEmpty);
    final out = <(String, String)>[
      (base.isEmpty ? '/' : '~', base.isEmpty ? '/' : base),
    ];
    var acc = base;
    for (final p in rest) {
      acc = '$acc/$p';
      out.add((p, acc));
    }
    return out;
  }

  Future<void> _start() async {
    final dir = _dir;
    if (dir == null) return;
    final link = Femme.of(context).link;
    setState(() => _starting = true);
    actionHaptic();
    String? opt(TextEditingController c) =>
        c.text.trim().isEmpty ? null : c.text.trim();
    try {
      final sid = (await link.req(
        Req.sessionCreate(
          cwd: dir,
          agent: _agent,
          mode: _mode,
          label: opt(_label),
          prompt: opt(_prompt),
          model: _agent == Agent.claude ? _model : null,
        ),
      )).session;
      if (mounted) Navigator.of(context).pop(sid);
    } catch (e) {
      if (mounted) await showProblem(context, 'Could not start', e);
    } finally {
      if (mounted) setState(() => _starting = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final crumbs = _crumbs();
    final shown = matchingFolders(_names, _filter);
    return SheetPage(
      title: 'New chat',
      doneLabel: 'Start',
      busy: _starting,
      onDone: _dir == null || _loading ? null : _start,
      child: ListView(
        children: [
          CupertinoListSection.insetGrouped(
            backgroundColor: FemmeColors.paperC,
            decoration: sectionBox(context),
            header: const Text('Folder'),
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(12, 8, 12, 4),
                child: CupertinoTextField(
                  decoration: fieldBox(context),
                  placeholderStyle: fieldHint(context),
                  controller: _path,
                  placeholder: '~/path/to/project',
                  autocorrect: false,
                  prefix: const Padding(
                    padding: EdgeInsets.only(left: 8),
                    child: Icon(CupertinoIcons.folder, size: 18),
                  ),
                  textInputAction: TextInputAction.go,
                  onChanged: _typed,
                  onSubmitted: (v) => _open(v.trim().isEmpty ? '~' : v.trim()),
                ),
              ),
              SizedBox(
                height: 36,
                child: ListView(
                  scrollDirection: Axis.horizontal,
                  padding: const EdgeInsets.symmetric(horizontal: 8),
                  children: [
                    for (final (i, (name, abs)) in crumbs.indexed) ...[
                      if (i > 0)
                        Icon(
                          CupertinoIcons.chevron_right,
                          size: 12,
                          color: muted,
                        ),
                      CupertinoButton(
                        sizeStyle: CupertinoButtonSize.small,
                        padding: const EdgeInsets.symmetric(horizontal: 6),
                        onPressed: i == crumbs.length - 1
                            ? null
                            : () => _open(abs),
                        child: Text(name),
                      ),
                    ],
                  ],
                ),
              ),
              if (_loading)
                const Padding(
                  padding: EdgeInsets.all(12),
                  child: CupertinoActivityIndicator(),
                ),
              if (_error != null)
                ListRow(
                  title: Text(_error!, style: TextStyle(color: muted)),
                  trailing: _missing
                      ? CupertinoButton(
                          sizeStyle: CupertinoButtonSize.small,
                          onPressed: () => _open(_path.text.trim(), make: true),
                          child: const Text('Create folder'),
                        )
                      : null,
                ),
              if (!_loading && _error == null && shown.isEmpty)
                ListRow(
                  title: Text(
                    _filter.isEmpty
                        ? 'no subfolders'
                        : 'no folder starts with $_filter',
                    style: TextStyle(color: muted),
                  ),
                ),
              for (final n in shown)
                ListRow(
                  leading: const Icon(CupertinoIcons.folder_fill),
                  title: Text(n),
                  trailing: const RowChevron(),
                  onTap: () {
                    tapHaptic();
                    _open('$_dir/$n');
                  },
                ),
            ],
          ),
          CupertinoListSection.insetGrouped(
            backgroundColor: FemmeColors.paperC,
            decoration: sectionBox(context),
            header: const Text('Agent'),
            children: [
              _segment<Agent>(_agent, const {
                Agent.claude: 'Claude',
                Agent.codex: 'Codex',
                Agent.pi: 'Pi',
                Agent.shell: 'Shell',
              }, (a) => setState(() => _agent = a)),
              _segment<Mode>(_mode, const {
                Mode.headless: 'Headless',
                Mode.tui: 'Terminal',
              }, (m) => setState(() => _mode = m)),
              if (_agent == Agent.claude)
                ListRow(
                  title: const Text('Model'),
                  additionalInfo: Text(
                    familyLabel(
                      chatModels.firstWhere((m) => m.$2 == _model).$1,
                      Femme.of(context).store.claudeModels,
                    ),
                  ),
                  trailing: const RowChevron(),
                  onTap: _pickModel,
                ),
            ],
          ),
          CupertinoListSection.insetGrouped(
            backgroundColor: FemmeColors.paperC,
            decoration: sectionBox(context),
            header: const Text('Start with'),
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(12, 8, 12, 4),
                child: CupertinoTextField(
                  decoration: fieldBox(context),
                  placeholderStyle: fieldHint(context),
                  controller: _label,
                  placeholder: 'label (optional)',
                ),
              ),
              Padding(
                padding: const EdgeInsets.fromLTRB(12, 4, 12, 8),
                child: CupertinoTextField(
                  decoration: fieldBox(context),
                  placeholderStyle: fieldHint(context),
                  controller: _prompt,
                  placeholder: 'first prompt (optional)',
                  minLines: 3,
                  maxLines: 8,
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }

  Widget _segment<T extends Object>(
    T value,
    Map<T, String> labels,
    void Function(T) set,
  ) => Padding(
    padding: const EdgeInsets.all(10),
    child: CupertinoSlidingSegmentedControl<T>(
      thumbColor: FemmeColors.panelC.resolveFrom(context),
      groupValue: value,
      onValueChanged: (v) {
        if (v != null) {
          tapHaptic();
          set(v);
        }
      },
      children: {for (final e in labels.entries) e.key: Text(e.value)},
    ),
  );

  Future<void> _pickModel() async {
    final newest = Femme.of(context).store.claudeModels;
    final m = await showCupertinoModalPopup<String>(
      context: context,
      builder: (c) => MenuSheet(
        title: const Text('Model'),
        actions: [
          for (final (label, id) in chatModels)
            MenuAction(
              isDefaultAction: id == _model,
              onPressed: () => Navigator.pop(c, id),
              child: Text(familyLabel(label, newest)),
            ),
        ],
        cancelButton: MenuAction(
          onPressed: () => Navigator.pop(c),
          child: const Text('Cancel'),
        ),
      ),
    );
    if (m != null) setState(() => _model = m);
  }
}
