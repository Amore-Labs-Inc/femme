import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';
import 'package:url_launcher/url_launcher.dart';

import '../../net/rpc.dart';
import '../../state/box.dart';
import '../../state/providers.dart';
import '../femme.dart';
import '../theme.dart';
import '../widgets.dart';
import 'accounts.dart';
import 'poll.dart';
import '../desk.dart';

/// The model providers the box's chats run on (OpenAI for Codex, Google Antigravity, the opencode
/// keys, TypeSafe…): signed in or not, a browser sign-in started on the box (Codex shows a page and
/// a code to enter there; Antigravity a page, then Google's code is pasted back) or an API key
/// pasted here. The desktop's `accounts/providers.rs`; the daemon's `/api/providers` routes.
class ProvidersSection extends StatefulWidget {
  const ProvidersSection({super.key});

  @override
  State<ProvidersSection> createState() => _ProvidersSectionState();
}

class _ProvidersSectionState extends State<ProvidersSection> with Polling {
  List<Provider>? _list;
  String? _error;

  /// The provider whose key field is open.
  String? _editing;
  final _key = TextEditingController();
  final _code = TextEditingController();
  bool _busy = false;

  /// The last action's outcome, and whether it failed.
  (String, bool)? _note;
  int _tick = 0;

  /// Ticks every 3 s; reads on each while a sign-in waits, else every 30 s.
  @override
  Duration get every => const Duration(seconds: 3);

  Future<Resp> _req(Object r) => Femme.of(context).link.req(r);

  @override
  Future<void> poll() async {
    final list = _list;
    final due = list == null || providersWaiting(list) || _tick % 10 == 0;
    _tick++;
    if (due) await _read();
  }

  Future<void> _read() async {
    try {
      final body = await boardCall(_req, 'GET', '/api/providers');
      final list = parseProviders(body);
      if (mounted) {
        setState(() {
          _list = list;
          _error = null;
        });
      }
    } catch (e) {
      if (mounted) setState(() => _error = describeProvidersError(e));
    }
  }

  /// A POST to one provider's route, then the list again.
  Future<void> _post(String id, String action, Object body, String done) async {
    if (_busy) return;
    setState(() {
      _busy = true;
      _note = null;
    });
    try {
      await boardCall(
        _req,
        'POST',
        '/api/providers/${Uri.encodeComponent(id)}/$action',
        body: body,
      );
      actionHaptic();
      _note = (done, false);
    } catch (e) {
      _note = (describeProvidersError(e), true);
    }
    if (!mounted) return;
    setState(() => _busy = false);
    await _read();
  }

  void _saveKey(String id) {
    final key = _key.text.trim();
    if (key.isEmpty) return;
    _key.clear();
    setState(() => _editing = null);
    _post(id, 'key', {'key': key}, 'key saved');
  }

  void _sendCode(String id) {
    final code = _code.text.trim();
    if (code.isEmpty) return;
    _code.clear();
    _post(id, 'code', {'code': code}, 'code sent');
  }

  @override
  void dispose() {
    _key.dispose();
    _code.dispose();
    super.dispose();
  }

  Widget _action(Provider p) {
    final String label;
    final VoidCallback? onTap;
    if (p.browser) {
      label = p.signedIn ? 'Sign in again' : 'Sign in';
      onTap = _busy
          ? null
          : () => _post(p.id, 'login', const {}, 'sign-in started');
    } else {
      label = p.signedIn ? 'Change key' : 'Add key';
      onTap = () => setState(() {
        _editing = _editing == p.id ? null : p.id;
        _key.clear();
      });
    }
    return CupertinoButton(
      sizeStyle: CupertinoButtonSize.small,
      padding: EdgeInsets.zero,
      onPressed: onTap,
      child: Text(label),
    );
  }

