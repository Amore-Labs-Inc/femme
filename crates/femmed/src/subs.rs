//! Subscriptions: which ones run now, what they cost and when they renew. The pure part: finding
//! the recurring charges in the bank's card transactions ([`detect`]), adding the plans of the
//! accounts FEMME is signed into ([`merge`]), the answer the apps show ([`answer`]) and which
//! pushes are due ([`reminders`], [`monthly`]). The reading lives in `compat/subs.rs`.
//!
//! Only current subscriptions are kept: a run of charges whose next one is more than [`GRACE`]
//! days overdue has stopped, and an account whose plan has ended is left out.

use std::collections::{BTreeMap, HashMap};

use chrono::{Datelike, Days, Months, NaiveDate};
use serde_json::{json, Value};

/// How many days a renewal may be late before the subscription counts as stopped.
pub const GRACE: i64 = 7;
/// A renewal this many days ahead (or fewer) gets a push.
pub const REMIND_DAYS: i64 = 3;
/// How far two charges of one subscription may differ (prices change, currencies move).
const SAME_AMOUNT: f64 = 0.35;
/// The owner's own entries (`femmed subs set`), in the state dir: id -> {amount, currency, paid_by}.
pub const OVERRIDES: &str = "subscriptions-overrides.json";
/// What paid for an account plan the bank does not show.
pub const PERSONAL_CARD: &str = "Cem's personal card";

/// One card charge: when, how much in the merchant's currency, and the card line it carried.
#[derive(Debug, Clone, PartialEq)]
pub struct Charge {
    pub date: NaiveDate,
    pub amount: f64,
    pub currency: String,
    /// The card descriptor (`OPENAI *CHATGPT SUBSCR`), the key charges are grouped by.
    pub descriptor: String,
    /// The bank's name for the merchant (`OpenAI`).
    pub merchant: String,
    /// What paid it, as the list shows it (`Mercury ••6965`).
    pub paid_by: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Monthly,
    Yearly,
}

