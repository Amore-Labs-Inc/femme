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
            "id_token": jwt(json!({"email": email, "https://api.openai.com/auth": {"chatgpt_plan_type": "plus", "chatgpt_user_id": format!("user of {account_id}")}})),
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
    /// A usage reading waits here until it is told to go on.
    pub usage_gate: Option<Arc<tokio::sync::Semaphore>>,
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
        if let Some(gate) = &self.usage_gate {
            gate.acquire().await.unwrap().forget();
        }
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
    fixture_with(FakeRemote::default())
}

fn fixture_with(remote: FakeRemote) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let state = dir.path().join("state");
    fs::create_dir_all(&home).unwrap();
    let remote = Arc::new(remote);
    let ca = daemon_on(&home, &state, &remote);
    Fixture {
        _dir: dir,
        home,
        root: state.join("codex-accounts"),
        remote,
        ca,
    }
}

/// How many codex processes are alive, as [`Fixture::alive`] says.
fn alive(home: &Path) -> usize {
    let said = fs::read_to_string(home.join("alive")).unwrap_or_default();
    said.parse().unwrap_or(0)
}

fn daemon_on(home: &Path, state: &Path, remote: &Arc<FakeRemote>) -> Arc<CodexAccounts> {
    let (home, state) = (home.to_owned(), state.to_owned());
    let codex = home.join("codex");
    CodexAccounts::with_remote(home, state, remote.clone(), codex, alive)
}

impl Fixture {
    /// From now on `n` codex processes are alive.
    pub fn alive(&self, n: usize) {
        fs::write(self.home.join("alive"), n.to_string()).unwrap();
    }

    /// The next daemon, on the same folders.
    pub fn restarted(mut self) -> Fixture {
        let state = self.root.parent().unwrap().to_owned();
        self.ca = daemon_on(&self.home, &state, &self.remote);
        self
    }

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
    assert!(f.ca.on_usage_limit("1#acc-1").await.is_none());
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
        f.ca.on_usage_limit("1#acc-1")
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
        f.ca.on_usage_limit("1#acc-1")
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
    f.ca.capture(&pending, &|| true).await.unwrap();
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
    f.ca.capture(&pending, &|| true).await.unwrap();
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
    f.ca.capture(&pending, &|| true).await.unwrap();
    assert_eq!(f.home_auth()["tokens"]["refresh_token"], "rt-1b");
    assert!(*f.ca.generation().borrow() > before);
}

/// Signs in with `auth` from the model providers' card, through a stand-in for `codex login
/// --device-auth` (it fails without a folder of its own), until the sign-in is over.
async fn card_sign_in(f: &Fixture, auth: &Value) {
    let (state, message) = card_sign_in_ends(f, auth).await;
    assert_eq!(state, "done", "{message}");
}

