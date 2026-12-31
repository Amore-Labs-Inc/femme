import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';

import '../../state/apps.dart';
import '../../state/box.dart';
import '../femme.dart';
import '../theme.dart';
import '../widgets.dart';
import '../desk.dart';

/// Asks before deleting [app]: the sheet lists what goes, and the user has to type the box's
/// sentence. True when the app was deleted.
Future<bool> showAppDelete(BuildContext context, AppInfo app) async {
  final gone = await showCupertinoSheet<bool>(
    context: context,
    scrollableBuilder: (_, _) => AppDeleteSheet(app: app),
  );
  return gone ?? false;
}

/// Deleting an app for good. The Delete button stays off until the field holds the sentence the
/// box gave, typed by hand: the field offers no paste, nothing is filled in, and the sentence
/// above it cannot be selected.
class AppDeleteSheet extends StatefulWidget {
  const AppDeleteSheet({super.key, required this.app});
  final AppInfo app;

  @override
  State<AppDeleteSheet> createState() => _AppDeleteSheetState();
}

class _AppDeleteSheetState extends State<AppDeleteSheet> {
  final _typed = TextEditingController();
  bool _volumes = false;
  bool _busy = false;
  String? _error;

  AppDelete get _how => widget.app.delete!;

  @override
  void dispose() {
    _typed.dispose();
    super.dispose();
  }

  Future<void> _delete() async {
    final link = Femme.of(context).link;
    final typed = _typed.text.trim();
    if (!deleteTyped(typed, _how.sentence) || _busy) return;
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      await boardCall(
        (r) => link.req(r, timeout: const Duration(minutes: 3)),
        'POST',
        appPath(widget.app.id, '/delete'),
        body: {'confirm': typed, 'volumes': _how.volumes && _volumes},
      );
      HapticFeedback.heavyImpact();
      if (mounted) Navigator.of(context).pop(true);
    } catch (e) {
      if (mounted) {
        setState(() {
          _busy = false;
          _error = describeAppsError(e);
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final muted = FemmeColors.mutedC.resolveFrom(context);
    final ready = deleteTyped(_typed.text, _how.sentence) && !_busy;
    return CupertinoPageScaffold(
      backgroundColor: FemmeColors.deskC,
      navigationBar: CupertinoNavigationBar(
        automaticallyImplyLeading: false,
        middle: Text('Delete ${widget.app.id}'),
        leading: CupertinoButton(
          padding: EdgeInsets.zero,
          onPressed: _busy ? null : () => Navigator.of(context).pop(false),
          child: const Text('Cancel'),
        ),
      ),
      child: DeskBody(
        child: ListView(
          children: [
            CupertinoListSection.insetGrouped(
              backgroundColor: FemmeColors.paperC,
              decoration: sectionBox(context),
              header: const Text('This deletes, for good'),
              children: [
                for (final w in _how.what)
                  Padding(
                    padding: const EdgeInsets.fromLTRB(20, 11, 16, 11),
                    child: Align(
                      alignment: Alignment.centerLeft,
                      child: Text(w),
                    ),
                  ),
                if (_how.what.isEmpty)
                  Padding(
                    padding: const EdgeInsets.fromLTRB(20, 11, 16, 11),
                    child: Align(
                      alignment: Alignment.centerLeft,
                      child: Text(widget.app.id),
                    ),
                  ),
              ],
            ),
            if (_how.volumes)
              CupertinoListSection.insetGrouped(
                backgroundColor: FemmeColors.paperC,
                decoration: sectionBox(context),
                footer: sectionFooter(
                  context,
                  'Off: its data (volumes) stays on the host.',
                ),
                children: [
                  ListRow(
                    title: const Text('Also delete its data'),
                    trailing: CupertinoSwitch(
                      activeTrackColor: FemmeColors.deepC.resolveFrom(context),
                      key: const ValueKey('delete-volumes'),
                      value: _volumes,
                      onChanged: _busy
                          ? null
                          : (v) => setState(() => _volumes = v),
                    ),
                  ),
                ],
              ),
            Padding(
              padding: const EdgeInsets.fromLTRB(20, 8, 20, 6),
              child: Text(
                'To confirm, type this sentence:',
                style: TextStyle(fontSize: 13, color: muted),
              ),
            ),
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 20),
              // Plain text on purpose: it is typed, not copied.
              child: Text(
                _how.sentence,
                style: const TextStyle(fontWeight: FontWeight.w600),
              ),
            ),
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 10, 16, 0),
              child: CupertinoTextField(
                decoration: fieldBox(context, on: !_busy),
                placeholderStyle: fieldHint(context),
                key: const ValueKey('delete-sentence'),
                controller: _typed,
                enabled: !_busy,
                autocorrect: false,
                enableSuggestions: false,
                textCapitalization: TextCapitalization.none,
                smartDashesType: SmartDashesType.disabled,
                smartQuotesType: SmartQuotesType.disabled,
                // no selection handles, no menu: nothing to paste with
                enableInteractiveSelection: false,
                contextMenuBuilder: (_, _) => const SizedBox.shrink(),
                onChanged: (_) => setState(() {}),
              ),
            ),
            if (_error != null)
              Padding(
                padding: const EdgeInsets.fromLTRB(20, 10, 20, 0),
                child: Text(
                  _error!,
                  style: TextStyle(
                    fontSize: 13,
                    color: FemmeColors.badC.resolveFrom(context),
                  ),
                ),
              ),
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 16, 16, 24),
              child: FillButton(
                key: const ValueKey('delete-go'),
                color: FemmeColors.badC.resolveFrom(context),
                onPressed: ready ? _delete : null,
                child: _busy
                    ? const CupertinoActivityIndicator()
                    : Text('Delete ${widget.app.id}'),
              ),
            ),
          ],
        ),
      ),
    );
  }
}
