//! Token upkeep. An access token is refreshed when it expires within ten minutes (its JWT `exp`).
//! Codex may refresh the box's own login by itself, so before the daemon refreshes the active
//! account it adopts codex's copy when that is the same account with a newer refresh token.

use base64::Engine as _;
use chrono::{DateTime, Utc};
use serde_json::Value;

use super::remote::{Failure, Refreshed};
use super::store;
use super::{lock, now, pretty, AccountTokens, CodexAccounts, SIGN_IN_AGAIN};

/// An access token this close to its `exp` is refreshed before it is used.
pub const EXPIRY_MARGIN_SECS: i64 = 600;

/// The payload of a JWT, unverified: the claims the daemon reads, never trusted for more.
pub fn claims(jwt: &str) -> Option<Value> {
    let payload = jwt.split('.').nth(1)?;
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    serde_json::from_slice(&raw).ok()
}

/// Whether an access token expires within [`EXPIRY_MARGIN_SECS`]. One without a readable `exp` counts as expiring.
pub fn expires_soon(access: &str, now: i64) -> bool {
    match claims(access).and_then(|c| c["exp"].as_i64()) {
        Some(exp) => exp - now < EXPIRY_MARGIN_SECS,
        None => true,
    }
}

/// The ChatGPT user a login is of, as its tokens say. An empty name is no name.
pub(super) fn user_of(t: &store::Tokens) -> Option<String> {
    let of = |jwt: &str| {
        let auth = claims(jwt)?["https://api.openai.com/auth"].take();
        ["chatgpt_user_id", "user_id"]
            .iter()
            .filter_map(|k| auth[k].as_str())
            .find(|id| !id.trim().is_empty())
            .map(str::to_owned)
    };
    t.id_token
        .as_deref()
        .and_then(of)
        .or_else(|| of(&t.access_token))
}

/// The email and plan of an id token: `email`, and `chatgpt_plan_type` under the OpenAI auth claim.
pub fn identity(id_token: &str) -> (Option<String>, Option<String>) {
    let c = claims(id_token).unwrap_or(Value::Null);
    let email = c["email"].as_str().map(str::to_owned);
    let plan = c["https://api.openai.com/auth"]["chatgpt_plan_type"]
        .as_str()
        .map(str::to_owned);
    (email, plan)
}

/// Whether two logins are of one ChatGPT user. No when either does not say whose it is.
pub(super) fn same_person(a: &store::Tokens, b: &store::Tokens) -> bool {
    matches!((user_of(a), user_of(b)), (Some(a), Some(b)) if a == b)
}

/// `last_refresh` of a codex auth.json as a time, when it parses.
pub(super) fn refreshed_at(auth: &Value) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(auth["last_refresh"].as_str()?)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

impl CodexAccounts {
    /// Tokens for account `n` ready to use: adopt codex's copy if it is newer, refresh when the
    /// access token is near its end, then read them.
    pub(super) async fn fresh(&self, n: u32) -> Result<AccountTokens, String> {
        self.adopt_home(n)?;
        let auth = store::read_auth(&store::auth_path(&self.root, n))?;
        let expiring = store::tokens_of(&auth).is_none_or(|t| expires_soon(&t.access_token, now()));
        if expiring {
            self.refresh_now(n).await?;
        }
        self.tokens(n)
    }

    /// If account `n` is the active one and codex's auth.json holds the same account with another,
    /// newer refresh token, takes codex's tokens (its copy is the one codex rotated). `true` when
    /// something changed. Never touches a non-active account.
    pub(super) fn adopt_home(&self, n: u32) -> Result<bool, String> {
        if self.load().book.active != Some(n) {
            return Ok(false);
        }
        let Some(home) = store::read_home_auth(&self.home) else {
            return Ok(false);
        };
        let Some(theirs) = store::tokens_of(&home) else {
            return Ok(false);
        };
        let path = store::auth_path(&self.root, n);
        let ours = store::read_auth(&path).ok();
        let same_account = self.is_login_of(n, &theirs);
        let ours_tokens = ours.as_ref().and_then(store::tokens_of);
        let differs = ours_tokens
            .as_ref()
            .is_none_or(|t| t.refresh_token != theirs.refresh_token);
        // Newer by `last_refresh`; an unreadable one on our side loses to theirs.
        let newer = match ours.as_ref().and_then(refreshed_at) {
            Some(ours_at) => refreshed_at(&home).is_some_and(|t| t >= ours_at),
            None => true,
        };
        if !same_account || !differs || !newer {
            return Ok(false);
        }
        store::write_private(&path, &pretty(&home))?;
        lock(&self.state).revoked.remove(&n);
        self.bump_if_active(n);
        Ok(true)
    }

