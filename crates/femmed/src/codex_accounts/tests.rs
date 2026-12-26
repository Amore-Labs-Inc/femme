//! The accounts against a fake ChatGPT and temp folders: never the real home, never the network.

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{json, Value};

use super::remote::{Failure, Refreshed, Remote};
use super::store;
use super::{now, pretty, CodexAccounts};

/// A JWT-shaped token with `claims` as its payload. Unsigned: the daemon never verifies one.
pub(super) fn jwt(claims: Value) -> String {
    let enc = |v: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v);
    format!(
        "{}.{}.sig",
        enc(br#"{"alg":"none"}"#),
        enc(claims.to_string().as_bytes())
    )
}

/// A codex auth.json for `account_id`: access token expiring at `exp`, id token naming `email`.
pub(crate) fn login(account_id: &str, refresh: &str, exp: i64, email: &str, last: &str) -> Value {
    json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": jwt(json!({"email": email, "https://api.openai.com/auth": {"chatgpt_plan_type": "plus"}})),
            "access_token": jwt(json!({"exp": exp, "sub": account_id})),
            "refresh_token": refresh,
            "account_id": account_id,
        },
        "last_refresh": last,
    })
}

/// The fake ChatGPT: refresh tokens it accepts (any other is refused), usage answers per account,
/// and an optional step run when a refresh arrives (it stands in for codex rotating the box's login).
#[derive(Default)]
pub(super) struct FakeRemote {
    pub refreshes: Mutex<HashMap<String, Refreshed>>,
    pub refresh_calls: Mutex<Vec<String>>,
    pub usage: Mutex<HashMap<String, Value>>,
    pub usage_calls: Mutex<Vec<String>>,
    /// Written to `home_auth` when the next refresh arrives, before it is answered.
    pub codex_rotates: Mutex<Option<(PathBuf, Value)>>,
}

#[async_trait]
impl Remote for FakeRemote {
    async fn usage(&self, _access: &str, account_id: &str) -> Result<Value, Failure> {
        self.usage_calls.lock().unwrap().push(account_id.to_owned());
        let answer = self.usage.lock().unwrap().get(account_id).cloned();
        answer.ok_or_else(|| Failure::Other("usage: HTTP 500".into()))
    }

    async fn refresh(&self, refresh_token: &str) -> Result<Refreshed, Failure> {
        self.refresh_calls
            .lock()
            .unwrap()
            .push(refresh_token.to_owned());
        if let Some((path, auth)) = self.codex_rotates.lock().unwrap().take() {
            store::write_private(&path, &pretty(&auth)).unwrap();
        }
        let answer = self.refreshes.lock().unwrap().get(refresh_token).cloned();
        answer.ok_or(Failure::Revoked)
    }
}

pub(super) struct Fixture {
    /// Keeps the temp folders alive for the test.
    pub _dir: tempfile::TempDir,
    pub home: PathBuf,
    pub root: PathBuf,
    pub remote: Arc<FakeRemote>,
    pub ca: Arc<CodexAccounts>,
}

pub(super) fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let state = dir.path().join("state");
    fs::create_dir_all(&home).unwrap();
    let remote = Arc::new(FakeRemote::default());
    let ca = CodexAccounts::with_remote(home.clone(), state.clone(), remote.clone());
    Fixture {
        _dir: dir,
        home,
        root: state.join("codex-accounts"),
        remote,
        ca,
    }
}

impl Fixture {
    /// Puts `auth` where codex keeps the box's login.
    pub fn put_home(&self, auth: &Value) {
        store::write_private(&store::home_auth(&self.home), &pretty(auth)).unwrap();
    }

    pub fn home_auth(&self) -> Value {
        store::read_auth(&store::home_auth(&self.home)).unwrap()
    }

    /// Account `n`'s stored auth.json.
    pub fn stored(&self, n: u32) -> Value {
        store::read_auth(&store::auth_path(&self.root, n)).unwrap()
    }

