//! The subscriptions panel's pure half: the daemon's answer to `GET /api/subscriptions` (a
//! `Req::BoardApi` call), and the words the panel shows for it (`≈ $40 / mo · €18.85 / mo`,
//! `renews Dec 9`, `ends in 2 days`, `updated 5 min ago`). No clock is read here: the callers pass
//! today in, so the tests do not depend on when they run.

use femme_proto::rpc::Resp;
use serde::Deserialize;

use crate::accounts::clock;

/// A renewal this many days away or nearer is highlighted, and said as a count of days.
pub const SOON_DAYS: i64 = 3;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// One current subscription, as the daemon lists it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Sub {
    /// The daemon's key for it.
    pub id: String,
    /// What it is called (`Claude`).
    pub name: String,
    /// The card descriptor or the account's email.
    pub detail: Option<String>,
    /// What one period costs.
    pub amount: Option<f64>,
    /// The amount's currency code.
    pub currency: Option<String>,
    /// `monthly` or `yearly`.
    pub period: Option<String>,
    /// The next renewal, `YYYY-MM-DD`.
    pub next: Option<String>,
    /// `Mercury` or `Cem's personal card`.
    pub paid_by: Option<String>,
    /// `active` or `cancelling` (it ends on `ends`).
    pub status: Option<String>,
    /// The last day of one being cancelled.
    pub ends: Option<String>,
    /// A page to manage it.
    pub manage_url: Option<String>,
}

/// The daemon's whole answer.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Subs {
    /// Sorted by `next`, soonest first: shown in this order.
    pub subs: Vec<Sub>,
    /// Per currency code; a yearly one counts a twelfth.
    pub monthly_total: serde_json::Map<String, serde_json::Value>,
    /// Unix ms of the daemon's last read.
    pub updated_at: Option<i64>,
    /// The sources that failed this time.
    pub errors: Vec<String>,
    /// AWS spend; `None` when it could not be read.
    pub aws: Option<Aws>,
}

/// AWS spend by month, as the daemon reads it from Cost Explorer.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Aws {
    /// The code every amount is in.
    pub currency: Option<String>,
    /// Newest first, up to 12; the first is this month.
    pub months: Vec<AwsMonth>,
    /// This whole month's usage as AWS expects it.
    pub forecast: Option<f64>,
    /// This month's biggest services, up to 5.
    pub top_services: Vec<AwsService>,
}

/// One month of AWS spend.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AwsMonth {
    /// `YYYY-MM`.
    pub month: String,
    /// The gross spend.
    pub usage: f64,
    /// What credits covered.
    pub credits: f64,
    /// What was charged after credits.
    pub paid: f64,
    /// The month is not closed yet.
    pub estimated: bool,
}

/// One service's spend this month.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AwsService {
    /// AWS's own name for it.
    pub name: String,
    /// The gross spend.
    pub usage: f64,
}

/// What a call for the list came back with.
#[derive(Debug, PartialEq)]
pub enum Fetched {
    /// The list.
    Subs(Subs),
    /// The daemon does not know the route: its FEMME is older than the app.
    Old,
    /// Why there is no list.
    Failed(String),
}

/// The daemon's answer to a subscriptions call, read.
pub fn fetched(answer: Result<Resp, String>) -> Fetched {
    match answer {
        Ok(Resp::BoardApi { status: 404, .. }) => Fetched::Old,
        Ok(Resp::BoardApi { status, body }) if (200..300).contains(&status) => match parse(&body) {
            Ok(subs) => Fetched::Subs(subs),
            Err(e) => Fetched::Failed(e),
        },
        Ok(Resp::BoardApi { status, body }) => {
            Fetched::Failed(crate::accounts::model::error_text(status, &body))
        }
        Ok(_) => Fetched::Failed("the daemon answered something else".into()),
        Err(e) => Fetched::Failed(e),
    }
}

/// The JSON body of `GET /api/subscriptions`.
pub fn parse(body: &str) -> Result<Subs, String> {
    serde_json::from_str(body).map_err(|e| format!("unreadable answer: {e}"))
}

