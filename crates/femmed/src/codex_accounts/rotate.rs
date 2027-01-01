//! Which account the box runs on. Every minute: read each account's usage, then move off the active
//! account when it is past its cap (5h or 7d), disabled, signed out or limited, to the eligible
//! account whose weekly window resets soonest ("consume-first"). A usage limit that a chat hits
//! mid-turn moves the box the same way at once. With no account left, the active one stays with
//! the problem `past every cap`, and [`CodexAccounts::soonest_reset`] says when one frees up.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use super::remote::Failure;
use super::store::{Account, HoldEnded};
use super::usage::Cached;
use super::{
    effective_cap, lock, now, store, AccountTokens, CodexAccounts, State, PAST_EVERY_CAP,
    SIGN_IN_AGAIN,
};

/// How often the rotation looks.
const TICK: Duration = Duration::from_secs(60);
/// How long a limited account stays out when its weekly reset is not known.
const LIMIT_HOLD_SECS: i64 = 3600;

fn limited(a: &Account, now: i64) -> bool {
    a.limited_until.is_some_and(|t| t > now)
}

/// Whether a reading has room under the account's caps (a window the reading lacks counts as empty).
fn has_room(c: &Cached, a: &Account) -> bool {
    c.used("5h").unwrap_or(0.0) < f64::from(effective_cap(a.five_hour_cap))
        && c.used("7d").unwrap_or(0.0) < f64::from(effective_cap(a.weekly_cap))
}

/// Whether the account is at or past one of its caps by its last reading.
fn over_cap(c: &Cached, a: &Account) -> bool {
    !has_room(c, a)
}

/// Whether the box must leave `a`: it is out, or past a cap while the user does not hold it.
fn must_leave(st: &State, a: &Account, now: i64) -> bool {
    out(st, a, now).is_some()
        || (!st.book.held(a.number, now) && st.usage.get(&a.number).is_some_and(|c| over_cap(c, a)))
}

/// Why `a` cannot be run on at all, held by the user or not: disabled, signed out, or a window used
/// up (a refused turn, or a reading of 100%).
fn out(st: &State, a: &Account, now: i64) -> Option<&'static str> {
    let full = |label: &str| {
        st.usage
            .get(&a.number)
            .and_then(|c| c.used(label))
            .is_some_and(|u| u >= 100.0)
    };
    if a.disabled {
        Some("the account was disabled")
    } else if st.revoked.contains(&a.number) {
        Some("its sign-in ended")
    } else if full("5h") {
        Some("its 5-hour limit is reached")
    } else if full("7d") {
        Some("its weekly limit is reached")
    } else if limited(a, now) {
        Some("its usage limit is reached")
    } else {
        None
    }
}

/// The moment account `a` has room again: its soonest reset among the windows holding it out (all
/// its windows when none is at its cap), or its limit's end. `None` when no reset is known.
fn free_at(st: &State, a: &Account, now: i64) -> Option<i64> {
    if let Some(t) = a.limited_until.filter(|t| *t > now) {
        return Some(t);
    }
    let c = st.usage.get(&a.number)?;
    let caps = [
        ("5h", effective_cap(a.five_hour_cap)),
        ("7d", effective_cap(a.weekly_cap)),
    ];
    let mut windows: Vec<&str> = caps
        .iter()
        .filter(|(label, cap)| c.used(label).is_some_and(|u| u >= f64::from(*cap)))
        .map(|(label, _)| *label)
        .collect();
    if windows.is_empty() {
        windows = vec!["5h", "7d"];
    }
    windows
        .iter()
        .filter_map(|label| c.resets(label))
        .filter(|t| *t > now)
        .min()
}

/// How long after a usage reading that failed the next one is tried.
const RETRY_SECS: i64 = 5 * 60;

impl CodexAccounts {
    /// Starts the rotation task: a tick every minute, until the accounts are dropped. Needs a runtime.
    pub fn spawn_rotation(self: &Arc<Self>) {
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        tracing::info!("codex accounts: {}", self.logins_that_name_their_user());
        let weak = Arc::downgrade(self);
        rt.spawn(async move {
            if let Some(me) = weak.upgrade() {
                me.adopt_finished().await;
            }
            loop {
                let Some(me) = weak.upgrade() else { return };
                me.tick().await;
                drop(me);
                tokio::time::sleep(TICK).await;
            }
        });
    }

    /// One pass: read the usage of every signed-in account, then apply the rotation rule when it is on.
    pub async fn tick(&self) {
        let numbers: Vec<u32> = {
            let mut st = self.load();
            // a login the user put there by hand is seen too
            self.note_box(&mut st);
            st.book.accounts.iter().map(|a| a.number).collect()
        };
        for n in numbers {
            if let Err(e) = self.usage_of(n).await {
                tracing::warn!("codex accounts: account {n}: usage: {e}");
            }
        }
        let _op = self.ops.lock().await;
        self.settle_if_rotating().await;
    }

