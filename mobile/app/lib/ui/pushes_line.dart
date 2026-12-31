import 'dart:async';
import 'dart:convert';

import 'package:flutter/cupertino.dart';

import '../net/link.dart';
import '../net/rpc.dart';
import '../state/box.dart' show boardCall;
import 'femme.dart';
import 'theme.dart';

/// How the day's push messages stand (`GET /api/push`): ntfy takes so many a day. All null when
/// nothing is pushed, nobody counts, or the box is too old to say.
typedef PushDay = ({int? left, bool low, DateTime? again});

const PushDay noPushDay = (left: null, low: false, again: null);

PushDay parsePushDay(String body) {
  final Object? v;
  try {
    v = jsonDecode(body);
  } on FormatException {
    return noPushDay;
  }
  if (v is! Map) return noPushDay;
  final left = v['left'], again = v['again'];
  return (
    left: left is int ? left : null,
    low: v['low'] == true,
    again: again is int
        ? DateTime.fromMillisecondsSinceEpoch(again * 1000)
        : null,
  );
}

/// What the home tab says of [day] at [now]: that this phone hears nothing more, and until when.
/// Null while there is enough, and once the new count has begun.
String? pushesLine(PushDay day, DateTime now) {
  final again = day.again;
  if (!day.low || (again != null && !again.isAfter(now))) return null;
  var until = '';
  if (again != null) {
    // to the nearest minute
    final t = again.add(const Duration(seconds: 30));
    String two(int n) => '$n'.padLeft(2, '0');
    until = ' until about ${two(t.hour)}:${two(t.minute)}';
  }
  final much = day.left == 0 ? '' : 'nearly ';
  return 'Phone notifications are ${much}used up$until. Look here for chats that wait.';
}

/// [pushesLine], asked of the box every two minutes while the tab is on show and the link is up.
class PushesLine extends StatefulWidget {
  const PushesLine({super.key});

  @override
  State<PushesLine> createState() => _PushesLineState();
}

class _PushesLineState extends State<PushesLine> {
  PushDay _day = noPushDay;
  Timer? _poll;
  Link? _link;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final link = Femme.of(context).link;
    if (!identical(link, _link)) {
      _link?.state.removeListener(_follow);
      _link = link..state.addListener(_follow);
    }
    _follow();
  }

  void _follow() {
    final on = TickerMode.valuesOf(context).enabled && _link!.isOnline;
    if (!on) {
      _poll?.cancel();
      _poll = null;
    } else if (_poll == null) {
      _poll = Timer.periodic(const Duration(minutes: 2), (_) => _ask());
      _ask();
    }
  }

  Future<void> _ask() async {
    PushDay day;
    try {
      day = parsePushDay(await boardCall(_link!.req, 'GET', '/api/push'));
    } on FemmeError catch (e) {
      // a box that does not know the question says nothing; one that is away changes nothing
      if (!e.code.startsWith('Http')) return;
      day = noPushDay;
    } on Exception {
      return;
    }
    if (mounted) setState(() => _day = day);
  }

  @override
  void dispose() {
    _poll?.cancel();
    _link?.state.removeListener(_follow);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final line = pushesLine(_day, DateTime.now());
    if (line == null) return const SizedBox(width: double.infinity);
    return Padding(
      padding: const EdgeInsets.fromLTRB(20, 8, 20, 0),
      child: Text(
        line,
        style: TextStyle(
          fontSize: 13,
          // it stands on the home, which is the desk
          color: FemmeColors.onDeskC.resolveFrom(context),
        ),
      ),
    );
  }
}