    /// Whether `t` is a login of account `n`: the same workspace and the same person.
    pub(super) fn is_login_of(&self, n: u32, t: &store::Tokens) -> bool {
        let same = |a: &store::Account| a.account_id == t.account_id;
        if !self.load().book.find(n).is_some_and(same) {
            return false;
        }
        let ours = store::read_auth(&store::auth_path(&self.root, n)).ok();
        let ours = ours.as_ref().and_then(store::tokens_of);
        ours.is_some_and(|ours| same_person(&ours, t))
    }

    /// The account `t` is a login of.
    pub(super) fn account_of(&self, t: &store::Tokens) -> Option<u32> {
        let numbers: Vec<u32> = self.load().book.accounts.iter().map(|a| a.number).collect();
        numbers.into_iter().find(|n| self.is_login_of(*n, t))
    }

    /// Refreshes account `n` now. A refused refresh token is tried once more after adopting codex's
    /// copy (codex may have rotated it first); if it is still refused, the account is signed out.
    pub(super) async fn refresh_now(&self, n: u32) -> Result<(), String> {
        for attempt in 0..2 {
            let auth = store::read_auth(&store::auth_path(&self.root, n))?;
            let token = store::tokens_of(&auth).ok_or(SIGN_IN_AGAIN)?.refresh_token;
            match self.remote.refresh(&token).await {
                Ok(r) => {
                    self.store_refreshed(n, auth, r).await?;
                    lock(&self.state).revoked.remove(&n);
                    return Ok(());
                }
                Err(Failure::Revoked | Failure::Unauthorized) => {
                    if attempt == 0 && self.adopt_home(n)? {
                        continue;
                    }
                    lock(&self.state).revoked.insert(n);
                    return Err(SIGN_IN_AGAIN.into());
                }
                Err(Failure::Other(e)) => return Err(e),
            }
        }
        Err(SIGN_IN_AGAIN.into())
    }

    /// Writes refreshed tokens into account `n`'s auth file, the book's identity when the answer
    /// carries an id token, and the home auth.json too when `n` is active.
    /// The box not taking them does not lose them: they are stored, and its chats are given them.
    async fn store_refreshed(&self, n: u32, mut auth: Value, r: Refreshed) -> Result<(), String> {
        let at = Utc::now().to_rfc3339();
        store::put_tokens(
            &mut auth,
            &r.access_token,
            r.refresh_token.as_deref(),
            r.id_token.as_deref(),
            &at,
        );
        store::write_private(&store::auth_path(&self.root, n), &pretty(&auth))?;
        let active = {
            let mut st = self.load();
            if let Some(id) = r.id_token.as_deref() {
                let (email, plan) = identity(id);
                if let Some(a) = st.book.find_mut(n) {
                    if email.is_some() {
                        a.email = email;
                    }
                    if plan.is_some() {
                        a.plan = plan;
                    }
                }
                // the email and plan alone: the box's login must not wait for them
                if let Err(e) = self.persist(&st) {
                    tracing::warn!("codex accounts: account {n}: {e}");
                }
            }
            st.book.active == Some(n)
        };
        if active {
            if let Err(e) = self.put_on_box(&auth).await {
                tracing::warn!("codex accounts: account {n}: new tokens not on the box: {e}");
            }
            self.bump();
        }
        Ok(())
    }

    fn bump_if_active(&self, n: u32) {
        if self.load().book.active == Some(n) {
            self.bump();
        }
    }
}

impl CodexAccounts {
    /// How many stored logins there are, how many of them name their ChatGPT user, and whether the
    /// box's own does. Counts only, for the log at the daemon's start: never whose they are.
    pub(super) fn logins_that_name_their_user(&self) -> String {
        let names = |auth: &Value| store::tokens_of(auth).is_some_and(|t| user_of(&t).is_some());
        let numbers: Vec<u32> = {
            let st = self.load();
            st.book.accounts.iter().map(|a| a.number).collect()
        };
        let named = numbers
            .iter()
            .filter_map(|n| store::read_auth(&store::auth_path(&self.root, *n)).ok())
            .filter(&names)
            .count();
        let own = match store::read_home_auth(&self.home) {
            None => "there is no login on the box",
            Some(auth) if names(&auth) => "the box's login names its user",
            Some(_) => "the box's login does not name its user",
        };
        format!(
            "{} stored accounts, {named} name their user; {own}",
            numbers.len()
        )
    }
}