    /// Reads account `n`'s usage unless its reading is fresh or one failed within [`RETRY_SECS`]. Its
    /// token is refreshed first when due, and a 401 earns one refresh and one more ask. Takes `ops`
    /// for the tokens alone: a chat that needs it does not wait for ChatGPT's answer.
    pub(super) async fn usage_of(&self, n: u32) -> Result<(), String> {
        let skip = {
            let st = self.load();
            let failed = st.usage_failed.get(&n);
            st.revoked.contains(&n)
                || st.usage.get(&n).is_some_and(|c| c.fresh(now()))
                || failed.is_some_and(|at| now() - at < RETRY_SECS)
        };
        if skip {
            return Ok(());
        }
        // what must be as it was when the answer comes: the account, its sign-in and its limit
        let asked = |st: &State| {
            let a = st.book.find(n)?;
            Some((st.signed.get(&n).copied(), a.limited_until))
        };
        let before = asked(&self.load());
        let read = self.ask_usage(n).await;
        let mut st = lock(&self.state);
        let after = asked(&st);
        if after.map(|a| a.0) != before.map(|b| b.0) {
            return Ok(()); // removed or signed in again meanwhile
        }
        let answer = match read {
            Ok(got) => got,
            Err(e) => {
                st.usage_failed.insert(n, now());
                return Err(e);
            }
        };
        st.usage_failed.remove(&n);
        let windows =
            super::usage::windows_of(&answer).ok_or("usage: no rate limits in the answer")?;
        st.usage.insert(n, Cached { at: now(), windows });
        // a limit reached while the answer was on its way is newer than the answer
        if after == before && super::usage::may_run(&answer) {
            self.end_hold(&mut st, n);
        }
        Ok(())
    }

    /// Asks ChatGPT for account `n`'s usage.
    async fn ask_usage(&self, n: u32) -> Result<Value, String> {
        let t = {
            let _op = self.ops.lock().await;
            self.fresh(n).await?
        };
        match self.remote.usage(&t.access_token, &t.account_id).await {
            Err(Failure::Unauthorized) => {}
            other => return other.map_err(failure_text),
        }
        let t = self.tokens_after(&t.key(), Some(&t.access_token)).await?;
        let got = self.remote.usage(&t.access_token, &t.account_id).await;
        got.map_err(failure_text)
    }

    /// Ends account `n`'s usage-limit hold, if it has one: its reading says it may run again (a
    /// plan bought again, a reset given early), so it need not wait for the window to end.
    fn end_hold(&self, st: &mut State, n: u32) {
        let Some(a) = st.book.find_mut(n).filter(|a| a.limited_until.is_some()) else {
            return;
        };
        a.limited_until = None;
        match self.persist(st) {
            Ok(()) => tracing::info!("codex accounts: account {n} may run again: its hold ends"),
            Err(e) => tracing::warn!("codex accounts: account {n}: {e}"),
        }
    }

    /// Ends the user's hold when its account is out, and keeps why for its card.
    fn end_user_hold(&self) {
        let mut st = self.load();
        let at = now();
        let Some(h) = st.book.hold.clone().filter(|h| h.until > at) else {
            return;
        };
        let Some(why) = st.book.find(h.account).and_then(|a| out(&st, a, at)) else {
            return;
        };
        st.book.hold = None;
        st.book.hold_ended = Some(HoldEnded {
            account: h.account,
            at,
            why: why.to_owned(),
        });
        tracing::info!(
            "codex accounts: account {}: the user's hold ended early: {why}",
            h.account
        );
        if let Err(e) = self.persist(&st) {
            tracing::warn!("codex accounts: ending a hold failed: {e}");
        }
    }

    /// The rotation rule, applied now (the caller holds `ops`): when the box is on an account it
    /// must leave, switch to the best other one. With none, the active account keeps the box and
    /// the problem `past every cap` when it is over a cap.
    pub(super) async fn settle(&self) -> Result<(), String> {
        let (active, leave) = {
            let st = self.load();
            let now = now();
            let leave = match st.book.active {
                None => true,
                Some(n) => st.book.find(n).is_some_and(|a| must_leave(&st, a, now)),
            };
            (st.book.active, leave)
        };
        if !leave {
            lock(&self.state).problem = None;
            return Ok(());
        }
        self.end_user_hold();
        let skip: Vec<u32> = active.into_iter().collect();
        let moved = self.switch_to_best(&skip).await?;
        if moved.is_none() {
            let over = {
                let st = self.load();
                active.is_some_and(|n| {
                    st.book
                        .find(n)
                        .is_some_and(|a| st.usage.get(&n).is_some_and(|c| over_cap(c, a)))
                })
            };
            lock(&self.state).problem = over.then(|| PAST_EVERY_CAP.to_string());
        }
        Ok(())
    }

