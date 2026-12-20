/// The box's subscriptions (`GET /api/subscriptions`, `POST /api/subscriptions/refresh`, both over
/// `Req::BoardApi`): what is paid for every month or year, from the bank and the providers' own
/// pages, and the text the Subscriptions page shows for it. Parsing never throws on a missing
/// field; only a body that is not a JSON object is a [FormatException].
library;

import 'dart:convert';

import 'package:intl/intl.dart';

import '../net/rpc.dart';
import 'box.dart';

/// One subscription, as the daemon lists it.
class Subscription {
  const Subscription({
    required this.id,
    required this.name,
    this.detail = '',
    this.amount,
    this.currency = '',
    this.period = 'monthly',
    this.lastCharged,
    this.next,
    this.paidBy = '',
    this.source = '',
    this.status = 'active',
    this.ends,
    this.manageUrl,
  });

  final String id;
  final String name;

  /// The card descriptor or the account's email.
  final String detail;

  /// Null when unknown.
  final double? amount;
  final String currency;

  /// `monthly` or `yearly`.
  final String period;
  final DateTime? lastCharged;

  /// The next renewal (a date, no time), null when unknown.
  final DateTime? next;

  /// `Mercury`, `<name>'s personal card`.
  final String paidBy;
  final String source;

  /// `active` or `cancelling`.
  final String status;

  /// The last day when cancelling.
  final DateTime? ends;
  final String? manageUrl;

  bool get cancelling => status == 'cancelling';
}

/// The whole answer.
class Subscriptions {
  const Subscriptions({
    this.subs = const [],
    this.monthlyTotal = const {},
    this.updatedAt,
    this.errors = const [],
    this.aws,
  });

  /// In the daemon's order (next renewal first, unknown last).
  final List<Subscription> subs;

  /// Per currency, a yearly one counted as a twelfth, in the daemon's order.
  final Map<String, double> monthlyTotal;
  final DateTime? updatedAt;

  /// The sources that failed on the last read, e.g. `mercury: HTTP 401`.
  final List<String> errors;

  /// The AWS account's spend; null when it could not be read (an `aws: …` error says why).
  final AwsSpend? aws;
}

/// One month of AWS spend.
class AwsMonth {
  const AwsMonth({
    required this.month,
    this.usage = 0,
    this.credits = 0,
    this.paid = 0,
    this.estimated = false,
  });

  /// `2026-12`.
  final String month;

  /// The gross spend.
  final double usage;
  final double credits;

  /// What was charged after credits.
  final double paid;

  /// Still running (this month).
  final bool estimated;
}

/// The AWS block: months newest first (up to 12), this month's forecast, its top services.
class AwsSpend {
  const AwsSpend({
    this.currency = 'USD',
    this.months = const [],
    this.forecast,
    this.topServices = const [],
  });

  final String currency;
  final List<AwsMonth> months;

  /// This whole month's usage as AWS expects it; null when unknown.
  final double? forecast;

  /// This month's biggest services, as (name, usage).
  final List<(String, double)> topServices;
}

double _num(Map m, String key) {
  final v = m[key];
  return v is num ? v.toDouble() : 0;
}

AwsSpend? _aws(Object? v) {
  if (v is! Map) return null;
  final f = v['forecast'];
  return AwsSpend(
    currency: _strOrNull(v, 'currency') ?? 'USD',
    months: [
      if (v['months'] is List)
        for (final m in v['months'] as List)
          if (m is Map && _str(m, 'month').isNotEmpty)
            AwsMonth(
              month: _str(m, 'month'),
              usage: _num(m, 'usage'),
              credits: _num(m, 'credits'),
              paid: _num(m, 'paid'),
              estimated: m['estimated'] == true,
            ),
    ],
    forecast: f is num ? f.toDouble() : null,
    topServices: [
      if (v['top_services'] is List)
        for (final t in v['top_services'] as List)
          if (t is Map && _str(t, 'name').isNotEmpty)
            (_str(t, 'name'), _num(t, 'usage')),
    ],
  );
}

String _str(Map m, String key) {
  final v = m[key];
  return v is String ? v : '';
}

String? _strOrNull(Map m, String key) {
  final v = m[key];
  return v is String && v.isNotEmpty ? v : null;
}

/// A `YYYY-MM-DD` day, as a local date.
DateTime? _day(Map m, String key) {
  final v = m[key];
  if (v is! String || v.isEmpty) return null;
  final d = DateTime.tryParse(v);
  return d == null ? null : DateTime(d.year, d.month, d.day);
}

/// The answer of either route. Entries without a name are dropped.
Subscriptions parseSubscriptions(String body) {
  final v = jsonDecode(body);
  if (v is! Map) throw const FormatException('not an object');
  final subs = <Subscription>[];
  final list = v['subs'];
  if (list is List) {
    for (final s in list) {
      if (s is! Map) continue;
      final name = _str(s, 'name');
      if (name.isEmpty) continue;
      final amount = s['amount'];
      subs.add(
        Subscription(
          id: _strOrNull(s, 'id') ?? name,
          name: name,
          detail: _str(s, 'detail'),
          amount: amount is num ? amount.toDouble() : null,
          currency: _str(s, 'currency'),
          period: _strOrNull(s, 'period') ?? 'monthly',
          lastCharged: _day(s, 'last_charged'),
          next: _day(s, 'next'),
          paidBy: _str(s, 'paid_by'),
          source: _str(s, 'source'),
          status: _strOrNull(s, 'status') ?? 'active',
          ends: _day(s, 'ends'),
          manageUrl: _strOrNull(s, 'manage_url'),
        ),
      );
    }
  }
  final totals = <String, double>{};
  final t = v['monthly_total'];
  if (t is Map) {
    for (final e in t.entries) {
      if (e.key is String && e.value is num) {
        totals[e.key as String] = (e.value as num).toDouble();
      }
    }
  }
  final at = v['updated_at'];
  final errs = v['errors'];
  return Subscriptions(
    subs: subs,
    monthlyTotal: totals,
    updatedAt: at is num && at > 0
        ? DateTime.fromMillisecondsSinceEpoch(at.toInt())
        : null,
    errors: [
      if (errs is List)
        for (final e in errs)
          if (e is String && e.isNotEmpty) e,
    ],
    aws: _aws(v['aws']),
  );
}