/// The sign written before an amount in `code`, or the code and a space.
fn symbol(code: &str) -> String {
    match code.to_ascii_uppercase().as_str() {
        "USD" => "$".into(),
        "EUR" => "€".into(),
        "GBP" => "£".into(),
        "TRY" => "₺".into(),
        "JPY" => "¥".into(),
        other => format!("{other} "),
    }
}

/// `$40`, `€18.85`: whole amounts without cents.
pub fn money(amount: f64, code: &str) -> String {
    let cents = (amount * 100.0).round() as i64;
    let num = if cents % 100 == 0 {
        format!("{}", cents / 100)
    } else {
        format!("{:.2}", cents as f64 / 100.0)
    };
    format!("{}{num}", symbol(code))
}

/// The header's line: `≈ $40 / mo · €18.85 / mo`, dollars first, then the rest by code. `None`
/// when there is nothing to add up.
pub fn totals(subs: &Subs) -> Option<String> {
    let mut all: Vec<(&str, f64)> = subs
        .monthly_total
        .iter()
        .filter_map(|(code, v)| Some((code.as_str(), v.as_f64()?)))
        .collect();
    all.sort_by_key(|(code, _)| (!code.eq_ignore_ascii_case("USD"), code.to_ascii_uppercase()));
    if all.is_empty() {
        return None;
    }
    let parts: Vec<String> = all
        .into_iter()
        .map(|(code, v)| format!("{} / mo", money(v, code)))
        .collect();
    Some(format!("≈ {}", parts.join(" · ")))
}

/// What one costs: `$20 / mo`, `€200 / yr`, `? / mo` when the amount is not known.
pub fn price(sub: &Sub) -> String {
    let per = match sub.period.as_deref() {
        Some("yearly") => " / yr",
        Some("monthly") => " / mo",
        _ => "",
    };
    let code = sub.currency.as_deref().unwrap_or("");
    match sub.amount {
        Some(a) => format!("{}{per}", money(a, code)),
        None => format!("?{per}"),
    }
}

/// Days from 1970-01-01 to a `YYYY-MM-DD` date.
pub fn day_of(date: &str) -> Option<i64> {
    let date = date.trim();
    if date.len() != 10 {
        return None;
    }
    Some(clock::parse_iso(&format!("{date}T00:00:00Z"))?.div_euclid(86_400))
}

/// The day number of today in the zone `offset` seconds east of UTC, at `now` (Unix seconds).
pub fn today(now: i64, offset: i64) -> i64 {
    (now + offset).div_euclid(86_400)
}

/// `Dec 9` for a `YYYY-MM-DD` date.
fn short_date(date: &str) -> Option<String> {
    let date = date.trim();
    let month: usize = date.get(5..7)?.parse().ok()?;
    let day: u32 = date.get(8..10)?.parse().ok()?;
    Some(format!("{} {day}", MONTHS.get(month.checked_sub(1)?)?))
}

/// `<verb> Dec 9`, or within [`SOON_DAYS`]: `<verb> today`, `<verb> tomorrow`, `<verb> in 2 days`.
fn when(verb: &str, date: &str, today: i64) -> Option<String> {
    let left = day_of(date)? - today;
    Some(match left {
        0 => format!("{verb} today"),
        1 => format!("{verb} tomorrow"),
        2..=SOON_DAYS => format!("{verb} in {left} days"),
        _ => format!("{verb} {}", short_date(date)?),
    })
}

/// Whether it is being cancelled (it ends rather than renews).
pub fn cancelling(sub: &Sub) -> bool {
    sub.status.as_deref() == Some("cancelling")
}

/// The row's date: `ends Dec 19` for one being cancelled (shown in amber), else `renews Dec 9`;
/// `None` when the daemon does not know the day.
pub fn date_text(sub: &Sub, today: i64) -> Option<String> {
    if cancelling(sub) {
        if let Some(ends) = &sub.ends {
            return when("ends", ends, today);
        }
    }
    when("renews", sub.next.as_deref()?, today)
}

/// A renewal within [`SOON_DAYS`] (today included) is highlighted; one being cancelled is not
/// (its amber date says enough).
pub fn renews_soon(sub: &Sub, today: i64) -> bool {
    if cancelling(sub) {
        return false;
    }
    sub.next
        .as_deref()
        .and_then(day_of)
        .is_some_and(|d| (0..=SOON_DAYS).contains(&(d - today)))
}

