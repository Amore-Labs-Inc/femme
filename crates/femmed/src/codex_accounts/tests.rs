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
pub(super) fn login(account_id: &str, refresh: &str, exp: i64, email: &str, last: &str) -> Value {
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

