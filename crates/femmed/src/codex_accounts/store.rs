//! The files under `<state>/codex-accounts/`: `accounts.json` (the book: every account without its
//! tokens) and `<n>/auth.json` (an account's codex-format login: the only place its tokens live).
//! The box's own `<home>/.codex/auth.json` is what codex reads; the daemon writes it on a switch.
//!
//! Every write goes to a temp file made with mode 600 and is renamed over the old one, so a crash
//! leaves the old file whole. Directories the daemon creates are mode 700. Nothing here logs.

use std::collections::BTreeMap;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// One account as the book keeps it. Caps are `None` for the default; the rest is as the page shows.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub number: u32,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub plan: Option<String>,
    pub account_id: String,
    #[serde(default)]
    pub added: i64,
    #[serde(default)]
    pub five_hour_cap: Option<u8>,
    #[serde(default)]
    pub weekly_cap: Option<u8>,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub limited_until: Option<i64>,
}

/// `accounts.json`: the accounts, the active one's number and whether the box rotates by itself.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Book {
    #[serde(default)]
    pub accounts: Vec<Account>,
    /// The highest number ever given, also when that account is gone: a chat names its account by
    /// number, so one is never given twice.
    #[serde(default)]
    pub last_number: u32,
    #[serde(default)]
    pub active: Option<u32>,
    /// For each ChatGPT workspace the person whose login the box's `auth.json` held last, also when
    /// that account is gone; `None` where that is not certain. No map: a book from before it.
    #[serde(default)]
    pub people: Option<BTreeMap<String, Option<String>>>,
    #[serde(default = "yes")]
    pub rotate: bool,
    /// The account the user switched to by hand, kept whatever the caps say.
    #[serde(default)]
    pub hold: Option<Hold>,
    /// How the last hold ended, when that was before its time.
    #[serde(default)]
    pub hold_ended: Option<HoldEnded>,
}

/// The user's hold on an account, until a unix time.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Hold {
    pub account: u32,
    pub until: i64,
}

/// A hold that ended early: when, and why in words.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct HoldEnded {
    pub account: u32,
    pub at: i64,
    pub why: String,
}

fn yes() -> bool {
    true
}

impl Default for Book {
    fn default() -> Book {
        Book {
            accounts: Vec::new(),
            last_number: 0,
            active: None,
            people: None,
            rotate: true,
            hold: None,
            hold_ended: None,
        }
    }
}

impl Book {
    pub fn find(&self, n: u32) -> Option<&Account> {
        self.accounts.iter().find(|a| a.number == n)
    }

    /// Whether the user holds account `n` now.
    pub fn held(&self, n: u32, now: i64) -> bool {
        self.hold
            .as_ref()
            .is_some_and(|h| h.account == n && h.until > now)
    }

    pub fn find_mut(&mut self, n: u32) -> Option<&mut Account> {
        self.accounts.iter_mut().find(|a| a.number == n)
    }

    /// The account a [`key`] names.
    pub fn by_key(&self, k: &str) -> Option<&Account> {
        self.accounts
            .iter()
            .find(|a| key(a.number, &a.account_id) == k)
    }

    /// The number a new account takes: one past the highest ever given.
    pub fn next_number(&self) -> u32 {
        let stored = self.accounts.iter().map(|a| a.number).max().unwrap_or(0);
        stored.max(self.last_number) + 1
    }
}

/// Account `n` with ChatGPT account id `account_id`, as one word.
pub fn key(n: u32, account_id: &str) -> String {
    format!("{n}#{account_id}")
}

/// The token fields of a codex auth.json (`tokens`). Debug shows no token.
#[derive(Clone, PartialEq, Eq)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    pub id_token: Option<String>,
    pub account_id: String,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tokens").finish_non_exhaustive()
    }
}

/// The tokens in a codex-format auth.json, or `None` when one of the required fields is missing.
pub fn tokens_of(auth: &Value) -> Option<Tokens> {
    let field = |k: &str| auth["tokens"][k].as_str().filter(|s| !s.is_empty());
    Some(Tokens {
        access_token: field("access_token")?.to_owned(),
        refresh_token: field("refresh_token")?.to_owned(),
        id_token: field("id_token").map(str::to_owned),
        account_id: field("account_id")?.to_owned(),
    })
}

/// Puts new tokens into a codex auth.json, keeping every other key codex wrote. `id_token` and
/// `refresh_token` stay as they are when the refresh did not send them.
pub fn put_tokens(
    auth: &mut Value,
    access: &str,
    refresh: Option<&str>,
    id: Option<&str>,
    at: &str,
) {
    if !auth["tokens"].is_object() {
        auth["tokens"] = json!({});
    }
    auth["tokens"]["access_token"] = json!(access);
    if let Some(r) = refresh {
        auth["tokens"]["refresh_token"] = json!(r);
    }
    if let Some(i) = id {
        auth["tokens"]["id_token"] = json!(i);
    }
    auth["last_refresh"] = json!(at);
}

pub fn book_path(root: &Path) -> PathBuf {
    root.join("accounts.json")
}

pub fn auth_path(root: &Path, n: u32) -> PathBuf {
    root.join(n.to_string()).join("auth.json")
}

