import 'package:flutter/cupertino.dart';

import '../../net/models.dart' hide Row;
import '../../state/archive.dart';
import '../../state/org.dart';
import '../femme.dart';
import '../archive.dart';
import '../theme.dart';
import '../widgets.dart';
import 'figure.dart';
import 'float_menu.dart';
import '../notes/notes_page.dart';

/// What was picked in the menu: a manager to talk to, or a chat to open.
typedef MenuPick = ({Manager? manager, String? sid});

/// The menu slides in from the left over the screen: search, the managers with how each does,
/// then the newest chats. A tap beside it, or a swipe back, closes it.
Future<MenuPick?> openMenu(BuildContext context) {
  final still = MediaQuery.disableAnimationsOf(context);
  return Navigator.of(context, rootNavigator: true).push(
    PageRouteBuilder<MenuPick>(
      opaque: false,
      barrierDismissible: true,
      barrierLabel: 'Close the menu',
      barrierColor: const Color(0x33000000),
      transitionDuration: still
          ? Duration.zero
          : const Duration(milliseconds: 220),
      reverseTransitionDuration: still
          ? Duration.zero
          : const Duration(milliseconds: 180),
      pageBuilder: (context, _, _) => const Align(
        alignment: Alignment.centerLeft,
        child: FractionallySizedBox(widthFactor: 0.84, child: MenuPanel()),
      ),
      transitionsBuilder: (context, a, _, child) => SlideTransition(
        position: Tween(begin: const Offset(-1, 0), end: Offset.zero).animate(
          CurvedAnimation(parent: a, curve: const Cubic(0.32, 0.72, 0, 1)),
        ),
        child: child,
      ),
    ),
  );
}

/// A manager's state in one quiet word; nothing for one that simply idles.
String menuWord(FloorState s) => switch (s) {
  FloorState.waiting => 'asks',
  FloorState.working => 'working',
  FloorState.failed => 'failed',
  FloorState.crashed => 'crashed',
  FloorState.interrupted => 'stopped',
  FloorState.paused => 'paused',
  FloorState.done => 'done',
  FloorState.asleep => 'asleep',
  FloorState.idle || FloorState.none => '',
};

/// The menu's own page.
class MenuPanel extends StatefulWidget {
  const MenuPanel({super.key});

  @override
  State<MenuPanel> createState() => _MenuPanelState();
}

class _MenuPanelState extends State<MenuPanel> {
  final _search = TextEditingController();

