//! `/api/subscriptions`: the subscriptions that run now (`crate::subs`), read from the bank
//! (Mercury, the vault's `MERCURY_API_KEY`, read-only), the box's ChatGPT accounts (Codex's) and its
//! Claude plan. Read every [`EVERY`] in the background and kept in `<state>/subscriptions.json`
//! with the pushes already sent: a renewal three days ahead, and the list on the 1st of the month.
//! Only reads: nothing here changes a plan or moves money.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::response::Response;
use chrono::{NaiveDate, Utc};
use serde_json::{json, Value};

use super::util::lock;
use super::{err, ok, App};
use crate::subs::{self, Charge, Period, Sub};

/// How often the sources are read.
const EVERY: Duration = Duration::from_secs(6 * 3600);
/// How far back the bank is read: a yearly plan needs its last two charges.
const BANK_DAYS: u64 = 400;
const FILE: &str = "subscriptions.json";
const MERCURY: &str = "https://api.mercury.com/api/v1";

/// One read at a time: the loop and a refresh button pressed together read once each, in turn.
static READING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent("femme")
        .build()
        .unwrap_or_default()
}

/// `GET /api/subscriptions`: the last read, or a read now when there is none.
pub(super) async fn list(app: &Arc<App>) -> Response {
    match saved(app)["answer"].clone() {
        Value::Null => refresh(app).await,
        a => ok(a),
    }
}

/// How long a refresh is waited for: the apps' call through `BoardApi` gives up at 10 s.
const REFRESH_WAIT: Duration = Duration::from_secs(8);

/// `POST /api/subscriptions/refresh`: reads every source now. A read slower than [`REFRESH_WAIT`]
/// goes on in the background and the last read is answered meanwhile (a read takes ~5 s).
pub(super) async fn refresh(app: &Arc<App>) -> Response {
    let reading = tokio::spawn({
        let app = app.clone();
        async move { read(&app).await }
    });
    match tokio::time::timeout(REFRESH_WAIT, reading).await {
        Ok(Ok(Ok(a))) => ok(a),
        Ok(Ok(Err(e))) => err(500, &e),
        Ok(Err(e)) => err(500, &e.to_string()),
        Err(_) => match saved(app)["answer"].clone() {
            Value::Null => err(504, "still reading: try again in a minute"),
            a => ok(a),
        },
    }
}

/// Reads the sources every [`EVERY`] and sends the pushes that are due, until the router is dropped.
pub(super) fn spawn(app: &Arc<App>) {
    let weak = Arc::downgrade(app);
    tokio::spawn(async move {
        loop {
            // held for the read only: the app holds the daemon, which must be able to go
            let Some(app) = weak.upgrade() else { return };
            match read(&app).await {
                Ok(_) => notify(&app),
                Err(e) => tracing::warn!("subscriptions: {e}"),
            }
            drop(app);
            tokio::time::sleep(EVERY).await;
        }
    });
}

fn saved(app: &App) -> Value {
    std::fs::read(app.cfg().state_path(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null)
}

/// What the owner set by hand (`femmed subs set`), by subscription id.
fn overrides(app: &App) -> Value {
    std::fs::read(app.cfg().state_path(subs::OVERRIDES))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null)
}

fn save(app: &App, v: &Value) -> Result<(), String> {
    let path = app.cfg().state_path(FILE);
    crate::keys::write_private(&path, v.to_string().as_bytes()).map_err(|e| e.to_string())
}

