import 'dart:convert';

import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/subscriptions.dart';
import 'package:femme_mobile/ui/box/subscriptions.dart';
import 'package:flutter_test/flutter_test.dart';

import 'apps_fake.dart';

const _body = '''
{
  "subs": [
    {"id": "mercury:CLAUDE.AI SUBSCRIPTION:9", "name": "Claude",
     "detail": "CLAUDE.AI SUBSCRIPTION", "amount": 20, "currency": "USD",
     "period": "monthly", "last_charged": "2026-11-09", "next": "2026-12-09",
     "paid_by": "Mercury", "source": "mercury", "status": "active", "ends": null,
     "manage_url": "https://example.com/manage"},
    {"id": "chatgpt:plus", "name": "ChatGPT Plus", "detail": "someone@example.com",
     "amount": 18.85, "currency": "EUR", "period": "monthly", "next": null,
     "paid_by": "Alex's personal card", "source": "chatgpt", "status": "cancelling",
     "ends": "2026-12-19"},
    {"id": "x", "name": "Domain", "amount": null, "currency": "USD", "period": "yearly"},
    {"id": "nameless", "amount": 3},
    "junk"
  ],
  "monthly_total": {"USD": 40.0, "EUR": 18.85},
  "updated_at": 1797683454000,
  "errors": ["mercury: HTTP 401", ""],
  "aws": {
    "currency": "USD",
    "months": [
      {"month": "2026-12", "usage": 6473.07, "credits": 6473.07, "paid": 0.0, "estimated": true},
      {"month": "2026-11", "usage": 4934.07, "credits": 4900.0, "paid": 34.07, "estimated": false},
      {"month": "2026-10", "usage": 2467.0, "credits": 2467.0, "paid": 0}
    ],
    "forecast": 8491.36,
    "top_services": [{"name": "Amazon Elastic Compute Cloud - Compute", "usage": 5000.0}, {"usage": 3}]
  }
}
''';

Subscription _sub({String status = 'active', DateTime? next, DateTime? ends}) =>
    Subscription(id: 'a', name: 'A', status: status, next: next, ends: ends);

