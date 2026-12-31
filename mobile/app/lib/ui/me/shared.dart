/// What was sent to FEMME from another app's share menu, and how it is doing.
library;

import 'package:flutter/cupertino.dart';

import '../../state/share_in.dart';
import '../chat/look.dart' show badText, toast;
import '../desk.dart';
import '../femme.dart';
import '../theme.dart';
import '../widgets.dart';

/// `sending 40 %`, `sent`, `not sent: no connection`.
String sharedLine(Shared s) => switch (s.state) {
  ShareState.sending =>
    s.have == 0 ? 'sending' : 'sending ${(s.part * 100).floor()} %',
  ShareState.sent => 'sent',
  ShareState.failed || ShareState.refused => 'not sent: ${_why(s.error)}',
};

String _why(String? error) => switch (error) {
  'not paired' => 'this phone is no longer paired with that box',
  'chat closed' => 'the chat is closed',
  'too big' => 'it is too big',
  'box disk full' => 'the box has no room left',
  'box too old' => 'the box has to be updated first',
  'no connection' => 'no connection',
  'box busy' => 'the box was busy',
  'expired' => 'too old, share it again',
  _ => 'it did not get through',
};

bool _isStuck(Shared s) =>
    s.state == ShareState.failed || s.state == ShareState.refused;

void _openShared(BuildContext context, ShareIn share) => Navigator.of(context)
    .push(CupertinoPageRoute<void>(builder: (_) => SharedPage(share: share)));

/// The home's quiet line, only while something did not arrive: he shares from another app and has
/// no reason to look under Me.
class NotSentLine extends StatelessWidget {
  const NotSentLine({super.key, required this.share});
  final ShareIn share;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: share,
    builder: (context, _) {
      final n = share.rows.where(_isStuck).length;
      if (n == 0) return const SizedBox(width: double.infinity);
      final color = FemmeColors.onDeskC.resolveFrom(context);
      return CupertinoButton(
        key: const ValueKey('home-not-sent'),
        padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 6),
        onPressed: () => _openShared(context, share),
        child: Row(
          children: [
            Flexible(
              child: Text(
                n == 1
                    ? '1 shared item was not sent'
                    : '$n shared items were not sent',
                style: TextStyle(fontSize: 13, color: color),
              ),
            ),
            const SizedBox(width: 4),
            Icon(CupertinoIcons.chevron_forward, size: 12, color: color),
          ],
        ),
      );
    },
  );
}

/// The row under Me; nothing until something was shared.
class SharedSection extends StatelessWidget {
  const SharedSection({super.key, required this.share});
  final ShareIn share;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: share,
    builder: (context, _) {
      final rows = share.rows;
      if (rows.isEmpty) return const SizedBox.shrink();
      final stuck = rows.where(_isStuck).length;
      final going = rows.where((s) => s.state == ShareState.sending).length;
      return CupertinoListSection.insetGrouped(
        backgroundColor: FemmeColors.paperC,
        decoration: sectionBox(context),
        children: [
          ListRow(
            key: const ValueKey('me-shared'),
            leading: const Icon(CupertinoIcons.square_arrow_up),
            title: const Text('Shared to FEMME', maxLines: 2),
            subtitle: Text(
              stuck > 0
                  ? '$stuck not sent'
                  : going > 0
                  ? '$going on the way'
                  : '${rows.length}',
            ),
            trailing: const RowChevron(),
            onTap: () => _openShared(context, share),
          ),
        ],
      );
    },
  );
}

class SharedPage extends StatefulWidget {
  const SharedPage({super.key, required this.share});
  final ShareIn share;

  @override
  State<SharedPage> createState() => _SharedPageState();
}

class _SharedPageState extends State<SharedPage> {
  /// Those asked to go again, until the phone has answered.
  final _again = <String>{};

  @override
  void initState() {
    super.initState();
    widget.share.watch(true);
  }

  @override
  void dispose() {
    widget.share.watch(false);
    super.dispose();
  }

