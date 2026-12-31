import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';
import 'package:package_info_plus/package_info_plus.dart';
import 'package:url_launcher/url_launcher.dart';

import '../net/link.dart';
import '../state/pairing.dart';
import '../state/prefs.dart';
import '../state/push.dart';
import 'femme.dart';
import 'me/pairing.dart';
import 'me/shared.dart';
import 'theme.dart';
import 'widgets.dart';
import 'desk.dart';

/// Settings, once: the paired box, pairing again, appearance, notifications, about.
class MeTab extends StatefulWidget {
  const MeTab({super.key});

  @override
  State<MeTab> createState() => _MeTabState();
}

class _MeTabState extends State<MeTab> {
  PackageInfo? _info;

  @override
  void initState() {
    super.initState();
    PairInfo.load().then((_) => mounted ? setState(() {}) : null);
    PackageInfo.fromPlatform()
        .then((i) => mounted ? setState(() => _info = i) : null)
        .catchError((_) => null);
  }

  Future<void> _pairAgain() {
    markUsed(context, 'pair again');
    return Navigator.of(context).push(
      CupertinoPageRoute<void>(
        builder: (c) => CupertinoPageScaffold(
          backgroundColor: FemmeColors.deskC,
          navigationBar: const CupertinoNavigationBar(
            middle: Text('Pair with QR'),
          ),
          child: DeskBody(
            child: ListView(
              children: [PairForm(onPaired: () => Navigator.of(c).pop())],
            ),
          ),
        ),
      ),
    );
  }

  Future<void> _forget() async {
    final f = Femme.of(context);
    final prefs = f.prefs;
    final unsent = f.notes?.unsent ?? 0;
    final ok = await confirmAction(
      context,
      title: 'Forget this box?',
      message:
          'The phone disconnects. Pair again with a new code from `femmed pair`.'
          '${unsent == 0 ? '' : ' ${unsent == 1 ? 'A note is' : '$unsent notes are'} not at the box yet: '
                    'kept on this phone, and sent when it is paired with this box again.'}',
      action: 'Forget',
    );
    if (ok && mounted) {
      actionHaptic();
      // Sent before the link goes.
      markUsed(context, 'forget box');
      await PairInfo.forget(prefs);
    }
  }

  Future<void> _open(String url) async {
    markUsed(context, 'open the board');
    final u = Uri.tryParse(url);
    if (u != null) await launchUrl(u, mode: LaunchMode.externalApplication);
  }

  @override
  Widget build(BuildContext context) {
    final f = Femme.of(context);
    final link = f.link.state.value;
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final host = f.prefs.host;
    final since = LinkClock.onlineSince;
    final board = host == null
        ? null
        : linkUrl(host).replace(
            scheme: linkUrl(host).scheme == 'ws' ? 'http' : 'https',
            path: '/',
          );
    final paired = PairInfo.pairedAt;
    return TabPage(
      title: 'Me',
      status: linkLine(link),
      dot: linkColor(link),
      slivers: [
        SliverToBoxAdapter(
          child: Column(
            children: [
              CupertinoListSection.insetGrouped(
                backgroundColor: FemmeColors.paperC,
                decoration: sectionBox(context),
                header: const Text('Pairing'),
                children: [
                  ListRow(
                    leading: const Icon(CupertinoIcons.cube_box),
                    title: Text(PairInfo.boxName ?? host ?? 'not paired'),
                    subtitle: host == null ? null : Text(host),
                  ),
                  ListRow(
                    title: const Text('This device'),
                    additionalInfo: Text(
                      paired == null
                          ? 'instance ${f.prefs.clientInstance}'
                          : pairedAgo(paired),
                    ),
                  ),
                  ListRow(
                    title: const Text('Connected'),
                    additionalInfo: Text(
                      link.online
                          ? (since == null ? 'yes' : 'for ${ago(since)}')
                          : link.phase.name,
                    ),
                  ),
                  ListRow(
                    leading: const Icon(CupertinoIcons.qrcode_viewfinder),
                    title: const Text('Pair with QR'),
                    trailing: const RowChevron(),
                    onTap: _pairAgain,
                  ),
                  ListRow(
                    leading: Icon(
                      CupertinoIcons.trash,
                      color: FemmeColors.badC.resolveFrom(context),
                    ),
                    title: Text(
                      'Forget this box',
                      style: TextStyle(
                        color: FemmeColors.badC.resolveFrom(context),
                      ),
                    ),
                    onTap: _forget,
                  ),
                ],
              ),
              CupertinoListSection.insetGrouped(
                backgroundColor: FemmeColors.paperC,
                decoration: sectionBox(context),
                header: const Text('Appearance'),
                children: [
                  // Full row width, as Settings' appearance picker.
                  Padding(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 16,
                      vertical: 10,
                    ),
                    // a tight width: the control fills it, in equal segments
                    child: SizedBox(
                      width: double.infinity,
                      child: CupertinoSlidingSegmentedControl<ThemePref>(
                        thumbColor: FemmeColors.panelC.resolveFrom(context),
                        key: const ValueKey('appearance'),
                        groupValue: f.prefs.theme,
                        onValueChanged: (t) {
                          if (t != null) {
                            tapHaptic();
                            markUsed(context, 'appearance: ${t.name}');
                            f.prefs.setTheme(t);
                          }
                        },
                        children: const {
                          ThemePref.system: Text('System'),
                          ThemePref.light: Text('Light'),
                          ThemePref.dark: Text('Dark'),
                        },
                      ),
                    ),
                  ),
                ],
              ),
              if (f.share case final share?) SharedSection(share: share),
              _PushSection(push: f.push, muted: muted),
              CupertinoListSection.insetGrouped(
                backgroundColor: FemmeColors.paperC,
                decoration: sectionBox(context),
                header: const Text('About'),
                children: [
                  ListRow(
                    title: const Text('FEMME for iPhone and Android'),
                    additionalInfo: Text(appVersionText(_info)),
                  ),
                  ListRow(
                    title: const Text('femmed'),
                    additionalInfo: Text(link.serverVersion ?? '—'),
                  ),
                  if (board != null)
                    ListRow(
                      title: const Text('Open the board'),
                      trailing: const Icon(CupertinoIcons.arrow_up_right),
                      onTap: () => _open(board.toString()),
                    ),
                ],
              ),
            ],
          ),
        ),
      ],
    );
  }
}

