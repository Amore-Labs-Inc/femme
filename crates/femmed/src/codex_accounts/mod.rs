//! Codex accounts on the box: several ChatGPT logins stored by the daemon, the one codex runs on
//! switched by usage caps, and every running Codex chat moved to it live (see `docs/accounts.md`).
//!
//! The daemon owns the refresh tokens. [`store`] keeps them in private files, [`remote`] talks to
//! ChatGPT (behind a trait, so the tests never do), [`usage`] reads the windows, [`refresh`] keeps
//! the tokens fresh, [`rotate`] picks the account and [`login`] runs the device sign-in into a
//! scratch home. The chat side reads [`CodexAccounts::active_tokens`] and watches
//! [`CodexAccounts::generation`].

pub(crate) mod home;
mod login;
mod refresh;
mod remote;
mod rotate;
mod store;
#[cfg(test)]
pub(crate) mod tests;
mod usage;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use femme_proto::Sid;
use serde_json::{json, Value};
use tokio::sync::watch;

pub(crate) use self::home::{BoxLogin, Starting};
use self::remote::{Http, Remote};
use self::store::{Account, Book};
use self::usage::Cached;

/// A cap the page sets nothing for: the box moves off an account at 95 percent.
pub const CAP_DEFAULT: u8 = 95;
/// The lowest cap a user may set.
pub const CAP_MIN: u8 = 50;
/// The highest cap a user may set (100 would never move the box off in time).
pub const CAP_MAX: u8 = 99;
/// The problem an account shows when it is refused: the page's words for it.
pub const SIGN_IN_AGAIN: &str = "sign in again";
/// The problem the active account shows when every account is past its cap.
pub const PAST_EVERY_CAP: &str = "past every cap";

/// What the chat side needs to run codex as one account. Debug never shows the token.
#[derive(Clone)]
pub struct AccountTokens {
    pub number: u32,
    pub email: Option<String>,
    pub plan: Option<String>,
    pub account_id: String,
    pub access_token: String,
    /// The accounts' [generation](CodexAccounts::generation) as these were read.
    pub generation: u64,
}

impl AccountTokens {
    /// Names the account to a chat. The account id alone does not: it is the ChatGPT workspace's, the
    /// same for two people in one.
    pub fn key(&self) -> String {
        store::key(self.number, &self.account_id)
    }
}

impl fmt::Debug for AccountTokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountTokens")
            .field("number", &self.number)
            .field("plan", &self.plan)
            .field("access_token", &"<redacted>")
            .finish_non_exhaustive()
    }
}

/// A refused request, with the HTTP status the route answers with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodexError {
    /// 400: the request names no such account or a value out of range.
    BadRequest(String),
    /// 409: the request conflicts with the state (a codex process still runs).
    Conflict(String),
    /// 502: codex or ChatGPT did not do what was asked.
    Upstream(String),
}

impl CodexError {
    pub fn status(&self) -> u16 {
        match self {
            CodexError::BadRequest(_) => 400,
            CodexError::Conflict(_) => 409,
            CodexError::Upstream(_) => 502,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            CodexError::BadRequest(m) | CodexError::Conflict(m) | CodexError::Upstream(m) => m,
        }
    }
}

/// A cap from a request: `null` is the default (`None`), a number must be 50 to 99.
pub fn parse_cap(v: &Value) -> Result<Option<u8>, CodexError> {
    if v.is_null() {
        return Ok(None);
    }
    match v.as_u64() {
        Some(n) if (CAP_MIN as u64..=CAP_MAX as u64).contains(&n) => Ok(Some(n as u8)),
        _ => Err(CodexError::BadRequest(format!(
            "a cap is {CAP_MIN} to {CAP_MAX}, or null for the default"
        ))),
    }
}

/// The cap in force: the one set, else the default, kept inside the allowed range.
pub fn effective_cap(set: Option<u8>) -> u8 {
    set.unwrap_or(CAP_DEFAULT).clamp(CAP_MIN, CAP_MAX)
}

/// Unix seconds now.
pub(crate) fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The state the mutex guards. Never held across an await.
#[derive(Default)]
pub(crate) struct State {
    loaded: bool,
    /// Why `accounts.json` could not be read: writes are refused while it is set.
    broken: Option<String>,
    pub(crate) book: Book,
    /// Accounts whose refresh token was refused: they show "sign in again" until they sign in.
    pub(crate) revoked: BTreeSet<u32>,
    /// The last usage reading of each account.
    pub(crate) usage: BTreeMap<u32, Cached>,
    /// When the last usage reading of an account failed (unix seconds), until one does not.
    pub(crate) usage_failed: BTreeMap<u32, i64>,
    /// How often an account was signed in again: an answer to a question from before that is dropped.
    pub(crate) signed: BTreeMap<u32, u32>,
    /// A problem on the active account (`past every cap`), cleared when it is no longer true.
    pub(crate) problem: Option<String>,
    /// The device sign-in in progress, or the last one's result.
    pub(crate) login: Option<login::Flow>,
}

