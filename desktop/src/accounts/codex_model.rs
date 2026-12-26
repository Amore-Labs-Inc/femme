//! The Codex accounts card as plain data: the `codex` key of `GET /api/accounts` (every account action
//! answers the same body), turned into view-models by pure functions so the conversion is tested
//! without a window. Field names are the daemon's (the shared contract's `HTTP API` section). A
//! missing or odd field is the same as an absent one; an entry without a number cannot be acted on
//! and is dropped, as the Claude list does. A body without `codex` (an older daemon) has no card.

use serde_json::Value;

use super::clock;
use super::model::{self, Caps, Usage};

/// Usage older than this many seconds gets a note saying how old it is.
const STALE_AFTER: i64 = 15 * 60;

/// The Codex part of the accounts body.
#[derive(Clone, Debug, PartialEq)]
pub struct CodexDoc {
    /// The stored accounts, in the order the daemon lists them.
    pub accounts: Vec<CodexAccount>,
    /// The number of the account the box runs on.
    pub active: Option<u32>,
    /// Whether the box moves off an account once its caps are reached (`rotate`).
    pub rotate: bool,
    /// The account the user holds, or how the last hold ended early.
    pub hold: Option<super::model::Hold>,
    /// The device sign-in in progress, or the outcome of the last one until it is closed.
    pub login: Option<CodexLogin>,
}

/// One stored Codex account. Its tokens never reach the card.
#[derive(Clone, Debug, PartialEq)]
pub struct CodexAccount {
    /// The number the switch, caps, disable and remove routes name it by.
    pub number: u32,
    /// The account's email, when the daemon read one.
    pub email: Option<String>,
    /// The ChatGPT plan (`plus`, `pro`, ...), when known.
    pub plan: Option<String>,
    /// The box runs on this account.
    pub active: bool,
    /// Held out of rotation.
    pub disabled: bool,
    /// The stored sign-in still works.
    pub signed_in: bool,
    /// Why the account needs attention, in words (`sign in again`, `past every cap`, ...).
    pub problem: Option<String>,
    /// The usage windows read for it, labelled as the daemon labels them (`5h`, `7d`). Empty when no
    /// reading exists.
    pub windows: Vec<(String, Usage)>,
    /// When the usage was read, seconds since the epoch.
    pub usage_at: Option<i64>,
    /// The caps the box applies: what the user set, or the box's default.
    pub caps: Caps,
    /// The caps the user set (`None` in a field: the default).
    pub cap_set: Caps,
    /// The account hit its limit and is held until the limit resets.
    pub limited: bool,
}

/// The device sign-in, as the card shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct CodexLogin {
    /// Where the code is entered.
    pub url: String,
    /// The one-time code, while the sign-in waits.
    pub code: Option<String>,
    pub state: LoginState,
    /// The daemon's words about the outcome.
    pub message: String,
}

/// Where a device sign-in stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginState {
    /// The code is out; the user enters it on the page.
    Waiting,
    /// The account was stored.
    Done,
    /// It did not work; the message says why.
    Failed,
}

impl LoginState {
    /// The daemon's word for a state. A word the card does not know is a failure: the sign-in can
    /// then be closed, where a waiting one could not be.
    pub fn of(word: &str) -> Self {
        match word {
            "waiting" => Self::Waiting,
            "done" => Self::Done,
            _ => Self::Failed,
        }
    }
}

/// `codex` of the accounts body: `None` when the key is missing or not an object (an old daemon).
pub fn parse(body: &Value) -> Option<CodexDoc> {
    body.get("codex")
        .filter(|c| c.is_object())
        .map(CodexDoc::from_json)
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)?.as_str().filter(|s| !s.is_empty())
}

fn number(v: &Value, key: &str) -> Option<u32> {
    u32::try_from(v.get(key)?.as_u64()?).ok()
}

/// One cap as the daemon holds it: a whole percent, or nothing.
fn percent(v: &Value, key: &str) -> Option<u8> {
    u8::try_from(v.get(key)?.as_u64()?).ok()
}

/// A `{five_hour, weekly}` object: absent or null fields are `None`.
fn caps(v: Option<&Value>) -> Caps {
    let v = v.filter(|c| c.is_object());
    Caps {
        five_hour: v.and_then(|c| percent(c, "five_hour")),
        weekly: v.and_then(|c| percent(c, "weekly")),
    }
}