    pub fn refresh_calls(&self) -> Vec<String> {
        self.remote.refresh_calls.lock().unwrap().clone()
    }

    pub fn answer_refresh(&self, token: &str, access: String, refresh: &str) {
        self.remote.refreshes.lock().unwrap().insert(
            token.to_owned(),
            Refreshed {
                access_token: access,
                refresh_token: Some(refresh.to_owned()),
                id_token: None,
            },
        );
    }
}

pub(super) fn mode(p: &Path) -> u32 {
    fs::metadata(p).unwrap().permissions().mode() & 0o777
}

const DAY: i64 = 86_400;

#[tokio::test]
async fn the_box_login_becomes_account_1_and_the_book_holds_no_tokens() {
    let f = fixture();
    f.put_home(&login(
        "acc-1",
        "rt-1",
        now() + DAY,
        "a@example.test",
        "2026-12-01T00:00:00Z",
    ));
    let view = f.ca.view();
    assert_eq!(view["active"], 1);
    let row = &view["accounts"][0];
    assert_eq!(row["number"], 1);
    assert_eq!(row["email"], "a@example.test");
    assert_eq!(row["plan"], "plus");
    assert_eq!(row["active"], true);
    assert_eq!(row["signed_in"], true);
    assert_eq!(row["limited"], false);
    assert_eq!(row["caps"], json!({"five_hour": 95, "weekly": 95}));
    assert_eq!(row["cap_set"], json!({"five_hour": null, "weekly": null}));

    let book = fs::read_to_string(store::book_path(&f.root)).unwrap();
    assert!(
        !book.contains("rt-1") && !book.contains("access_token") && !book.contains("refresh_token")
    );
    assert_eq!(mode(&store::book_path(&f.root)), 0o600);
    assert_eq!(mode(&f.root), 0o700);
    let stored = store::tokens_of(&f.stored(1)).unwrap();
    assert_eq!(stored.refresh_token, "rt-1");
    assert_eq!(mode(&store::auth_path(&f.root, 1)), 0o600);
}

#[tokio::test]
async fn a_fresh_access_token_is_used_without_asking_chatgpt() {
    let f = fixture();
    f.put_home(&login(
        "acc-1",
        "rt-1",
        now() + DAY,
        "a@example.test",
        "2026-12-01T00:00:00Z",
    ));
    let t = f.ca.active_tokens().await.unwrap();
    assert_eq!(
        (t.number, t.account_id.as_str(), t.plan.as_deref()),
        (1, "acc-1", Some("plus"))
    );
    assert!(f.refresh_calls().is_empty());
    let debug = format!("{t:?}");
    assert!(debug.contains("<redacted>") && !debug.contains(&t.access_token));
}

#[tokio::test]
async fn a_token_near_its_end_is_refreshed_before_use_and_stored_privately() {
    let f = fixture();
    f.put_home(&login(
        "acc-1",
        "rt-1",
        now() + 60,
        "a@example.test",
        "2026-12-01T00:00:00Z",
    ));
    let fresh = jwt(json!({"exp": now() + 10 * DAY, "sub": "acc-1"}));
    f.answer_refresh("rt-1", fresh.clone(), "rt-2");
    let before = *f.ca.generation().borrow();

    let t = f.ca.active_tokens().await.unwrap();
    assert_eq!(t.access_token, fresh);
    assert_eq!(f.refresh_calls(), ["rt-1"]);
    assert_eq!(
        store::tokens_of(&f.stored(1)).unwrap().refresh_token,
        "rt-2"
    );
    assert_eq!(f.home_auth()["tokens"]["refresh_token"], "rt-2");
    assert_eq!(mode(&store::home_auth(&f.home)), 0o600);
    assert!(
        *f.ca.generation().borrow() > before,
        "a token change bumps the generation"
    );

    f.ca.active_tokens().await.unwrap();
    assert_eq!(f.refresh_calls().len(), 1, "the new token is good for days");
}

