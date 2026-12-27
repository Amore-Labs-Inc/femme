import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';
import 'package:local_auth/local_auth.dart';

import '../../state/apps.dart';
import '../../state/box.dart';
import '../../state/secret_hold.dart';
import '../femme.dart';
import '../theme.dart';
import '../widgets.dart';

/// Asks the phone to check who holds it: Face ID, Touch ID, a fingerprint, or the passcode.
abstract class DeviceAuth {
  const DeviceAuth();

  /// Null: it is the owner. An empty string: they cancelled. Anything else: why the phone could
  /// not check, in words.
  Future<String?> confirm(String reason);
}

/// The phone's own check (`local_auth`). Fails closed: a phone that cannot check shows nothing.
class LocalDeviceAuth extends DeviceAuth {
  const LocalDeviceAuth();

  @override
  Future<String?> confirm(String reason) async {
    try {
      final ok = await LocalAuthentication().authenticate(
        localizedReason: reason,
      );
      return ok ? null : '';
    } on LocalAuthException catch (e) {
      return authProblem(e.code);
    } on MissingPluginException {
      return 'This device cannot check that it is you, so the value stays hidden.';
    } on PlatformException {
      return 'The phone could not check that it is you.';
    }
  }
}

/// Why the check did not happen; empty when the user (or the system) just called it off.
String authProblem(LocalAuthExceptionCode code) => switch (code) {
  LocalAuthExceptionCode.userCanceled ||
  LocalAuthExceptionCode.systemCanceled ||
  LocalAuthExceptionCode.timeout ||
  LocalAuthExceptionCode.authInProgress ||
  LocalAuthExceptionCode.userRequestedFallback => '',
  LocalAuthExceptionCode.noCredentialsSet ||
  LocalAuthExceptionCode.noBiometricsEnrolled ||
  LocalAuthExceptionCode.noBiometricHardware => 'Set a passcode on this phone first: a secret is shown only after the phone checked it is you.',
  LocalAuthExceptionCode.temporaryLockout ||
  LocalAuthExceptionCode.biometricLockout =>
    'Too many tries. Unlock the phone, then try again.',
  _ => 'The phone could not check that it is you.',
};

/// A page that can show one secret: [hold] keeps it for 30 seconds, and it is dropped when the
/// page closes and when the app leaves the foreground (so the app switcher never pictures it).
mixin SecretHolder<T extends StatefulWidget> on State<T> {
  final hold = SecretHold();
  late final AppLifecycleListener _life;

  @override
  void initState() {
    super.initState();
    hold.addListener(_onHold);
    _life = AppLifecycleListener(
      onStateChange: (s) {
        if (s != AppLifecycleState.resumed) hold.drop();
      },
    );
  }

  void _onHold() {
    if (mounted) setState(() {});
  }

  @override
  void dispose() {
    _life.dispose();
    hold.removeListener(_onHold);
    hold.dispose();
    super.dispose();
  }

  /// Checks who holds the phone ([auth]), then asks the box for [name]'s value at [path] and
  /// holds it. A refusal or a failure is shown in words; the value is in none of them.
  Future<void> reveal({
    required DeviceAuth auth,
    required String name,
    required String path,
  }) async {
    final link = Femme.of(context).link;
    final why = await auth.confirm('Show the value of $name');
    if (!mounted) return;
    if (why != null) {
      if (why.isNotEmpty) await showNote(context, 'Not shown', why);
      return;
    }
    try {
      final body = await boardCall(
        (r) => link.req(r, timeout: const Duration(seconds: 20), resend: false),
        'POST',
        path,
      );
      final value = parseRevealed(body);
      if (!mounted) return;
      hold.show(name, value);
      tapHaptic();
    } catch (e) {
      if (mounted) await showNote(context, 'Not shown', describeAppsError(e));
    }
  }
}

/// A plain alert with one OK.
Future<void> showNote(BuildContext context, String title, String message) =>
    showCupertinoDialog<void>(
      context: context,
      builder: (c) => CupertinoAlertDialog(
        title: Text(title),
        content: Text(message),
        actions: [
          CupertinoDialogAction(
            isDefaultAction: true,
            onPressed: () => Navigator.pop(c),
            child: const Text('OK'),
          ),
        ],
      ),
    );

const monoStyle = TextStyle(
  fontFamily: monoFamily,
  fontFamilyFallback: monoFallback,
  fontSize: 13,
  height: 1.35,
);

/// Text the user can select and copy (the iOS handles and menu): values, notes, logs. A tap on
/// it does nothing else.
class SelectText extends StatelessWidget {
  const SelectText(
    this.text, {
    super.key,
    this.style,
    this.maxLines,
    this.overflow,
  }) : span = null;
  const SelectText.rich(
    InlineSpan this.span, {
    super.key,
    this.style,
    this.maxLines,
    this.overflow,
  }) : text = '';
  final String text;
  final InlineSpan? span;
  final TextStyle? style;

  /// Holds the text to this many lines; what does not fit ends as [overflow] says.
  final int? maxLines;
  final TextOverflow? overflow;

  @override
  Widget build(BuildContext context) => SelectableRegion(
    selectionControls: cupertinoTextSelectionHandleControls,
    contextMenuBuilder: (context, state) =>
        CupertinoAdaptiveTextSelectionToolbar.buttonItems(
          anchors: state.contextMenuAnchors,
          buttonItems: state.contextMenuButtonItems,
        ),
    child: span == null
        ? Text(text, style: style, maxLines: maxLines, overflow: overflow)
        : Text.rich(
            span!,
            style: style,
            maxLines: maxLines,
            overflow: overflow,
          ),
  );
}

/// A secret while [hold] has it: the value (selectable), the seconds left, Copy and Hide.
class RevealedValue extends StatelessWidget {
  const RevealedValue({super.key, required this.hold, required this.name});
  final SecretHold hold;
  final String name;

  @override
  Widget build(BuildContext context) {
    final value = hold.valueOf(name);
    if (value == null) return const SizedBox.shrink();
    final muted = FemmeColors.mutedC.resolveFrom(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        SelectText(value, style: monoStyle),
        Row(
          children: [
            Expanded(
              child: Text(
                'hidden again in ${hold.secondsLeft} s',
                style: TextStyle(fontSize: 13, color: muted),
              ),
            ),
            CupertinoButton(
              sizeStyle: CupertinoButtonSize.small,
              onPressed: () {
                Clipboard.setData(ClipboardData(text: value));
                tapHaptic();
              },
              child: const Text('Copy'),
            ),
            CupertinoButton(
              sizeStyle: CupertinoButtonSize.small,
              onPressed: hold.drop,
              child: const Text('Hide'),
            ),
          ],
        ),
      ],
    );
  }
}

/// The eye that asks for a secret: a 44 pt control, so the row around it stays plain content.
class RevealButton extends StatelessWidget {
  const RevealButton({super.key, required this.name, required this.onPressed});
  final String name;
  final VoidCallback? onPressed;

  @override
  Widget build(BuildContext context) => Semantics(
    button: true,
    label: 'Show $name',
    child: CupertinoButton(
      padding: EdgeInsets.zero,
      minimumSize: const Size(44, 44),
      onPressed: onPressed,
      child: const Icon(CupertinoIcons.eye, size: 22),
    ),
  );
}