/// The daemon's Codex accounts. One per daemon, shared as an `Arc`.
pub struct CodexAccounts {
    /// The box's home: codex's login is `<home>/.codex/auth.json`.
    home: PathBuf,
    /// `<state>/codex-accounts`: the book, the accounts' auth files and pending sign-ins.
    root: PathBuf,
    remote: Arc<dyn Remote>,
    /// The `codex` a sign-in runs.
    codex: PathBuf,
    state: Mutex<State>,
    /// One multi-step operation at a time (a refresh, a switch, a tick, a sign-in's capture).
    pub(crate) ops: tokio::sync::Mutex<()>,
    generation: watch::Sender<u64>,
    /// Held while the box's `auth.json` is written, and while a codex process starts: see [`home`].
    home_lock: Arc<tokio::sync::Mutex<()>>,
    /// The last refusal in the log: its rule, and how many codex processes were alive.
    refused: Mutex<Option<(&'static str, usize)>>,
    /// Refusals of either rule since the start, whether or not they were logged.
    refusals: std::sync::atomic::AtomicUsize,
    alive: home::Alive,
    /// What the phone was told of the time in which no account has room.
    outage: Mutex<Outage>,
}

/// Every chat meets the same limit, and the phone hears of it once for all of them.
#[derive(Default)]
struct Outage {
    /// The chats whose messages wait.
    chats: HashSet<Sid>,
    /// The phone heard of it, and that is not over ([`Outage::over`]).
    told: bool,
    /// The phone heard that one of the user's own messages goes on.
    over: bool,
}

/// How long the user's own switch holds an account, and how long the line about an early end shows.
const HOLD_SECS: i64 = 2 * 3600;

impl CodexAccounts {
    /// The daemon's accounts over the box's `home` and the daemon's `state_dir`. Nothing is read
    /// until the first call that needs the book.
    pub fn new(home: PathBuf, state_dir: PathBuf) -> Arc<CodexAccounts> {
        Self::with_remote(
            home,
            state_dir,
            Arc::new(Http::new()),
            "codex".into(),
            home::alive,
        )
    }

    pub(crate) fn with_remote(
        home: PathBuf,
        state_dir: PathBuf,
        remote: Arc<dyn Remote>,
        codex: PathBuf,
        alive: home::Alive,
    ) -> Arc<CodexAccounts> {
        Arc::new(CodexAccounts {
            home,
            root: state_dir.join("codex-accounts"),
            remote,
            codex,
            state: Mutex::default(),
            ops: tokio::sync::Mutex::new(()),
            outage: Mutex::default(),
            generation: watch::channel(0).0,
            home_lock: Arc::default(),
            refused: Mutex::default(),
            refusals: Default::default(),
            alive,
        })
    }

    /// Messages of chat `sid` wait since no account has room: whether the phone is to hear of it, as of
    /// the first chat that says so. `there`: whether a chat is still there to wait.
    pub(crate) fn runs_out(&self, sid: Sid, there: impl Fn(Sid) -> bool) -> bool {
        let mut o = self.outage.lock().unwrap();
        o.chats.retain(|s| *s == sid || there(*s));
        if o.chats.is_empty() {
            *o = Outage::default();
        }
        if !o.chats.insert(sid) || o.told && !o.over {
            return false;
        }
        (o.told, o.over) = (true, false);
        true
    }

    /// Chat `sid` waited when the last daemon ended, which told the phone.
    pub(crate) fn still_out(&self, sid: Sid) {
        let mut o = self.outage.lock().unwrap();
        o.chats.insert(sid);
        o.told = true;
    }

    /// An account has room again for chat `sid`, `own`: a message of the user's waited in it. Whether
    /// that is news for them.
    pub(crate) fn runs_again(&self, sid: Sid, own: bool) -> bool {
        let mut o = self.outage.lock().unwrap();
        own && o.told && o.chats.contains(&sid) && !std::mem::replace(&mut o.over, true)
    }

    /// Whether messages of chat `sid` wait since every account is out.
    pub(crate) fn is_out(&self, sid: Sid) -> bool {
        self.outage.lock().unwrap().chats.contains(&sid)
    }