#[tokio::test]
async fn codexs_newer_login_for_the_active_account_is_adopted_before_a_refresh() {
    let f = fixture();
    f.put_home(&login(
        "acc-1",
        "rt-1",
        now() + DAY,
        "a@example.test",
        "2026-12-01T00:00:00Z",
    ));
    f.ca.active_tokens().await.unwrap();
    // Codex refreshed the box's own login: another refresh token, newer, access token about to end.
    f.put_home(&login(
        "acc-1",
        "rt-2",
        now() + 60,
        "a@example.test",
        "2026-12-02T00:00:00Z",
    ));
    f.answer_refresh("rt-2", jwt(json!({"exp": now() + 10 * DAY})), "rt-3");

    f.ca.active_tokens().await.unwrap();
    assert_eq!(
        f.refresh_calls(),
        ["rt-2"],
        "the copy codex wrote is the one refreshed"
    );
    assert_eq!(
        store::tokens_of(&f.stored(1)).unwrap().refresh_token,
        "rt-3"
    );
}

#[tokio::test]
async fn a_refused_refresh_signs_the_account_out_and_the_page_says_so() {
    let f = fixture();
    f.put_home(&login(
        "acc-1",
        "rt-1",
        now() + 60,
        "a@example.test",
        "2026-12-01T00:00:00Z",
    ));
    // The fake refuses rt-1 (invalid_grant): nothing answered for it.
    let err = f.ca.active_tokens().await.unwrap_err();
    assert_eq!(err, "sign in again");
    let row = f.ca.view()["accounts"][0].clone();
    assert_eq!(
        (row["signed_in"].clone(), row["problem"].clone()),
        (json!(false), json!("sign in again"))
    );
    assert_eq!(
        f.refresh_calls(),
        ["rt-1"],
        "a refused token is not retried in a loop"
    );
}

#[tokio::test]
async fn a_refused_token_is_retried_once_with_the_copy_codex_rotated_meanwhile() {
    let f = fixture();
    f.put_home(&login(
        "acc-1",
        "rt-1",
        now() + 60,
        "a@example.test",
        "2026-12-01T00:00:00Z",
    ));
    f.ca.view(); // loads: account 1 holds rt-1
                 // While our refresh of rt-1 is in flight, codex rotates the box's login to rt-2 (valid).
    let newer = login(
        "acc-1",
        "rt-2",
        now() + 60,
        "a@example.test",
        "2026-12-02T00:00:00Z",
    );
    *f.remote.codex_rotates.lock().unwrap() = Some((store::home_auth(&f.home), newer));
    f.answer_refresh("rt-2", jwt(json!({"exp": now() + 10 * DAY})), "rt-3");

    let t = f.ca.active_tokens().await.unwrap();
    assert_eq!(t.number, 1);
    assert_eq!(f.refresh_calls(), ["rt-1", "rt-2"]);
    assert_eq!(
        store::tokens_of(&f.stored(1)).unwrap().refresh_token,
        "rt-3"
    );
    assert_eq!(f.ca.view()["accounts"][0]["signed_in"], true);
}

#[tokio::test]
async fn no_active_account_is_an_error_not_a_guess() {
    let f = fixture();
    assert_eq!(
        f.ca.active_tokens().await.unwrap_err(),
        "no Codex account is active"
    );
    assert_eq!(f.ca.view()["accounts"], json!([]));
    assert!(!f.root.exists(), "nothing is written for an empty box");
}

/// wham/usage's answer for one account: the 5h window and the weekly one.
pub(super) fn usage_answer(five: f64, five_reset: i64, week: f64, week_reset: i64) -> Value {
    json!({"plan_type": "plus", "rate_limit": {
        "primary_window": {"used_percent": five, "limit_window_seconds": 18000, "reset_at": five_reset},
        "secondary_window": {"used_percent": week, "limit_window_seconds": 604800, "reset_at": week_reset}}})
}