  Future<void> _retry(Shared s) async {
    if (!_again.add(s.id)) return;
    setState(() {});
    try {
      final did = await widget.share.retry(s.id);
      final now = widget.share.rows.where((r) => r.id == s.id).firstOrNull;
      if (!did && mounted && now != null && _isStuck(now)) {
        toast(context, 'It cannot be sent again from here: share it once more');
      }
    } on Object catch (e) {
      if (mounted) await showProblem(context, 'Not sent', e);
    } finally {
      _again.remove(s.id);
      if (mounted) setState(() {});
    }
  }

  Future<void> _forget(Shared s) async {
    if (s.state != ShareState.sent) {
      final ok = await confirmAction(
        context,
        title: 'Take it off the list?',
        message: s.state == ShareState.sending
            ? 'What is still on its way to ${s.target} is stopped.'
            : 'It did not arrive in ${s.target}, and is then gone here.',
        action: 'Take off',
      );
      if (!ok) return;
    }
    try {
      await widget.share.forget(s.id);
    } on Object catch (e) {
      if (mounted) await showProblem(context, 'Still on the list', e);
    }
  }

  void _open(Shared s) => Navigator.of(context, rootNavigator: true).push(
    CupertinoPageRoute<void>(
      builder: (context) =>
          sessionScreen(Femme.of(context).store.session(s.sid), s.sid),
    ),
  );

  @override
  Widget build(BuildContext context) => CupertinoPageScaffold(
    backgroundColor: FemmeColors.deskC.resolveFrom(context),
    child: CustomScrollView(
      slivers: [
        CupertinoSliverNavigationBar(
          largeTitle: const Text('Shared'),
          previousPageTitle: 'Me',
          backgroundColor: FemmeColors.deskC.resolveFrom(context),
        ),
        SliverPaper(
          slivers: [
            SliverToBoxAdapter(
              child: ListenableBuilder(
                listenable: widget.share,
                builder: (context, _) => _list(context, widget.share.rows),
              ),
            ),
          ],
        ),
      ],
    ),
  );

  Widget _list(BuildContext context, List<Shared> rows) {
    final muted = FemmeColors.mutedC.resolveFrom(context);
    if (rows.isEmpty) {
      return Padding(
        padding: const EdgeInsets.all(32),
        child: Text(
          'Nothing here now. What you send to FEMME from another app stands here for 7 days.',
          textAlign: TextAlign.center,
          style: TextStyle(color: muted),
        ),
      );
    }
    return CupertinoListSection.insetGrouped(
      // the sheet's round corners lie behind it: a ground of its own would square them
      backgroundColor: const Color(0x00000000),
      decoration: sectionBox(context),
      footer: const Text('Sent ones go from this list after 7 days.'),
      children: [
        for (final s in rows)
          ListRow(
            key: ValueKey('shared-${s.id}'),
            title: Text(s.target.isEmpty ? 'a chat' : s.target, maxLines: 2),
            // why it did not arrive is the point of the row: it goes on in the next line, and
            // the button stands under it instead of taking its room
            subtitle: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  [
                    sharedLine(s),
                    if (s.files > 0)
                      s.files == 1 ? '1 file' : '${s.files} files',
                    ago(s.created),
                  ].join(' · '),
                  maxLines: 5,
                  style: _isStuck(s)
                      ? TextStyle(color: badText(context))
                      : null,
                ),
                if (s.state == ShareState.failed)
                  CupertinoButton(
                    key: ValueKey('again-${s.id}'),
                    padding: const EdgeInsets.only(right: 16),
                    onPressed: _again.contains(s.id) ? null : () => _retry(s),
                    child: const Text(
                      'Try again',
                      style: TextStyle(fontWeight: FontWeight.w600),
                    ),
                  ),
              ],
            ),
            trailing: CupertinoButton(
              key: ValueKey('off-${s.id}'),
              padding: const EdgeInsets.symmetric(horizontal: 8),
              onPressed: () => _forget(s),
              child: Icon(
                CupertinoIcons.xmark,
                size: 16,
                color: muted,
                semanticLabel: 'take off the list',
              ),
            ),
            onTap: s.state == ShareState.sent ? () => _open(s) : null,
          ),
      ],
    );
  }
}