impl CodexDoc {
    fn from_json(v: &Value) -> Self {
        Self {
            accounts: v
                .get("accounts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(CodexAccount::from_json)
                .collect(),
            active: number(v, "active"),
            rotate: v.get("rotate").and_then(Value::as_bool).unwrap_or(false),
            hold: super::model::Hold::from_json(v),
            login: v.get("login").and_then(CodexLogin::from_json),
        }
    }
}

impl CodexAccount {
    fn from_json(a: &Value) -> Option<Self> {
        let number = number(a, "number")?;
        let windows = a
            .get("usage")
            .filter(|u| u.is_object())
            .and_then(|u| u.get("windows")?.as_array())
            .into_iter()
            .flatten()
            .filter_map(|w| {
                Some((
                    text(w, "label")?.to_owned(),
                    Usage {
                        pct: w.get("used_percent")?.as_f64()?,
                        resets_at: w.get("resets_at").and_then(Value::as_i64),
                        countdown: None,
                    },
                ))
            })
            .collect();
        Some(Self {
            number,
            email: text(a, "email").map(str::to_owned),
            plan: text(a, "plan").map(str::to_owned),
            active: a.get("active").and_then(Value::as_bool).unwrap_or(false),
            disabled: a.get("disabled").and_then(Value::as_bool).unwrap_or(false),
            signed_in: a.get("signed_in").and_then(Value::as_bool).unwrap_or(false),
            problem: text(a, "problem").map(str::to_owned),
            windows,
            usage_at: a.get("usage_at").and_then(Value::as_i64),
            caps: caps(a.get("caps")),
            cap_set: caps(a.get("cap_set")),
            limited: a.get("limited").and_then(Value::as_bool).unwrap_or(false),
        })
    }

    /// The name on the account's line: its email, else `account N`.
    pub fn title(&self) -> String {
        self.email
            .clone()
            .unwrap_or_else(|| format!("account {}", self.number))
    }

    /// The switch button is there for an account the box is not on, and only when its sign-in works.
    pub fn can_switch(&self) -> bool {
        !self.active && self.signed_in
    }

    /// What removing it does, said before it is done. The daemon refuses it for the account in use while
    /// Codex runs, and says so.
    pub fn removing(&self, others: bool) -> String {
        let then = match (self.active, others) {
            (false, _) => "",
            (true, true) => " Codex goes on with another account.",
            (true, false) => " It is the only one: Codex on the box is signed out.",
        };
        format!(
            "remove {}? its stored sign-in is deleted.{then}",
            self.number
        )
    }

    /// A disabled account is drawn dimmed.
    pub fn dimmed(&self) -> bool {
        self.disabled
    }

    /// The red line for a sign-in that does not work: the daemon's problem, else `sign in again`. Sign
    /// in again is remove then add; the card only says it. `None` while the sign-in works.
    pub fn sign_in_problem(&self) -> Option<String> {
        if self.signed_in {
            return None;
        }
        Some(
            self.problem
                .clone()
                .unwrap_or_else(|| "sign in again".into()),
        )
    }

    /// The usage bars, labelled as the daemon labels them.
    pub fn bars(&self) -> Vec<(&str, &Usage)> {
        self.windows.iter().map(|(l, u)| (l.as_str(), u)).collect()
    }

