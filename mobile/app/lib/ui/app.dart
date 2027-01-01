import 'dart:async';
import 'dart:io' show Directory;

import 'package:flutter/cupertino.dart';

import '../net/lifecycle.dart';
import '../net/link.dart';
import '../state/box_watch.dart';
import '../state/links.dart';
import '../state/notes/notes.dart';
import '../state/org.dart';
import '../state/push.dart';
import '../state/pairing.dart';
import '../state/prefs.dart';
import '../state/share_in.dart';
import '../state/store.dart';
import 'box.dart';
import 'chat/held.dart';
import 'chats.dart';
import 'femme.dart';
import 'home/places.dart';
import 'me.dart';
import 'now.dart';
import 'pair.dart';
import 'theme.dart';
import 'widgets.dart';
import 'photos/host.dart';

class FemmeApp extends StatefulWidget {
  const FemmeApp({
    super.key,
    required this.prefs,
    this.links,
    this.link,
    this.notesDir,
    this.notesCopyDir,
  });
  final Prefs prefs;

  /// Where the notes are kept, and the copy of what the box has of them; null when the phone
  /// gives no place.
  final Directory? notesDir, notesCopyDir;

  /// The connection to use; a new [Link] when null (tests hand one that never dials).
  final Link? link;

  /// The `femme://` links to act on; [DeepLinks.platform] when null (tests hand their own).
  final Stream<DeepLink>? links;

  @override
  State<FemmeApp> createState() => _FemmeAppState();
}

class _FemmeAppState extends State<FemmeApp> {
  late final Link _link =
      widget.link ?? Link(clientInstance: widget.prefs.clientInstance);
  final Store _store = Store();
  late final LinkLifecycle _lifecycle = LinkLifecycle(_link);
  late final LinkClock _clock = LinkClock(_link.state);
  late final BoxWatch _boxWatch = BoxWatch(_link.req, _link.state);
  late final PushSync _push = PushSync(_link.req, _link.state, widget.prefs);
  late final OrgWatch _org = OrgWatch(_link, keeper: widget.prefs);
  final ShareIn _share = ShareIn();
  late final ShareOffers _offers = ShareOffers(
    _share,
    _store,
    _org,
    () => widget.prefs.paired ? widget.prefs.host : null,
  );
  late final AppLifecycleListener _front = AppLifecycleListener(
    onResume: () => _share.look().ignore(),
  );
  late final Notes _notes = Notes(
    _link,
    dir: widget.notesDir,
    copyDir: widget.notesCopyDir,
    host: () => widget.prefs.host,
    epoch: () => _store.epoch,
    linkState: _link.state,
  );
  (String, String)? _connectedTo;
  final _nav = GlobalKey<NavigatorState>();
  StreamSubscription<DeepLink>? _links;

  /// The session a link asked to open; [Shell] takes it (and clears it) once it is on screen.
  final _openSid = ValueNotifier<String?>(null);

  @override
  void initState() {
    super.initState();
    _store.attach(_link);
    _lifecycle;
    _clock;
    _boxWatch;
    _push;
    _org;
    _offers;
    _front;
    _share.look().ignore();
    _notes;
    PairInfo.load();
    widget.prefs.addListener(_onPrefs);
    _onPrefs();
    _links = (widget.links ?? DeepLinks.platform()).listen(_onLink);
  }

  void _onLink(DeepLink l) {
    switch (l) {
      case OpenSession(:final sid):
        // Unpaired there is no box to open it on; the link is dropped.
        if (widget.prefs.paired) _openSid.value = sid;
      case Pair():
        _afterFirstFrame(() => _pair(l));
    }
  }

  /// Runs [f] once the app's navigator is built (a link can come before the first frame).
  void _afterFirstFrame(VoidCallback f) {
    if (_nav.currentContext != null) return f();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _afterFirstFrame(f);
    });
    WidgetsBinding.instance.ensureVisualUpdate();
  }

  /// Pairs with the link's box; asks first when it would replace a different pairing.
  Future<void> _pair(Pair p) async {
    final prefs = widget.prefs;
    if (prefs.paired) {
      if (prefs.host == p.link.address && prefs.token == p.token) return;
      final ok = await confirmAction(
        _nav.currentContext!,
        title: 'Pair with ${p.name}?',
        message: 'This replaces the current box.',
        action: 'Pair',
      );
      if (!ok || !mounted) return;
    }
    await PairInfo.save(prefs, p.link);
  }

  /// Connects when pairing is saved or changes; drops the link when it is forgotten.
  void _onPrefs() {
    final p = widget.prefs;
    final target = p.paired ? (p.host!, p.token!) : null;
    if (target != _connectedTo) {
      final had = _connectedTo?.$1;
      if (had != null && had != target?.$1) {
        _notes.forget();
      }
      _connectedTo = target;
      // another box, or none: its managers are not this one's
      _org.reset();
      if (had != null) _offers.reset();
      if (target == null) {
        _link.pause();
      } else {
        _link.connect(target.$1, target.$2);
      }
    }
    setState(() {});
  }

  @override
  void dispose() {
    widget.prefs.removeListener(_onPrefs);
    _links?.cancel();
    _openSid.dispose();
    _lifecycle.dispose();
    _clock.dispose();
    _boxWatch.dispose();
    _push.dispose();
    _front.dispose();
    _offers.dispose();
    _share.dispose();
    _org.dispose();
    _notes.dispose();
    _link.close();
    _store.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final brightness = switch (widget.prefs.theme) {
      ThemePref.system => null,
      ThemePref.light => Brightness.light,
      ThemePref.dark => Brightness.dark,
    };
    return Femme(
      store: _store,
      link: _link,
      prefs: widget.prefs,
      boxWatch: _boxWatch,
      push: _push,
      org: _org,
      share: _share,
      notes: _notes,
      child: CupertinoApp(
        title: 'FEMME',
        debugShowCheckedModeBanner: false,
        navigatorKey: _nav,
        theme: femmeTheme(brightness),
        // text that is marked, and the cursor of a field that names none, in the palette's pink
        builder: (context, child) => DefaultSelectionStyle(
          selectionColor: FemmeColors.accent.withValues(alpha: 0.35),
          cursorColor: FemmeColors.linkC.resolveFrom(context),
          child: child!,
        ),
        home: widget.prefs.paired
            ? Shell(open: _openSid)
            : PairScreen(prefs: widget.prefs),
      ),
    );
  }
}