/// Reads every source, keeps the answer and answers it. A source that fails is named in `errors`
/// and the others still count.
async fn read(app: &Arc<App>) -> Result<Value, String> {
    let _one = READING.lock().await;
    let today = Utc::now().date_naive();
    let http = client();
    let mut errors = Vec::new();
    let charges = match mercury(app, &http, today).await {
        Ok(charges) => charges,
        Err(e) => {
            errors.push(format!("mercury: {e}"));
            Vec::new()
        }
    };
    let bank = subs::detect(&charges, today);
    let mut accounts = Vec::new();
    accounts.extend(chatgpt(app, &http, today, &mut errors).await);
    match claude(app, &http, today).await {
        Ok(s) => accounts.extend(s),
        Err(e) => errors.push(format!("claude: {e}")),
    }
    let mut list = subs::merge(bank, accounts, &charges);
    subs::apply_overrides(&mut list, &overrides(app), today);
    let cfg = app.cfg().clone();
    let aws = match tokio::task::spawn_blocking(move || aws(&cfg, today)).await {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => {
            errors.push(format!("aws: {e}"));
            Value::Null
        }
        Err(e) => {
            errors.push(format!("aws: {e}"));
            Value::Null
        }
    };
    let mut answer = subs::answer(&list, Utc::now().timestamp_millis(), &errors);
    answer["aws"] = aws;
    let mut file = saved(app);
    if !file.is_object() {
        file = json!({});
    }
    file["answer"] = answer.clone();
    save(app, &file)?;
    Ok(answer)
}

/// The pushes due now: renewals within three days, and the month's list on the 1st. Each is
/// noted in the file so it goes once.
fn notify(app: &App) {
    let topic = app.cfg().ntfy_topic.clone();
    let mut file = saved(app);
    let answer = file["answer"].clone();
    if answer.is_null() || topic.is_empty() {
        return;
    }
    let notifier = crate::notify::Notifier::new(Some(topic));
    let today = Utc::now().date_naive();
    let sent: HashMap<String, bool> =
        serde_json::from_value(file["reminded"].clone()).unwrap_or_default();
    let due = subs::reminders(&answer, today, &sent);
    let monthly = subs::monthly(&answer, today, file["monthly"].as_str());
    if due.is_empty() && monthly.is_none() {
        return;
    }
    // Old renewals drop out so the file stays small.
    let mut kept: serde_json::Map<String, Value> = sent
        .into_keys()
        .filter(|k| {
            k.rsplit('@')
                .next()
                .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
                .is_some_and(|d| d >= today)
        })
        .map(|k| (k, json!(true)))
        .collect();
    for (key, title, message) in due {
        notifier.push(title, message, 3);
        kept.insert(key, json!(true));
    }
    file["reminded"] = Value::Object(kept);
    if let Some((month, title, body)) = monthly {
        notifier.push(title, body, 3);
        file["monthly"] = json!(month);
    }
    if let Err(e) = save(app, &file) {
        tracing::warn!("subscriptions: {e}");
    }
}

/// The bank's card charges of the last [`BANK_DAYS`], in the merchant's own currency.
async fn mercury(
    app: &App,
    http: &reqwest::Client,
    today: NaiveDate,
) -> Result<Vec<Charge>, String> {
    let key = crate::keys::get(&app.cfg().state_dir, "MERCURY_API_KEY")
        .map_err(|e| e.to_string())?
        .ok_or("no MERCURY_API_KEY in the key vault")?;
    let start = today
        .checked_sub_days(chrono::Days::new(BANK_DAYS))
        .unwrap_or(today);
    let cards = mercury_cards(http, &key).await?;
    let mut all = Vec::new();
    const PAGE: usize = 500;
    loop {
        let r = http
            .get(format!(
                "{MERCURY}/transactions?start={start}&limit={PAGE}&offset={}",
                all.len()
            ))
            .bearer_auth(&key)
            .send()
            .await
            .map_err(|e| e.without_url().to_string())?;
        if !r.status().is_success() {
            return Err(format!("HTTP {}", r.status().as_u16()));
        }
        let v: Value = r.json().await.map_err(|e| e.without_url().to_string())?;
        let page = v["transactions"].as_array().cloned().unwrap_or_default();
        let n = page.len();
        all.extend(page);
        if n < PAGE {
            break;
        }
    }
    Ok(all.iter().filter_map(|t| charge(t, &cards)).collect())
}