/// Push through ntfy: on/off, this phone's topic, what to push, and how the box took it.
class _PushSection extends StatelessWidget {
  const _PushSection({required this.push, required this.muted});
  final PushSync? push;
  final Color muted;

  @override
  Widget build(BuildContext context) {
    final p = push;
    if (p == null) return const SizedBox.shrink();
    final rules = p.rules;
    final topic = p.topic;
    final status = p.error != null
        ? (p.unsupported
              ? 'The box is too old for push: update femmed.'
              : 'Not registered yet: ${p.error}')
        : p.registered != null
        ? 'Registered with the box.'
        : (p.on ? 'Registering…' : null);
    return CupertinoListSection.insetGrouped(
      backgroundColor: FemmeColors.paperC,
      decoration: sectionBox(context),
      header: const Text('Notifications'),
      footer: sectionFooter(
        context,
        p.on
            ? 'Install the ntfy app, open the link above and allow notifications: the box '
                  'posts to your topic when a session needs you or finishes. The topic name '
                  'is the secret; make a new one if it leaks.'
            : 'The box pushes through ntfy, so the lock screen tells you when a session '
                  'needs you or is done. No account needed: the ntfy app and a topic.',
      ),
      children: [
        ListRow(
          title: const Text('Push through ntfy'),
          trailing: CupertinoSwitch(
            activeTrackColor: FemmeColors.deepC.resolveFrom(context),
            value: p.on,
            onChanged: (v) {
              tapHaptic();
              markUsed(context, 'notifications: ${onOff(v)}');
              p.setOn(v);
            },
          ),
        ),
        if (p.on && topic != null) ...[
          ListRow(
            title: const Text('Topic'),
            subtitle: Text(
              topic,
              style: const TextStyle(
                fontFamily: monoFamily,
                fontFamilyFallback: monoFallback,
                fontSize: 13,
              ),
            ),
            trailing: Text(
              'Copy',
              style: TextStyle(color: FemmeColors.linkC.resolveFrom(context)),
            ),
            onTap: () {
              tapHaptic();
              markUsed(context, 'notifications: copy topic');
              Clipboard.setData(ClipboardData(text: topic));
            },
          ),
          ListRow(
            title: const Text('Subscribe in ntfy'),
            trailing: const Icon(CupertinoIcons.arrow_up_right),
            onTap: () {
              markUsed(context, 'notifications: open ntfy');
              launchUrl(
                Uri.parse('https://ntfy.sh/$topic'),
                mode: LaunchMode.externalApplication,
              );
            },
          ),
          ListRow(
            title: const Text('When a session needs you'),
            trailing: CupertinoSwitch(
              activeTrackColor: FemmeColors.deepC.resolveFrom(context),
              value: rules.blocked,
              onChanged: (v) {
                markUsed(context, 'notify when needed: ${onOff(v)}');
                p.setRules(rules.copyWith(blocked: v));
              },
            ),
          ),
          ListRow(
            title: const Text('When a session finishes'),
            trailing: CupertinoSwitch(
              activeTrackColor: FemmeColors.deepC.resolveFrom(context),
              value: rules.done,
              onChanged: (v) {
                markUsed(context, 'notify when done: ${onOff(v)}');
                p.setRules(rules.copyWith(done: v));
              },
            ),
          ),
          ListRow(
            title: const Text('When Claude sends you a message'),
            subtitle: const Text(
              'its own pushes, when it has something to tell you',
            ),
            trailing: CupertinoSwitch(
              activeTrackColor: FemmeColors.deepC.resolveFrom(context),
              value: rules.claude,
              onChanged: (v) {
                markUsed(context, 'notify on claude message: ${onOff(v)}');
                p.setRules(rules.copyWith(claude: v));
              },
            ),
          ),
          ListRow(
            title: const Text('Quiet from 23:00 to 07:00'),
            trailing: CupertinoSwitch(
              activeTrackColor: FemmeColors.deepC.resolveFrom(context),
              value: rules.quiet != null,
              onChanged: (v) {
                markUsed(context, 'quiet hours: ${onOff(v)}');
                p.setRules(
                  v
                      ? rules.copyWith(quiet: (23, 7))
                      : rules.copyWith(clearQuiet: true),
                );
              },
            ),
          ),
          ListRow(
            title: const Text('New topic'),
            subtitle: const Text('the old one stops getting pushes'),
            onTap: () {
              actionHaptic();
              markUsed(context, 'notifications: new topic');
              p.rotate();
            },
          ),
        ],
        if (status != null)
          ListRow(
            title: Text(
              status,
              style: TextStyle(
                color: p.error != null
                    ? FemmeColors.badC.resolveFrom(context)
                    : muted,
                fontSize: 14,
              ),
            ),
          ),
      ],
    );
  }
}

/// The commit this build was made from, passed by CI as `--dart-define=FEMME_SHA=<sha>`; empty
/// in a local build.
const femmeSha = String.fromEnvironment('FEMME_SHA');

/// `1.0.0 (12) · a3ca099`: the app version, its build number and, when the build knows it, the
/// commit (desktop `menu.rs` VERSION + COMMIT).
String appVersionText(PackageInfo? info, {String sha = femmeSha}) {
  if (info == null) return '—';
  final short = sha.length > 7 ? sha.substring(0, 7) : sha;
  final v = '${info.version} (${info.buildNumber})';
  return short.isEmpty ? v : '$v · $short';
}

/// `paired just now`, else `paired 5m ago` (the `ago` helper says `now` under a minute).
String pairedAgo(DateTime t, {DateTime? now}) {
  final a = ago(t, now: now);
  return a == 'now' ? 'paired just now' : 'paired $a ago';
}
