import 'package:flutter/cupertino.dart';
import 'package:url_launcher/url_launcher.dart';

import '../../state/apps.dart';
import '../../state/box.dart';
import '../femme.dart';
import '../theme.dart';
import '../widgets.dart';
import 'app_dot.dart';
import 'poll.dart';
import 'reveal.dart';
import '../desk.dart';

/// A pushed page of an app: its name in the bar, grey grouped ground.
class _Page extends StatelessWidget {
  const _Page({required this.title, required this.child, this.trailing});
  final String title;
  final Widget child;
  final Widget? trailing;

  @override
  Widget build(BuildContext context) => CupertinoPageScaffold(
    backgroundColor: FemmeColors.deskC.resolveFrom(context),
    navigationBar: CupertinoNavigationBar(
      middle: Text(title),
      trailing: trailing,
    ),
    child: DeskBody(child: child),
  );
}

Widget _muted(BuildContext context, String text) => Padding(
  padding: const EdgeInsets.fromLTRB(20, 24, 20, 0),
  child: Text(
    text,
    style: TextStyle(color: FemmeColors.mutedC.resolveFrom(context)),
  ),
);

Widget _failed(BuildContext context, String text) => Padding(
  padding: const EdgeInsets.fromLTRB(20, 16, 20, 0),
  child: Text(
    text,
    style: TextStyle(color: FemmeColors.badC.resolveFrom(context)),
  ),
);

/// An app's domains: each one selectable text, with a button that opens it.
class AppDomainsScreen extends StatelessWidget {
  const AppDomainsScreen({super.key, required this.app});
  final AppInfo app;

  @override
  Widget build(BuildContext context) => _Page(
    title: 'Domains',
    child: ListView(
      children: [
        if (app.domains.isEmpty)
          _muted(context, 'no domains')
        else
          CupertinoListSection.insetGrouped(
            backgroundColor: FemmeColors.paperC,
            decoration: sectionBox(context),
            header: Text(app.id),
            children: [
              for (final d in app.domains)
                Padding(
                  padding: const EdgeInsets.fromLTRB(20, 0, 8, 0),
                  child: Row(
                    children: [
                      Expanded(child: SelectText(d)),
                      CupertinoButton(
                        minimumSize: const Size(44, 44),
                        padding: const EdgeInsets.symmetric(horizontal: 8),
                        onPressed: () {
                          tapHaptic();
                          launchUrl(
                            Uri.parse('https://$d'),
                            mode: LaunchMode.externalApplication,
                          );
                        },
                        child: const Text('Open'),
                      ),
                    ],
                  ),
                ),
            ],
          ),
      ],
    ),
  );
}

/// The notes agents read about an app: selectable text, and Edit (a sheet with Cancel and Done).
class AppNotesScreen extends StatefulWidget {
  const AppNotesScreen({super.key, required this.app});
  final AppInfo app;

  @override
  State<AppNotesScreen> createState() => _AppNotesScreenState();
}

class _AppNotesScreenState extends State<AppNotesScreen> {
  late String _notes = widget.app.notes;
  bool _busy = false;

  Future<void> _edit() async {
    final link = Femme.of(context).link;
    final text = await showCupertinoSheet<String>(
      context: context,
      scrollableBuilder: (_, _) => _NotesSheet(initial: _notes),
    );
    if (text == null || text == _notes || !mounted) return;
    setState(() => _busy = true);
    try {
      final body = await boardCall(
        link.req,
        'PATCH',
        appPath(widget.app.id),
        body: {'notes': text},
      );
      final saved = parseApp(body).notes;
      actionHaptic();
      if (mounted) setState(() => _notes = saved);
    } catch (e) {
      if (mounted) {
        await showNote(context, 'Notes not saved', describeAppsError(e));
      }
    }
    if (mounted) setState(() => _busy = false);
  }

  @override
  Widget build(BuildContext context) => _Page(
    title: 'Notes',
    trailing: _busy
        ? const CupertinoActivityIndicator()
        : CupertinoButton(
            padding: EdgeInsets.zero,
            onPressed: _edit,
            child: const Text('Edit'),
          ),
    child: ListView(
      padding: const EdgeInsets.fromLTRB(20, 16, 20, 32),
      children: [
        if (_notes.trim().isEmpty)
          Text(
            'No notes. What is written here is what agents read about ${widget.app.id}.',
            style: TextStyle(color: FemmeColors.mutedC.resolveFrom(context)),
          )
        else
          SelectText(_notes),
      ],
    ),
  );
}

class _NotesSheet extends StatefulWidget {
  const _NotesSheet({required this.initial});
  final String initial;

  @override
  State<_NotesSheet> createState() => _NotesSheetState();
}

class _NotesSheetState extends State<_NotesSheet> {
  late final _text = TextEditingController(text: widget.initial);