  List<Widget> _rows(Provider p, Color muted) {
    final status = providerStatus(p);
    return [
      ListRow(
        title: Text(p.name),
        subtitle: Text.rich(
          TextSpan(
            children: [
              if (p.usedFor.isNotEmpty) TextSpan(text: '${p.usedFor} · '),
              TextSpan(
                text: status,
                style: p.signedIn
                    ? null
                    : TextStyle(color: FemmeColors.badC.resolveFrom(context)),
              ),
              if (p.usage?.plan case final plan?)
                TextSpan(text: ' · $plan plan'),
            ],
          ),
          maxLines: 2,
          overflow: TextOverflow.ellipsis,
        ),
        trailing: _action(p),
      ),
      if (p.usage case final u? when u.windows.isNotEmpty)
        _Line(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              for (final (label, use) in u.windows)
                UsageBar(label, use, DateTime.now()),
            ],
          ),
        ),
      if (_editing == p.id)
        _Line(
          child: Row(
            children: [
              Expanded(
                child: CupertinoTextField(
                  decoration: fieldBox(context),
                  placeholderStyle: fieldHint(context),
                  key: ValueKey('provider-key-${p.id}'),
                  controller: _key,
                  autofocus: true,
                  autocorrect: false,
                  enableSuggestions: false,
                  obscureText: true,
                  placeholder: 'paste the API key',
                  onSubmitted: (_) => _saveKey(p.id),
                ),
              ),
              CupertinoButton(
                sizeStyle: CupertinoButtonSize.small,
                onPressed: _busy ? null : () => _saveKey(p.id),
                child: const Text('Save'),
              ),
            ],
          ),
        ),
      if (p.login case final l?) _login(p, l, muted),
    ];
  }

  /// A sign-in in progress: the page to open and Codex's code, or the field for Google's code;
  /// once it ends, its message.
  Widget _login(Provider p, ProviderLogin l, Color muted) {
    if (!l.waiting) {
      return _Line(
        child: Text(
          l.message.isEmpty ? l.state : l.message,
          style: TextStyle(
            fontSize: 13,
            color: l.failed ? FemmeColors.badC.resolveFrom(context) : muted,
          ),
        ),
      );
    }
    final url = Uri.tryParse(l.url);
    final open = CupertinoButton(
      sizeStyle: CupertinoButtonSize.small,
      padding: EdgeInsets.zero,
      onPressed: url == null
          ? null
          : () => launchUrl(url, mode: LaunchMode.externalApplication),
      child: const Text('Open sign-in page'),
    );
    final code = l.code;
    return _Line(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          open,
          if (code != null)
            Wrap(
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                Text('then enter ', style: TextStyle(color: muted)),
                Text(
                  code,
                  style: const TextStyle(
                    fontFamily: monoFamily,
                    fontFamilyFallback: monoFallback,
                    fontWeight: FontWeight.w700,
                    fontSize: 17,
                  ),
                ),
                CupertinoButton(
                  sizeStyle: CupertinoButtonSize.small,
                  onPressed: () {
                    Clipboard.setData(ClipboardData(text: code));
                    tapHaptic();
                  },
                  child: const Text('Copy'),
                ),
                Text(
                  '(15 minutes)',
                  style: TextStyle(fontSize: 13, color: muted),
                ),
              ],
            )
          else
            Row(
              children: [
                Expanded(
                  child: CupertinoTextField(
                    decoration: fieldBox(context),
                    placeholderStyle: fieldHint(context),
                    key: ValueKey('provider-code-${p.id}'),
                    controller: _code,
                    autocorrect: false,
                    enableSuggestions: false,
                    placeholder: 'the code Google shows after signing in',
                    onSubmitted: (_) => _sendCode(p.id),
                  ),
                ),
                CupertinoButton(
                  sizeStyle: CupertinoButtonSize.small,
                  onPressed: _busy ? null : () => _sendCode(p.id),
                  child: const Text('Send'),
                ),
              ],
            ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final list = _list;
    final note = _note;
    return CupertinoListSection.insetGrouped(
      backgroundColor: FemmeColors.paperC,
      decoration: sectionBox(context),
      header: const Text('Model providers'),
      footer: note != null && note.$2
          ? Text(
              note.$1,
              style: TextStyle(
                fontSize: 13,
                color: FemmeColors.badC.resolveFrom(context),
              ),
            )
          : sectionFooter(
              context,
              note?.$1 ?? "The sign-ins and keys the box's chats run on.",
            ),
      children: [
        if (list == null && _error == null)
          const ListRow(title: CupertinoActivityIndicator()),
        if (_error != null)
          ListRow(
            title: Text(
              _error!,
              style: TextStyle(color: FemmeColors.badC.resolveFrom(context)),
              maxLines: 3,
            ),
          ),
        for (final p in list ?? const <Provider>[]) ..._rows(p, muted),
      ],
    );
  }
}

/// A line under a provider's row, indented like its title.
class _Line extends StatelessWidget {
  const _Line({required this.child});
  final Widget child;

  @override
  Widget build(BuildContext context) =>
      Padding(padding: const EdgeInsets.fromLTRB(20, 4, 14, 8), child: child);
}