impl Fixture {
    /// Adds an account as the page's sign-in does (the next number, not active).
    pub fn add(&self, auth: &Value) -> u32 {
        let mut st = self.ca.load();
        self.ca.adopt_new(&mut st, auth).unwrap()
    }

    /// Active account number, as the book has it.
    pub fn active(&self) -> Option<u32> {
        self.ca.load().book.active
    }
}

/// Three accounts (1 is the box's login), with the account ids `acc-1`..`acc-3`.
fn three_accounts() -> Fixture {
    let f = fixture();
    let exp = now() + 10 * DAY;
    f.put_home(&login(
        "acc-1",
        "rt-1",
        exp,
        "one@example.test",
        "2026-12-01T00:00:00Z",
    ));
    f.add(&login(
        "acc-2",
        "rt-2",
        exp,
        "two@example.test",
        "2026-12-01T00:00:00Z",
    ));
    f.add(&login(
        "acc-3",
        "rt-3",
        exp,
        "three@example.test",
        "2026-12-01T00:00:00Z",
    ));
    f
}

#[tokio::test]
async fn past_its_cap_the_box_moves_to_the_account_whose_week_resets_soonest() {
    let f = three_accounts();
    let (now_s, five, week) = (now(), now() + 3600, now() + 5 * DAY);
    f.remote
        .usage
        .lock()
        .unwrap()
        .insert("acc-1".into(), usage_answer(96.0, five, 20.0, week));
    f.remote.usage.lock().unwrap().insert(
        "acc-2".into(),
        usage_answer(10.0, five, 10.0, now_s + 9 * DAY),
    );
    f.remote.usage.lock().unwrap().insert(
        "acc-3".into(),
        usage_answer(10.0, five, 10.0, now_s + 2 * DAY),
    );
    let before = *f.ca.generation().borrow();

    f.ca.tick().await;

    assert_eq!(f.active(), Some(3));
    assert_eq!(f.home_auth()["tokens"]["account_id"], "acc-3");
    assert!(
        *f.ca.generation().borrow() > before,
        "a switch bumps the generation"
    );
    let view = f.ca.view();
    assert_eq!(view["accounts"][0]["usage"]["windows"][0]["label"], "5h");
    assert_eq!(view["accounts"][2]["active"], true);
    assert_eq!(view["accounts"][0]["problem"], json!(null));
}

#[tokio::test]
async fn usage_is_read_at_most_every_two_minutes() {
    let f = three_accounts();
    for n in ["acc-1", "acc-2", "acc-3"] {
        f.remote
            .usage
            .lock()
            .unwrap()
            .insert(n.into(), usage_answer(5.0, now() + 3600, 5.0, now() + DAY));
    }
    f.ca.tick().await;
    f.ca.tick().await;
    assert_eq!(
        f.remote.usage_calls.lock().unwrap().len(),
        3,
        "the second tick is served from the cache"
    );
}

#[tokio::test]
async fn with_no_account_left_the_active_one_stays_past_every_cap_and_the_soonest_reset_is_named() {
    let f = three_accounts();
    let (five1, five2, week2) = (now() + 3600, now() + 2 * 3600, now() + 6 * DAY);
    f.remote.usage.lock().unwrap().insert(
        "acc-1".into(),
        usage_answer(96.0, five1, 20.0, now() + 5 * DAY),
    );
    f.remote
        .usage
        .lock()
        .unwrap()
        .insert("acc-2".into(), usage_answer(97.0, five2, 40.0, week2));
    f.remote.usage.lock().unwrap().insert(
        "acc-3".into(),
        usage_answer(10.0, five2, 99.0, now() + 4 * DAY),
    );
    // Account 3 is out of its weekly cap too, so only accounts 1 and 2 hold the box out.
    f.ca.tick().await;
    assert_eq!(f.active(), Some(1), "nothing has room: the box stays put");
    assert_eq!(f.ca.view()["accounts"][0]["problem"], "past every cap");

    // The mid-turn path: a usage limit on account 1 with nowhere to go returns no tokens.
    assert!(f.ca.on_usage_limit("acc-1").await.is_none());
    assert_eq!(f.active(), Some(1));
    let limited = f.ca.load().book.find(1).unwrap().limited_until;
    assert!(
        limited.is_some_and(|t| t > now()),
        "account 1 is held out past now"
    );

    // Account 1 is held until its full 5-hour window resets (in 1 h), before account 2's (in 2 h):
    // that is the account and time the chat reports.
    let (n, at) = f.ca.soonest_reset().expect("a reset is known");
    assert_eq!((n, at), (1, five1));
}

