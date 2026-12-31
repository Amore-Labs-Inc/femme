import 'dart:async';

import 'package:flutter/cupertino.dart';
import 'package:intl/intl.dart';

import 'look.dart';

/// `18:53`, or `6:53 PM` on a phone set to 12 hours.
String clock(DateTime t, {required bool h24}) =>
    DateFormat(h24 ? 'HH:mm' : 'h:mm a').format(t);

bool isH24(BuildContext context) => MediaQuery.alwaysUse24HourFormatOf(context);

/// When an answer was finished, as short as it is clear at [now]: today the time alone, then
/// `yesterday 18:53`, then `29 Dec 18:53`, with the year when it is another one.
String answeredAt(DateTime t, DateTime now, {required bool h24}) {
  final time = clock(t, h24: h24);
  // whole days of the calendar, also over a change to summer time
  final days = DateTime.utc(
    now.year,
    now.month,
    now.day,
  ).difference(DateTime.utc(t.year, t.month, t.day)).inDays;
  if (days == 0) return time;
  if (days == 1) return 'yesterday $time';
  return '${DateFormat(t.year == now.year ? 'd MMM' : 'd MMM y').format(t)} $time';
}

/// The quiet line under the end of an answer: when it was finished. It lies outside the message, so a
/// copy does not take it along, and says `yesterday` by itself once the day is over.
class AnswerTime extends StatefulWidget {
  const AnswerTime(this.ts, {super.key});

  /// Unix ms.
  final int ts;

  @override
  State<AnswerTime> createState() => _AnswerTimeState();
}

class _AnswerTimeState extends State<AnswerTime> {
  Timer? _midnight;

  @override
  void initState() {
    super.initState();
    _wait();
  }

  void _wait() {
    final now = DateTime.now();
    final next = DateTime(now.year, now.month, now.day + 1);
    _midnight = Timer(next.difference(now) + const Duration(seconds: 1), () {
      setState(() {});
      _wait();
    });
  }

  @override
  void dispose() {
    _midnight?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(16, 0, 16, 6),
    child: Align(
      alignment: Alignment.centerLeft,
      child: Text(
        answeredAt(
          DateTime.fromMillisecondsSinceEpoch(widget.ts),
          DateTime.now(),
          h24: isH24(context),
        ),
        style: small(context),
      ),
    ),
  );
}