final _noAttention = ValueNotifier(false);

/// The four places (Home, Chats, Box, Me); each its own navigator, so pushes keep the row,
/// while a chat opens over all of it. Home carries the count of chats that wait for him; Box a
/// red dot while an account's sign-in is red.
class Shell extends StatefulWidget {
  const Shell({super.key, this.open});

  /// A session to open (from a `femme://session/<sid>` link): the shell switches to Now, pushes
  /// its chat there and sets this back to null. The chat subscribes on its own, so a session the
  /// store has not seen yet still opens.
  final ValueNotifier<String?>? open;

  @override
  State<Shell> createState() => _ShellState();
}

class _ShellState extends State<Shell> {
  final _tabs = CupertinoTabController();
  final _navs = List.generate(4, (_) => GlobalKey<NavigatorState>());

  /// Each tab's root list, for the scroll to the top on a second tap of its tab.
  final _scrolls = List.generate(4, (_) => ScrollController());

  /// The tab on screen before a tap (the controller already holds the new one when the bar's
  /// `onTap` runs).
  int _shownTab = 0;

  @override
  void initState() {
    super.initState();
    HeldSend.onUnsent = _onUnsent;
    widget.open?.addListener(_onOpen);
    // A link that came before the shell was built is applied after its first frame.
    WidgetsBinding.instance.addPostFrameCallback((_) => _onOpen());
  }

  @override
  void didUpdateWidget(Shell old) {
    super.didUpdateWidget(old);
    if (old.open != widget.open) {
      old.open?.removeListener(_onOpen);
      widget.open?.addListener(_onOpen);
      _onOpen();
    }
  }

  @override
  void dispose() {
    if (HeldSend.onUnsent == _onUnsent) HeldSend.onUnsent = null;
    widget.open?.removeListener(_onOpen);
    _tabs.dispose();
    for (final c in _scrolls) {
      c.dispose();
    }
    super.dispose();
  }

  /// A message that waited for its files did not go, and its chat is not on screen.
  void _onUnsent(HeldSend held, {required bool isClosed}) {
    if (!mounted) return;
    final name = held.store.session(held.sid)?.title ?? 'the chat';
    if (isClosed) {
      showUnsent(
        context,
        '$name was closed before the files were up.',
        words: held.text,
      );
    } else {
      showUnsent(
        context,
        'A file for $name did not go up. '
        'The message waits in its chat, open it to try again.',
      );
    }
  }

  void _onOpen() {
    final sid = widget.open?.value;
    if (sid == null || !mounted) return;
    widget.open!.value = null;
    _tabs.index = 0;
    _shownTab = 0;
    // The chat opens over the whole screen, as every chat does; one that was open goes first.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      final nav = Navigator.of(context, rootNavigator: true);
      nav.popUntil((r) => r.isFirst);
      final s = Femme.of(context).store.session(sid);
      nav.push(CupertinoPageRoute<void>(builder: (_) => sessionScreen(s, sid)));
    });
    WidgetsBinding.instance.ensureVisualUpdate();
  }

  /// A tab tapped again, as iOS does: back to the tab's first page, or, already there, its
  /// list to the top.
  void _onTabTap(int i) {
    final again = i == _shownTab;
    _shownTab = i;
    if (!again) {
      markUsed(context, 'tab: ${const ['home', 'chats', 'box', 'me'][i]}');
      return;
    }
    final nav = _navs[i].currentState;
    if (nav != null && nav.canPop()) {
      nav.popUntil((r) => r.isFirst);
      return;
    }
    final c = _scrolls[i];
    if (c.hasClients && c.offset > c.position.minScrollExtent) {
      c.animateTo(
        c.position.minScrollExtent,
        duration: const Duration(milliseconds: 180),
        curve: const Cubic(0.32, 0.72, 0, 1),
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final f = Femme.of(context);
    final waiting = f.store.needsYou.length;
    final attention = f.boxWatch?.attention ?? _noAttention;
    // the photos cover the places at the foot, as the keyboard does
    return PhotoHost(
      child: CupertinoTabScaffold(
        controller: _tabs,
        tabBar: PlacesBar(
          onTap: _onTabTap,
          waiting: waiting,
          attention: attention,
          paper: FemmeColors.deskC.resolveFrom(context),
        ),
        tabBuilder: (context, i) => CupertinoTabView(
          navigatorKey: _navs[i],
          // The root page's list takes this as its primary controller (pushed pages have their
          // own route's), so a second tap of the tab can scroll it.
          builder: (context) => PrimaryScrollController(
            controller: _scrolls[i],
            child: switch (i) {
              0 => const NowTab(),
              1 => const ChatsTab(),
              2 => const BoxTab(),
              _ => const MeTab(),
            },
          ),
        ),
      ),
    );
  }
}
