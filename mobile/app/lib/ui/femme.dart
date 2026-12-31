import 'package:flutter/widgets.dart';

import '../net/link.dart';
import '../state/box_watch.dart';
import '../state/notes/notes.dart';
import '../state/org.dart';
import '../state/prefs.dart';
import '../state/push.dart';
import '../state/share_in.dart';
import '../state/store.dart';
import '../state/usage.dart';

/// Hands the store, the link and the prefs down the tree; widgets that call [Femme.of] rebuild
/// when any of them changes.
class Femme extends InheritedNotifier<Listenable> {
  Femme({
    super.key,
    required this.store,
    required this.link,
    required this.prefs,
    this.boxWatch,
    this.push,
    this.org,
    this.share,
    this.notes,
    required super.child,
  }) : super(
         notifier: Listenable.merge([store, link.state, prefs, ?push, ?org]),
       );

  final Store store;
  final Link link;
  final Prefs prefs;

  /// The Box tab's sign-in watcher; absent in tests that do not need it.
  final BoxWatch? boxWatch;

  /// Push registration with the box; absent in tests that do not need it.
  final PushSync? push;

  /// The managers and whose each chat is; absent in tests that do not need it, and then the
  /// app shows what it shows on a box too old to know managers.
  final OrgWatch? org;

  /// What was shared to FEMME from other apps; absent in tests that do not need it. What shows it
  /// listens itself.
  final ShareIn? share;

  /// The notes; absent in tests that do not need them. They change with every letter typed into
  /// one, so nobody rebuilds for them here: what shows them listens itself.
  final Notes? notes;

  static Femme of(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<Femme>()!;
}

/// Tells the box [feature] was used ([used]); nothing when [context] is gone or has no [Femme]
/// above it. Does not make [context] depend on [Femme], so it can run in callbacks and `initState`.
void markUsed(BuildContext context, String feature) {
  if (!context.mounted) return;
  final f = context.getInheritedWidgetOfExactType<Femme>();
  if (f != null) used(f.link, feature);
}

/// `on` / `off`, for a switch's feature name.
String onOff(bool on) => on ? 'on' : 'off';