    /// The small line under the bars: why there is no reading, or how old the one shown is.
    pub fn note(&self, now: i64) -> Option<String> {
        if self.windows.is_empty() {
            return Some("no usage reading yet".into());
        }
        self.usage_at
            .filter(|at| now - at > STALE_AFTER)
            .map(|at| format!("usage read {}", clock::ago(now - at)))
    }
}

impl CodexLogin {
    fn from_json(v: &Value) -> Option<Self> {
        // `{}` (or no state at all) is no sign-in.
        let state = LoginState::of(text(v, "state")?);
        Some(Self {
            url: text(v, "url").unwrap_or_default().to_owned(),
            code: text(v, "code").map(str::to_owned),
            state,
            message: text(v, "message").unwrap_or_default().to_owned(),
        })
    }
}

/// Reads both cap boxes of an account: empty is the default, else 50 to 99 (see [`model::parse_cap`]).
pub fn read_caps(five: &str, weekly: &str) -> Result<(Option<u8>, Option<u8>), String> {
    Ok((model::parse_cap(five)?, model::parse_cap(weekly)?))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// The Codex part of the fixture: the `accounts.codex` object.
    fn fixture() -> Value {
        let all: Value = serde_json::from_str(include_str!("fixture.json")).unwrap();
        all["accounts"]["codex"].clone()
    }

    /// 2026-11-03 10:00:00 UTC, a little after the fixture's readings.
    fn now() -> i64 {
        clock::parse_iso("2026-11-03T10:00:00Z").unwrap()
    }

    fn doc() -> CodexDoc {
        CodexDoc::from_json(&fixture())
    }

    #[test]
    fn the_fixture_has_three_accounts_and_the_box_runs_the_first() {
        let d = doc();
        assert_eq!(
            d.accounts.iter().map(|a| a.number).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert_eq!(d.active, Some(1));
        assert!(d.rotate);
        assert_eq!(d.login, None);
        let ada = &d.accounts[0];
        assert_eq!(ada.title(), "ada@example.test");
        assert_eq!(ada.plan.as_deref(), Some("plus"));
        assert!(ada.active && !ada.disabled && ada.signed_in && !ada.limited);
    }

    #[test]
    fn the_key_is_optional_and_must_be_an_object() {
        let whole: Value = serde_json::from_str(include_str!("fixture.json")).unwrap();
        assert!(parse(&whole["accounts"]).is_some());
        assert!(
            parse(&json!({"cswap": null})).is_none(),
            "no codex key: no card"
        );
        assert!(parse(&json!({"codex": null})).is_none());
        assert!(parse(&json!({"codex": "x"})).is_none());
        // An object with nothing in it is still the card, with no accounts.
        let empty = parse(&json!({"codex": {}})).unwrap();
        assert!(empty.accounts.is_empty());
        assert_eq!(
            (empty.active, empty.rotate, empty.login),
            (None, false, None)
        );
    }

    #[test]
    fn an_entry_without_a_number_is_dropped() {
        let d = CodexDoc::from_json(&json!({"accounts": [
            {"email": "no-number@example.test"},
            {"number": "2"},
            {"number": 4, "email": "ok@example.test"},
            7, null
        ]}));
        assert_eq!(d.accounts.len(), 1);
        assert_eq!(d.accounts[0].number, 4);
        assert_eq!(d.accounts[0].title(), "ok@example.test");
        assert_eq!(
            CodexDoc::from_json(&json!({"accounts": [{"number": 5}]})).accounts[0].title(),
            "account 5"
        );
    }

    #[test]
    fn the_switch_remove_and_dim_rules() {
        let d = doc();
        let (ada, grace, linus) = (&d.accounts[0], &d.accounts[1], &d.accounts[2]);
        // The account in use cannot be switched to; removing it says what the box does then.
        assert!(!ada.can_switch() && grace.can_switch());
        assert!(ada
            .removing(true)
            .ends_with("goes on with another account."));
        assert!(ada.removing(false).ends_with("is signed out."));
        assert!(grace.removing(true).ends_with("is deleted."));
        // A signed-out account has nothing to switch to.
        assert!(!linus.can_switch());
        assert!(linus.dimmed() && !grace.dimmed());
    }

    #[test]
    fn a_signed_out_account_says_what_is_wrong_in_red() {
        let d = doc();
        assert_eq!(d.accounts[0].sign_in_problem(), None);
        assert_eq!(
            d.accounts[2].sign_in_problem().as_deref(),
            Some("sign in again"),
            "the fixture gives no problem: the default words"
        );
        let other = CodexAccount::from_json(&json!({
            "number": 9, "signed_in": false, "problem": "past every cap"
        }))
        .unwrap();
        assert_eq!(
            other.sign_in_problem().as_deref(),
            Some("past every cap"),
            "the daemon's words win"
        );
    }

    #[test]
    fn bars_are_the_windows_with_their_percentages_and_resets() {
        let d = doc();
        let ada = &d.accounts[0];
        let bars = ada.bars();
        assert_eq!(
            bars.iter().map(|(l, _)| *l).collect::<Vec<_>>(),
            ["5h", "7d"]
        );
        assert_eq!(bars[0].1.pct, 24.0);
        assert!((bars[0].1.fill() - 0.24).abs() < 1e-6);
        // The countdown is counted from now: the 5-hour window resets at 13:00, three hours on.
        assert_eq!(bars[0].1.text(now()), "24% · 3h 0m");
        assert_eq!(bars[1].1.text(now()), "40% · 4d 10h");
        // A window with no reset time shows its percentage only.
        let bare = CodexAccount::from_json(&json!({
            "number": 1, "usage": {"windows": [
                {"label": "5h", "used_percent": 12.5, "resets_at": null},
                {"used_percent": 3}
            ]}
        }))
        .unwrap();
        assert_eq!(
            bare.windows.len(),
            1,
            "a window without a label is left out"
        );
        assert_eq!(bare.bars()[0].1.text(now()), "13%");
    }

    #[test]
    fn a_missing_reading_and_an_old_one_say_so() {
        let d = doc();
        // The fresh reading says nothing.
        assert_eq!(d.accounts[0].note(now()), None);
        // Linus has no usage at all.
        assert_eq!(
            d.accounts[2].note(now()).as_deref(),
            Some("no usage reading yet")
        );
        // A reading older than 15 minutes says how old it is.
        assert_eq!(
            d.accounts[0].note(now() + 3600).as_deref(),
            Some("usage read 1h ago")
        );
    }

    #[test]
    fn caps_read_the_effective_values_and_what_the_user_set() {
        let d = doc();
        let grace = &d.accounts[1];
        assert_eq!(
            grace.caps,
            Caps {
                five_hour: Some(80),
                weekly: Some(95)
            }
        );
        assert_eq!(
            grace.cap_set,
            Caps {
                five_hour: Some(80),
                weekly: None
            },
            "a null in cap_set is the default"
        );
        // Out-of-range numbers are not caps.
        let odd = CodexAccount::from_json(&json!({
            "number": 3, "caps": {"five_hour": 300, "weekly": "70"}
        }))
        .unwrap();
        assert_eq!(odd.caps, Caps::default());
    }

    #[test]
    fn a_cap_box_is_empty_for_the_default_or_fifty_to_ninety_nine() {
        assert_eq!(read_caps("", " "), Ok((None, None)));
        assert_eq!(read_caps("50", "99"), Ok((Some(50), Some(99))));
        assert!(read_caps("49", "").is_err());
        assert!(read_caps("", "100").is_err());
    }

    #[test]
    fn the_login_states_map_to_the_card_and_unknown_words_fail() {
        assert_eq!(LoginState::of("waiting"), LoginState::Waiting);
        assert_eq!(LoginState::of("done"), LoginState::Done);
        assert_eq!(LoginState::of("failed"), LoginState::Failed);
        assert_eq!(LoginState::of("expired-ish"), LoginState::Failed);
        assert_eq!(LoginState::of(""), LoginState::Failed);
    }

    #[test]
    fn a_sign_in_reads_its_link_code_and_outcome() {
        let waiting = CodexLogin::from_json(&json!({
            "url": "https://auth.example.test/device", "code": "ABCD-12345",
            "state": "waiting", "message": ""
        }))
        .unwrap();
        assert_eq!(waiting.url, "https://auth.example.test/device");
        assert_eq!(waiting.code.as_deref(), Some("ABCD-12345"));
        assert_eq!(waiting.state, LoginState::Waiting);
        let done = CodexLogin::from_json(&json!({
            "url": "", "code": null, "state": "done", "message": "stored as account 4"
        }))
        .unwrap();
        assert_eq!((done.code, done.state), (None, LoginState::Done));
        assert_eq!(done.message, "stored as account 4");
        let failed =
            CodexLogin::from_json(&json!({"state": "failed", "message": "timed out"})).unwrap();
        assert_eq!(failed.state, LoginState::Failed);
        assert_eq!(failed.url, "", "no link to open");
        // `{}` is no sign-in at all, as the Claude one reads it.
        assert_eq!(CodexLogin::from_json(&json!({})), None);
        assert_eq!(CodexLogin::from_json(&json!({"url": "x"})), None);
    }

    #[test]
    fn the_sign_in_in_the_body_becomes_the_card_login() {
        let d = CodexDoc::from_json(&json!({
            "accounts": [], "active": null, "rotate": false,
            "login": {"url": "https://auth.example.test/device", "code": "ABCD-1", "state": "waiting", "message": ""}
        }));
        assert_eq!(d.login.unwrap().code.as_deref(), Some("ABCD-1"));
        assert_eq!(d.active, None);
        assert!(!d.rotate);
    }
}