impl Period {
    fn name(self) -> &'static str {
        match self {
            Period::Monthly => "monthly",
            Period::Yearly => "yearly",
        }
    }

    fn after(self, d: NaiveDate) -> NaiveDate {
        let months = match self {
            Period::Monthly => 1,
            Period::Yearly => 12,
        };
        d.checked_add_months(Months::new(months)).unwrap_or(d)
    }

    /// Whether two charges `gap` days apart are one period apart.
    fn fits(self, gap: i64) -> bool {
        match self {
            Period::Monthly => (26..=35).contains(&gap),
            Period::Yearly => (350..=380).contains(&gap),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sub {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub amount: Option<f64>,
    pub currency: Option<String>,
    pub period: Period,
    pub last_charged: Option<NaiveDate>,
    pub next: Option<NaiveDate>,
    pub paid_by: String,
    /// `mercury`, `chatgpt` or `claude`.
    pub source: &'static str,
    /// Set when the plan is cancelled and runs out on this day.
    pub ends: Option<NaiveDate>,
    pub manage_url: Option<String>,
    /// When the plan began, when the source says: a plan set to another period by hand renews on
    /// its anniversaries from here.
    pub started: Option<NaiveDate>,
}

/// A friendly name and a page to manage it, for card lines worth naming.
fn known(descriptor: &str, merchant: &str) -> (String, Option<&'static str>) {
    let d = descriptor.to_uppercase();
    let table: [(&str, &str, Option<&'static str>); 8] = [
        (
            "CHATGPT",
            "ChatGPT Plus",
            Some("https://chatgpt.com/#settings/Billing"),
        ),
        (
            "CLAUDE",
            "Claude",
            Some("https://claude.ai/settings/billing"),
        ),
        (
            "COLAB",
            "Google Colab",
            Some("https://colab.research.google.com/signup"),
        ),
        (
            "GOOGLE ONE",
            "Google One",
            Some("https://one.google.com/settings"),
        ),
        (
            "HETZNER",
            "Hetzner",
            Some("https://accounts.hetzner.com/invoice"),
        ),
        (
            "SUPABASE",
            "Supabase",
            Some("https://supabase.com/dashboard/org/_/billing"),
        ),
        (
            "LINKEDIN",
            "LinkedIn",
            Some("https://www.linkedin.com/premium/manage"),
        ),
        (
            "GITHUB",
            "GitHub",
            Some("https://github.com/settings/billing"),
        ),
    ];
    for (key, name, url) in table {
        if d.contains(key) {
            return (name.into(), url);
        }
    }
    let name = if merchant.trim().is_empty() {
        descriptor
    } else {
        merchant
    };
    (name.trim().to_string(), None)
}

fn similar(a: f64, b: f64) -> bool {
    let (a, b) = (a.abs(), b.abs());
    a.max(b) == 0.0 || (a - b).abs() / a.max(b) <= SAME_AMOUNT
}

/// The subscriptions in `charges` that still run on `today`: per card line, charges a month (or a
/// year) apart for about the same amount form a run; a run of two or more is a subscription, and
/// it still runs when its next charge is no more than [`GRACE`] days overdue. One card line may hold
/// several runs (three seats renewing on different days).
pub fn detect(charges: &[Charge], today: NaiveDate) -> Vec<Sub> {
    let mut by_line: BTreeMap<String, Vec<&Charge>> = BTreeMap::new();
    for c in charges {
        by_line
            .entry(c.descriptor.trim().to_uppercase())
            .or_default()
            .push(c);
    }
    let mut subs = Vec::new();
    for (line, mut list) in by_line {
        list.sort_by_key(|c| c.date);
        // Each run: its charges and its period, once its second charge set it.
        let mut runs: Vec<(Vec<&Charge>, Option<Period>)> = Vec::new();
        for c in list {
            let best = runs
                .iter()
                .enumerate()
                .filter_map(|(i, (run, period))| {
                    let tail = run.last()?;
                    let gap = (c.date - tail.date).num_days();
                    let fits = match period {
                        Some(p) => p.fits(gap),
                        None => Period::Monthly.fits(gap) || Period::Yearly.fits(gap),
                    };
                    (fits && tail.currency == c.currency && similar(tail.amount, c.amount))
                        .then_some((i, gap))
                })
                // The run whose last charge is closest to a whole period back.
                .min_by_key(|(_, gap)| (gap - 30).abs().min((gap - 365).abs()));
            match best {
                Some((i, gap)) => {
                    let run = &mut runs[i];
                    run.1.get_or_insert(if Period::Monthly.fits(gap) {
                        Period::Monthly
                    } else {
                        Period::Yearly
                    });
                    run.0.push(c);
                }
                None => runs.push((vec![c], None)),
            }
        }
        for (run, period) in runs {
            let (Some(period), Some(last)) = (period, run.last()) else {
                continue;
            };
            let next = period.after(last.date);
            if (today - next).num_days() > GRACE {
                continue;
            }
            let (name, url) = known(&last.descriptor, &last.merchant);
            subs.push(Sub {
                id: format!("mercury:{line}:{}", run[0].date),
                name,
                detail: last.descriptor.trim().to_string(),
                amount: Some(last.amount),
                currency: Some(last.currency.clone()),
                period,
                last_charged: Some(last.date),
                next: Some(next),
                paid_by: last.paid_by.clone(),
                source: "mercury",
                ends: None,
                manage_url: url.map(str::to_string),
                started: None,
            });
        }
    }
    subs
}

/// The next time day `day` of a month comes, on or after `today` (the last day of a shorter month).
pub fn next_monthly(day: u32, today: NaiveDate) -> NaiveDate {
    let on = |d: NaiveDate| {
        let first = d.with_day(1).unwrap_or(d);
        let last = first
            .checked_add_months(Months::new(1))
            .and_then(|n| n.checked_sub_days(Days::new(1)))
            .unwrap_or(first);
        first.with_day(day.min(last.day())).unwrap_or(last)
    };
    let this = on(today);
    if this >= today {
        this
    } else {
        on(today.checked_add_months(Months::new(1)).unwrap_or(today))
    }
}

/// The bank's runs plus the account plans: an account plan the bank pays (a run of the same name
/// renewing within four days of it, else a single charge of that name one period before its
/// renewal, give or take four days: a plan bought again) takes the bank's amount and last charge;
/// one the bank does not show is paid by [`PERSONAL_CARD`]. The bank's runs not matched stay.
pub fn merge(mut bank: Vec<Sub>, accounts: Vec<Sub>, charges: &[Charge]) -> Vec<Sub> {
    let mut out = Vec::new();
    for mut a in accounts {
        let matched = bank.iter().position(|b| {
            b.name
                .starts_with(a.name.split(' ').next().unwrap_or(&a.name))
                && match (a.next, b.next) {
                    (Some(x), Some(y)) => {
                        let gap = (x - y).num_days().rem_euclid(30);
                        gap <= 4 || gap >= 26
                    }
                    _ => true,
                }
        });
        match matched {
            Some(i) => {
                let b = bank.remove(i);
                a.amount = b.amount;
                a.currency = b.currency;
                a.last_charged = b.last_charged;
                a.paid_by = b.paid_by;
            }
            None => a.paid_by = PERSONAL_CARD.into(),
        }
        out.push(a);
    }
    // Plans with no run: each single charge pays one plan at most, the closest pairs first.
    let mut pairs: Vec<(i64, usize, usize)> = out
        .iter()
        .enumerate()
        .filter(|(_, a)| a.paid_by == PERSONAL_CARD)
        .flat_map(|(ai, a)| {
            near_charges(a, charges)
                .into_iter()
                .map(move |(ci, gap)| (gap, ai, ci))
        })
        .collect();
    pairs.sort();
    let (mut paid, mut used) = (Vec::new(), Vec::new());
    for (_, ai, ci) in pairs {
        if paid.contains(&ai) || used.contains(&ci) {
            continue;
        }
        let (a, c) = (&mut out[ai], &charges[ci]);
        a.amount = Some(c.amount);
        a.currency = Some(c.currency.clone());
        a.last_charged = Some(c.date);
        a.paid_by = c.paid_by.clone();
        paid.push(ai);
        used.push(ci);
    }
    out.extend(bank);
    out.sort_by_key(|s| (s.next.is_none(), s.next, s.name.clone()));
    out
}

/// The charges named like plan `a` (`ChatGPT Plus` for a `ChatGPT` plan) within four days of one
/// period before its renewal: (index, days off).
fn near_charges(a: &Sub, charges: &[Charge]) -> Vec<(usize, i64)> {
    let (Some(next), word) = (a.next, a.name.split(' ').next().unwrap_or(&a.name)) else {
        return Vec::new();
    };
    let Some(due) = next.checked_sub_months(Months::new(match a.period {
        Period::Monthly => 1,
        Period::Yearly => 12,
    })) else {
        return Vec::new();
    };
    charges
        .iter()
        .enumerate()
        .filter(|(_, c)| known(&c.descriptor, &c.merchant).0.starts_with(word))
        .map(|(i, c)| (i, (c.date - due).num_days().abs()))
        .filter(|(_, gap)| *gap <= 4)
        .collect()
}

/// The next renewal on or after `today` of a plan that `started` and renews each `period`.
pub fn next_from(started: NaiveDate, period: Period, today: NaiveDate) -> NaiveDate {
    match period {
        Period::Monthly => next_monthly(started.day(), today),
        Period::Yearly => {
            let mut d = started;
            while d < today {
                d = Period::Yearly.after(d);
            }
            d
        }
    }
}

/// Applies what the owner set by hand (`femmed subs set`): per id, `amount`, `currency`,
/// `paid_by` and `period` (`monthly` / `yearly`), each when present. What no source can tell (a
/// plan that costs nothing, a card the bank does not show, a yearly team plan). A period set on a
/// plan whose start is known moves its renewal to that period's next one after `today`.
pub fn apply_overrides(subs: &mut [Sub], overrides: &Value, today: NaiveDate) {
    for s in subs {
        let o = &overrides[s.id.as_str()];
        if let Some(a) = o["amount"].as_f64() {
            s.amount = Some(a);
        }
        if let Some(c) = o["currency"].as_str() {
            s.currency = Some(c.to_string());
        }
        if let Some(p) = o["paid_by"].as_str() {
            s.paid_by = p.to_string();
        }
        let period = match o["period"].as_str() {
            Some("yearly") => Some(Period::Yearly),
            Some("monthly") => Some(Period::Monthly),
            _ => None,
        };
        if let Some(p) = period {
            s.period = p;
            if let Some(started) = s.started {
                s.next = Some(next_from(started, p, today));
            }
        }
    }
}

fn day(d: Option<NaiveDate>) -> Value {
    d.map_or(Value::Null, |d| json!(d.to_string()))
}

/// The list the apps show (the contract in `docs/subscriptions.md`).
pub fn answer(subs: &[Sub], updated_at: i64, errors: &[String]) -> Value {
    let mut totals: BTreeMap<String, f64> = BTreeMap::new();
    for s in subs {
        if let (Some(a), Some(c)) = (s.amount, &s.currency) {
            let per_month = match s.period {
                Period::Monthly => a,
                Period::Yearly => a / 12.0,
            };
            *totals.entry(c.clone()).or_default() += per_month;
        }
    }
    let totals: BTreeMap<String, f64> = totals
        .into_iter()
        .map(|(c, t)| (c, (t * 100.0).round() / 100.0))
        .collect();
    json!({
        "subs": subs.iter().map(|s| json!({
            "id": s.id,
            "name": s.name,
            "detail": s.detail,
            "amount": s.amount,
            "currency": s.currency,
            "period": s.period.name(),
            "last_charged": day(s.last_charged),
            "next": day(s.next),
            "paid_by": s.paid_by,
            "source": s.source,
            "status": if s.ends.is_some() { "cancelling" } else { "active" },
            "ends": day(s.ends),
            "manage_url": s.manage_url,
        })).collect::<Vec<_>>(),
        "monthly_total": totals,
        "updated_at": updated_at,
        "errors": errors,
    })
}

fn price(s: &Value) -> String {
    match (s["amount"].as_f64(), s["currency"].as_str()) {
        (Some(a), Some(c)) => format!("{a:.2} {c}"),
        _ => "price unknown".into(),
    }
}

/// One line per subscription of an [`answer`]: what `femmed subs` prints and the monthly push says.
pub fn lines(answer: &Value) -> Vec<String> {
    answer["subs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| {
            let when = match (s["ends"].as_str(), s["next"].as_str()) {
                (Some(e), _) => format!("ends {e}"),
                (None, Some(n)) => format!("renews {n}"),
                _ => "renewal unknown".into(),
            };
            format!(
                "{} · {} {} · {} · {}",
                s["name"].as_str().unwrap_or("?"),
                price(s),
                s["period"].as_str().unwrap_or(""),
                when,
                s["paid_by"].as_str().unwrap_or("")
            )
        })
        .collect()
}

/// The monthly totals of an [`answer`] as text (`40.00 USD + 18.85 EUR a month`).
pub fn total_text(answer: &Value) -> String {
    let parts: Vec<String> = answer["monthly_total"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(c, t)| t.as_f64().map(|t| format!("{t:.2} {c}")))
        .collect();
    if parts.is_empty() {
        "nothing priced".into()
    } else {
        format!("{} a month", parts.join(" + "))
    }
}

/// AWS spend of an answer as lines: this month (with the forecast) and up to `past` months before.
pub fn aws_lines(answer: &Value, past: usize) -> Vec<String> {
    let aws = &answer["aws"];
    let Some(months) = aws["months"].as_array() else {
        return Vec::new();
    };
    let money = |v: &Value| format!("${:.2}", v.as_f64().unwrap_or(0.0));
    months
        .iter()
        .take(past + 1)
        .enumerate()
        .map(|(i, m)| {
            let forecast = match (i, aws["forecast"].as_f64()) {
                (0, Some(f)) => format!(" (forecast ${f:.2})"),
                _ => String::new(),
            };
            format!(
                "AWS {}: {} used{forecast} · paid {} after {} credits",
                m["month"].as_str().unwrap_or("?"),
                money(&m["usage"]),
                money(&m["paid"]),
                money(&m["credits"]),
            )
        })
        .collect()
}

/// What `femmed subs` prints from the daemon's file at `path`.
pub fn print(path: &std::path::Path) -> Result<String, String> {
    let file: Value = std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or("nothing read yet: the daemon reads the sources a minute after it starts")?;
    let a = &file["answer"];
    let mut out = lines(a);
    if out.is_empty() {
        out.push("No current subscriptions found.".into());
    }
    out.push(format!("Total: {}", total_text(a)));
    let aws = aws_lines(a, 11);
    if !aws.is_empty() {
        out.push(String::new());
        out.extend(aws);
    }
    for top in a["aws"]["top_services"].as_array().into_iter().flatten() {
        out.push(format!(
            "  {} ${:.2}",
            top["name"].as_str().unwrap_or("?"),
            top["usage"].as_f64().unwrap_or(0.0)
        ));
    }
    for e in a["errors"].as_array().into_iter().flatten() {
        out.push(format!("could not read {}", e.as_str().unwrap_or("?")));
    }
    if let Some(at) = a["updated_at"]
        .as_i64()
        .and_then(chrono::DateTime::from_timestamp_millis)
    {
        out.push(format!("read {}", at.format("%Y-%m-%d %H:%M UTC")));
    }
    Ok(out.join("\n"))
}

/// `femmed subs set`: what is known by hand about the subscription `which` names (its id, or a
/// word of its name or detail that only it has), kept in [`OVERRIDES`] beside the daemon's file
/// `answer_path`, and put into the last read at once (the next read applies it again).
pub fn set_override(
    answer_path: &std::path::Path,
    which: &str,
    fields: &Value,
) -> Result<String, String> {
    let dir = answer_path.parent().ok_or("no state dir")?;
    let mut file: Value = std::fs::read(answer_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or("nothing read yet: the daemon reads the sources a minute after it starts")?;
    let needle = which.to_lowercase();
    let subs = file["answer"]["subs"].as_array_mut().ok_or("no list")?;
    let hits: Vec<usize> = subs
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            s["id"] == which
                || ["name", "detail"].iter().any(|k| {
                    s[*k]
                        .as_str()
                        .is_some_and(|v| v.to_lowercase().contains(&needle))
                })
        })
        .map(|(i, _)| i)
        .collect();
    let i = match hits.as_slice() {
        [i] => *i,
        [] => return Err(format!("no subscription matches {which:?}")),
        _ => {
            let ids: Vec<&str> = hits
                .iter()
                .filter_map(|i| subs[*i]["id"].as_str())
                .collect();
            return Err(format!(
                "{which:?} matches several, give one id: {}",
                ids.join(", ")
            ));
        }
    };
    let id = subs[i]["id"].as_str().unwrap_or_default().to_string();
    for k in ["amount", "currency", "paid_by", "period"] {
        if !fields[k].is_null() {
            subs[i][k] = fields[k].clone();
        }
    }
    let entry = subs[i].clone();
    let path = dir.join(OVERRIDES);
    let mut all: Value = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| json!({}));
    for k in ["amount", "currency", "paid_by", "period"] {
        if !fields[k].is_null() {
            all[&id][k] = fields[k].clone();
        }
    }
    let write = |p: &std::path::Path, v: &Value| {
        crate::keys::write_private(p, v.to_string().as_bytes()).map_err(|e| e.to_string())
    };
    write(&path, &all)?;
    write(answer_path, &file)?;
    Ok(format!("{id}: {}", lines(&json!({"subs": [entry]}))[0]))
}