  @override
  void dispose() {
    _text.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => SheetPage(
    title: 'Notes',
    onDone: () => Navigator.of(context).pop(_text.text),
    child: ListView(
      padding: const EdgeInsets.all(16),
      children: [
        CupertinoTextField(
          decoration: fieldBox(context),
          placeholderStyle: fieldHint(context),
          key: const ValueKey('notes-field'),
          controller: _text,
          autofocus: true,
          minLines: 8,
          maxLines: null,
          textAlignVertical: TextAlignVertical.top,
          placeholder: 'What agents should know about this app',
        ),
      ],
    ),
  );
}

/// An app's last 30 events, newest first, read every 15 s while shown.
class AppEventsScreen extends StatefulWidget {
  const AppEventsScreen({super.key, required this.appId});
  final String appId;

  @override
  State<AppEventsScreen> createState() => _AppEventsScreenState();
}

class _AppEventsScreenState extends State<AppEventsScreen> with Polling {
  List<AppEvent>? _events;
  String? _error;

  @override
  Duration get every => const Duration(seconds: 15);

  @override
  Future<void> poll() async {
    final link = Femme.of(context).link;
    try {
      final body = await boardCall(
        link.req,
        'GET',
        '/api/apps/events?app=${Uri.encodeQueryComponent(widget.appId)}&last=30',
      );
      final events = parseAppEvents(body);
      if (mounted) {
        setState(() {
          _events = events;
          _error = null;
        });
      }
    } catch (e) {
      if (mounted) setState(() => _error = describeAppsError(e));
    }
  }

  Widget _row(BuildContext context, AppEvent e) {
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final level = eventLevel(e.kind);
    return Padding(
      padding: const EdgeInsets.fromLTRB(20, 10, 16, 10),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Padding(
            padding: const EdgeInsets.only(top: 6, right: 10),
            child: AppDot(level),
          ),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  eventWord(e.kind),
                  style: TextStyle(
                    fontWeight: FontWeight.w600,
                    color: level == AppLevel.bad
                        ? FemmeColors.badC.resolveFrom(context)
                        : null,
                  ),
                ),
                if (e.detail.isNotEmpty)
                  SelectText(
                    e.detail,
                    style: TextStyle(fontSize: 13, color: muted),
                  ),
              ],
            ),
          ),
          if (e.ts != null)
            Padding(
              padding: const EdgeInsets.only(left: 8, top: 2),
              child: Text(
                '${agoWords(e.ts!, DateTime.now())} ago',
                style: TextStyle(fontSize: 13, color: muted),
              ),
            ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final events = _events;
    return _Page(
      title: 'Events',
      child: ListView(
        children: [
          if (events == null && _error == null)
            const Padding(
              padding: EdgeInsets.all(32),
              child: CupertinoActivityIndicator(),
            ),
          if (_error != null) _failed(context, _error!),
          if (events != null && events.isEmpty)
            _muted(context, 'nothing has happened to ${widget.appId} yet'),
          if (events != null && events.isNotEmpty)
            CupertinoListSection.insetGrouped(
              backgroundColor: FemmeColors.paperC,
              decoration: sectionBox(context),
              header: Text(widget.appId),
              children: [for (final e in events) _row(context, e)],
            ),
        ],
      ),
    );
  }
}

/// The last 200 lines an app logged, as the box gives them (every secret replaced by its name):
/// selectable monospaced text. Read once, and again with the button.
class AppLogsScreen extends StatefulWidget {
  const AppLogsScreen({super.key, required this.appId});
  final String appId;

  @override
  State<AppLogsScreen> createState() => _AppLogsScreenState();
}

class _AppLogsScreenState extends State<AppLogsScreen> {
  String? _lines;
  String? _error;
  bool _busy = false;
  bool _asked = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (!_asked) {
      _asked = true;
      _read();
    }
  }

  Future<void> _read() async {
    final link = Femme.of(context).link;
    setState(() => _busy = true);
    try {
      final body = await boardCall(
        (r) => link.req(r, timeout: const Duration(seconds: 60)),
        'GET',
        appPath(widget.appId, '/logs?tail=200'),
      );
      final lines = parseAppLogs(body);
      if (mounted) {
        setState(() {
          _lines = lines;
          _error = null;
        });
      }
    } catch (e) {
      if (mounted) setState(() => _error = describeAppsError(e));
    }
    if (mounted) setState(() => _busy = false);
  }

  @override
  Widget build(BuildContext context) {
    final lines = _lines;
    return _Page(
      title: 'Logs',
      trailing: _busy
          ? const CupertinoActivityIndicator()
          : CupertinoButton(
              padding: EdgeInsets.zero,
              onPressed: () {
                tapHaptic();
                _read();
              },
              child: const Text('Reload'),
            ),
      child: ListView(
        padding: const EdgeInsets.fromLTRB(12, 12, 12, 32),
        children: [
          if (_error != null) _failed(context, _error!),
          if (lines != null && lines.trim().isEmpty)
            _muted(context, 'no log lines'),
          if (lines != null && lines.trim().isNotEmpty)
            SelectText(
              lines,
              key: const ValueKey('app-logs'),
              style: monoStyle.copyWith(fontSize: 12),
            ),
        ],
      ),
    );
  }
}