/// Every card of every Mercury account, card id -> its last four digits.
async fn mercury_cards(
    http: &reqwest::Client,
    key: &str,
) -> Result<HashMap<String, String>, String> {
    let get = |url: String| async move {
        let r = http
            .get(url)
            .bearer_auth(key)
            .send()
            .await
            .map_err(|e| e.without_url().to_string())?;
        if !r.status().is_success() {
            return Err(format!("HTTP {}", r.status().as_u16()));
        }
        r.json::<Value>()
            .await
            .map_err(|e| e.without_url().to_string())
    };
    let accounts = get(format!("{MERCURY}/accounts")).await?;
    let mut cards = HashMap::new();
    for a in accounts["accounts"].as_array().into_iter().flatten() {
        let Some(id) = a["id"].as_str() else { continue };
        // Mercury's ids are UUIDs: nothing in them needs escaping.
        let list = get(format!("{MERCURY}/account/{id}/cards")).await?;
        for c in list["cards"].as_array().into_iter().flatten() {
            if let (Some(id), Some(last)) = (c["cardId"].as_str(), c["lastFourDigits"].as_str()) {
                cards.insert(id.to_string(), last.to_string());
            }
        }
    }
    Ok(cards)
}

/// A card payment, sent or pending (a plan bought today), as a [`Charge`], paid by the card
/// `cards` names; anything else (transfers, fees, refunds, failed) is `None`.
fn charge(t: &Value, cards: &HashMap<String, String>) -> Option<Charge> {
    if t["kind"] != "debitCardTransaction" || !(t["status"] == "sent" || t["status"] == "pending") {
        return None;
    }
    let usd = t["amount"].as_f64().filter(|a| *a < 0.0)?;
    let when = t["postedAt"].as_str().or(t["createdAt"].as_str())?;
    let date = NaiveDate::parse_from_str(when.get(..10)?, "%Y-%m-%d").ok()?;
    let m = &t["merchant"];
    let (amount, currency) = match (m["amount"].as_f64(), m["currency"].as_str()) {
        // The merchant's amount is in cents of its own currency.
        (Some(a), Some(c)) => (a.abs() / 100.0, c.to_string()),
        _ => (usd.abs(), "USD".to_string()),
    };
    let merchant = t["counterpartyName"].as_str().unwrap_or("").to_string();
    let descriptor = t["bankDescription"]
        .as_str()
        .filter(|d| !d.trim().is_empty())
        .unwrap_or(&merchant)
        .to_string();
    let paid_by = match t["cardId"].as_str().and_then(|id| cards.get(id)) {
        Some(last) => format!("Mercury ••{last}"),
        None => "Mercury".to_string(),
    };
    Some(Charge {
        date,
        amount,
        currency,
        descriptor,
        merchant,
        paid_by,
    })
}

/// Months of AWS spend shown: this one and the eleven before.
const AWS_MONTHS: u32 = 12;

/// Runs `aws ce <args>` (the box's role reads Cost Explorer) and answers its JSON.
fn ce(cfg: &crate::config::Config, args: &[&str]) -> Result<Value, String> {
    let out = super::util::tool(cfg, "aws")
        .arg("ce")
        .args(args)
        .args(["--output", "json"])
        .output()
        .map_err(|e| format!("could not run aws: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(why
            .lines()
            .last()
            .unwrap_or("aws ce failed")
            .trim()
            .to_string());
    }
    serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
}