#[tokio::test]
async fn a_usage_limit_mid_turn_moves_the_box_and_returns_the_new_tokens_to_retry_on() {
    let f = three_accounts();
    let five = now() + 3600;
    f.remote.usage.lock().unwrap().insert(
        "acc-1".into(),
        usage_answer(40.0, five, 40.0, now() + 3 * DAY),
    );
    f.remote.usage.lock().unwrap().insert(
        "acc-2".into(),
        usage_answer(10.0, five, 30.0, now() + 6 * DAY),
    );
    f.remote.usage.lock().unwrap().insert(
        "acc-3".into(),
        usage_answer(10.0, five, 50.0, now() + 2 * DAY),
    );
    f.ca.tick().await;
    assert_eq!(
        f.active(),
        Some(1),
        "account 1 has room, so a tick leaves it be"
    );

    // Codex hits the usage limit on account 1 mid-turn: account 3 resets its week soonest of those with room.
    let t =
        f.ca.on_usage_limit("acc-1")
            .await
            .expect("accounts 2 and 3 have room");
    assert_eq!((t.number, t.account_id.as_str()), (3, "acc-3"));
    assert_eq!(f.active(), Some(3));
    assert_eq!(f.home_auth()["tokens"]["account_id"], "acc-3");
    assert!(f
        .ca
        .load()
        .book
        .find(1)
        .unwrap()
        .limited_until
        .is_some_and(|t| t > now()));
}

#[tokio::test]
async fn a_usage_limit_holds_the_account_until_the_window_that_is_full_resets() {
    let f = three_accounts();
    let five = now() + 3600;
    f.remote.usage.lock().unwrap().insert(
        "acc-1".into(),
        usage_answer(100.0, five, 40.0, now() + 3 * DAY),
    );
    f.remote.usage.lock().unwrap().insert(
        "acc-2".into(),
        usage_answer(10.0, five, 30.0, now() + 6 * DAY),
    );
    f.remote.usage.lock().unwrap().insert(
        "acc-3".into(),
        usage_answer(10.0, five, 50.0, now() + 2 * DAY),
    );
    // Account 1's 5-hour window is full, so a tick moves the box off it and the hold for the chat's
    // limit is the 5-hour reset, not the week's.
    f.ca.tick().await;
    // The box is already on another account with room: the chat goes on there.
    let t =
        f.ca.on_usage_limit("acc-1")
            .await
            .expect("tokens of the active account");
    assert_ne!(t.account_id, "acc-1");
    assert_eq!(
        f.ca.load().book.find(1).unwrap().limited_until,
        Some(five),
        "held until its 5-hour window resets"
    );
}

#[tokio::test]
async fn a_reading_that_says_the_account_may_run_ends_its_hold() {
    let f = three_accounts();
    {
        let mut st = f.ca.load();
        st.book.find_mut(1).unwrap().limited_until = Some(now() + 5 * 3600);
    }
    let mut answer = usage_answer(0.0, now() + 5 * 3600, 0.0, now() + 7 * DAY);
    // Still limited by its own word: the hold stays.
    answer["rate_limit"]["allowed"] = json!(false);
    answer["rate_limit"]["limit_reached"] = json!(true);
    f.remote
        .usage
        .lock()
        .unwrap()
        .insert("acc-1".into(), answer.clone());
    f.ca.usage_of(1).await.unwrap();
    assert!(f.ca.load().book.find(1).unwrap().limited_until.is_some());
    // The plan was bought again: allowed, no limit reached.
    answer["rate_limit"]["allowed"] = json!(true);
    answer["rate_limit"]["limit_reached"] = json!(false);
    f.remote
        .usage
        .lock()
        .unwrap()
        .insert("acc-1".into(), answer);
    f.ca.state.lock().unwrap().usage.clear();
    f.ca.usage_of(1).await.unwrap();
    assert_eq!(f.ca.load().book.find(1).unwrap().limited_until, None);
}