    /// The best account to run on that is not in `skip`: enabled, signed in, not limited, with a
    /// reading and room under both caps; the one whose weekly window resets soonest.
    fn best(&self, skip: &[u32]) -> Option<u32> {
        let st = self.load();
        let now = now();
        st.book
            .accounts
            .iter()
            .filter(|a| !skip.contains(&a.number))
            .filter(|a| !a.disabled && !st.revoked.contains(&a.number) && !limited(a, now))
            .filter(|a| st.usage.get(&a.number).is_some_and(|c| has_room(c, a)))
            .min_by_key(|a| {
                let weekly = st.usage.get(&a.number).and_then(|c| c.resets("7d"));
                (weekly.unwrap_or(i64::MAX), a.number)
            })
            .map(|a| a.number)
    }

    /// Switches to the best account not in `skip`, trying the next when one cannot be used.
    /// `Ok(None)` when no account has room.
    pub(super) async fn switch_to_best(
        &self,
        skip: &[u32],
    ) -> Result<Option<AccountTokens>, String> {
        let mut skip = skip.to_vec();
        while let Some(n) = self.best(&skip) {
            match self.switch_to(n).await {
                Ok(t) => return Ok(Some(t)),
                Err(e) => {
                    if !super::home::waits_for_chats(&e) {
                        tracing::warn!("codex accounts: account {n} cannot be used: {e}");
                    }
                    skip.push(n);
                }
            }
        }
        Ok(None)
    }

    /// Makes account `n` the active one: its tokens are ready (refreshed when due), codex's
    /// `auth.json` on the box is written with them, the book is saved and the generation moves.
    /// The caller holds `ops`.
    pub(super) async fn switch_to(&self, n: u32) -> Result<AccountTokens, String> {
        let old = self.load().book.active;
        if let Some(old) = old.filter(|o| *o != n) {
            // Codex may have rotated the old account's login on the box: keep its newer tokens.
            self.adopt_home(old)?;
        }
        let mut t = self.fresh(n).await?;
        let auth = store::read_auth(&store::auth_path(&self.root, n))?;
        // the book first: a login on the box that the book does not know would be written over
        self.set_active(Some(n))?;
        if let Err(e) = self.put_on_box(&auth).await {
            if let Err(e) = self.set_active(old) {
                tracing::warn!("codex accounts: back to the last account: {e}");
            }
            return Err(e);
        }
        self.bump();
        t.generation = *self.generation.borrow();
        tracing::info!("codex accounts: the box runs on account {n}");
        Ok(t)
    }

    pub(super) fn set_active(&self, n: Option<u32>) -> Result<(), String> {
        let mut st = self.load();
        let was = std::mem::replace(&mut st.book.active, n);
        if let Err(e) = self.persist(&st) {
            st.book.active = was;
            return Err(e);
        }
        st.problem = None;
        Ok(())
    }

    /// A chat hit a usage limit on the account `key` ([`AccountTokens::key`]). That account is held out until its
    /// window that is full resets (see [`hold_until`]). The chat then goes on with the box's active
    /// account when that one has room, else with the best other account; the tokens come back for
    /// the chat to retry on. `None` only when every account is out: see
    /// [`CodexAccounts::soonest_reset`] for when one frees up.
    pub async fn on_usage_limit(&self, key: &str) -> Option<AccountTokens> {
        let _op = self.ops.lock().await;
        let held = {
            let mut st = self.load();
            let n = st.book.by_key(key).map(|a| a.number);
            if let Some(n) = n {
                let until = hold_until(&st, n, now());
                if let Some(a) = st.book.find_mut(n) {
                    a.limited_until = Some(until);
                }
                if let Err(e) = self.persist(&st) {
                    tracing::warn!("codex accounts: saving a limit failed: {e}");
                }
            }
            n
        };
        self.end_user_hold();
        self.with_room(held.into_iter().collect()).await
    }

    /// Whether account `key` may be run on now ([`Self::usable`]).
    pub fn may_run(&self, key: &str) -> bool {
        let n = self.load().book.by_key(key).map(|a| a.number);
        n.is_some_and(|n| self.usable(n))
    }

    /// When the limit that account `key` hit is over, as it was said.
    pub fn reset_of(&self, key: &str) -> Option<i64> {
        self.load().book.by_key(key)?.limited_until
    }