/// AWS spend (Cost Explorer; each read costs AWS $0.01, three per read here): usage and credits per
/// month for [`AWS_MONTHS`], this month's forecast, and this month's five biggest services.
fn aws(cfg: &crate::config::Config, today: NaiveDate) -> Result<Value, String> {
    use chrono::Datelike;
    let first = today.with_day(1).unwrap_or(today);
    let from = first
        .checked_sub_months(chrono::Months::new(AWS_MONTHS - 1))
        .unwrap_or(first);
    let next_month = first
        .checked_add_months(chrono::Months::new(1))
        .unwrap_or(first);
    let tomorrow = today.succ_opt().unwrap_or(today);
    let period = |a: NaiveDate, b: NaiveDate| format!("Start={a},End={b}");
    let months = ce(
        cfg,
        &[
            "get-cost-and-usage",
            "--time-period",
            &period(from, tomorrow),
            "--granularity",
            "MONTHLY",
            "--metrics",
            "UnblendedCost",
            "--group-by",
            "Type=DIMENSION,Key=RECORD_TYPE",
        ],
    )?;
    let services = ce(
        cfg,
        &[
            "get-cost-and-usage",
            "--time-period",
            &period(first, tomorrow),
            "--granularity",
            "MONTHLY",
            "--metrics",
            "UnblendedCost",
            "--group-by",
            "Type=DIMENSION,Key=SERVICE",
            "--filter",
            r#"{"Dimensions":{"Key":"RECORD_TYPE","Values":["Usage"]}}"#,
        ],
    )?;
    // A forecast needs a day left in the month; on the last day there is none.
    let forecast = (tomorrow < next_month)
        .then(|| {
            ce(
                cfg,
                &[
                    "get-cost-forecast",
                    "--time-period",
                    &period(tomorrow, next_month),
                    "--granularity",
                    "MONTHLY",
                    "--metric",
                    "UNBLENDED_COST",
                    "--filter",
                    r#"{"Dimensions":{"Key":"RECORD_TYPE","Values":["Usage"]}}"#,
                ],
            )
        })
        .transpose()
        .unwrap_or(None);
    Ok(aws_answer(&months, &services, forecast.as_ref()))
}

fn amount(v: &Value) -> f64 {
    let a = v["Amount"].as_str().and_then(|s| s.parse::<f64>().ok());
    (a.unwrap_or(0.0) * 100.0).round() / 100.0
}

/// The `aws` part of the answer from Cost Explorer's three replies: `{currency, months: [{month,
/// usage, credits, paid, estimated}] (newest first), forecast, top_services: [{name, usage}]}`.
/// `forecast` is the whole month's usage as AWS expects it.
fn aws_answer(months: &Value, services: &Value, forecast: Option<&Value>) -> Value {
    let mut list: Vec<Value> = months["ResultsByTime"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            let mut by = HashMap::new();
            for g in r["Groups"].as_array().into_iter().flatten() {
                let kind = g["Keys"][0].as_str().unwrap_or("").to_string();
                *by.entry(kind).or_insert(0.0) += amount(&g["Metrics"]["UnblendedCost"]);
            }
            let usage = by.get("Usage").copied().unwrap_or(0.0);
            let credits = -by.get("Credit").copied().unwrap_or(0.0);
            let total: f64 = by.values().sum();
            json!({
                "month": r["TimePeriod"]["Start"].as_str().and_then(|s| s.get(..7)),
                "usage": usage,
                "credits": credits,
                // `+ 0.0` turns a -0.0 (credits that cancel the usage) into 0.
                "paid": (total * 100.0).round() / 100.0 + 0.0,
                "estimated": r["Estimated"].as_bool().unwrap_or(false),
            })
        })
        .collect();
    // The months before the account spent anything say nothing.
    while list.len() > 1 && list[0]["usage"].as_f64() == Some(0.0) {
        list.remove(0);
    }
    list.reverse();
    let mut top: Vec<(String, f64)> = services["ResultsByTime"][0]["Groups"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|g| {
            (
                g["Keys"][0].as_str().unwrap_or("").to_string(),
                amount(&g["Metrics"]["UnblendedCost"]),
            )
        })
        .filter(|(_, a)| *a >= 0.01)
        .collect();
    top.sort_by(|a, b| b.1.total_cmp(&a.1));
    top.truncate(5);
    // Cost Explorer's total already holds the month so far (2026-12-20: 6473 spent + ~170 a day
    // for the 12 days left came back as 8491 for the month).
    let forecast = forecast.map(|f| amount(&f["Total"]));
    json!({
        "currency": "USD",
        "months": list,
        "forecast": forecast,
        "top_services": top.into_iter().map(|(name, usage)| json!({"name": name, "usage": usage})).collect::<Vec<_>>(),
    })
}