void main() {
  group('parse', () {
    test('reads every field and skips what has no name', () {
      final s = parseSubscriptions(_body);
      expect(s.subs.map((e) => e.name), ['Claude', 'ChatGPT Plus', 'Domain']);
      final c = s.subs[0];
      expect(c.id, 'mercury:CLAUDE.AI SUBSCRIPTION:9');
      expect(c.detail, 'CLAUDE.AI SUBSCRIPTION');
      expect(c.amount, 20.0);
      expect(c.currency, 'USD');
      expect(c.lastCharged, DateTime(2026, 11, 9));
      expect(c.next, DateTime(2026, 12, 9));
      expect(c.paidBy, 'Mercury');
      expect(c.source, 'mercury');
      expect(c.cancelling, isFalse);
      expect(c.manageUrl, 'https://example.com/manage');
      final g = s.subs[1];
      expect(g.cancelling, isTrue);
      expect(g.ends, DateTime(2026, 12, 19));
      expect(g.next, isNull);
      expect(g.manageUrl, isNull);
      expect(s.subs[2].amount, isNull);
      expect(s.subs[2].period, 'yearly');
      expect(s.monthlyTotal, {'USD': 40.0, 'EUR': 18.85});
      expect(s.monthlyTotal.keys, ['USD', 'EUR']);
      expect(s.updatedAt, DateTime.fromMillisecondsSinceEpoch(1797683454000));
      expect(s.errors, ['mercury: HTTP 401']);
    });

    test('an empty object is an empty list; a non-object is an error', () {
      final s = parseSubscriptions('{}');
      expect(s.subs, isEmpty);
      expect(s.monthlyTotal, isEmpty);
      expect(s.updatedAt, isNull);
      expect(s.errors, isEmpty);
      expect(() => parseSubscriptions('[]'), throwsFormatException);
    });
  });

  group('text', () {
    test('price', () {
      final s = parseSubscriptions(_body).subs;
      expect(subPriceText(s[0]), '20 USD / month');
      expect(subPriceText(s[1]), '18.85 EUR / month');
      expect(subPriceText(s[2]), 'amount unknown / year');
    });

    test('renews, or ends in amber when cancelling', () {
      expect(subWhenText(_sub(next: DateTime(2026, 12, 9))), 'renews Dec 9');
      expect(
        subWhenText(
          _sub(
            status: 'cancelling',
            next: DateTime(2026, 12, 9),
            ends: DateTime(2026, 12, 19),
          ),
        ),
        'ends Dec 19',
      );
      expect(subWhenText(_sub(status: 'cancelling')), 'ends soon');
      expect(subWhenText(_sub()), isNull);
    });

    test('totals per currency, in order', () {
      expect(subsTotalText({'USD': 40.0, 'EUR': 18.85}), '40 USD · 18.85 EUR');
      expect(subsTotalText({'USD': 41.666}), '41.67 USD');
      expect(subsTotalText({}), '0');
    });

    test('updated, the payer tag, the errors line', () {
      final now = DateTime(2026, 12, 20, 12);
      expect(
        subsUpdatedText(now.subtract(const Duration(minutes: 5)), now),
        'updated 5 min ago',
      );
      expect(subsUpdatedText(now, now), 'updated moments ago');
      expect(
        subsUpdatedText(now.subtract(const Duration(hours: 3)), now),
        'updated 3 h ago',
      );
      expect(subsUpdatedText(null, now), isNull);
      expect(paidByTag('Mercury'), 'Mercury');
      expect(paidByTag("Alex's personal card"), "Alex's card");
      expect(subsErrorsText(const []), isNull);
      expect(
        subsErrorsText(const ['mercury: HTTP 401', 'claude: timed out']),
        "Couldn't read mercury: HTTP 401 · claude: timed out",
      );
    });

    test('an old box is told apart from a failure', () {
      expect(subsUnsupported(FemmeError('Http404', 'HTTP 404')), isTrue);
      expect(subsUnsupported(FemmeError('Unsupported', '')), isTrue);
      expect(subsUnsupported(FemmeError('Http500', 'boom')), isFalse);
      expect(
        describeSubsError(FemmeError('Http404', 'HTTP 404')),
        'Update FEMME on the box to see subscriptions.',
      );
    });
  });

  group('renews soon', () {
    final now = DateTime(2026, 12, 20, 23, 30);
    test('today through 3 days ahead', () {
      for (final (d, soon) in [
        (19, false),
        (20, true),
        (21, true),
        (23, true),
        (24, false),
      ]) {
        expect(
          subRenewsSoon(_sub(next: DateTime(2026, 12, d)), now),
          soon,
          reason: 'Dec $d',
        );
      }
    });

    test('across a month end', () {
      expect(
        subRenewsSoon(
          _sub(next: DateTime(2027, 1, 2)),
          DateTime(2026, 12, 31, 8),
        ),
        isTrue,
      );
    });

    test('not when cancelling or with no date', () {
      expect(
        subRenewsSoon(
          _sub(status: 'cancelling', next: DateTime(2026, 12, 21)),
          now,
        ),
        isFalse,
      );
      expect(subRenewsSoon(_sub(), now), isFalse);
    });
  });

  group('aws', () {
    test('parses, and is null when absent', () {
      final a = parseSubscriptions(_body).aws!;
      expect(a.currency, 'USD');
      expect(a.months.map((m) => m.month), ['2026-12', '2026-11', '2026-10']);
      expect(a.months.first.estimated, isTrue);
      expect(a.months[1].paid, 34.07);
      expect(a.forecast, 8491.36);
      expect(a.topServices, [
        ('Amazon Elastic Compute Cloud - Compute', 5000.0),
      ]);
      expect(parseSubscriptions('{"aws": null}').aws, isNull);
    });

    test('this month, past months, bars', () {
      final a = parseSubscriptions(_body).aws!;
      expect(
        awsThisMonthText(a),
        r'AWS this month: $6,473 (forecast $8,491) · paid $0, credits $6,473',
      );
      expect(
        awsThisMonthText(
          AwsSpend(months: [AwsMonth(month: '2026-12', usage: 10)]),
        ),
        r'AWS this month: $10 · paid $0, credits $0',
      );
      expect(awsThisMonthText(const AwsSpend()), isNull);
      final past = awsPastMonths(a);
      expect(past.map((m) => m.month), ['2026-11', '2026-10']);
      expect(awsMonthLabel('2026-11'), 'Nov 2026');
      expect(awsMonthText(past[0], 'USD'), r'$4,934 · paid $34');
      expect(awsMoney(1204.4, 'EUR'), '1,204 EUR');
      expect(awsBarFraction(past[0], past), 1.0);
      expect(awsBarFraction(past[1], past), closeTo(0.5, 0.001));
      expect(awsBarFraction(const AwsMonth(month: 'x'), const []), 0);
    });
  });

  group('page', () {
    testWidgets('lists the subscriptions, total and errors', (t) async {
      final box = FakeBox()..answers['GET /api/subscriptions'] = (200, _body);
      await pumpBox(t, box, const SubscriptionsScreen());
      expect(box.calls, ['GET /api/subscriptions']);
      expect(find.text('40 USD · 18.85 EUR'), findsOneWidget);
      expect(find.text('Claude'), findsOneWidget);
      expect(find.text('ChatGPT Plus'), findsOneWidget);
      expect(find.text("Alex's card"), findsOneWidget);
      expect(find.text("Couldn't read mercury: HTTP 401"), findsOneWidget);
      await t.scrollUntilVisible(find.text('Nov 2026'), 200);
      expect(
        find.text(
          r'AWS this month: $6,473 (forecast $8,491) · paid $0, credits $6,473',
        ),
        findsOneWidget,
      );
      expect(find.text(r'$4,934 · paid $34'), findsOneWidget);
      await closeBox(t);
    });

    testWidgets('empty list', (t) async {
      final box = FakeBox()
        ..answers['GET /api/subscriptions'] = (
          200,
          jsonEncode({'subs': [], 'monthly_total': {}, 'errors': []}),
        );
      await pumpBox(t, box, const SubscriptionsScreen());
      expect(find.text('No current subscriptions found.'), findsOneWidget);
      await closeBox(t);
    });

    testWidgets('an old box: a quiet line to update it', (t) async {
      final box = FakeBox()..answers['GET /api/subscriptions'] = (404, '');
      await pumpBox(t, box, const SubscriptionsScreen());
      expect(
        find.text('Update FEMME on the box to see subscriptions.'),
        findsOneWidget,
      );
      await closeBox(t);
    });
  });
}