    /// Nothing waits in chat `sid` any more, however that came.
    pub(crate) fn waits_no_more(&self, sid: Sid) {
        let mut o = self.outage.lock().unwrap();
        if o.chats.remove(&sid) && o.chats.is_empty() {
            *o = Outage::default();
        }
    }

    /// The generation: bumped on every switch and on every token change of the active account. A
    /// chat compares it with the one it applied and re-applies the tokens when they differ.
    pub fn generation(&self) -> watch::Receiver<u64> {
        self.generation.subscribe()
    }

    fn bump(&self) {
        self.generation.send_modify(|g| *g += 1);
    }

    /// The state, loaded on first use. A guard: never hold it across an await.
    pub(crate) fn load(&self) -> MutexGuard<'_, State> {
        let mut st = lock(&self.state);
        if st.loaded {
            return st;
        }
        st.loaded = true;
        match store::read_book(&self.root) {
            Ok(Some(book)) => st.book = book,
            Ok(None) => {}
            Err(e) => {
                tracing::error!("codex accounts: {e}");
                st.broken = Some(e);
                return st;
            }
        }
        if st.book.accounts.is_empty() {
            // First run: the box's own login becomes account 1, the active one.
            if let Some(auth) = store::read_home_auth(&self.home) {
                if let Err(e) = self.adopt_new(&mut st, &auth) {
                    tracing::error!("codex accounts: adopting the box's login failed: {e}");
                }
            }
        }
        self.first_people(&mut st);
        self.note_box(&mut st);
        st
    }

    /// A book from before [`Book::people`]: the one account of a workspace, when it says whose it is,
    /// is the person that was there; with two of them that is not certain.
    fn first_people(&self, st: &mut State) {
        if st.book.people.is_some() {
            return;
        }
        let mut people = BTreeMap::new();
        for a in &st.book.accounts {
            let auth = store::read_auth(&store::auth_path(&self.root, a.number)).ok();
            let who = auth.as_ref().and_then(store::tokens_of);
            let who = who.as_ref().and_then(refresh::user_of);
            people
                .entry(a.account_id.clone())
                .and_modify(|p| *p = None)
                .or_insert(who);
        }
        let none = people.is_empty();
        st.book.people = Some(people);
        if none {
            return;
        }
        if let Err(e) = self.persist(st) {
            tracing::warn!("codex accounts: {e}");
        }
    }

    /// Writes the book, unless it could not be read in the first place.
    pub(crate) fn persist(&self, st: &State) -> Result<(), String> {
        match &st.broken {
            Some(e) => Err(format!("accounts.json cannot be read: {e}")),
            None => store::write_book(&self.root, &st.book),
        }
    }

    /// Stores `auth` as a new account (the next number), makes it active when nothing is, and
    /// writes the book. The auth file goes first, so a crash leaves at worst an unlisted folder.
    pub(crate) fn adopt_new(&self, st: &mut State, auth: &Value) -> Result<u32, String> {
        let t = store::tokens_of(auth).ok_or("the login has no tokens")?;
        refresh::user_of(&t).ok_or(home::NAMELESS)?;
        let (email, plan) = refresh::identity(t.id_token.as_deref().unwrap_or(""));
        let n = st.book.next_number();
        store::write_private(&store::auth_path(&self.root, n), &pretty(auth))?;
        st.book.accounts.push(Account {
            number: n,
            email,
            plan,
            account_id: t.account_id,
            added: now(),
            five_hour_cap: None,
            weekly_cap: None,
            disabled: false,
            limited_until: None,
        });
        st.book.last_number = n;
        if st.book.active.is_none() {
            st.book.active = Some(n);
        }
        self.persist(st)?;
        Ok(n)
    }

    /// The tokens codex should run on now: the active account's, refreshed first when its access
    /// token expires within ten minutes. Err when no account is active or it needs a sign-in.
    pub async fn active_tokens(&self) -> Result<AccountTokens, String> {
        let _op = self.ops.lock().await;
        let active = self.load().book.active;
        let n = active.ok_or("no Codex account is active")?;
        self.fresh(n).await
    }

    /// The active account's [`AccountTokens::key`], when one is active.
    pub(crate) fn active_key(&self) -> Option<String> {
        let st = self.load();
        let n = st.book.active?;
        st.book.find(n).map(|a| store::key(n, &a.account_id))
    }