fn date_of(v: &Value) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(v.as_str()?.get(..10)?, "%Y-%m-%d").ok()
}

/// The plan of one Codex account, `None` when it has ended.
async fn chatgpt_one(
    app: &App,
    http: &reqwest::Client,
    n: u32,
    today: NaiveDate,
) -> Result<Option<Sub>, String> {
    let t = app.codex_accounts.tokens(n)?;
    let r = http
        // The account id is a UUID: nothing in it needs escaping.
        .get(format!(
            "https://chatgpt.com/backend-api/subscriptions?account_id={}",
            t.account_id
        ))
        .bearer_auth(&t.access_token)
        .header("chatgpt-account-id", &t.account_id)
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?;
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status().as_u16()));
    }
    let v: Value = r.json().await.map_err(|e| e.without_url().to_string())?;
    Ok(chatgpt_sub(&v, t.email.as_deref().unwrap_or(""), today))
}

/// The ChatGPT plan of each of the box's Codex accounts that still runs (renewing, or cancelled
/// but not yet over); an account that cannot be read is named in `errors` and the others go on.
async fn chatgpt(
    app: &App,
    http: &reqwest::Client,
    today: NaiveDate,
    errors: &mut Vec<String>,
) -> Vec<Sub> {
    let mut out = Vec::new();
    for a in app.codex_accounts.view()["accounts"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let Some(n) = a["number"].as_u64().and_then(|n| u32::try_from(n).ok()) else {
            continue;
        };
        match chatgpt_one(app, http, n, today).await {
            Ok(s) => out.extend(s),
            Err(e) => errors.push(format!("chatgpt account {n}: {e}")),
        }
    }
    out
}

/// One account's answer as a [`Sub`], `None` when its plan has ended.
fn chatgpt_sub(v: &Value, email: &str, today: NaiveDate) -> Option<Sub> {
    let e = &v["entitlement"];
    let expires = date_of(&e["expires_at"]);
    let active = e["has_active_subscription"].as_bool().unwrap_or(false);
    if !active && expires.is_none_or(|d| d < today) {
        return None;
    }
    let renews = date_of(&e["renews_at"]);
    let ending = renews.is_none() && v["will_renew"] == false;
    let plan = e["subscription_plan"].as_str().unwrap_or("");
    let name = if plan.contains("pro") {
        "ChatGPT Pro"
    } else if plan.contains("plus") {
        "ChatGPT Plus"
    } else {
        "ChatGPT"
    };
    let period = match e["billing_period"].as_str() {
        Some("yearly" | "annual") => Period::Yearly,
        _ => Period::Monthly,
    };
    Some(Sub {
        id: format!("chatgpt:{email}"),
        name: name.into(),
        detail: email.into(),
        amount: None,
        currency: e["billing_currency"].as_str().map(str::to_string),
        period,
        last_charged: None,
        next: renews.or(expires),
        paid_by: String::new(),
        source: "chatgpt",
        ends: if ending { expires } else { None },
        manage_url: Some("https://chatgpt.com/#settings/Billing".into()),
        started: None,
    })
}

/// The Claude plan of the account Claude Code runs on (its organization's, for a team), with the
/// number of the box's accounts in that organization as seats.
async fn claude(app: &App, http: &reqwest::Client, today: NaiveDate) -> Result<Vec<Sub>, String> {
    let path = app.cfg().home.join(".claude/.credentials.json");
    let creds: Value = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or("Claude Code is not signed in on the box")?;
    let token = creds["claudeAiOauth"]["accessToken"]
        .as_str()
        .ok_or("no Claude sign-in")?;
    let r = http
        .get("https://api.anthropic.com/api/oauth/profile")
        .bearer_auth(token)
        .header("anthropic-beta", "oauth-2025-04-20")
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?;
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status().as_u16()));
    }
    let v: Value = r.json().await.map_err(|e| e.without_url().to_string())?;
    let seats = {
        let accounts = lock(&app.accounts);
        let org = v["organization"]["name"].as_str().unwrap_or("");
        accounts["cswap"]["accounts"].as_array().map_or(0, |l| {
            l.iter().filter(|a| a["organizationName"] == org).count()
        })
    };
    Ok(claude_sub(&v, seats, today).into_iter().collect())
}