#[tokio::test]
async fn a_finished_sign_in_adds_an_account_and_signing_in_again_replaces_that_login() {
    let f = three_accounts();
    let pending = f.root.join("pending-test");
    store::make_dir(&pending).unwrap();
    let new = login(
        "acc-4",
        "rt-4",
        now() + DAY,
        "four@example.test",
        "2026-12-03T00:00:00Z",
    );
    store::write_private(&pending.join("auth.json"), &pretty(&new)).unwrap();
    f.ca.capture(&pending).await.unwrap();
    let view = f.ca.view();
    assert_eq!(view["accounts"].as_array().unwrap().len(), 4);
    assert_eq!(view["accounts"][3]["email"], "four@example.test");
    assert_eq!(f.active(), Some(1), "a new account does not take the box");

    // Account 2's own ChatGPT account signs in again: same number, new login, refused state cleared.
    f.ca.load().revoked.insert(2);
    let again = login(
        "acc-2",
        "rt-2b",
        now() + DAY,
        "two@example.test",
        "2026-12-04T00:00:00Z",
    );
    store::write_private(&pending.join("auth.json"), &pretty(&again)).unwrap();
    f.ca.capture(&pending).await.unwrap();
    let view = f.ca.view();
    assert_eq!(view["accounts"].as_array().unwrap().len(), 4);
    assert_eq!(view["accounts"][1]["signed_in"], true);
    assert_eq!(
        store::tokens_of(&f.stored(2)).unwrap().refresh_token,
        "rt-2b"
    );
}

#[tokio::test]
async fn signing_in_again_on_the_active_account_rewrites_the_boxs_login() {
    let f = three_accounts();
    let pending = f.root.join("pending-test");
    store::make_dir(&pending).unwrap();
    let again = login(
        "acc-1",
        "rt-1b",
        now() + DAY,
        "one@example.test",
        "2026-12-05T00:00:00Z",
    );
    store::write_private(&pending.join("auth.json"), &pretty(&again)).unwrap();
    let before = *f.ca.generation().borrow();
    f.ca.capture(&pending).await.unwrap();
    assert_eq!(f.home_auth()["tokens"]["refresh_token"], "rt-1b");
    assert!(*f.ca.generation().borrow() > before);
}

#[tokio::test]
async fn no_sign_in_means_no_login_in_the_view() {
    let f = fixture();
    f.ca.login_cancel();
    assert_eq!(f.ca.view()["login"], json!(null));
}

#[tokio::test]
async fn a_switch_by_hand_holds_past_the_caps_until_released() {
    let f = three_accounts();
    let (five, week) = (now() + 3600, now() + 3 * DAY);
    let set = |acc: &str, used: f64| {
        let answer = usage_answer(used, five, 20.0, week);
        f.remote.usage.lock().unwrap().insert(acc.into(), answer);
    };
    set("acc-1", 10.0);
    set("acc-2", 97.0); // past the default cap of 95, not used up
    set("acc-3", 10.0);
    f.ca.switch(2).await.unwrap();
    f.ca.tick().await;
    assert_eq!(f.active(), Some(2), "the cap does not move the box");
    let v = f.ca.view();
    assert_eq!(v["hold"]["account"], 2);
    assert!((7190..=7200).contains(&(v["hold"]["until"].as_i64().unwrap() - now())));
    // A chat still on account 1 that hits its limit goes on with the held account.
    let t = f.ca.on_usage_limit("acc-1").await.unwrap();
    assert_eq!((t.account_id.as_str(), f.active()), ("acc-2", Some(2)));

    f.ca.release().await.unwrap();
    assert_eq!(f.active(), Some(3), "the caps count again at once");
    assert!(
        f.ca.view()["hold"].is_null(),
        "an automatic switch holds nothing"
    );
}

