import 'package:flutter/cupertino.dart';

import '../../state/offer.dart';
import '../chat.dart' show openChat;
import '../femme.dart';
import '../home/shapes.dart';
import '../theme.dart';

/// The card over the message box when a manager offers to move the user to another one. Nothing
/// moves until Go; the look is all in [OfferLook].
class OfferCard extends StatefulWidget {
  const OfferCard({super.key, required this.sid});
  final String sid;

  @override
  State<OfferCard> createState() => _OfferCardState();
}

class _OfferCardState extends State<OfferCard> {
  OfferWatch? _watch;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final f = Femme.of(context);
    final org = f.org;
    if (org == null) return;
    _watch ??= OfferWatch(org, f.link, widget.sid)
      ..addListener(() => setState(() {}));
    _watch!.visible(TickerMode.valuesOf(context).enabled);
  }

  @override
  void dispose() {
    _watch?.dispose();
    super.dispose();
  }

  Future<void> _answer(bool go) async {
    final to = await _watch!.answer(go);
    if (to == null || to == widget.sid || !mounted) return;
    // the user may have gone on to another page or tab meanwhile
    final here = ModalRoute.of(context)?.isCurrent ?? false;
    if (here && TickerMode.valuesOf(context).enabled) openChat(context, to);
  }

  @override
  Widget build(BuildContext context) {
    final w = _watch;
    final o = w?.offer;
    if (w == null || o == null) return const SizedBox(width: double.infinity);
    return OfferLook(
      title: o.title,
      why: o.why,
      error: w.error,
      onGo: w.sending ? null : () => _answer(true),
      onStay: w.sending ? null : () => _answer(false),
    );
  }
}

/// How the card looks. `null` callbacks: an answer is on its way.
class OfferLook extends StatelessWidget {
  const OfferLook({
    super.key,
    required this.title,
    required this.why,
    required this.onGo,
    required this.onStay,
    this.error,
  });
  final String title;
  final String why;
  final String? error;
  final VoidCallback? onGo;
  final VoidCallback? onStay;

  @override
  Widget build(BuildContext context) {
    final ink = FemmeColors.inkC.resolveFrom(context);
    final paper = FemmeColors.paperC.resolveFrom(context);
    final small = TextStyle(
      fontSize: 14,
      color: FemmeColors.mutedC.resolveFrom(context),
    );
    Widget button(String label, VoidCallback? on, {required bool dark}) =>
        Expanded(
          child: CupertinoButton(
            minimumSize: const Size(44, 44),
            padding: const EdgeInsets.symmetric(vertical: 10),
            color: dark ? ink : FemmeColors.panelC.resolveFrom(context),
            borderRadius: BorderRadius.circular(22),
            onPressed: on,
            child: Text(
              label,
              style: TextStyle(
                fontSize: 17,
                fontWeight: FontWeight.w600,
                color: dark ? paper : ink,
              ),
            ),
          ),
        );
    return Container(
      // the app's soft shape, as the card of a question on the home
      margin: const EdgeInsets.fromLTRB(16, 6, 16, 6),
      padding: const EdgeInsets.fromLTRB(16, 14, 16, 12),
      decoration: softBox(context, radius: 24),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(
            "This is $title's. Move you there?",
            style: TextStyle(
              fontSize: 17,
              fontWeight: FontWeight.w600,
              color: ink,
            ),
          ),
          if (why.isNotEmpty) ...[
            const SizedBox(height: 2),
            Text(why, style: small),
          ],
          if (error != null) ...[
            const SizedBox(height: 6),
            Text(
              'That did not work: $error',
              style: small.copyWith(
                color: FemmeColors.badC.resolveFrom(context),
              ),
            ),
          ],
          const SizedBox(height: 10),
          Row(
            children: [
              button('Stay', onStay, dark: false),
              const SizedBox(width: 10),
              button('Go', onGo, dark: true),
            ],
          ),
        ],
      ),
    );
  }
}