/// The profile's plan as a [`Sub`], `None` unless its subscription is active.
fn claude_sub(v: &Value, seats: usize, today: NaiveDate) -> Option<Sub> {
    let org = &v["organization"];
    if org["subscription_status"] != "active" {
        return None;
    }
    let started = date_of(&org["subscription_created_at"])?;
    let tier = org["rate_limit_tier"].as_str().unwrap_or("");
    let plan = if org["organization_type"] == "claude_team" {
        format!("Claude Team ({})", org["name"].as_str().unwrap_or("team"))
    } else if tier.contains("max_20x") {
        "Claude Max 20x".into()
    } else if tier.contains("max") {
        "Claude Max 5x".into()
    } else {
        "Claude Pro".into()
    };
    let detail = match seats {
        0 => v["account"]["email"].as_str().unwrap_or("").to_string(),
        1 => "1 seat".into(),
        n => format!("{n} seats"),
    };
    use chrono::Datelike;
    Some(Sub {
        id: format!("claude:{}", org["name"].as_str().unwrap_or("")),
        name: plan,
        detail,
        amount: None,
        currency: None,
        period: Period::Monthly,
        last_charged: None,
        next: Some(subs::next_monthly(started.day(), today)),
        paid_by: String::new(),
        source: "claude",
        ends: None,
        manage_url: Some("https://claude.ai/settings/billing".into()),
        started: Some(started),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn only_sent_card_payments_are_charges_in_the_merchants_currency() {
        let card = json!({"kind": "debitCardTransaction", "status": "sent", "amount": -21.43,
            "postedAt": "2026-10-02T10:00:00Z", "counterpartyName": "OpenAI",
            "bankDescription": "OPENAI *CHATGPT SUBSCR", "cardId": "card-1",
            "merchant": {"amount": -1885, "currency": "EUR"}});
        let cards = HashMap::from([("card-1".to_string(), "6965".to_string())]);
        let c = charge(&card, &cards).unwrap();
        assert_eq!(c.paid_by, "Mercury ••6965");
        assert_eq!((c.amount, c.currency.as_str()), (18.85, "EUR"));
        assert_eq!(c.date, d("2026-10-02"));
        assert_eq!(c.descriptor, "OPENAI *CHATGPT SUBSCR");
        let mut pending = card.clone();
        pending["status"] = json!("pending");
        pending["postedAt"] = Value::Null;
        pending["createdAt"] = json!("2026-12-20T09:00:00Z");
        assert_eq!(charge(&pending, &cards).unwrap().date, d("2026-12-20"));
        let mut failed = card.clone();
        failed["status"] = json!("failed");
        assert!(charge(&failed, &cards).is_none());
        let mut wire = card.clone();
        wire["kind"] = json!("outgoingPayment");
        assert!(charge(&wire, &cards).is_none());
        let mut refund = card;
        refund["amount"] = json!(5.0);
        assert!(charge(&refund, &cards).is_none());
    }

    #[test]
    fn an_ended_chatgpt_plan_is_left_out_and_a_cancelled_one_ends() {
        let today = d("2026-12-20");
        let ended = json!({"will_renew": false, "entitlement": {"has_active_subscription": false,
            "subscription_plan": "chatgptplusplan", "expires_at": "2026-12-19T13:46:54+00:00",
            "renews_at": null}});
        assert!(chatgpt_sub(&ended, "a@x", today).is_none());
        let renewing = json!({"will_renew": true, "entitlement": {"has_active_subscription": true,
            "subscription_plan": "chatgptplusplan", "expires_at": "2027-01-17T21:25:31+00:00",
            "renews_at": "2027-01-17T15:25:31+00:00", "billing_period": "monthly",
            "billing_currency": "USD"}});
        let s = chatgpt_sub(&renewing, "b@x", today).unwrap();
        assert_eq!(
            (s.name.as_str(), s.next, s.ends),
            ("ChatGPT Plus", Some(d("2027-01-17")), None)
        );
        let cancelling = json!({"will_renew": false, "entitlement": {"has_active_subscription": true,
            "subscription_plan": "chatgptplusplan", "expires_at": "2027-01-05T00:00:00+00:00",
            "renews_at": null}});
        assert_eq!(
            chatgpt_sub(&cancelling, "c@x", today).unwrap().ends,
            Some(d("2027-01-05"))
        );
    }

    #[test]
    fn aws_spend_per_month_newest_first_with_the_top_services() {
        let months = json!({"ResultsByTime": [
            {"TimePeriod": {"Start": "2026-10-01"}, "Estimated": false, "Groups": []},
            {"TimePeriod": {"Start": "2026-11-01"}, "Estimated": false, "Groups": [
                {"Keys": ["Credit"], "Metrics": {"UnblendedCost": {"Amount": "-4934.07"}}},
                {"Keys": ["Usage"], "Metrics": {"UnblendedCost": {"Amount": "4934.07"}}}]},
            {"TimePeriod": {"Start": "2026-12-01"}, "Estimated": true, "Groups": [
                {"Keys": ["Credit"], "Metrics": {"UnblendedCost": {"Amount": "-6000"}}},
                {"Keys": ["Usage"], "Metrics": {"UnblendedCost": {"Amount": "6473.07"}}}]}]});
        let services = json!({"ResultsByTime": [{"Groups": [
            {"Keys": ["Amazon S3"], "Metrics": {"UnblendedCost": {"Amount": "12.5"}}},
            {"Keys": ["Amazon Elastic Compute Cloud - Compute"], "Metrics": {"UnblendedCost": {"Amount": "5000"}}},
            {"Keys": ["Tax"], "Metrics": {"UnblendedCost": {"Amount": "0"}}}]}]});
        let forecast = json!({"Total": {"Amount": "8491.36"}});
        let a = aws_answer(&months, &services, Some(&forecast));
        assert_eq!(a["months"][0]["month"], "2026-12");
        assert_eq!(a["months"][0]["usage"], json!(6473.07));
        assert_eq!(a["months"][0]["credits"], json!(6000.0));
        assert_eq!(a["months"][0]["paid"], json!(473.07));
        assert_eq!(a["months"][0]["estimated"], true);
        assert_eq!(a["months"][1]["paid"], json!(0.0));
        assert_eq!(
            a["months"].as_array().unwrap().len(),
            2,
            "the empty month before is left out"
        );
        assert!(a["months"][1]["paid"].as_f64().unwrap().is_sign_positive());
        assert_eq!(a["forecast"], json!(8491.36));
        let top: Vec<_> = a["top_services"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].clone())
            .collect();
        assert_eq!(
            top,
            [
                json!("Amazon Elastic Compute Cloud - Compute"),
                json!("Amazon S3")
            ]
        );
    }

    #[test]
    fn a_claude_team_renews_on_its_start_day_with_its_seats() {
        let v = json!({"account": {"email": "a@x"}, "organization": {"name": "Exposure AI",
            "organization_type": "claude_team", "rate_limit_tier": "default_claude_max_5x",
            "subscription_status": "active", "subscription_created_at": "2026-10-07T12:41:34Z"}});
        let s = claude_sub(&v, 4, d("2026-12-20")).unwrap();
        assert_eq!(s.name, "Claude Team (Exposure AI)");
        assert_eq!(s.detail, "4 seats");
        assert_eq!(s.next, Some(d("2027-01-07")));
        let mut off = v;
        off["organization"]["subscription_status"] = json!("canceled");
        assert!(claude_sub(&off, 4, d("2026-12-20")).is_none());
    }
}