/// Where codex keeps the box's login.
pub fn home_auth(home: &Path) -> PathBuf {
    home.join(".codex").join("auth.json")
}

/// The book, or `None` when there is no file yet. An unreadable file is an error, never a reset.
pub fn read_book(root: &Path) -> Result<Option<Book>, String> {
    match fs::read(book_path(root)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| "accounts.json is not valid JSON".to_owned()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("accounts.json: {e}")),
    }
}

pub fn write_book(root: &Path, book: &Book) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(book).map_err(|_| "accounts.json: encode".to_owned())?;
    write_private(&book_path(root), &text)
}

/// An auth.json on disk, or why it could not be read (never its contents).
pub fn read_auth(path: &Path) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|_| format!("{} is not valid JSON", path.display()))
}

/// The box's auth.json when it is there and parses; the caller never learns why it did not.
pub fn read_home_auth(home: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(home_auth(home)).ok()?).ok()
}

/// Writes `bytes` to `path` through a temp file beside it: mode 600 from the first byte, then renamed.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path.parent().ok_or("no folder for a private file")?;
    make_dir(dir)?;
    let tmp = path.with_extension("json.tmp");
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(fail)?;
        f.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(fail)?;
        f.write_all(bytes).map_err(fail)?;
        f.sync_all().map_err(fail)?;
    }
    fs::rename(&tmp, path).map_err(fail)?;
    // the rename too: after a power cut the old file would be back, its refresh token used
    if let Err(e) = fs::File::open(dir).and_then(|d| d.sync_all()) {
        // the file is there, and is what everybody reads now
        tracing::warn!("{}: its folder was not synced: {e}", path.display());
    }
    Ok(())
}

/// Creates `dir` (and its parents) with mode 700 when it is missing; an existing one is left alone.
pub fn make_dir(dir: &Path) -> Result<(), String> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))
}

/// Deletes an account's folder (its auth.json with it); a folder that is already gone is fine.
pub fn remove_account_dir(root: &Path, n: u32) -> Result<(), String> {
    match fs::remove_dir_all(root.join(n.to_string())) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("account {n}: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(p: &Path) -> u32 {
        fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn the_book_round_trips_and_its_files_are_private() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("codex-accounts");
        assert_eq!(read_book(&root).unwrap(), None);
        let book = Book {
            accounts: vec![Account {
                number: 1,
                email: Some("a@example.test".into()),
                plan: Some("plus".into()),
                account_id: "acc-1".into(),
                added: 1_797_000_000,
                five_hour_cap: Some(90),
                weekly_cap: None,
                disabled: true,
                limited_until: Some(1_797_500_000),
            }],
            last_number: 3,
            active: Some(1),
            people: Some([("acc-1".into(), Some("a".into())), ("acc-2".into(), None)].into()),
            rotate: false,
            hold: None,
            hold_ended: None,
        };
        write_book(&root, &book).unwrap();
        assert_eq!(read_book(&root).unwrap(), Some(book));
        assert_eq!(mode(&root), 0o700);
        assert_eq!(mode(&book_path(&root)), 0o600);
        assert!(!root.join("accounts.json.tmp").exists());
    }

    #[test]
    fn an_auth_file_is_written_private_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = auth_path(&dir.path().join("codex-accounts"), 2);
        write_private(&path, br#"{"tokens":{}}"#).unwrap();
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
        assert_eq!(read_auth(&path).unwrap(), json!({"tokens": {}}));
        // A later write replaces the file whole, through the same private mode.
        write_private(&path, br#"{"tokens":{"x":1}}"#).unwrap();
        assert_eq!(mode(&path), 0o600);
        assert_eq!(read_auth(&path).unwrap()["tokens"]["x"], 1);
        remove_account_dir(&dir.path().join("codex-accounts"), 2).unwrap();
        assert!(!path.exists());
        remove_account_dir(&dir.path().join("codex-accounts"), 2).unwrap();
    }

    #[test]
    fn a_damaged_book_is_an_error_not_an_empty_book() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(book_path(dir.path()), "{not json").unwrap();
        let err = read_book(dir.path()).unwrap_err();
        assert!(
            !err.contains("not json"),
            "error must not echo the file: {err}"
        );
    }

    #[test]
    fn tokens_are_read_and_replaced_without_touching_other_keys() {
        let mut auth = json!({
            "auth_mode": "chatgpt", "OPENAI_API_KEY": null, "last_refresh": "old",
            "tokens": {"id_token": "i1", "access_token": "a1", "refresh_token": "r1", "account_id": "acc"}
        });
        let t = tokens_of(&auth).unwrap();
        assert_eq!(
            (t.access_token.as_str(), t.account_id.as_str()),
            ("a1", "acc")
        );
        assert_eq!(t.id_token.as_deref(), Some("i1"));
        put_tokens(&mut auth, "a2", Some("r2"), None, "now");
        assert_eq!(auth["tokens"]["access_token"], "a2");
        assert_eq!(auth["tokens"]["refresh_token"], "r2");
        assert_eq!(auth["tokens"]["id_token"], "i1");
        assert_eq!(auth["auth_mode"], "chatgpt");
        assert_eq!(auth["last_refresh"], "now");
        assert_eq!(tokens_of(&json!({"tokens": {"access_token": "a"}})), None);
    }
}