    /// Fresh tokens of the account `key`, active or not, for a chat whose access token
    /// `refused` was not taken: refreshed also when it had not run out, but only when it is still
    /// the newest (another chat may have asked first). `None` when it is not known which one that was
    /// (a daemon since): then it may be the newest.
    pub(crate) async fn tokens_after(
        &self,
        key: &str,
        refused: Option<&str>,
    ) -> Result<AccountTokens, String> {
        let _op = self.ops.lock().await;
        let n = self.load().book.by_key(key).map(|a| a.number);
        let n = n.ok_or("the chat's account is not stored any more")?;
        let had = self.tokens(n).ok().map(|t| t.access_token);
        let t = self.fresh(n).await?;
        if refused.or(had.as_deref()) != Some(&t.access_token) {
            return Ok(t);
        }
        self.refresh_now(n).await?;
        self.tokens(n)
    }

    /// Account `n`'s tokens for a request, with the book's details. Err when it is refused or unknown.
    pub(crate) fn tokens(&self, n: u32) -> Result<AccountTokens, String> {
        let st = self.load();
        if st.revoked.contains(&n) {
            return Err(SIGN_IN_AGAIN.into());
        }
        let account = st.book.find(n).ok_or_else(|| format!("no account {n}"))?;
        let auth = store::read_auth(&store::auth_path(&self.root, n))?;
        let t = store::tokens_of(&auth).ok_or(SIGN_IN_AGAIN)?;
        Ok(AccountTokens {
            generation: *self.generation.borrow(),
            number: n,
            email: account.email.clone(),
            plan: account.plan.clone(),
            account_id: t.account_id,
            access_token: t.access_token,
        })
    }

    /// The accounts window as the page reads it: `accounts`, `active`, `rotate` and `login`.
    pub fn view(&self) -> Value {
        let st = self.load();
        let now = now();
        let rows: Vec<Value> = st
            .book
            .accounts
            .iter()
            .map(|a| {
                let active = st.book.active == Some(a.number);
                let signed_in = !st.revoked.contains(&a.number)
                    && store::auth_path(&self.root, a.number).is_file();
                let problem = if !signed_in {
                    Some(SIGN_IN_AGAIN.to_string())
                } else if active {
                    st.problem.clone()
                } else {
                    None
                };
                let cached = st.usage.get(&a.number);
                json!({
                    "number": a.number,
                    "email": a.email,
                    "plan": a.plan,
                    "active": active,
                    "disabled": a.disabled,
                    "signed_in": signed_in,
                    "problem": problem,
                    "usage": cached.map(Cached::json),
                    "usage_at": cached.map(|c| c.at),
                    "caps": {
                        "five_hour": effective_cap(a.five_hour_cap),
                        "weekly": effective_cap(a.weekly_cap),
                    },
                    "cap_set": {"five_hour": a.five_hour_cap, "weekly": a.weekly_cap},
                    "limited": a.limited_until.is_some_and(|t| t > now),
                })
            })
            .collect();
        json!({
            "accounts": rows,
            "active": st.book.active,
            "rotate": st.book.rotate,
            "hold": st.book.hold.as_ref().filter(|h| h.until > now),
            "hold_ended": st.book.hold_ended.as_ref().filter(|h| h.at + HOLD_SECS > now),
            "login": login::view(&st),
        })
    }
}

impl CodexAccounts {
    /// Makes account `n` the one the box runs on. An account that is signed out cannot be made
    /// active. This is the user's own switch: it holds the account for [`HOLD_SECS`], from now when
    /// it was active already.
    pub async fn switch(&self, n: u32) -> Result<(), CodexError> {
        let _op = self.ops.lock().await;
        let (known, active, refused) = {
            let st = self.load();
            (
                st.book.find(n).is_some(),
                st.book.active,
                st.revoked.contains(&n),
            )
        };
        if !known {
            return Err(CodexError::BadRequest(format!("no account {n}")));
        }
        if refused {
            return Err(CodexError::Conflict(format!(
                "account {n} must sign in again first"
            )));
        }
        // the box may have been refused the account it is meant to run on
        if active != Some(n) || self.box_login().await.key != self.active_key() {
            self.switch_to(n).await.map_err(CodexError::Upstream)?;
        }
        let mut st = self.load();
        st.book.hold = Some(store::Hold {
            account: n,
            until: now() + HOLD_SECS,
        });
        st.book.hold_ended = None;
        self.persist(&st).map_err(CodexError::Upstream)
    }

    /// Gives the account the user holds back to the rotation, whose rule applies at once.
    pub async fn release(&self) -> Result<(), CodexError> {
        let _op = self.ops.lock().await;
        {
            let mut st = self.load();
            st.book.hold = None;
            self.persist(&st).map_err(CodexError::Upstream)?;
        }
        self.settle_if_rotating().await;
        Ok(())
    }