/// The tag for who pays: `Mercury`, `Cem's card` (the daemon's `Cem's personal card`).
pub fn payer(sub: &Sub) -> Option<String> {
    let p = sub.paid_by.as_deref()?.trim();
    if p.is_empty() {
        return None;
    }
    Some(p.replace("personal card", "card"))
}

/// `$6,473`: whole units with thousands separators, for the AWS block's large sums.
pub fn round_money(amount: f64, code: &str) -> String {
    let n = amount.round() as i64;
    let digits = n.unsigned_abs().to_string();
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let sign = if n < 0 { "-" } else { "" };
    format!("{sign}{}{grouped}", symbol(code))
}

impl Aws {
    fn code(&self) -> &str {
        self.currency.as_deref().unwrap_or("USD")
    }

    /// `AWS this month: $6,473 (forecast $8,491) · paid $0, credits $6,473`; `None` with no month.
    pub fn headline(&self) -> Option<String> {
        let m = self.months.first()?;
        let code = self.code();
        let forecast = self
            .forecast
            .map(|f| format!(" (forecast {})", round_money(f, code)))
            .unwrap_or_default();
        Some(format!(
            "AWS this month: {}{forecast} · paid {}, credits {}",
            round_money(m.usage, code),
            round_money(m.paid, code),
            round_money(m.credits, code)
        ))
    }

    /// This month's top services: (name, `$5,000`).
    pub fn services(&self) -> Vec<(String, String)> {
        let code = self.code();
        self.top_services
            .iter()
            .map(|s| (s.name.clone(), round_money(s.usage, code)))
            .collect()
    }