    /// Account `n` has a reading with room.
    #[cfg(test)]
    pub(crate) fn gives_room(&self, n: u32) {
        let windows = Vec::new();
        self.load().usage.insert(n, Cached { at: now(), windows });
    }

    /// How often account `key` was signed in again ([`super::State::signed`]).
    pub fn signs(&self, key: &str) -> u32 {
        let st = self.load();
        let n = st.book.by_key(key).map(|a| a.number);
        n.and_then(|n| st.signed.get(&n).copied()).unwrap_or(0)
    }

    /// The account the user holds by hand and that may be run on: its number, its key and when the hold
    /// ends. Only the hold's end or a limit moves the box off it, never one chat it fails.
    pub fn picked(&self) -> Option<(u32, String, i64)> {
        let h = self.load().book.hold.clone().filter(|h| h.until > now())?;
        let key = store::key(h.account, &self.load().book.find(h.account)?.account_id);
        self.usable(h.account).then_some((h.account, key, h.until))
    }

    /// The tokens of an account that has room now, for a chat whose messages wait for one: none of
    /// `rest`, the keys of those that just failed it.
    pub async fn room(&self, rest: &[String]) -> Option<AccountTokens> {
        let _op = self.ops.lock().await;
        let skip = {
            let st = self.load();
            let number = |key: &String| st.book.by_key(key).map(|a| a.number);
            rest.iter().filter_map(number).collect()
        };
        self.with_room(skip).await
    }

    /// The active account's tokens when it is not in `skip` and has room, else the best other one's, which
    /// the box then moves to. The caller holds `ops`.
    async fn with_room(&self, skip: Vec<u32>) -> Option<AccountTokens> {
        let active = self.load().book.active;
        if let Some(m) = active.filter(|m| !skip.contains(m)) {
            if self.usable(m) {
                if let Ok(t) = self.fresh(m).await {
                    return Some(t);
                }
            }
        }
        if self.picked().is_some_and(|(n, ..)| active == Some(n)) {
            return None;
        }
        match self.switch_to_best(&skip).await {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!("codex accounts: moving off a limit failed: {e}");
                None
            }
        }
    }

    /// Whether account `n` may be run on now: enabled, signed in, not held and not past a cap.
    fn usable(&self, n: u32) -> bool {
        let st = self.load();
        let now = now();
        st.book.find(n).is_some_and(|a| !must_leave(&st, a, now))
    }

    /// Whether any account may be run on now.
    pub(crate) fn any_free(&self) -> bool {
        let st = self.load();
        let now = now();
        let mut all = st.book.accounts.iter();
        all.any(|a| !must_leave(&st, a, now))
    }

    /// When the first account frees up, when every account is out: the account number and the unix
    /// time its soonest reset comes (see [`free_at`]). `None` when no reset is known.
    pub fn soonest_reset(&self) -> Option<(u32, i64)> {
        let st = self.load();
        let now = now();
        st.book
            .accounts
            .iter()
            .filter(|a| !a.disabled && !st.revoked.contains(&a.number))
            .filter_map(|a| free_at(&st, a, now).map(|t| (a.number, t)))
            .min_by_key(|(n, t)| (*t, *n))
    }
}

/// When an account that hit a usage limit may be used again: the reset of the window that is at
/// its cap (the 5-hour one, else the weekly one). When the cache says neither is at its cap yet
/// (it is stale), the earliest known reset that is still ahead. An hour when none is known.
fn hold_until(st: &State, n: u32, now: i64) -> i64 {
    let Some(a) = st.book.accounts.iter().find(|a| a.number == n) else {
        return now + LIMIT_HOLD_SECS;
    };
    let c = st.usage.get(&n);
    let caps = [
        ("5h", effective_cap(a.five_hour_cap)),
        ("7d", effective_cap(a.weekly_cap)),
    ];
    let full: Vec<&str> = caps
        .iter()
        .filter(|(label, cap)| {
            c.and_then(|c| c.used(label))
                .is_some_and(|u| u >= f64::from(*cap))
        })
        .map(|(label, _)| *label)
        .collect();
    let windows = if full.is_empty() {
        vec!["5h", "7d"]
    } else {
        full
    };
    windows
        .iter()
        .filter_map(|label| c.and_then(|c| c.resets(label)))
        .filter(|t| *t > now)
        .min()
        .unwrap_or(now + LIMIT_HOLD_SECS)
}

/// The text of a failed call, never a token.
fn failure_text(f: Failure) -> String {
    match f {
        Failure::Unauthorized => "usage: refused".into(),
        Failure::Revoked => SIGN_IN_AGAIN.into(),
        Failure::Other(e) => e,
    }
}