#[tokio::test]
async fn a_hold_ends_when_its_account_is_out() {
    let f = three_accounts();
    for acc in ["acc-1", "acc-2", "acc-3"] {
        let answer = usage_answer(10.0, now() + 3600, 20.0, now() + 3 * DAY);
        f.remote.usage.lock().unwrap().insert(acc.into(), answer);
    }
    f.ca.tick().await;
    // A refused turn: the chat gets another account's tokens at once.
    f.ca.switch(2).await.unwrap();
    let t = f.ca.on_usage_limit("acc-2").await.unwrap();
    assert_ne!(t.account_id, "acc-2");
    let v = f.ca.view();
    assert!(v["hold"].is_null());
    assert_eq!(v["hold_ended"]["account"], 2);
    assert_eq!(v["hold_ended"]["why"], "its usage limit is reached");
    // Disabled by the user.
    f.ca.switch(3).await.unwrap();
    assert!(
        f.ca.view()["hold_ended"].is_null(),
        "a new hold, no old line"
    );
    f.ca.set_disabled(3, true).await.unwrap();
    assert_eq!(f.active(), Some(1));
    assert_eq!(f.ca.view()["hold_ended"]["why"], "the account was disabled");
    // Its time is over: the caps move the box again, and nothing is said.
    f.ca.set_caps(1, Some(Some(50)), None).await.unwrap();
    f.ca.set_disabled(3, false).await.unwrap();
    f.ca.switch(1).await.unwrap();
    {
        let mut st = f.ca.load();
        st.usage.get_mut(&1).unwrap().windows =
            super::usage::windows_of(&usage_answer(60.0, now() + 3600, 20.0, now() + 3 * DAY))
                .unwrap();
    }
    f.ca.set_rotate(true).await.unwrap();
    assert_eq!(f.active(), Some(1), "held past its cap of 50");
    f.ca.load().book.hold.as_mut().unwrap().until = now() - 1;
    f.ca.set_rotate(true).await.unwrap();
    assert_eq!(f.active(), Some(3), "account 2 is limited");
    let v = f.ca.view();
    assert!(v["hold"].is_null() && v["hold_ended"].is_null());
}

/// The line in the log at the start: how many logins name their user, in numbers, and nothing of theirs.
#[test]
fn the_start_says_in_numbers_how_many_logins_name_their_user() {
    let f = fixture();
    assert_eq!(
        f.ca.logins_that_name_their_user(),
        "0 stored accounts, 0 name their user; there is no login on the box"
    );
    let f = fixture();
    let of = |claims: Value| {
        let mut a = login("acc-a", "r-a", 0, "a@example.com", "2026-01-01T00:00:00Z");
        a["tokens"]["id_token"] = json!(jwt(json!({"https://api.openai.com/auth": claims})));
        a
    };
    // Account 1 is the box's own login, adopted at the first look: it names nobody.
    f.put_home(&of(json!({"chatgpt_user_id": "", "user_id": ""})));
    assert_eq!(
        f.ca.logins_that_name_their_user(),
        "1 stored accounts, 0 name their user; the box's login does not name its user"
    );
    for named in [
        json!({"chatgpt_user_id": "user-x"}),
        json!({"user_id": "user-x"}),
        json!({"chatgpt_user_id": "", "user_id": "user-x"}),
    ] {
        f.put_home(&of(named));
        store::write_private(&store::auth_path(&f.root, 1), &pretty(&f.home_auth())).unwrap();
        assert_eq!(
            f.ca.logins_that_name_their_user(),
            "1 stored accounts, 1 name their user; the box's login names its user"
        );
    }
}