/// Signs in from the card and answers how that ended.
async fn card_sign_in_ends(f: &Fixture, auth: &Value) -> (String, String) {
    store::write_private(&f.home.join("next.json"), &pretty(auth)).unwrap();
    let script = format!(
        "#!/bin/sh\n[ -n \"$CODEX_HOME\" ] || exit 1\necho https://auth.example.test/device\n\
         echo ABCD-12345\ncp '{}/next.json' \"$CODEX_HOME/auth.json\"\n",
        f.home.display()
    );
    fs::write(f.home.join("codex"), script).unwrap();
    fs::set_permissions(f.home.join("codex"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = "/api/providers/codex/login";
    let (status, body) = crate::providers::call(&f.home, &f.ca, "POST", path, "{}").await;
    assert_eq!(
        (status, serde_json::from_str::<Value>(&body).unwrap()),
        (
            200,
            json!({"url": "https://auth.example.test/device", "code": "ABCD-12345"})
        )
    );
    for _ in 0..100 {
        if f.ca.view()["login"]["state"] != "waiting" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let login = f.ca.view()["login"].take();
    let text = |k: &str| login[k].as_str().unwrap_or_default().to_owned();
    (text("state"), text("message"))
}

/// The model providers' card (desktop and phone) signs in to Codex too: it ends as an account, and
/// the box's own login stays the active account's.
#[tokio::test]
async fn the_providers_cards_sign_in_ends_as_an_account_too() {
    let f = three_accounts();
    let before = f.home_auth();
    let four = login("acc-4", "rt-4", now() + DAY, "four@example.test", "x");
    card_sign_in(&f, &four).await;
    assert_eq!(f.ca.view()["accounts"][3]["email"], "four@example.test");
    assert_eq!(f.active(), Some(1), "the box stays on its account");
    assert_eq!(f.home_auth(), before);
}

#[tokio::test]
async fn the_first_sign_in_from_the_card_is_the_one_the_box_runs_on() {
    let f = fixture();
    let one = login("acc-1", "rt-1", now() + DAY, "one@example.test", "x");
    card_sign_in(&f, &one).await;
    assert_eq!(f.active(), Some(1));
    assert_eq!(f.home_auth()["tokens"]["refresh_token"], "rt-1");
    assert_eq!(f.ca.active_tokens().await.unwrap().account_id, "acc-1");
}

#[tokio::test]
async fn the_active_account_signed_in_again_from_the_card_goes_on_with_the_new_login() {
    let f = three_accounts();
    f.ca.load().revoked.insert(1);
    assert!(f.ca.active_tokens().await.is_err());
    let before = *f.ca.generation().borrow();
    let again = login("acc-1", "rt-1b", now() + DAY, "one@example.test", "x");
    card_sign_in(&f, &again).await;
    let one = &f.ca.view()["accounts"][0];
    assert_eq!(
        (&one["signed_in"], &one["problem"]),
        (&json!(true), &json!(null))
    );
    assert_eq!(f.ca.view()["accounts"].as_array().unwrap().len(), 3);
    assert_eq!(f.home_auth()["tokens"]["refresh_token"], "rt-1b");
    assert!(
        *f.ca.generation().borrow() > before,
        "running chats take the new login"
    );
    f.ca.active_tokens().await.unwrap();
}

/// A turn that runs past the end of its access token, on an account the box has left.
#[tokio::test]
async fn a_chat_gets_fresh_tokens_of_its_own_account_and_a_refresh_token_is_used_once() {
    let f = three_accounts();
    f.ca.load().book.active = Some(2);
    let old = store::tokens_of(&f.stored(1)).unwrap().access_token;
    let new = jwt(json!({"exp": now() + 5 * DAY, "sub": "acc-1"}));
    f.remote.refreshes.lock().unwrap().insert(
        "rt-1".into(),
        Refreshed {
            access_token: new.clone(),
            refresh_token: Some("rt-1b".into()),
            id_token: None,
        },
    );
    // Two chats were refused the same token: the second gets what the first one's request brought.
    for _ in 0..2 {
        let t = f.ca.tokens_after("1#acc-1", Some(&old)).await.unwrap();
        assert_eq!((t.account_id.as_str(), &t.access_token), ("acc-1", &new));
    }
    assert_eq!(*f.remote.refresh_calls.lock().unwrap(), ["rt-1"]);
    assert_eq!(f.stored(1)["tokens"]["refresh_token"], "rt-1b");
    assert_eq!(
        f.home_auth()["tokens"]["refresh_token"],
        "rt-1",
        "not the box's account any more: its login is not written"
    );
    assert!(f.ca.tokens_after("9#acc-9", None).await.is_err());
}

/// [`login`] of `user` in the workspace `account_id`.
fn login_of(account_id: &str, user: &str, refresh: &str, last: &str) -> Value {
    let mail = format!("{user}@example.test");
    let mut auth = login(account_id, refresh, now() + DAY, &mail, last);
    let who = json!({"chatgpt_plan_type": "team", "chatgpt_user_id": user});
    auth["tokens"]["id_token"] = json!(jwt(
        json!({"email": mail, "https://api.openai.com/auth": who})
    ));
    auth
}

/// Codex tells two people of one workspace apart only when it writes the box's login: the second one's
/// sign-in is refused, and the first account stays as it is. So is one that does not say whose it is.
#[tokio::test]
async fn a_second_person_of_a_workspace_is_refused() {
    let f = fixture();
    let ann = |rt: &str, at: &str| login_of("ws-1", "ann", rt, at);
    f.put_home(&ann("rt-ann", "2026-12-01T00:00:00Z"));
    let bob = login_of("ws-1", "bob", "rt-bob", "2026-12-02T00:00:00Z");
    let mut nameless = bob.clone();
    nameless["tokens"]["id_token"] = json!(jwt(json!({"email": "ann@example.test"})));
    let there = super::login::other_person(&[(1, Some("ann@example.test".into()))]);
    let refused = [(&bob, there.as_str()), (&nameless, super::home::NAMELESS)];
    for (other, why) in refused {
        let (state, message) = card_sign_in_ends(&f, other).await;
        assert_eq!((state.as_str(), message.as_str()), ("failed", why));
        assert_eq!(f.ca.view()["accounts"].as_array().unwrap().len(), 1);
        assert_eq!(f.stored(1)["tokens"]["refresh_token"], "rt-ann");
        assert_eq!(f.home_auth()["tokens"]["refresh_token"], "rt-ann");
        assert!(f.ca.left().is_empty());
        // found in the box's file it is not taken either, and the box's account is not known
        f.put_home(other);
        assert_eq!(f.ca.box_login().await.key, None);
        f.ca.active_tokens().await.unwrap();
        assert_eq!(f.stored(1)["tokens"]["refresh_token"], "rt-ann");
        f.put_home(&ann("rt-ann", "2026-12-01T00:00:00Z"));
    }
    // the same person again renews the account
    card_sign_in(&f, &ann("rt-ann2", "2026-12-03T00:00:00Z")).await;
    assert_eq!(f.ca.view()["accounts"].as_array().unwrap().len(), 1);
    assert_eq!(f.stored(1)["tokens"]["refresh_token"], "rt-ann2");
    assert_eq!(f.ca.box_login().await.key.as_deref(), Some("1#ws-1"));
}

/// What codex 0.178.0 does before it refreshes: it takes the login in the box's file when that is of the
/// workspace it is on. Whose it then is.
fn codex_reads_again(f: &Fixture, workspace: &str) -> Option<String> {
    let t = store::tokens_of(&f.home_auth()).filter(|t| t.account_id == workspace)?;
    let auth =
        super::refresh::claims(t.id_token.as_deref()?)?["https://api.openai.com/auth"].take();
    auth["chatgpt_user_id"].as_str().map(str::to_owned)
}

/// The text of a refusal: what to do first, then why.
fn says_close_first(e: &str) {
    assert!(e.starts_with("close the Codex chats first"), "{e}");
}

/// A codex process of ann reads the box's file again before it refreshes: while it is alive there is at
/// no point a login of bob, of the same workspace, for it to go on with. Not after her account is gone,
/// and not after a daemon restart.
#[tokio::test]
async fn a_running_codex_never_goes_on_as_another_person_of_the_workspace() {
    let f = fixture();
    f.put_home(&login_of("ws-1", "ann", "rt-ann", "2026-12-01T00:00:00Z"));
    let bob = login_of("ws-1", "bob", "rt-bob", "2026-12-02T00:00:00Z");
    let cat = login_of("ws-2", "cat", "rt-cat", "2026-12-02T00:00:00Z");
    drop(f.ca.load());
    f.alive(1);
    // a workspace the box never had: with chats open
    card_sign_in(&f, &cat).await;
    f.ca.switch(2).await.unwrap();
    assert_eq!(
        codex_reads_again(&f, "ws-1"),
        None,
        "it fails, and can be sent again"
    );
    f.ca.remove(1).await.unwrap();
    card_sign_in(&f, &bob).await;
    says_close_first(f.ca.switch(3).await.unwrap_err().message());
    assert_eq!(f.active(), Some(2));
    assert_eq!(codex_reads_again(&f, "ws-1"), None);
    let f = f.restarted();
    says_close_first(f.ca.switch(3).await.unwrap_err().message());
    f.alive(0);
    f.ca.switch(3).await.unwrap();
    assert_eq!(codex_reads_again(&f, "ws-1").as_deref(), Some("bob"));
    // the same person goes and comes back whatever runs
    f.alive(1);
    f.ca.switch(2).await.unwrap();
    f.ca.switch(3).await.unwrap();
}

/// How often this daemon refused something, also where nobody was told.
fn refusals(f: &Fixture) -> usize {
    f.ca.refusals.load(std::sync::atomic::Ordering::Relaxed)
}

/// Puts accounts into the book as a daemon from before [`store::Book::people`] left them.
fn old_book(f: &Fixture, auths: &[Value]) {
    let mut st = f.ca.load();
    for auth in auths {
        f.ca.adopt_new(&mut st, auth).unwrap();
    }
    st.book.people = None;
    f.ca.persist(&st).unwrap();
}

/// A book from before the rule may hold two people of one workspace: nobody knows which of them a process
/// is on, so the box goes to neither while one is alive, by hand or by rotation.
#[tokio::test]
async fn an_old_book_with_two_of_a_workspace_does_not_switch_between_them() {
    let f = fixture();
    let of = |ws: &str, who: &str| login_of(ws, who, &format!("rt-{who}"), "2026-12-01T00:00:00Z");
    f.put_home(&of("ws-1", "ann"));
    old_book(&f, &[of("ws-1", "bob"), of("ws-2", "cat")]);
    let f = f.restarted();
    f.alive(1);
    says_close_first(f.ca.switch(2).await.unwrap_err().message());
    // ann is out of usage, bob has the most room: cat it is
    for (acc, used) in [("ws-1", 10.0), ("ws-2", 50.0)] {
        let answer = usage_answer(used, now() + 3600, 10.0, now() + 3 * DAY);
        f.remote.usage.lock().unwrap().insert(acc.into(), answer);
    }
    f.ca.tick().await;
    let before = refusals(&f);
    assert_eq!(f.ca.on_usage_limit("1#ws-1").await.unwrap().number, 3);
    // bob was passed over: counted, though the box took a login after it
    assert!(refusals(&f) > before);
    assert!(f.ca.switch(2).await.is_err());
    assert_eq!(f.active(), Some(3));
    f.alive(0);
    f.ca.switch(2).await.unwrap();
    assert_eq!(f.active(), Some(2));
}

/// The day of the update: a book of three accounts in three workspaces from before the rule, and Codex
/// chats that live on over the restart. The user's switch, the rotation, the move after a limit and the
/// renewal of tokens all work at once.
#[tokio::test]
async fn an_old_book_with_one_of_each_workspace_goes_on_with_chats_open() {
    let f = fixture();
    let of = |ws: &str, who: &str| login_of(ws, who, &format!("rt-{who}"), "2026-12-01T00:00:00Z");
    f.put_home(&of("ws-1", "ann"));
    old_book(&f, &[of("ws-2", "cat"), of("ws-3", "dan")]);
    let f = f.restarted();
    f.alive(3);
    let on_box = |f: &Fixture, n: u32, who: &str| {
        assert_eq!(f.active(), Some(n));
        assert_eq!(
            codex_reads_again(f, &format!("ws-{n}")).as_deref(),
            Some(who)
        );
    };
    let uses = |ws: &str, used: f64, days: i64| {
        let answer = usage_answer(used, now() + 3600, 10.0, now() + days * DAY);
        f.remote.usage.lock().unwrap().insert(ws.into(), answer);
        f.ca.load().usage.clear();
    };
    // the user's switch, there and back
    f.ca.switch(2).await.unwrap();
    on_box(&f, 2, "cat");
    f.ca.switch(1).await.unwrap();
    on_box(&f, 1, "ann");
    f.ca.release().await.unwrap();
    // the rotation, past the cap of the first
    uses("ws-1", 97.0, 3);
    uses("ws-2", 10.0, 3);
    uses("ws-3", 10.0, 5);
    f.ca.tick().await;
    on_box(&f, 2, "cat");
    // a chat at its limit
    let moved = f.ca.on_usage_limit("2#ws-2").await.unwrap();
    assert_eq!(moved.number, 3);
    on_box(&f, 3, "dan");
    // signed in again, the account in use and another one
    card_sign_in(
        &f,
        &login_of("ws-3", "dan", "rt-dan1", "2026-12-20T00:00:00Z"),
    )
    .await;
    card_sign_in(
        &f,
        &login_of("ws-1", "ann", "rt-ann1", "2026-12-20T00:00:00Z"),
    )
    .await;
    on_box(&f, 3, "dan");
    assert_eq!(f.home_auth()["tokens"]["refresh_token"], "rt-dan1");
    assert_eq!(f.stored(1)["tokens"]["refresh_token"], "rt-ann1");
    // the first sign-in of a workspace, and onto it
    card_sign_in(
        &f,
        &login_of("ws-4", "eve", "rt-eve", "2026-12-20T00:00:00Z"),
    )
    .await;
    f.ca.switch(4).await.unwrap();
    on_box(&f, 4, "eve");
    f.ca.switch(3).await.unwrap();
    // and the renewal, in place
    let _op = f.ca.ops.lock().await;
    renews(&f, "rt-dan1", "rt-dan2");
    f.ca.refresh_now(3).await.unwrap();
    on_box(&f, 3, "dan");
    assert_eq!(f.home_auth()["tokens"]["refresh_token"], "rt-dan2");
    assert_eq!(refusals(&f), 0, "nothing was refused");
}

/// The very first sign-in on a box without an account, with a codex alive that has no login.
#[tokio::test]
async fn the_first_sign_in_of_all_needs_no_chat_closed() {
    let f = fixture();
    f.alive(1);
    card_sign_in(
        &f,
        &login_of("ws-1", "ann", "rt-ann", "2026-12-01T00:00:00Z"),
    )
    .await;
    assert_eq!(f.active(), Some(1));
    assert_eq!(codex_reads_again(&f, "ws-1").as_deref(), Some("ann"));
    assert_eq!(refusals(&f), 0);
}

/// Answers the refresh token `old` with `new`.
fn renews(f: &Fixture, old: &str, new: &str) {
    let r = Refreshed {
        access_token: jwt(json!({"exp": now() + 5 * DAY, "new": new})),
        refresh_token: Some(new.into()),
        id_token: None,
    };
    f.remote.refreshes.lock().unwrap().insert(old.into(), r);
}

/// Newer tokens of the very login the box has go in, also when it is not certain who was there before.
/// With another person's login there, put by hand, they do not; they are stored all the same.
#[tokio::test]
async fn renewed_tokens_are_never_lost() {
    let f = fixture();
    let of = |who: &str| login_of("ws-1", who, &format!("rt-{who}"), "2026-12-01T00:00:00Z");
    f.put_home(&of("ann"));
    old_book(&f, &[of("bob")]);
    let f = f.restarted();
    f.alive(1);
    let _op = f.ca.ops.lock().await;
    renews(&f, "rt-ann", "rt-ann2");
    f.ca.refresh_now(1).await.unwrap();
    assert_eq!(f.home_auth()["tokens"]["refresh_token"], "rt-ann2");
    f.put_home(&of("bob"));
    let before = *f.ca.generation().borrow();
    renews(&f, "rt-ann2", "rt-ann3");
    f.ca.refresh_now(1).await.unwrap();
    assert_eq!(f.stored(1)["tokens"]["refresh_token"], "rt-ann3");
    assert_eq!(f.home_auth()["tokens"]["refresh_token"], "rt-bob");
    assert!(
        *f.ca.generation().borrow() > before,
        "the chats are given them"
    );
}

/// Whose login the box has is kept also when the daemon has no account of it, as after a `codex login`
/// in a terminal: a process may be on it.
#[tokio::test]
async fn a_login_put_there_by_hand_counts() {
    let f = fixture();
    let of = |ws: &str, who: &str| login_of(ws, who, &format!("rt-{who}"), "2026-12-01T00:00:00Z");
    f.put_home(&of("ws-1", "ann"));
    f.ca.tick().await;
    f.alive(1);
    f.put_home(&of("ws-2", "cat"));
    f.ca.tick().await;
    f.put_home(&of("ws-1", "ann"));
    card_sign_in(&f, &of("ws-2", "dan")).await;
    says_close_first(f.ca.switch(2).await.unwrap_err().message());
    f.alive(0);
    f.ca.switch(2).await.unwrap();
}

/// The daemon ended between the name in the book and the login on the box: at the next start of a codex
/// they do not agree, and neither person comes in after the other while it is alive.
#[tokio::test]
async fn a_name_that_is_not_the_files_is_a_doubt() {
    let f = fixture();
    let of = |who: &str| login_of("ws-1", who, &format!("rt-{who}"), "2026-12-01T00:00:00Z");
    f.put_home(&of("ann"));
    old_book(&f, &[of("bob")]);
    f.ca.load().book.people = Some([("ws-1".into(), Some("bob".into()))].into());
    f.alive(1);
    drop(f.ca.starting().await);
    let people = f.ca.load().book.people.clone().unwrap();
    assert_eq!(people["ws-1"], None);
    says_close_first(f.ca.switch(2).await.unwrap_err().message());
    f.alive(0);
    drop(f.ca.starting().await);
    let people = f.ca.load().book.people.clone().unwrap();
    assert_eq!(
        people["ws-1"].as_deref(),
        Some("ann"),
        "none is alive: as the file says"
    );
    // the one that was started then is ann's: bob does not pass for the same person
    f.alive(1);
    says_close_first(f.ca.switch(2).await.unwrap_err().message());
    assert_eq!(codex_reads_again(&f, "ws-1").as_deref(), Some("ann"));
}

/// A codex that is about to start reads the login it was started for: none is written before it is there.
#[tokio::test]
async fn the_box_login_stays_while_a_codex_starts() {
    let f = three_accounts();
    let starting = f.ca.starting().await;
    assert_eq!(starting.login.key.as_deref(), Some("1#acc-1"));
    let ca = f.ca.clone();
    let switch = tokio::spawn(async move { ca.switch(2).await });
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert_eq!(f.home_auth()["tokens"]["refresh_token"], "rt-1");
    drop(starting);
    switch.await.unwrap().unwrap();
    assert_eq!(f.home_auth()["tokens"]["refresh_token"], "rt-2");
}

/// One codex whose start gets no answer does not keep the box's login from the others for ever; its own
/// chat goes on waiting for it.
#[tokio::test]
async fn a_start_without_an_answer_lets_the_box_login_go() {
    let f = three_accounts();
    let before = f.ca.box_login().await;
    let starting = f.ca.starting().await;
    let (answer, spawn) = tokio::sync::oneshot::channel::<u32>();
    let chat = tokio::spawn(super::Starting::over(Some(starting), spawn));
    tokio::time::pause();
    let wait = std::time::Duration::from_secs(60);
    let switched = tokio::time::timeout(wait, f.ca.switch(2)).await;
    switched.expect("the login is free again").unwrap();
    assert!(!chat.is_finished());
    assert!(
        f.ca.box_login().await != before,
        "the late one cannot be sure"
    );
    answer.send(7).unwrap();
    assert_eq!(chat.await.unwrap(), Ok(7));
}

/// One account, and another person of its workspace signs in: what the refusal says to do works.
#[tokio::test]
async fn the_refusal_of_another_person_names_steps_that_work() {
    let f = fixture();
    let of = |who: &str| login_of("ws-1", who, &format!("rt-{who}"), "2026-12-01T00:00:00Z");
    f.put_home(&of("ann"));
    f.alive(1);
    let (state, message) = card_sign_in_ends(&f, &of("bob")).await;
    assert_eq!(state, "failed");
    let steps = [
        "close the Codex chats",
        "remove account 1 (ann@example.test)",
        "sign in again",
    ];
    let at: Vec<_> = steps.iter().map(|s| message.find(s).unwrap()).collect();
    assert!(at.is_sorted(), "{message}");
    // not before the first step
    let e = f.ca.remove(1).await.unwrap_err();
    says_close_first(e.message());
    let short = "try again in a few seconds";
    assert!(e.message().contains(short), "{}", e.message());
    assert_eq!(f.active(), Some(1));
    f.alive(0);
    f.ca.remove(1).await.unwrap();
    assert_eq!(f.active(), None);
    assert!(!store::home_auth(&f.home).exists(), "left without a login");
    card_sign_in(&f, &of("bob")).await;
    assert_eq!(f.active(), Some(2));
    assert_eq!(codex_reads_again(&f, "ws-1").as_deref(), Some("bob"));
}

/// Another person of the workspace signed in on the box by hand: removing the account leaves that login,
/// the only copy, where it is. One of the account's own goes, also when it was renewed meanwhile.
#[tokio::test]
async fn removing_the_last_account_leaves_a_login_that_is_not_its_own() {
    for (who, stays) in [("bob", true), ("ann", false)] {
        let f = fixture();
        f.put_home(&login_of("ws-1", "ann", "rt-ann", "2026-12-01T00:00:00Z"));
        drop(f.ca.load());
        let there = login_of("ws-1", who, "rt-by-hand", "2026-11-01T00:00:00Z");
        f.put_home(&there);
        f.ca.remove(1).await.unwrap();
        assert_eq!(store::home_auth(&f.home).exists(), stays, "{who}");
        if stays {
            assert_eq!(f.home_auth(), there);
        }
    }
}

/// The box goes to another account when the one it is on is removed.
#[tokio::test]
async fn removing_the_active_account_moves_the_box() {
    let f = three_accounts();
    f.ca.load().revoked.insert(2);
    f.ca.remove(1).await.unwrap();
    assert_eq!(f.active(), Some(3));
    assert_eq!(f.home_auth()["tokens"]["refresh_token"], "rt-3");
}

/// Signed in while the box cannot take it: the account is stored, and the card says what to do.
#[tokio::test]
async fn an_account_the_box_cannot_take_yet_is_stored() {
    let f = fixture();
    let of = |who: &str| login_of("ws-1", who, &format!("rt-{who}"), "2026-12-01T00:00:00Z");
    f.put_home(&of("ann"));
    f.ca.remove(1).await.unwrap();
    f.alive(1); // one of ann's that started before a look at the processes was possible
    let (state, message) = card_sign_in_ends(&f, &of("bob")).await;
    assert_eq!(state, "done");
    assert!(message.contains("close the Codex chats first"), "{message}");
    assert_eq!(f.active(), None);
    f.alive(0);
    f.ca.switch(2).await.unwrap();
    assert_eq!(codex_reads_again(&f, "ws-1").as_deref(), Some("bob"));
}

/// A sign-in that does not say whose it is comes in nowhere: not as the first of its workspace, not
/// from the box, and an empty name is none.
#[tokio::test]
async fn a_sign_in_without_a_user_is_refused_everywhere() {
    let mut nameless = login_of("ws-9", "", "rt-9", "2026-12-01T00:00:00Z");
    let f = fixture();
    f.put_home(&nameless);
    assert!(f.ca.load().book.accounts.is_empty());
    let f = three_accounts();
    let (state, message) = card_sign_in_ends(&f, &nameless).await;
    assert_eq!(
        (state.as_str(), message.as_str()),
        ("failed", super::home::NAMELESS)
    );
    assert!(f.ca.left().is_empty());
    let who = json!({"chatgpt_user_id": "", "user_id": "nia"});
    let id = jwt(json!({"https://api.openai.com/auth": who}));
    nameless["tokens"]["id_token"] = json!(id);
    card_sign_in(&f, &nameless).await;
}

/// Puts `auth` where a sign-in that was done is found after a restart.
fn left_behind(f: &Fixture, name: &str, auth: &Value) -> PathBuf {
    let dir = f.root.join(name);
    store::make_dir(&dir).unwrap();
    store::write_private(&dir.join("auth.json"), &pretty(auth)).unwrap();
    dir
}

/// A sign-in that was refused for good does not come in by itself once the account in its way is gone.
#[tokio::test]
async fn a_refused_sign_in_is_not_kept_for_a_restart() {
    let f = fixture();
    let of = |who: &str| login_of("ws-1", who, &format!("rt-{who}"), "2026-12-01T00:00:00Z");
    f.put_home(&of("ann"));
    drop(f.ca.load());
    let refused = [
        left_behind(&f, "pending-bob", &of("bob")),
        left_behind(&f, "signed-nobody", &of("")),
    ];
    let f = f.restarted();
    f.ca.adopt_finished().await;
    assert!(refused.iter().all(|dir| !dir.exists()));
    f.ca.remove(1).await.unwrap();
    let f = f.restarted();
    f.ca.adopt_finished().await;
    assert!(f.ca.load().book.accounts.is_empty());
}

/// The same through the card: codex had written the login when the user cancelled. It ends late, and
/// does not undo the account's login, nor after a restart.
#[tokio::test]
async fn a_cancelled_sign_in_that_ends_late_undoes_nothing() {
    let f = three_accounts();
    drop(f.ca.load());
    let mail = "one@example.test";
    let late = login(
        "acc-1",
        "rt-late",
        now() + DAY,
        mail,
        "2026-12-01T00:00:00Z",
    );
    codex_signs_in(&f, &late, "exec sleep 30");
    f.ca.login_start().await.unwrap();
    f.ca.login_cancel();
    let kept = |f: &Fixture| {
        let names = fs::read_dir(&f.root).unwrap().flatten();
        let mut names = names.map(|e| e.file_name().to_string_lossy().into_owned());
        names.any(|n| n.starts_with("signed-"))
    };
    for _ in 0..100 {
        if kept(&f) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(kept(&f), "codex was ended and its login looked at");
    // behind the capture, if that is still under way
    drop(f.ca.ops.lock().await);
    assert_eq!(f.stored(1)["tokens"]["refresh_token"], "rt-1");
    let f = f.restarted();
    f.ca.adopt_finished().await;
    assert_eq!(f.stored(1)["tokens"]["refresh_token"], "rt-1");
    assert_eq!(f.home_auth()["tokens"]["refresh_token"], "rt-1");
}

/// Tokens say which generation they are of, read under the same lock: the box moving on right after
/// does not make them pass for the newer account's.
#[tokio::test]
async fn tokens_carry_the_generation_they_were_read_at() {
    let f = three_accounts();
    f.ca.switch(2).await.unwrap();
    let two = f.ca.active_tokens().await.unwrap();
    assert_eq!(two.generation, *f.ca.generation().borrow());
    f.ca.switch(3).await.unwrap();
    assert!(two.generation < *f.ca.generation().borrow());
    for acc in ["acc-1", "acc-2", "acc-3"] {
        let answer = usage_answer(10.0, now() + 3600, 20.0, now() + 3 * DAY);
        f.remote.usage.lock().unwrap().insert(acc.into(), answer);
    }
    f.ca.tick().await;
    let moved = f.ca.on_usage_limit("3#acc-3").await.unwrap();
    assert_eq!(moved.generation, *f.ca.generation().borrow());
}

/// A sign-in that is not the one the user waits for any more takes an account's place only when it is
/// newer for certain.
#[tokio::test]
async fn a_cancelled_sign_in_replaces_a_login_only_when_it_is_newer() {
    let f = three_accounts();
    drop(f.ca.load());
    let of = |rt: &str, at: &str| login("acc-1", rt, now() + DAY, "one@example.test", at);
    f.ca.load().revoked.insert(1);
    let old = left_behind(&f, "signed-a", &of("rt-old", "2026-11-01T00:00:00Z"));
    f.ca.capture(&old, &|| false).await.unwrap();
    assert_eq!(f.stored(1)["tokens"]["refresh_token"], "rt-1");
    // no time, and the very time of the stored one: neither says which is newer
    for at in ["no time", "2026-12-01T00:00:00Z"] {
        let odd = left_behind(&f, "signed-b", &of("rt-odd", at));
        assert!(f.ca.capture(&odd, &|| false).await.is_err());
        assert_eq!(f.stored(1)["tokens"]["refresh_token"], "rt-1");
    }
    let new = left_behind(&f, "signed-c", &of("rt-new", "2026-12-30T00:00:00Z"));
    f.ca.capture(&new, &|| false).await.unwrap();
    assert_eq!(f.stored(1)["tokens"]["refresh_token"], "rt-new");
}

/// A removed account's number is not given again: a chat still on it is not taken for the next one.
#[tokio::test]
async fn a_removed_accounts_number_is_never_another_persons() {
    let f = fixture();
    f.put_home(&login_of("ws-1", "ann", "rt-ann", "2026-12-01T00:00:00Z"));
    let bob = login_of("ws-2", "bob", "rt-bob", "2026-12-02T00:00:00Z");
    card_sign_in(&f, &bob).await;
    // as a book from before the field
    f.ca.load().book.last_number = 0;
    f.ca.remove(2).await.unwrap();
    let cat = login_of("ws-2", "cat", "rt-cat", "2026-12-03T00:00:00Z");
    card_sign_in(&f, &cat).await;
    assert!(f.ca.tokens_after("2#ws-2", None).await.is_err());
    let three = f.ca.tokens_after("3#ws-2", Some("another")).await.unwrap();
    assert_eq!(three.number, 3);
    f.ca.on_usage_limit("2#ws-2").await;
    let limited = |a: &store::Account| a.limited_until.is_some();
    assert!(!f.ca.load().book.accounts.iter().any(limited));
}

/// A chat that needs its tokens does not wait for ChatGPT to answer a usage reading.
#[tokio::test]
async fn a_slow_usage_reading_holds_no_chat_up() {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let f = fixture_with(FakeRemote {
        usage_gate: Some(gate.clone()),
        ..FakeRemote::default()
    });
    f.put_home(&login(
        "acc-1",
        "rt-1",
        now() + DAY,
        "one@example.test",
        "x",
    ));
    let ca = f.ca.clone();
    let tick = tokio::spawn(async move { ca.tick().await });
    while f.remote.usage_calls.lock().unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    let wait = std::time::Duration::from_secs(2);
    let t = tokio::time::timeout(wait, f.ca.active_tokens()).await;
    assert_eq!(t.expect("not behind the reading").unwrap().number, 1);
    gate.add_permits(10);
    tick.await.unwrap();
    // it failed (the fake has no answer): not asked again by the next passes
    f.ca.tick().await;
    assert_eq!(f.remote.usage_calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_switch_the_box_does_not_take_leaves_the_account_active() {
    let f = three_accounts();
    drop(f.ca.load());
    fs::remove_dir_all(f.home.join(".codex")).unwrap();
    fs::write(f.home.join(".codex"), "in the way").unwrap();
    assert!(f.ca.switch_to(2).await.is_err());
    assert_eq!(f.active(), Some(1));
    let book = store::read_book(&f.root).unwrap().unwrap();
    assert_eq!(book.active, Some(1));
}

/// The daemon ended with a sign-in done and not taken yet: the next one takes it, once.
#[tokio::test]
async fn a_sign_in_the_last_daemon_left_is_taken() {
    let f = three_accounts();
    drop(f.ca.load());
    let left = |name: &str, auth: Option<&Value>| {
        let dir = f.root.join(name);
        store::make_dir(&dir).unwrap();
        if let Some(auth) = auth {
            store::write_private(&dir.join("auth.json"), &pretty(auth)).unwrap();
        }
    };
    let four = login(
        "acc-4",
        "rt-4",
        now() + DAY,
        "four@example.test",
        "2026-12-08T00:00:00Z",
    );
    left("signed-a", Some(&four));
    // taken before, its folder not removed: older than what account 1 has now
    let old = login(
        "acc-1",
        "rt-0",
        now() + DAY,
        "one@example.test",
        "2020-01-01T00:00:00Z",
    );
    left("pending-b", Some(&old));
    left("pending-c", None);
    f.ca.adopt_finished().await;
    assert_eq!(f.ca.view()["accounts"].as_array().unwrap().len(), 4);
    assert_eq!(f.stored(1)["tokens"]["refresh_token"], "rt-1");
    assert!(!f.root.join("signed-a").exists() && !f.root.join("pending-b").exists());
}

/// A sign-in that could not be stored stays on disk, and one that does not say whether it is newer than
/// what the account has is neither taken nor lost.
#[tokio::test]
async fn a_finished_sign_in_is_removed_only_when_stored_or_older() {
    let f = three_accounts();
    let left = |name: &str, auth: &Value| {
        let dir = f.root.join(name);
        store::make_dir(&dir).unwrap();
        store::write_private(&dir.join("auth.json"), &pretty(auth)).unwrap();
        dir
    };
    let mail = "one@example.test";
    let timeless = left("signed-a", &login("acc-1", "rt-x", now() + DAY, mail, "x"));
    // the account's folder cannot be written: a file is where it should be
    let four = login("acc-4", "rt-4", now() + DAY, "four@example.test", "x");
    let four = left("signed-b", &four);
    fs::write(f.root.join("4"), "in the way").unwrap();
    f.ca.adopt_finished().await;
    assert!(timeless.exists() && four.exists());
    assert_eq!(f.stored(1)["tokens"]["refresh_token"], "rt-1");
    // the next start
    fs::remove_file(f.root.join("4")).unwrap();
    f.ca.adopt_finished().await;
    assert!(timeless.exists() && !four.exists());
    assert_eq!(f.stored(4)["tokens"]["refresh_token"], "rt-4");
    // an account that is removed does not come back from what was left of it
    f.ca.switch(2).await.unwrap();
    f.ca.remove(1).await.unwrap();
    f.ca.adopt_finished().await;
    assert!(!timeless.exists());
    assert_eq!(f.ca.view()["accounts"].as_array().unwrap().len(), 3);
}

/// A new login for the active account that was stored, but did not reach the box's login: the next start
/// finishes it.
#[tokio::test]
async fn a_sign_in_that_stopped_half_way_is_finished() {
    let f = three_accounts();
    let again = login(
        "acc-1",
        "rt-1b",
        now() + DAY,
        "one@example.test",
        "2026-12-20T00:00:00Z",
    );
    let dir = f.root.join("signed-a");
    store::make_dir(&dir).unwrap();
    store::write_private(&dir.join("auth.json"), &pretty(&again)).unwrap();
    store::write_private(&store::auth_path(&f.root, 1), &pretty(&again)).unwrap();
    f.ca.adopt_finished().await;
    assert_eq!(f.home_auth()["tokens"]["refresh_token"], "rt-1b");
    assert!(!dir.exists());
}

/// A new daemon does not know which token a chat was refused: it does not hand out the same again.
#[tokio::test]
async fn a_refused_token_nobody_remembers_is_refreshed() {
    let f = three_accounts();
    let new = jwt(json!({"exp": now() + 5 * DAY, "sub": "acc-1"}));
    f.remote.refreshes.lock().unwrap().insert(
        "rt-1".into(),
        Refreshed {
            access_token: new.clone(),
            refresh_token: Some("rt-1b".into()),
            id_token: None,
        },
    );
    let t = f.ca.tokens_after("1#acc-1", None).await.unwrap();
    assert_eq!(t.access_token, new);
}

/// An account that is signed in again while its usage is asked for: the answer was for the old login.
#[tokio::test]
async fn a_usage_answer_from_before_a_sign_in_is_dropped() {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let f = fixture_with(FakeRemote {
        usage_gate: Some(gate.clone()),
        ..FakeRemote::default()
    });
    let mail = "one@example.test";
    f.put_home(&login("acc-1", "rt-1", now() + DAY, mail, "x"));
    let ca = f.ca.clone();
    let asked = tokio::spawn(async move { ca.usage_of(1).await });
    while f.remote.usage_calls.lock().unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    *f.ca.load().signed.entry(1).or_default() += 1;
    gate.add_permits(1);
    asked.await.unwrap().unwrap();
    let st = f.ca.load();
    assert!(st.usage.is_empty() && st.usage_failed.is_empty());
}

/// Two accounts, account 1 active, whose usage answers wait at a gate; and a pass that is asking.
async fn asking() -> (
    Fixture,
    Arc<tokio::sync::Semaphore>,
    tokio::task::JoinHandle<()>,
) {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let f = fixture_with(FakeRemote {
        usage_gate: Some(gate.clone()),
        ..FakeRemote::default()
    });
    let auth = |n: u32| {
        let (acc, rt, mail) = (
            format!("acc-{n}"),
            format!("rt-{n}"),
            format!("{n}@example.test"),
        );
        login(&acc, &rt, now() + DAY, &mail, "2026-12-01T00:00:00Z")
    };
    f.put_home(&auth(1));
    {
        let mut st = f.ca.load();
        f.ca.adopt_new(&mut st, &auth(2)).unwrap();
    }
    for (acc, used) in [("acc-1", 99.0), ("acc-2", 10.0)] {
        let answer = usage_answer(used, now() + 3600, 10.0, now() + 3 * DAY);
        f.remote.usage.lock().unwrap().insert(acc.into(), answer);
    }
    let ca = f.ca.clone();
    let tick = tokio::spawn(async move { ca.tick().await });
    while f.remote.usage_calls.lock().unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    (f, gate, tick)
}

#[tokio::test]
async fn rotation_turned_off_during_a_pass_moves_nothing() {
    for off in [false, true] {
        let (f, gate, tick) = asking().await;
        if off {
            f.ca.set_rotate(false).await.unwrap();
        }
        gate.add_permits(2);
        tick.await.unwrap();
        assert_eq!(f.active(), Some(if off { 1 } else { 2 }));
    }
}

#[tokio::test]
async fn a_limit_reached_while_usage_is_asked_for_stays() {
    let (f, gate, tick) = asking().await;
    let until = now() + 3600;
    f.ca.load().book.find_mut(1).unwrap().limited_until = Some(until);
    gate.add_permits(2);
    tick.await.unwrap();
    let st = f.ca.load();
    assert_eq!(st.book.find(1).unwrap().limited_until, Some(until));
}

#[tokio::test]
async fn an_answer_for_a_removed_account_leaves_nothing() {
    for fails in [false, true] {
        let (f, gate, tick) = asking().await;
        gate.add_permits(1);
        while f.remote.usage_calls.lock().unwrap().len() < 2 {
            tokio::task::yield_now().await;
        }
        f.ca.set_rotate(false).await.unwrap();
        f.ca.remove(2).await.unwrap();
        if fails {
            f.remote.usage.lock().unwrap().clear();
        }
        gate.add_permits(1);
        tick.await.unwrap();
        let st = f.ca.load();
        assert!(!st.usage.contains_key(&2) && !st.usage_failed.contains_key(&2));
    }
}

/// While a sign-in left behind waits for its turn, the account gets a newer login: that one stays.
#[tokio::test]
async fn a_left_sign_in_is_compared_when_it_is_its_turn() {
    let f = three_accounts();
    drop(f.ca.load());
    let mail = "one@example.test";
    let of = |rt: &str, at: &str| login("acc-1", rt, now() + DAY, mail, at);
    let dir = f.root.join("signed-a");
    store::make_dir(&dir).unwrap();
    let left = of("rt-left", "2026-12-20T00:00:00Z");
    store::write_private(&dir.join("auth.json"), &pretty(&left)).unwrap();
    let op = f.ca.ops.lock().await;
    let ca = f.ca.clone();
    let adopt = tokio::spawn(async move { ca.adopt_finished().await });
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    let newer = of("rt-new", "2026-12-21T00:00:00Z");
    store::write_private(&store::auth_path(&f.root, 1), &pretty(&newer)).unwrap();
    drop(op);
    adopt.await.unwrap();
    assert_eq!(f.stored(1)["tokens"]["refresh_token"], "rt-new");
    assert!(!dir.exists(), "proven older");
}

/// Two sign-ins to one account that are stored in the wrong order: the newer login stays. An account
/// that is signed out takes the older one all the same.
#[tokio::test]
async fn sign_ins_stored_out_of_order_leave_the_newer_login() {
    let f = three_accounts();
    drop(f.ca.load());
    let mail = "one@example.test";
    let left = |name: &str, rt: &str, at: &str| {
        let dir = f.root.join(name);
        store::make_dir(&dir).unwrap();
        let auth = login("acc-1", rt, now() + DAY, mail, at);
        store::write_private(&dir.join("auth.json"), &pretty(&auth)).unwrap();
        dir
    };
    let older = left("signed-a", "rt-older", "2026-12-20T00:00:00Z");
    let newer = left("signed-b", "rt-newer", "2026-12-21T00:00:00Z");
    f.ca.capture(&newer, &|| true).await.unwrap();
    f.ca.capture(&older, &|| true).await.unwrap();
    assert_eq!(f.stored(1)["tokens"]["refresh_token"], "rt-newer");
    assert_eq!(f.home_auth()["tokens"]["refresh_token"], "rt-newer");
    f.ca.load().revoked.insert(1);
    f.ca.capture(&older, &|| true).await.unwrap();
    assert_eq!(f.stored(1)["tokens"]["refresh_token"], "rt-older");
}

/// The card's sign-in ends while the disk refuses it: it says so, and the next daemon has it.
#[tokio::test]
async fn a_sign_in_that_could_not_be_stored_is_there_after_a_restart() {
    let f = three_accounts();
    drop(f.ca.load());
    fs::write(f.root.join("4"), "in the way").unwrap();
    let four = login("acc-4", "rt-4", now() + DAY, "four@example.test", "x");
    codex_signs_in(&f, &four, "");
    f.ca.login_start().await.unwrap();
    for _ in 0..100 {
        if f.ca.view()["login"]["state"] != "waiting" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(f.ca.view()["login"]["state"], "failed");
    assert!(f.ca.load().book.find(4).is_none());
    fs::remove_file(f.root.join("4")).unwrap();
    let f = f.restarted();
    f.ca.adopt_finished().await;
    assert_eq!(f.ca.load().book.find(4).unwrap().account_id, "acc-4");
    assert_eq!(f.stored(4)["tokens"]["refresh_token"], "rt-4");
}

/// A `codex` that writes the login `auth`, prints its link and then runs `end`.
fn codex_signs_in(f: &Fixture, auth: &Value, end: &str) {
    store::write_private(&f.home.join("next.json"), &pretty(auth)).unwrap();
    let script = format!(
        "#!/bin/sh\ncp '{}/next.json' \"$CODEX_HOME/auth.json\"\n\
         echo https://auth.example.test/device\necho ABCD-12345\n{end}\n",
        f.home.display()
    );
    fs::write(f.home.join("codex"), script).unwrap();
    fs::set_permissions(f.home.join("codex"), fs::Permissions::from_mode(0o755)).unwrap();
}

/// Cancelled when codex had written the login but not ended: the sign-in was done, and is kept.
#[tokio::test]
async fn a_cancel_after_the_login_was_written_loses_nothing() {
    let f = three_accounts();
    drop(f.ca.load());
    let four = login("acc-4", "rt-4", now() + DAY, "four@example.test", "x");
    codex_signs_in(&f, &four, "exec sleep 30");
    f.ca.login_start().await.unwrap();
    f.ca.login_cancel();
    for _ in 0..100 {
        if f.ca.load().book.find(4).is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(f.stored(4)["tokens"]["refresh_token"], "rt-4");
}

#[test]
fn no_token_shows_in_a_debug_line() {
    let t = store::tokens_of(&login("acc-1", "RT-secret", 1, "one@example.test", "x")).unwrap();
    let r = Refreshed {
        access_token: "AT-secret".into(),
        refresh_token: Some("RT-secret".into()),
        id_token: None,
    };
    let said = format!("{t:?} {r:?}");
    assert!(
        !said.contains("secret") && !said.contains(&t.access_token),
        "{said}"
    );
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
    let t = f.ca.on_usage_limit("1#acc-1").await.unwrap();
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
    let t = f.ca.on_usage_limit("2#acc-2").await.unwrap();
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
    // the box's own login is not adopted while it names nobody
    let nobody = of(json!({"chatgpt_user_id": "", "user_id": ""}));
    f.put_home(&nobody);
    assert_eq!(
        f.ca.logins_that_name_their_user(),
        "0 stored accounts, 0 name their user; the box's login does not name its user"
    );
    for named in [
        json!({"chatgpt_user_id": "user-x"}),
        json!({"user_id": "user-x"}),
        json!({"chatgpt_user_id": "", "user_id": "user-x"}),
    ] {
        let f = fixture();
        f.put_home(&of(named));
        assert_eq!(
            f.ca.logins_that_name_their_user(),
            "1 stored accounts, 1 name their user; the box's login names its user"
        );
        // one that is stored from before the rule
        store::write_private(&store::auth_path(&f.root, 1), &pretty(&nobody)).unwrap();
        assert_eq!(
            f.ca.logins_that_name_their_user(),
            "1 stored accounts, 0 name their user; the box's login names its user"
        );
    }
}

/// One outage for all chats: it is over when none waits any more, however each one's wait ended.
#[tokio::test]
async fn an_outage_is_told_once_for_all_chats() {
    let f = fixture();
    let ca = &f.ca;
    let (a, b, gone) = (femme_proto::Id(1), femme_proto::Id(2), femme_proto::Id(3));
    let there = |s| s != gone;
    assert!(ca.runs_out(a, there));
    assert!(!ca.runs_out(b, there) && !ca.runs_out(a, there));
    // no message of the user's in the first, one in the second
    assert!(!ca.runs_again(a, false));
    ca.waits_no_more(a);
    assert!(!ca.runs_out(b, there), "it still waits, as before");
    assert!(ca.runs_again(b, true));
    // the account is out again at once: that is news after `works again`
    ca.waits_no_more(b);
    assert!(ca.runs_out(a, there));
    // given up, not gone on
    ca.waits_no_more(a);
    assert!(ca.runs_out(b, there));
    ca.waits_no_more(b);
    // a chat that was closed while it waited does not hold the outage open
    assert!(ca.runs_out(gone, there));
    assert!(ca.runs_out(a, there));
    ca.waits_no_more(a);
    // one that waited for the account the user picked had no push, and gets none when it goes on
    assert!(!ca.runs_again(a, true));
    // after a restart nobody hears of the same outage twice
    ca.still_out(a);
    assert!(!ca.runs_out(b, there) && ca.runs_again(a, true));
}