    /// Sets account `n`'s caps: `None` leaves a cap as it is, `Some(None)` is the default. The rule
    /// is applied at once when rotation is on.
    pub async fn set_caps(
        &self,
        n: u32,
        five_hour: Option<Option<u8>>,
        weekly: Option<Option<u8>>,
    ) -> Result<(), CodexError> {
        let _op = self.ops.lock().await;
        {
            let mut st = self.load();
            let a = st
                .book
                .find_mut(n)
                .ok_or_else(|| CodexError::BadRequest(format!("no account {n}")))?;
            if let Some(c) = five_hour {
                a.five_hour_cap = c;
            }
            if let Some(c) = weekly {
                a.weekly_cap = c;
            }
            self.persist(&st).map_err(CodexError::Upstream)?;
        }
        self.settle_if_rotating().await;
        Ok(())
    }

    /// Takes account `n` in or out of rotation. Disabling the active account moves the box off it
    /// even with rotation off: that is the user's own switch.
    pub async fn set_disabled(&self, n: u32, disabled: bool) -> Result<(), CodexError> {
        let _op = self.ops.lock().await;
        let (active, rotate) = {
            let mut st = self.load();
            let a = st
                .book
                .find_mut(n)
                .ok_or_else(|| CodexError::BadRequest(format!("no account {n}")))?;
            a.disabled = disabled;
            self.persist(&st).map_err(CodexError::Upstream)?;
            (st.book.active, st.book.rotate)
        };
        if rotate || (disabled && active == Some(n)) {
            self.settle_logged().await;
        }
        Ok(())
    }

    /// Turns the automatic rotation on or off. On applies the rule at once.
    pub async fn set_rotate(&self, on: bool) -> Result<(), CodexError> {
        let _op = self.ops.lock().await;
        {
            let mut st = self.load();
            st.book.rotate = on;
            self.persist(&st).map_err(CodexError::Upstream)?;
        }
        if on {
            self.settle_logged().await;
        }
        Ok(())
    }

    /// Removes account `n` and its login. From the active one the box goes to another account, or is left
    /// without a login when none can be used; only while no codex process is alive.
    pub async fn remove(&self, n: u32) -> Result<(), CodexError> {
        let _op = self.ops.lock().await;
        let active = {
            let st = self.load();
            if st.book.find(n).is_none() {
                return Err(CodexError::BadRequest(format!("no account {n}")));
            }
            st.book.active == Some(n)
        };
        if active {
            self.leave(n).await.map_err(CodexError::Conflict)?;
        }
        // its sign-ins that could not be stored go with it, or the next start brings it back
        let left = self.left_of(n);
        {
            let mut st = self.load();
            // a book from before the field
            st.book.last_number = st.book.next_number() - 1;
            st.usage_failed.remove(&n);
            st.book.accounts.retain(|a| a.number != n);
            st.revoked.remove(&n);
            st.usage.remove(&n);
            self.persist(&st).map_err(CodexError::Upstream)?;
        }
        for dir in left {
            let _ = std::fs::remove_dir_all(dir);
        }
        store::remove_account_dir(&self.root, n).map_err(CodexError::Upstream)
    }

    /// Takes the box off account `n`: onto the best other account, else any other that works, else none.
    async fn leave(&self, n: u32) -> Result<(), String> {
        self.none_alive("the box runs on this account")?;
        if self.switch_to_best(&[n]).await?.is_some() {
            return Ok(());
        }
        let others: Vec<u32> = {
            let st = self.load();
            let usable = |a: &&Account| a.number != n && !a.disabled;
            let all = st.book.accounts.iter().filter(usable);
            all.map(|a| a.number).collect()
        };
        for other in others {
            match self.switch_to(other).await {
                Ok(_) => return Ok(()),
                Err(e) => tracing::warn!("codex accounts: account {other} cannot be used: {e}"),
            }
        }
        self.clear_box(n).await?;
        self.set_active(None)?;
        self.bump();
        Ok(())
    }

    /// The rotation rule when rotation is on; caller holds `ops`.
    pub(super) async fn settle_if_rotating(&self) {
        if self.load().book.rotate {
            self.settle_logged().await;
        }
    }

    /// [`CodexAccounts::settle`], its failure logged: the page's next read shows the state either way.
    async fn settle_logged(&self) {
        if let Err(e) = self.settle().await {
            tracing::warn!("codex accounts: rotation: {e}");
        }
    }
}

/// `v` as the pretty JSON the files hold.
pub(crate) fn pretty(v: &Value) -> Vec<u8> {
    serde_json::to_vec_pretty(v).unwrap_or_default()
}

/// The mutex lock, past poisoning: the state is plain data, always whole.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