/// `20 USD`, `18.85 EUR`: two decimals, none when whole.
String moneyText(double amount, String currency) {
  final n = amount == amount.roundToDouble()
      ? amount.toStringAsFixed(0)
      : amount.toStringAsFixed(2);
  return currency.isEmpty ? n : '$n $currency';
}

/// `20 USD / month`, `120 EUR / year`, `amount unknown / month`.
String subPriceText(Subscription s) {
  final per = s.period == 'yearly' ? 'year' : 'month';
  final a = s.amount;
  return '${a == null ? 'amount unknown' : moneyText(a, s.currency)} / $per';
}

/// `renews Dec 9`, or `ends Dec 19` when cancelling; null when the box knows no date.
String? subWhenText(Subscription s) {
  final fmt = DateFormat('MMM d');
  if (s.cancelling) {
    final e = s.ends;
    return e == null ? 'ends soon' : 'ends ${fmt.format(e)}';
  }
  final n = s.next;
  return n == null ? null : 'renews ${fmt.format(n)}';
}

/// An active subscription that renews today or in the next 3 days.
bool subRenewsSoon(Subscription s, DateTime now) {
  final n = s.next;
  if (s.cancelling || n == null) return false;
  final today = DateTime(now.year, now.month, now.day);
  final days = (DateTime(n.year, n.month, n.day).difference(today).inHours / 24)
      .round();
  return days >= 0 && days <= 3;
}

/// The payer as a short tag: `Mercury`, `Cem's card` for `Cem's personal card`.
String paidByTag(String paidBy) =>
    paidBy.replaceAll(RegExp(r'\s*personal\s+', caseSensitive: false), ' ');

/// `40 USD · 18.85 EUR`, the currencies in the daemon's order; `0` when nothing is paid.
String subsTotalText(Map<String, double> totals) {
  if (totals.isEmpty) return '0';
  return [for (final e in totals.entries) moneyText(e.value, e.key)]
      .join(' · ');
}

/// `updated 5 min ago`, `updated moments ago`; null when the box never read.
String? subsUpdatedText(DateTime? at, DateTime now) {
  if (at == null) return null;
  final d = now.difference(at);
  final when = d.inMinutes < 1
      ? 'moments'
      : d.inHours < 1
      ? '${d.inMinutes} min'
      : d.inDays < 1
      ? '${d.inHours} h'
      : '${d.inDays} d';
  return 'updated $when ago';
}

/// The failed sources as one line, or null when none failed.
String? subsErrorsText(List<String> errors) =>
    errors.isEmpty ? null : "Couldn't read ${errors.join(' · ')}";

/// Whether a failed request means the box's daemon predates the route.
bool subsUnsupported(Object e) =>
    e is FemmeError && (e.code == 'Unsupported' || e.code == 'Http404');

/// A failed request in words.
String describeSubsError(Object e) {
  if (subsUnsupported(e)) {
    return 'Update FEMME on the box to see subscriptions.';
  }
  if (e is FormatException) return 'bad subscriptions list: ${e.message}';
  return describeError(e);
}

/// A whole amount with thousands marks: `$6,473` for dollars, `1,204 EUR` otherwise.
String awsMoney(double amount, String currency) {
  final n = NumberFormat('#,##0', 'en_US').format(amount.round());
  return currency == 'USD' ? '\$$n' : '$n $currency';
}

/// `AWS this month: $6,473 (forecast $8,491) · paid $0, credits $6,473`; null with no months.
String? awsThisMonthText(AwsSpend a) {
  if (a.months.isEmpty) return null;
  final m = a.months.first;
  String money(double v) => awsMoney(v, a.currency);
  final f = a.forecast;
  return 'AWS this month: ${money(m.usage)}'
      '${f == null ? '' : ' (forecast ${money(f)})'}'
      ' · paid ${money(m.paid)}, credits ${money(m.credits)}';
}

/// The months before this one, newest first.
List<AwsMonth> awsPastMonths(AwsSpend a) =>
    a.months.length <= 1 ? const [] : a.months.sublist(1);

/// `Nov 2026` for `2026-11`; the raw text when it is not a month.
String awsMonthLabel(String month) {
  final d = DateTime.tryParse('$month-01');
  return d == null ? month : DateFormat('MMM y', 'en_US').format(d);
}

/// One past month's figures: `$4,934 · paid $0`.
String awsMonthText(AwsMonth m, String currency) =>
    '${awsMoney(m.usage, currency)} · paid ${awsMoney(m.paid, currency)}';

/// How long a month's bar is next to the biggest month in [months], 0..1.
double awsBarFraction(AwsMonth m, List<AwsMonth> months) {
  var max = 0.0;
  for (final x in months) {
    if (x.usage > max) max = x.usage;
  }
  return max <= 0 ? 0 : (m.usage / max).clamp(0.0, 1.0);
}