  @override
  void dispose() {
    _search.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final f = Femme.of(context);
    final org = f.org?.org;
    final ink = FemmeColors.inkC.resolveFrom(context);
    // the menu is the desk drawn out: names in ink, their quiet words in the desk's own quiet
    // colour, the search field a piece of paper on it
    final muted = FemmeColors.onDeskC.resolveFrom(context);
    final paper = FemmeColors.deskC.resolveFrom(context);
    final q = _search.text.trim().toLowerCase();
    bool has(String t) => q.isEmpty || t.toLowerCase().contains(q);

    final people = [
      for (final m in org?.people ?? const <Manager>[])
        if (has(m.title)) m,
    ];
    // The newest chats first; a manager's own chat is its line above, not a chat here.
    final own = {
      for (final m in org?.people ?? const <Manager>[])
        for (final s in m.seats) ?s.sid,
    };
    final all = [
      for (final s in f.store.live)
        if (!own.contains(s.id) && has(s.title)) s,
    ]..sort((a, b) => b.rev.compareTo(a.rev));
    final away = archivedOf(f.store, f.org?.listed);
    final chats = [
      for (final s in all)
        if (!away.contains(s.id)) s,
    ];
    final archived = [
      for (final s in all)
        if (away.contains(s.id)) s,
    ];

    Widget head(String t) => Padding(
      padding: const EdgeInsets.fromLTRB(20, 18, 20, 4),
      child: Text(
        t,
        style: TextStyle(
          fontSize: 13,
          fontWeight: FontWeight.w600,
          color: muted,
        ),
      ),
    );

    Widget line({
      required Key key,
      required String title,
      required VoidCallback onTap,
      Widget? leading,
      String word = '',
      bool loud = false,
      bool dot = false,
      String? spoken,
      VoidCallback? onHold,
    }) => Semantics(
      button: true,
      label: spoken ?? title,
      excludeSemantics: true,
      onTap: onTap,
      onLongPress: onHold,
      child: GestureDetector(
        onLongPress: onHold,
        child: CupertinoButton(
          key: key,
          padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 4),
          minimumSize: const Size(44, 48),
          onPressed: onTap,
          child: LayoutBuilder(
            builder: (context, row) {
              const name = TextStyle(fontSize: 17);
              final said = TextStyle(
                fontSize: 14,
                fontWeight: loud ? FontWeight.w600 : FontWeight.w400,
              );
              // Where the name and its state word do not both fit on the line, as with large
              // text, the word goes under the name: the name keeps the room, and the state
              // stays a word (a mark would read like the dot of 'finished').
              var under = false;
              if (word.isNotEmpty) {
                final base = DefaultTextStyle.of(context).style;
                final scaler = MediaQuery.textScalerOf(context);
                double wide(String t, TextStyle st) => (TextPainter(
                  text: TextSpan(text: t, style: base.merge(st)),
                  textDirection: TextDirection.ltr,
                  textScaler: scaler,
                  maxLines: 1,
                )..layout()).width;
                under =
                    wide(title, name) + 8 + wide(word, said) >
                    row.maxWidth - (leading == null ? 0 : 44);
              }
              final state = Text(
                word,
                key: under ? ValueKey('menu-under-$title') : null,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: said.copyWith(color: loud ? ink : muted),
              );
              return Row(
                children: [
                  if (leading != null) ...[
                    SizedBox(width: 32, child: Center(child: leading)),
                    const SizedBox(width: 12),
                  ],
                  Expanded(
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          title,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: name.copyWith(color: ink),
                        ),
                        if (under) state,
                      ],
                    ),
                  ),
                  if (word.isNotEmpty && !under)
                    Padding(
                      padding: const EdgeInsets.only(left: 8),
                      child: state,
                    ),
                  if (dot)
                    Padding(
                      padding: const EdgeInsets.only(left: 8),
                      child: Container(
                        width: 8,
                        height: 8,
                        decoration: BoxDecoration(
                          color: ink,
                          shape: BoxShape.circle,
                        ),
                      ),
                    ),
                ],
              );
            },
          ),
        ),
      ),
    );

    Widget chat(Session s) {
      final unread = !s.needsYou && s.attention == Attention.done;
      final word = s.needsYou
          ? 'asks'
          : s.status == SessionStatus.working
          ? 'working'
          : '';
      return SessionActions(
        session: s,
        color: paper,
        // here a swipe closes the menu, never a chat
        swipe: false,
        child: line(
          key: ValueKey('menu-chat-${s.id}'),
          title: s.title,
          word: word,
          loud: s.needsYou,
          dot: unread,
          spoken: unread
              ? '${s.title}, done'
              : word.isEmpty
              ? s.title
              : '${s.title}, $word',
          onTap: () => Navigator.of(context).pop((manager: null, sid: s.id)),
        ),
      );
    }

    // A swipe to the left puts the menu away, wherever on it the finger starts.
    return GestureDetector(
      key: const ValueKey('menu-panel'),
      behavior: HitTestBehavior.translucent,
      onHorizontalDragEnd: (d) {
        if ((d.primaryVelocity ?? 0) < -150) Navigator.of(context).maybePop();
      },
      child: ColoredBox(
        color: paper,
        child: SafeArea(
          right: false,
          child: CustomScrollView(
            slivers: [
              SliverToBoxAdapter(
                child: Padding(
                  padding: const EdgeInsets.fromLTRB(16, 12, 16, 0),
                  child: CupertinoSearchTextField(
                    controller: _search,
                    placeholder: 'Search',
                    borderRadius: BorderRadius.circular(22),
                    backgroundColor: FemmeColors.paperC.resolveFrom(context),
                    placeholderStyle: TextStyle(
                      color: FemmeColors.mutedC.resolveFrom(context),
                    ),
                    itemColor: FemmeColors.mutedC,
                    padding: const EdgeInsets.symmetric(
                      horizontal: 12,
                      vertical: 11,
                    ),
                    onChanged: (_) => setState(() {}),
                  ),
                ),
              ),
              if (people.isNotEmpty)
                SliverToBoxAdapter(child: head('Managers')),
              SliverList.list(
                children: [
                  for (final m in people)
                    () {
                      final floor = floorOf(
                        m,
                        org!,
                        f.store.session,
                        live: f.store.live,
                      );
                      final word = menuWord(floor.state);
                      final seat = seatFor(m);
                      // finished and not looked at: holding the line offers OK, as a long press
                      // on a chat does
                      final chat = floor.state == FloorState.done
                          ? f.store.sessions[floor.sid ?? floor.seat?.sid]
                          : null;
                      return Builder(
                        builder: (anchor) => line(
                          key: ValueKey('menu-${m.id}'),
                          title: m.title,
                          leading: Figure(
                            look: seat?.look,
                            color: seat?.color,
                            size: 30,
                          ),
                          // finished and not looked at yet: a dot; anything else in a word
                          word: floor.state == FloorState.done ? '' : word,
                          loud: floor.state == FloorState.waiting,
                          dot: floor.state == FloorState.done,
                          spoken: word.isEmpty ? m.title : '${m.title}, $word',
                          onTap: () =>
                              Navigator.of(context)
                                  .pop((manager: m, sid: null)),
                          onHold: chat == null
                              ? null
                              : () async {
                                  final pick = await showFloatMenu<String>(
                                    anchor,
                                    [
                                      const FloatItem(
                                        'ok',
                                        'OK',
                                        icon: CupertinoIcons.checkmark,
                                      ),
                                    ],
                                  );
                                  if (pick == 'ok' && anchor.mounted) {
                                    await okSession(anchor, chat);
                                  }
                                },
                        ),
                      );
                    }(),
                ],
              ),
              // the only way to them when the app starts without a connection and lists no chat
              if (f.notes case final notes? when has('Notes'))
                SliverToBoxAdapter(
                  child: ListenableBuilder(
                    listenable: notes,
                    builder: (context, _) => !notes.isKnown
                        ? const SizedBox.shrink()
                        : line(
                            key: const ValueKey('menu-notes'),
                            title: 'Notes',
                            leading: SizedBox(
                              width: 30,
                              child: Icon(
                                CupertinoIcons.square_list,
                                size: 24,
                                color: muted,
                              ),
                            ),
                            onTap: () {
                              final nav = Navigator.of(context)..pop();
                              openNotes(nav.context, notes);
                            },
                          ),
                  ),
                ),
              if (chats.isNotEmpty) SliverToBoxAdapter(child: head('Chats')),
              SliverList.builder(
                itemCount: chats.length,
                itemBuilder: (context, i) => chat(chats[i]),
              ),
              ...archiveSlivers(
                archived: archived,
                org: f.org?.listed,
                prefs: f.prefs,
                isSearching: q.isNotEmpty,
                color: muted,
                inset: 20,
                // under the fold's own word, past its chevron
                chats: (chats, inset) => SliverPadding(
                  padding: EdgeInsets.only(left: inset),
                  sliver: SliverList.builder(
                    itemCount: chats.length,
                    itemBuilder: (context, i) => chat(chats[i]),
                  ),
                ),
              ),
              if (people.isEmpty && all.isEmpty)
                SliverToBoxAdapter(
                  child: Padding(
                    padding: const EdgeInsets.all(20),
                    child: Text(
                      q.isEmpty ? 'No chats yet.' : 'Nothing called that.',
                      style: TextStyle(fontSize: 16, color: muted),
                    ),
                  ),
                ),
              const SliverPadding(padding: EdgeInsets.only(bottom: 24)),
            ],
          ),
        ),
      ),
    );
  }
}