    /// The past months, newest first, this month left out: (`Nov 2026`, `$4,934 · paid $0`, the
    /// usage as a share of the biggest month shown, 0..=1, for its bar).
    pub fn past(&self) -> Vec<(String, String, f32)> {
        let code = self.code();
        let past = self.months.get(1..).unwrap_or_default();
        let most = past.iter().map(|m| m.usage).fold(0.0_f64, f64::max);
        past.iter()
            .map(|m| {
                let share = if most > 0.0 {
                    (m.usage / most).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                (
                    month_label(&m.month),
                    format!(
                        "{} · paid {}",
                        round_money(m.usage, code),
                        round_money(m.paid, code)
                    ),
                    share as f32,
                )
            })
            .collect()
    }
}

/// `Nov 2026` for `2026-11`; the text itself when it is not a month.
pub fn month_label(month: &str) -> String {
    let parsed = month.get(5..7).and_then(|m| m.parse::<usize>().ok());
    match (
        month.get(..4),
        parsed.and_then(|m| MONTHS.get(m.checked_sub(1)?)),
    ) {
        (Some(year), Some(name)) if month.len() == 7 => format!("{name} {year}"),
        _ => month.to_owned(),
    }
}

/// `updated 5 min ago` for a read at `updated_ms`, at `now` (Unix seconds).
pub fn updated(updated_ms: i64, now: i64) -> String {
    let age = (now - updated_ms.div_euclid(1000)).max(0);
    let minutes = age / 60;
    if minutes < 1 {
        "updated just now".into()
    } else if minutes < 60 {
        format!("updated {minutes} min ago")
    } else if minutes < 1440 {
        format!("updated {} h ago", minutes / 60)
    } else {
        format!("updated {} d ago", minutes / 1440)
    }
}

/// The sources that failed, on one line: `couldn't read mercury: HTTP 401 · …`.
pub fn errors_line(subs: &Subs) -> Option<String> {
    let errs: Vec<&str> = subs
        .errors
        .iter()
        .map(|e| e.trim())
        .filter(|e| !e.is_empty())
        .collect();
    if errs.is_empty() {
        None
    } else {
        Some(format!("couldn't read {}", errs.join(" · ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = r#"{
      "subs": [
        {"id": "mercury:CLAUDE.AI SUBSCRIPTION:9", "name": "Claude",
         "detail": "CLAUDE.AI SUBSCRIPTION", "amount": 20.0, "currency": "USD",
         "period": "monthly", "last_charged": "2026-11-09", "next": "2026-12-09",
         "paid_by": "Mercury", "source": "mercury", "status": "active", "ends": null,
         "manage_url": null},
        {"id": "chatgpt:x", "name": "ChatGPT", "detail": "me@example.com", "amount": 18.85,
         "currency": "EUR", "period": "monthly", "next": "2026-12-22",
         "paid_by": "Cem's personal card", "source": "chatgpt", "status": "cancelling",
         "ends": "2026-12-22", "manage_url": "https://chatgpt.com/#settings"},
        {"id": "y", "name": "Domain", "amount": null, "currency": null, "period": "yearly",
         "next": null, "paid_by": null, "status": "active", "some_new_field": 1}
      ],
      "monthly_total": {"USD": 40.0, "EUR": 18.85},
      "updated_at": 1797683454000,
      "errors": ["mercury: HTTP 401", " "]
    }"#;

    /// 2026-12-20 is day 20807.
    fn dec20() -> i64 {
        day_of("2026-12-20").unwrap()
    }

    #[test]
    fn parses_the_contract() {
        let s = parse(BODY).unwrap();
        assert_eq!(s.subs.len(), 3);
        assert_eq!(s.subs[0].name, "Claude");
        assert_eq!(s.subs[0].amount, Some(20.0));
        assert_eq!(
            s.subs[1].manage_url.as_deref(),
            Some("https://chatgpt.com/#settings")
        );
        assert_eq!(s.subs[2].amount, None);
        assert_eq!(s.updated_at, Some(1797683454000));
        assert_eq!(parse("{}").unwrap(), Subs::default());
        assert!(parse("nope").is_err());
    }

    #[test]
    fn totals_put_dollars_first() {
        let s = parse(BODY).unwrap();
        assert_eq!(totals(&s).as_deref(), Some("≈ $40 / mo · €18.85 / mo"));
        assert_eq!(totals(&Subs::default()), None);
        let s = parse(r#"{"monthly_total": {"GBP": 5, "CHF": 1.5}}"#).unwrap();
        assert_eq!(totals(&s).as_deref(), Some("≈ CHF 1.50 / mo · £5 / mo"));
    }

    #[test]
    fn prices() {
        let s = parse(BODY).unwrap();
        assert_eq!(price(&s.subs[0]), "$20 / mo");
        assert_eq!(price(&s.subs[1]), "€18.85 / mo");
        assert_eq!(price(&s.subs[2]), "? / yr");
        assert_eq!(money(9.5, "usd"), "$9.50");
    }

    #[test]
    fn dates_say_renews_or_ends() {
        let s = parse(BODY).unwrap();
        let today = dec20();
        let mut claude = s.subs[0].clone();
        claude.next = Some("2027-01-09".into());
        assert_eq!(date_text(&claude, today).as_deref(), Some("renews Jan 9"));
        // Within three days it is a count.
        for (next, said) in [
            ("2026-12-20", "renews today"),
            ("2026-12-21", "renews tomorrow"),
            ("2026-12-23", "renews in 3 days"),
            ("2026-12-24", "renews Dec 24"),
        ] {
            claude.next = Some(next.into());
            assert_eq!(date_text(&claude, today).as_deref(), Some(said), "{next}");
        }
        assert_eq!(
            date_text(&s.subs[1], today).as_deref(),
            Some("ends in 2 days")
        );
        assert_eq!(
            date_text(&s.subs[1], today - 10).as_deref(),
            Some("ends Dec 22")
        );
        assert_eq!(date_text(&s.subs[2], today), None);
    }

    #[test]
    fn soon_is_three_days_and_not_for_cancelling() {
        let s = parse(BODY).unwrap();
        let mut sub = s.subs[0].clone();
        let today = dec20();
        for (next, soon) in [
            ("2026-12-19", false),
            ("2026-12-20", true),
            ("2026-12-23", true),
            ("2026-12-24", false),
        ] {
            sub.next = Some(next.into());
            assert_eq!(renews_soon(&sub, today), soon, "{next}");
        }
        assert!(!renews_soon(&s.subs[1], today));
        assert!(!renews_soon(&s.subs[2], today));
    }

    #[test]
    fn today_follows_the_zone() {
        let midnight = day_of("2026-12-20").unwrap() * 86_400;
        assert_eq!(today(midnight - 60, 0), dec20() - 1);
        assert_eq!(today(midnight - 60, 3600), dec20());
    }

    #[test]
    fn payer_tags() {
        let s = parse(BODY).unwrap();
        assert_eq!(payer(&s.subs[0]).as_deref(), Some("Mercury"));
        assert_eq!(payer(&s.subs[1]).as_deref(), Some("Cem's card"));
        assert_eq!(payer(&s.subs[2]), None);
    }

    #[test]
    fn updated_ago() {
        let at = 1_797_683_454_000;
        let now = at / 1000;
        assert_eq!(updated(at, now + 20), "updated just now");
        assert_eq!(updated(at, now + 5 * 60 + 10), "updated 5 min ago");
        assert_eq!(updated(at, now + 3 * 3600), "updated 3 h ago");
        assert_eq!(updated(at, now + 2 * 86_400), "updated 2 d ago");
        assert_eq!(updated(at, now - 100), "updated just now");
    }

    #[test]
    fn errors_on_one_line() {
        let s = parse(BODY).unwrap();
        assert_eq!(
            errors_line(&s).as_deref(),
            Some("couldn't read mercury: HTTP 401")
        );
        assert_eq!(errors_line(&Subs::default()), None);
    }

    const AWS: &str = r#"{"aws": {
      "currency": "USD",
      "months": [
        {"month": "2026-12", "usage": 6473.07, "credits": 6473.07, "paid": 0.0, "estimated": true},
        {"month": "2026-11", "usage": 4934.07, "credits": 4934.07, "paid": 0.0, "estimated": false},
        {"month": "2026-10", "usage": 1233.5, "credits": 1000.0, "paid": 233.5, "estimated": false}
      ],
      "forecast": 8491.36,
      "top_services": [{"name": "Amazon Elastic Compute Cloud - Compute", "usage": 5000.0}]
    }}"#;

    #[test]
    fn aws_block() {
        let aws = parse(AWS).unwrap().aws.unwrap();
        assert_eq!(
            aws.headline().as_deref(),
            Some("AWS this month: $6,473 (forecast $8,491) · paid $0, credits $6,473")
        );
        assert_eq!(
            aws.services(),
            vec![(
                "Amazon Elastic Compute Cloud - Compute".into(),
                "$5,000".into()
            )]
        );
        let past = aws.past();
        assert_eq!(past.len(), 2);
        assert_eq!(past[0].0, "Nov 2026");
        assert_eq!(past[0].1, "$4,934 · paid $0");
        assert_eq!(past[0].2, 1.0);
        assert_eq!(past[1].1, "$1,234 · paid $234");
        assert!((past[1].2 - 0.25).abs() < 0.01);
        let mut no_forecast = aws.clone();
        no_forecast.forecast = None;
        assert_eq!(
            no_forecast.headline().as_deref(),
            Some("AWS this month: $6,473 · paid $0, credits $6,473")
        );
        assert_eq!(Aws::default().headline(), None);
        assert!(Aws::default().past().is_empty());
        assert_eq!(parse(r#"{"aws": null}"#).unwrap().aws, None);
        assert_eq!(parse(BODY).unwrap().aws, None);
    }

    #[test]
    fn round_money_groups_thousands() {
        assert_eq!(round_money(0.4, "USD"), "$0");
        assert_eq!(round_money(999.5, "USD"), "$1,000");
        assert_eq!(round_money(1234567.0, "EUR"), "€1,234,567");
        assert_eq!(round_money(-1500.0, "USD"), "-$1,500");
        assert_eq!(month_label("2026-01"), "Jan 2026");
        assert_eq!(month_label("soon"), "soon");
    }

    #[test]
    fn answers() {
        let ok = Resp::BoardApi {
            status: 200,
            body: BODY.into(),
        };
        assert!(matches!(fetched(Ok(ok)), Fetched::Subs(s) if s.subs.len() == 3));
        let old = Resp::BoardApi {
            status: 404,
            body: "{\"error\":\"not found\"}".into(),
        };
        assert_eq!(fetched(Ok(old)), Fetched::Old);
        let bad = Resp::BoardApi {
            status: 500,
            body: "{\"error\":\"boom\"}".into(),
        };
        assert_eq!(fetched(Ok(bad)), Fetched::Failed("boom".into()));
        assert_eq!(fetched(Err("down".into())), Fetched::Failed("down".into()));
    }
}