/// The renewals of an [`answer`] due a push on `today`: within [`REMIND_DAYS`] and not yet in `sent`
/// (keys `id@next`). Each comes as (key, title, message).
pub fn reminders(
    answer: &Value,
    today: NaiveDate,
    sent: &HashMap<String, bool>,
) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for s in answer["subs"].as_array().into_iter().flatten() {
        let Some(next) = s["next"].as_str() else {
            continue;
        };
        let Ok(d) = NaiveDate::parse_from_str(next, "%Y-%m-%d") else {
            continue;
        };
        let days = (d - today).num_days();
        if !(0..=REMIND_DAYS).contains(&days) || s["ends"].is_string() {
            continue;
        }
        let key = format!("{}@{next}", s["id"].as_str().unwrap_or(""));
        if sent.contains_key(&key) {
            continue;
        }
        let when = match days {
            0 => "today".to_string(),
            1 => "tomorrow".to_string(),
            n => format!("in {n} days"),
        };
        let name = s["name"].as_str().unwrap_or("A subscription");
        out.push((
            key,
            format!("{name} renews {when}"),
            format!("{} · {}", price(s), s["paid_by"].as_str().unwrap_or("")),
        ));
    }
    out
}

/// The month's summary, when `today` is the 1st and `last` (`YYYY-MM` of the last one sent) is not
/// this month: (this month, title, message).
pub fn monthly(
    answer: &Value,
    today: NaiveDate,
    last: Option<&str>,
) -> Option<(String, String, String)> {
    let month = today.format("%Y-%m").to_string();
    if today.day() != 1 || last == Some(month.as_str()) {
        return None;
    }
    let lines = lines(answer);
    let n = lines.len();
    let title = format!(
        "{n} subscription{} · {}",
        if n == 1 { "" } else { "s" },
        total_text(answer)
    );
    let mut body = if lines.is_empty() {
        vec!["No current subscriptions found.".to_string()]
    } else {
        lines
    };
    // On the 1st the newest month has just begun: last month is the one worth a line.
    body.extend(aws_lines(answer, 1).into_iter().skip(1));
    let body = body.join("\n");
    Some((month, title, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn c(date: &str, amount: f64, cur: &str, line: &str) -> Charge {
        Charge {
            date: d(date),
            amount,
            currency: cur.into(),
            descriptor: line.into(),
            merchant: "M".into(),
            paid_by: "Mercury ••6965".into(),
        }
    }

    #[test]
    fn monthly_runs_are_found_and_stopped_ones_left_out() {
        let charges = vec![
            // Running: last charge Nov 14, next Dec 14, today Dec 20 is within the grace.
            c("2026-10-14", 165.6, "TRY", "GOOGLE *Colab"),
            c("2026-11-14", 165.6, "TRY", "GOOGLE *Colab"),
            // Stopped: last Sep 15, next Oct 15 is two months overdue.
            c("2026-08-15", 25.0, "USD", "SUPABASE"),
            c("2026-09-15", 25.5, "USD", "SUPABASE"),
            // One charge only: not a subscription yet.
            c("2026-12-01", 10.0, "USD", "RUNPOD.IO"),
            // Top-ups days apart: no run.
            c("2026-08-05", 10.0, "USD", "CEREBRAS"),
            c("2026-08-06", 10.0, "USD", "CEREBRAS"),
        ];
        let subs = detect(&charges, d("2026-12-20"));
        assert_eq!(subs.len(), 1, "{subs:?}");
        assert_eq!(subs[0].name, "Google Colab");
        assert_eq!(subs[0].next, Some(d("2026-12-14")));
        assert_eq!(subs[0].period, Period::Monthly);
        assert_eq!(subs[0].amount, Some(165.6));
    }

    #[test]
    fn one_card_line_holds_one_run_per_renewal_day() {
        let line = "ANTHROPIC* CLAUDE SUB";
        let charges = vec![
            c("2026-10-06", 20.0, "USD", line),
            c("2026-10-09", 20.0, "USD", line),
            c("2026-11-06", 20.0, "USD", line),
            c("2026-11-09", 20.0, "USD", line),
            c("2026-12-06", 20.0, "USD", line),
            c("2026-12-09", 20.0, "USD", line),
        ];
        let subs = detect(&charges, d("2026-12-20"));
        let nexts: Vec<_> = subs.iter().map(|s| s.next.unwrap().to_string()).collect();
        assert_eq!(nexts, ["2027-01-06", "2027-01-09"]);
        assert_ne!(subs[0].id, subs[1].id);
    }

    #[test]
    fn a_price_change_keeps_the_run_and_another_currency_does_not() {
        let charges = vec![
            c("2026-09-06", 19.69, "EUR", "Hetzner Online GmbH"),
            c("2026-10-06", 22.98, "EUR", "Hetzner Online GmbH"),
            c("2026-11-06", 22.98, "USD", "Hetzner Online GmbH"),
        ];
        let subs = detect(&charges, d("2026-11-10"));
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].last_charged, Some(d("2026-10-06")));
    }

    #[test]
    fn yearly_runs_renew_a_year_later() {
        let charges = vec![
            c("2025-12-01", 99.0, "USD", "SOMEAPP YEARLY"),
            c("2026-12-01", 99.0, "USD", "SOMEAPP YEARLY"),
        ];
        let subs = detect(&charges, d("2026-12-20"));
        assert_eq!(subs[0].period, Period::Yearly);
        assert_eq!(subs[0].next, Some(d("2027-12-01")));
        let a = answer(&subs, 0, &[]);
        assert_eq!(a["monthly_total"]["USD"], json!(8.25));
    }

    #[test]
    fn next_monthly_takes_the_day_this_month_or_the_next() {
        assert_eq!(next_monthly(7, d("2026-12-20")), d("2027-01-07"));
        assert_eq!(next_monthly(20, d("2026-12-20")), d("2026-12-20"));
        assert_eq!(next_monthly(31, d("2027-02-10")), d("2027-02-28"));
    }

    fn account(name: &str, next: &str, source: &'static str) -> Sub {
        Sub {
            id: format!("{source}:x"),
            name: name.into(),
            detail: "someone".into(),
            amount: None,
            currency: None,
            period: Period::Monthly,
            last_charged: None,
            next: Some(d(next)),
            paid_by: String::new(),
            source,
            ends: None,
            manage_url: None,
            started: None,
        }
    }

    #[test]
    fn an_account_the_bank_pays_takes_its_price_else_the_personal_card() {
        let charges = [
            c("2026-11-17", 18.85, "EUR", "OPENAI *CHATGPT SUBSCR"),
            c("2026-12-17", 18.85, "EUR", "OPENAI *CHATGPT SUBSCR"),
            // Bought again today: one charge, no run yet.
            c("2026-12-20", 20.0, "USD", "OPENAI* CHATGPT SUBSCR"),
        ];
        let bank = detect(&charges[..2], d("2026-12-20"));
        let subs = merge(
            bank,
            vec![
                account("ChatGPT Plus", "2027-01-17", "chatgpt"),
                account("Claude Team (Exposure AI)", "2027-01-07", "claude"),
                account("ChatGPT Plus", "2027-01-20", "chatgpt"),
            ],
            &charges,
        );
        assert_eq!(subs.len(), 3);
        // Today's single charge is 0 days off the Jan 20 plan and 3 off the Jan 17 one, whose run
        // pays it already; a second plan renewing on the 17th would not take it again.
        let again = subs
            .iter()
            .find(|s| s.next == Some(d("2027-01-20")))
            .unwrap();
        assert_eq!(
            (again.paid_by.as_str(), again.amount, again.last_charged),
            ("Mercury ••6965", Some(20.0), Some(d("2026-12-20")))
        );
        let claude = subs.iter().find(|s| s.source == "claude").unwrap();
        assert_eq!(claude.paid_by, PERSONAL_CARD);
        let gpt = subs
            .iter()
            .find(|s| s.next == Some(d("2027-01-17")))
            .unwrap();
        assert_eq!(
            (gpt.paid_by.as_str(), gpt.amount),
            ("Mercury ••6965", Some(18.85))
        );
        // Sorted by the next renewal.
        assert_eq!(subs[0].source, "claude");
    }

    #[test]
    fn one_charge_pays_one_plan_the_closest() {
        let charges = [c("2026-12-20", 20.0, "USD", "OPENAI* CHATGPT SUBSCR")];
        let subs = merge(
            Vec::new(),
            vec![
                account("ChatGPT Plus", "2027-01-17", "chatgpt"),
                account("ChatGPT Plus", "2027-01-20", "chatgpt"),
            ],
            &charges,
        );
        assert_eq!(
            subs[0].paid_by, PERSONAL_CARD,
            "Jan 17 is 3 days off and loses it"
        );
        assert_eq!(subs[1].paid_by, "Mercury ••6965");
    }

    #[test]
    fn overrides_set_the_price_and_the_payer_by_id() {
        let mut subs = vec![account("Claude Team (Exposure AI)", "2027-01-07", "claude")];
        subs[0].started = Some(d("2026-10-07"));
        apply_overrides(
            &mut subs,
            &json!({"claude:x": {"amount": 0.0, "currency": "USD", "paid_by": "Mercury ••6965",
                "period": "yearly"}}),
            d("2026-12-20"),
        );
        assert_eq!(subs[0].period, Period::Yearly);
        assert_eq!(subs[0].next, Some(d("2027-10-07")));
        // A year on, the next anniversary.
        apply_overrides(
            &mut subs,
            &json!({"claude:x": {"period": "yearly"}}),
            d("2027-10-08"),
        );
        assert_eq!(subs[0].next, Some(d("2028-10-07")));
        assert_eq!(subs[0].amount, Some(0.0));
        assert_eq!(subs[0].currency.as_deref(), Some("USD"));
        assert_eq!(subs[0].paid_by, "Mercury ••6965");
        apply_overrides(
            &mut subs,
            &json!({"other": {"amount": 5.0}}),
            d("2026-12-20"),
        );
        assert_eq!(subs[0].amount, Some(0.0));
    }

    #[test]
    fn set_override_finds_one_by_a_word_and_keeps_it_for_the_next_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("subscriptions.json");
        let mut a = account("ChatGPT Plus", "2027-01-17", "chatgpt");
        a.id = "chatgpt:varro@x".into();
        a.detail = "varro@x".into();
        let mut b = account("ChatGPT Plus", "2027-01-20", "chatgpt");
        b.id = "chatgpt:onur@x".into();
        b.detail = "onur@x".into();
        let file = json!({"answer": answer(&[a, b], 0, &[])});
        std::fs::write(&path, file.to_string()).unwrap();
        let set = json!({"amount": 20.0, "currency": "USD", "paid_by": "Mercury ••6965"});
        assert!(set_override(&path, "chatgpt", &set)
            .unwrap_err()
            .contains("several"));
        assert!(set_override(&path, "nobody", &set).is_err());
        let line = set_override(&path, "varro", &set).unwrap();
        assert!(
            line.contains("20.00 USD") && line.contains("Mercury ••6965"),
            "{line}"
        );
        let kept: Value =
            serde_json::from_slice(&std::fs::read(dir.path().join(OVERRIDES)).unwrap()).unwrap();
        assert_eq!(kept["chatgpt:varro@x"]["paid_by"], "Mercury ••6965");
        let now: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(now["answer"]["subs"][0]["amount"], json!(20.0));
        assert!(now["answer"]["subs"][1]["amount"].is_null());
    }

    #[test]
    fn reminders_come_once_per_renewal_within_three_days() {
        let mut s = account("Claude", "2026-12-22", "claude");
        s.amount = Some(20.0);
        s.currency = Some("USD".into());
        let far = account("Later", "2027-01-30", "chatgpt");
        let a = answer(&[s, far], 0, &[]);
        let today = d("2026-12-20");
        let due = reminders(&a, today, &HashMap::new());
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].1, "Claude renews in 2 days");
        assert_eq!(due[0].2, "20.00 USD · ");
        let sent = HashMap::from([(due[0].0.clone(), true)]);
        assert!(reminders(&a, today, &sent).is_empty());
    }

    #[test]
    fn the_monthly_summary_goes_on_the_first_once() {
        let mut s = account("Claude", "2027-01-07", "claude");
        s.amount = Some(20.0);
        s.currency = Some("USD".into());
        s.paid_by = PERSONAL_CARD.into();
        let a = answer(&[s], 0, &[]);
        assert!(monthly(&a, d("2026-12-20"), None).is_none());
        let (month, title, body) = monthly(&a, d("2027-01-01"), Some("2026-12")).unwrap();
        assert_eq!(month, "2027-01");
        assert_eq!(title, "1 subscription · 20.00 USD a month");
        assert_eq!(
            body,
            "Claude · 20.00 USD monthly · renews 2027-01-07 · Cem's personal card"
        );
        assert!(monthly(&a, d("2027-01-01"), Some("2027-01")).is_none());
    }
}
