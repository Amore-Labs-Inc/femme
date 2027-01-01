//! A Codex chat's account. Its process takes the account the daemon has made active, live, with
//! `account/login/start` (never during a running turn): when the daemon's accounts change, when the
//! turn ends, and before the chat's next message. One login is open at a time: until the process has
//! answered it no other goes out, and "switched" is said after its yes.
//!
//! A turn that ends at a usage limit holds back what waits. The chat moves to an account that has room
//! and sends the message that failed once more, then the waiting ones in their order; when every
//! account is out it says which one resets first, and when, and keeps what waits, over a daemon restart
//! too. Once an account has room, however that came, it all goes out in its order. A new message of the
//! user is tried at once meanwhile; one from another chat waits with the others.

use std::future::Future;
use std::time::Duration;

use chrono::DateTime;
use femme_agents::{AgentStatus, ChatgptTokens, Error, Out};
use femme_proto::state::{Agent, Session, SessionStatus};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::time::Instant;

use super::{event_item, put, Actor, Daemon, Id, Put, Sid};
use crate::codex_accounts::{AccountTokens, Starting};
use crate::daemon::now_ms;

impl Daemon {
    /// Whether a message in the chat waits for a Codex account, or is on its try meanwhile: until when,
    /// as its line says it. Empty when no time is known, or when it only waits for its turn here, behind
    /// others. In doubt it does. Asked of the chat itself: an
    /// account switch that is under way is decided first.
    pub(crate) async fn waits_for_account(&self, sid: Sid) -> Option<String> {
        let s = self.session(sid).ok()?;
        if s.agent != Agent::Codex || s.status == SessionStatus::Closed {
            return None;
        }
        let doubt = Some(String::new());
        let Some(head) = self.sessions.head(sid) else {
            // a chat that gave up holds nothing
            return doubt.filter(|_| s.status != SessionStatus::Failed);
        };
        head.waits_for_account().await.unwrap_or(doubt)
    }
}

/// The process's tokens, as the driver takes them.
fn tokens_of(t: &AccountTokens) -> ChatgptTokens {
    ChatgptTokens {
        access_token: t.access_token.clone(),
        account_id: t.account_id.clone(),
        plan: t.plan.clone(),
    }
}

/// How long a process may take to answer a login (0.178.0: under a second).
const LOGIN_WAIT: Duration = Duration::from_secs(10);

/// How often a chat whose messages wait looks whether an account has room, beside every change of the
/// accounts.
const LOOK: Duration = Duration::from_secs(60);

/// The priority of the two pushes about an outage.
const OUT_AT: u8 = 3;

/// The minutes before an account that failed is tried again for them: the first time, the second, ...
const RESTS: [u64; 4] = [2, 5, 15, 30];

/// An account that failed a chat: not tried again for its waiting messages before `until`, unless it is
/// signed in anew.
pub(super) struct Rest {
    pub(super) until: Instant,
    pub(super) times: usize,
    signs: u32,
}

/// How the line about waiting messages begins; [`wait_line`] is the whole.
const WAITS: &str = "every account is out of usage: ";

/// What the line says once they wait no more.
const WAITED: &str = "messages waited here for an account";

/// What the line says of the account the user picked by hand, after its number.
const PICKED: &str = ", picked by hand, does not work in this chat now: ";

/// `n` messages wait for an account, `until` the reset that is known to come first.
fn wait_line(n: usize, until: Option<i64>, now: i64) -> String {
    let (what, wait) = messages(n);
    match until {
        Some(at) => format!(
            "{WAITS}{n} {what} {wait} until {}, {}",
            when(at),
            distance(at - now)
        ),
        None => format!("{WAITS}{n} {what} {wait} until one has room"),
    }
}

/// `n` messages wait for `account`, which the user holds until `until` and which fails this chat.
fn picked_line(n: usize, account: u32, until: i64, now: i64) -> String {
    let (what, wait) = messages(n);
    let (at, away) = (when(until), distance(until - now));
    format!(
        "account {account}{PICKED}{n} {what} {wait} for it, at most until {at}, {away}; pick another \
         account to send sooner"
    )
}

fn messages(n: usize) -> (&'static str, &'static str) {
    if n == 1 {
        ("message", "waits")
    } else {
        ("messages", "wait")
    }
}

/// How far away a time is, for who does not count in UTC: `in about 4 hours`.
fn distance(secs: i64) -> String {
    let (n, unit) = match (secs + 30) / 60 {
        ..=1 => return "in a minute".to_owned(),
        m @ 2..=59 => (m, "minutes"),
        m @ 60..=2849 => ((m + 30) / 60, "hours"),
        m => ((m + 720) / 1440, "days"),
    };
    let unit = if n == 1 { "hour" } else { unit };
    format!("in about {n} {unit}")
}

/// Whether an event's text says that messages wait. Older daemons began a line of another kind the
/// same way (`…: account 1 resets first, …`), and nobody rewrites those: they say nothing of a wait.
pub(crate) fn is_wait_line(text: &str) -> bool {
    let waits = text.strip_prefix(WAITS);
    waits.is_some_and(|rest| rest.contains(" wait"))
        || (text.starts_with("account ") && text.contains(PICKED))
}

/// The chat's messages wait until an account has room.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Waits {
    /// The item that says so, and what it says.
    line: String,
    text: String,
}

/// What is known of the process's logins beside the account it is on. Saved with the chat: a new daemon
/// finds the same process, and cannot ask it.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Logins {
    /// The process was started by a daemon that keeps this. Another may have a login unanswered that
    /// nobody knows of: it is given none.
    kept: bool,
    /// The login the process was given and has not answered. No second one goes out before that.
    open: Option<Open>,
    /// The account the running turn, or the last one, began on; `None` when that is not certain.
    turn: Option<String>,
    /// Messages wait for an account. The next process keeps this.
    waits: Option<Waits>,
    /// The message a limit stopped goes again once the process took the login it was given. Nobody was
    /// told of that failure yet, and a daemon that ends now forgets the message.
    #[serde(default)]
    moves: bool,
}

#[cfg(test)]
impl Logins {
    /// Of a process a daemon that keeps this started.
    pub(super) fn kept() -> Logins {
        Logins {
            kept: true,
            ..Default::default()
        }
    }

    /// Whether messages wait for an account.
    pub(super) fn waits(&self) -> bool {
        self.waits.is_some()
    }

    /// The unanswered login's number.
    pub(super) fn request(&self) -> Option<u64> {
        self.open.as_ref().map(|o| o.request)
    }
}

/// A login the process was given: the driver's number for it, the account's key, and the account the
/// process was on before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Open {
    request: u64,
    key: String,
    before: Option<String>,
    /// It was not answered in time: the chat goes on without it, on an account that is not known.
    late: bool,
}

/// `work` with an answer within 8 s: Codex gives up after 10. It runs on by itself after that, since
/// a refresh cut short would lose the refresh token it was just given.
async fn soon<T: Send + 'static>(
    work: impl Future<Output = Result<T, String>> + Send + 'static,
) -> Result<T, String> {
    match tokio::time::timeout(Duration::from_secs(8), tokio::spawn(work)).await {
        Ok(Ok(got)) => got,
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("no answer within 8 s".to_owned()),
    }
}

/// Resolves when the daemon's accounts changed; `false` once they cannot change any more. Pends
/// forever for a chat that has no accounts (not Codex).
pub(super) async fn account_changed(rx: &mut Option<watch::Receiver<u64>>) -> bool {
    match rx {
        Some(rx) => rx.changed().await.is_ok(),
        None => std::future::pending().await,
    }
}

/// Why a chat at its limit is not moved.
enum Stays {
    /// Every account is out.
    Out,
    /// What the chat says.
    Why(String),
}

impl Actor {
    /// Follows the daemon's accounts. A process found running is as the last daemon wrote it down.
    pub(super) fn account_begin(&mut self, d: &Daemon) {
        if self.driver.agent() != Agent::Codex {
            return;
        }
        self.account_rx = Some(d.codex_accounts.generation());
        if let Some(w) = &self.saved.codex.waits {
            if w.text.starts_with(WAITS) {
                d.codex_accounts.still_out(self.sid);
            }
            self.account_keeps();
        }
        if !self.live {
            return;
        }
        if !self.saved.codex.kept {
            self.account_known(d, None);
        }
        if let Some(open) = &self.saved.codex.open {
            self.driver.login_open(open.request);
            if open.late {
                self.driver.login_given_up(&mut self.out);
            } else {
                self.account_late = Some(Instant::now() + LOGIN_WAIT);
            }
        }
    }

    /// A process is about to start, on the login of `auth.json`, which stays as it is while the answer
    /// is kept. Whose that is counts once the process has its thread ([`Actor::account_started`]).
    /// None may start before it is saved that its account is not known: the next daemon would take it
    /// for one on the last process's account.
    pub(super) async fn account_start(&mut self, d: &Daemon) -> Result<Option<Starting>, String> {
        if self.agent != Agent::Codex {
            return Ok(None);
        }
        (self.account_late, self.account_access) = (None, None);
        self.saved.account = None;
        self.saved.codex = Logins {
            kept: true,
            waits: self.saved.codex.waits.take(),
            ..Default::default()
        };
        let mut tries = 1;
        while !self.state_saved(d) {
            if tries == 3 {
                return Err("the chat's state could not be saved".to_owned());
            }
            tries += 1;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let starting = d.codex_accounts.starting().await;
        self.account_gen = Some(starting.login.generation);
        self.account_starts = Some(starting.login.clone());
        Ok(Some(starting))
    }

    /// The process has its thread. It runs on the login `auth.json` held all the while; if that moved
    /// meanwhile nobody knows which of the two codex read, and it stays unknown until the process says
    /// yes to one of ours.
    pub(super) async fn account_started(&mut self, d: &Daemon) {
        let Some(before) = self.account_starts.take() else {
            return;
        };
        if d.codex_accounts.box_login().await == before {
            self.account_known(d, before.key);
        } else {
            // so that the next idle moment gives it one
            self.account_gen = None;
        }
    }

    /// The process ended. A usage limit it was to be moved off is not followed up in the next one.
    pub(super) fn account_ended(&mut self, d: &Daemon) {
        self.account_late = None;
        self.account_again = false;
        // what waits for an account is not lost with the process
        if self.account_moved() && self.saved.codex.waits.is_none() {
            let text =
                "usage limit reached; Codex ended before the account was switched: send the \
                        message again";
            self.event(d, text);
            self.tell_given_up(d, self.waiting.failed_others());
        }
    }

    /// Which account the process runs on, or that it is not known. Saved, since a new daemon cannot
    /// ask the process.
    fn account_known(&mut self, d: &Daemon, key: Option<String>) {
        if self.saved.account != key {
            self.saved.account = key;
            self.save_state(d);
        }
    }

    /// A turn begins: a usage limit in it is that of the account the process is on now. `replay`: it
    /// began while no daemon was there, and nobody knows.
    pub(super) fn account_turn(&mut self, d: &Daemon, replay: bool) {
        if self.agent != Agent::Codex {
            return;
        }
        let again = std::mem::take(&mut self.account_again);
        if replay {
            // what was read in a turn nobody saw begin is not told from what was read before it
            self.account_turn_at = i64::MAX;
        } else if !again {
            self.account_turn_at = now_ms();
        }
        let on = self.saved.account.clone().filter(|_| !replay);
        if self.saved.codex.turn != on {
            self.saved.codex.turn = on;
            self.save_state(d);
        }
    }

    /// Hands the process `t`. Until it answers, its account is not known and no turn starts. Saved
    /// before it goes out: whatever happens to the daemon, the request is known of. Not saved, it does
    /// not go out, and all is as before.
    pub(super) async fn account_give(
        &mut self,
        d: &Daemon,
        t: &AccountTokens,
    ) -> Result<(), Error> {
        let mut out = Out::default();
        let request = self.driver.set_account(&tokens_of(t), &mut out)?;
        let before = self.saved.account.take();
        let last = self.saved.codex.open.replace(Open {
            request,
            key: t.key(),
            before: before.clone(),
            late: false,
        });
        if !self.state_saved(d) {
            self.driver.login_unsent(request);
            (self.saved.account, self.saved.codex.open) = (before, last);
            return Err(Error::Bad("the switch could not be saved".to_owned()));
        }
        self.out.stdin.append(&mut out.stdin);
        self.account_access = Some(t.access_token.clone());
        self.account_gen = Some(t.generation);
        self.account_late = Some(Instant::now() + LOGIN_WAIT);
        self.flush().await;
        Ok(())
    }

    /// The process answered the login `request`, perhaps after it was given up, or while no daemon was
    /// there. A yes puts it on that account from then on: a turn that runs keeps the one it began on.
    pub(super) async fn account_answered(&mut self, d: &Daemon, request: u64, taken: bool) {
        let open = &mut self.saved.codex.open;
        let Some(o) = open.take_if(|o| o.request == request) else {
            return;
        };
        self.account_late = None;
        let refused = o.key.clone();
        if taken {
            self.saved.account = Some(o.key);
        } else {
            tracing::warn!(sid = %self.sid, "codex account: the process refused its login");
            // it stays on the one it had
            self.saved.account = o.before;
            self.account_access = None;
        }
        self.save_state(d);
        let Some(number) = self.recover else {
            return;
        };
        self.account_moved();
        self.save_state(d);
        if self.saved.codex.waits.is_some() {
            self.driver.wait();
            if taken {
                self.account_goes_on(d).await;
            } else {
                // they wait on; the account is tried again after a pause, another one at once
                self.account_rests(d, &refused);
                if !std::mem::replace(&mut self.account_told, true) {
                    let text = "Codex refused the account switch: the messages wait on, and it is \
                                tried again later";
                    self.event(d, text);
                }
                self.account_says(d);
            }
            return;
        }
        let again = self.account_release(taken).await;
        let text = match (taken, again) {
            (true, true) => format!("usage limit reached: switched to account {number}; retrying"),
            (true, false) => format!(
                "usage limit reached: switched to account {number}; the message was not sent again"
            ),
            (false, _) => format!(
                "usage limit reached: Codex refused the switch to account {number}, and the message \
                 was not sent again"
            ),
        };
        self.event(d, &text);
        if !(taken && again) {
            self.tell_given_up(d, self.waiting.failed_others());
        }
    }

    /// The chat has decided about a turn that ended at a usage limit: what waited goes on in its order,
    /// after the message that failed when that may go `again`. Answers whether it does.
    async fn account_release(&mut self, again: bool) -> bool {
        let goes = self.driver.unpark(again, &mut self.out);
        self.account_again = goes;
        self.flush().await;
        goes
    }

    /// The process did not answer a login in time. What waited for that goes on; its account stays
    /// unknown, and it gets no other login, until it answers or is started anew.
    pub(super) async fn account_overdue(&mut self, d: &Daemon) {
        if self.replay_until.is_some() {
            // the answer may be in what is still to be read
            self.account_late = Some(Instant::now() + Duration::from_secs(1));
            return;
        }
        tracing::warn!(sid = %self.sid, "codex account: the process did not answer its login");
        self.account_late = None;
        if let Some(open) = &mut self.saved.codex.open {
            open.late = true;
        }
        let waits = self.saved.codex.waits.is_some();
        let lost = self.account_moved() && !waits;
        self.save_state(d);
        let text = match lost {
            true => {
                "usage limit reached: Codex did not answer the account switch, and the message was not \
                 sent again"
            }
            false => "Codex did not answer the account switch; the chat goes on without it",
        };
        self.event(d, text);
        if lost {
            self.tell_given_up(d, self.waiting.failed_others());
        }
        self.driver.login_given_up(&mut self.out);
        if self.saved.codex.waits.is_some() {
            // no account can be given to this process any more: they go on the one it has
            self.driver.wait();
            self.account_goes_on(d).await;
        }
        self.account_release(false).await;
    }

    /// The process asks for new tokens in the middle of a turn: its own account's, also when the
    /// box has moved on. It waits 10 s; when its account is not known, or there are none by then, it
    /// is told so.
    pub(super) async fn account_tokens_wanted(&mut self, d: &Daemon, request: &str) {
        let got = match self.saved.account.clone() {
            Some(id) => {
                let (ca, refused) = (d.codex_accounts.clone(), self.account_access.clone());
                soon(async move { ca.tokens_after(&id, refused.as_deref()).await }).await
            }
            None => Err("the chat's account is not known".to_owned()),
        };
        match &got {
            Ok(t) => self.account_access = Some(t.access_token.clone()),
            Err(e) => {
                tracing::warn!(sid = %self.sid, %e, "codex account: no fresh tokens in a turn")
            }
        }
        let t = got.ok().as_ref().map(tokens_of);
        self.driver.give_tokens(request, t.as_ref(), &mut self.out);
        self.flush().await;
    }

    /// Brings the process onto the daemon's active account when that moved since it last took
    /// one, and handles a turn that ended at a usage limit. Nothing happens while a turn runs or is on
    /// its way, a message waits or a login is unanswered; the end of each calls this again.
    pub(super) async fn account_sync(&mut self, d: &Daemon) {
        // a sleeping chat takes the account when it wakes
        if self.saved.asleep
            || !self.live
            || self.replay_until.is_some()
            || self.driver.agent() != Agent::Codex
            || self.driver.status() != AgentStatus::Idle
            || !self.driver.at_rest()
        {
            return;
        }
        if self.driver.parked() {
            // else on its way to another account, perhaps since before this daemon
            if self.saved.codex.open.as_ref().is_none_or(|o| o.late) {
                self.account_limit(d).await;
            }
            return;
        }
        if self.saved.codex.waits.is_some() {
            self.account_look(d).await;
            return;
        }
        if !self.account_may_switch() {
            return;
        }
        let gen = *d.codex_accounts.generation().borrow();
        if self.account_gen == Some(gen) {
            return;
        }
        if d.codex_accounts.active_key().is_none() {
            self.account_gen = Some(gen);
            return;
        }
        // a message may be waiting behind this: in time, or it goes out on the account it has
        let ca = d.codex_accounts.clone();
        let t = match soon(async move { ca.active_tokens().await }).await {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!(sid = %self.sid, %e, "codex account: no tokens to give");
                return;
            }
        };
        match self.account_give(d, &t).await {
            // no thread yet: the next call tries again
            Ok(()) | Err(Error::State(_)) => {}
            Err(e) => tracing::warn!(sid = %self.sid, %e, "codex account not switched"),
        }
    }

    /// Whether the process may be given a login: every one it was given is answered.
    fn account_may_switch(&self) -> bool {
        self.saved.codex.kept && self.saved.codex.open.is_none()
    }

    /// The turn ended at its account's usage limit: move to an account that has room, and once the
    /// process says yes send that message once more. Else the chat says why not, and what waits goes on.
    async fn account_limit(&mut self, d: &Daemon) {
        let moved = self.account_move(d).await;
        if let Some(key) = self.saved.codex.turn.clone() {
            self.account_rests(d, &key);
        }
        let text = match moved {
            Ok(number) => {
                self.recover = Some(number);
                self.saved.codex.moves = true;
                self.save_state(d);
                return;
            }
            Err(Stays::Out) => {
                self.account_tried = false;
                self.account_kept(d);
                self.account_says(d);
                return;
            }
            Err(Stays::Why(text)) => text,
        };
        self.event(d, &text);
        if self.saved.codex.waits.is_some() {
            self.account_tried = false;
            self.account_kept(d);
            return;
        }
        // whose turn it was is read after this too
        if !self.turn_ends {
            self.tell_given_up(d, self.waiting.failed_others());
        }
        self.account_release(false).await;
    }

    /// The account `key` failed this chat: what waits is not sent on it again for a while, each time a
    /// longer one, whatever its usage reading says, but not past its reset. Until a turn ends well.
    pub(super) fn account_rests(&mut self, d: &Daemon, key: &str) {
        let reset = d.codex_accounts.reset_of(key);
        let left = reset.map(|at| u64::try_from(at - now_ms() / 1000).unwrap_or(0));
        let now = Instant::now();
        let signs = d.codex_accounts.signs(key);
        let known = self.account_rest.get(key).filter(|r| r.signs == signs);
        let times = known.map_or(0, |r| r.times);
        let pause = RESTS[times.min(RESTS.len() - 1)] * 60;
        let until = now + Duration::from_secs(left.map_or(pause, |left| left.min(pause)));
        let times = times + 1;
        let rest = Rest {
            until,
            times,
            signs,
        };
        self.account_rest.insert(key.to_owned(), rest);
    }

    /// The message whose turn the limit stopped is kept with the others: Codex had read it, and now it
    /// waits again, so its row says so.
    fn account_kept(&mut self, d: &Daemon) {
        let (first, had) = (!self.driver.waits(), self.driver.held_prompts().len());
        self.account_keeps();
        let held = self.driver.held_prompts();
        let Some(h) = (if first { held.first() } else { held.last() }) else {
            return;
        };
        if held.len() == had {
            return;
        }
        let wrote = d.write_items(|tx, _, published| {
            crate::sent::unread(tx, self.sid, &h.text, self.account_turn_at, published)
        });
        if let Err(e) = wrote {
            tracing::warn!(sid = %self.sid, %e, "codex account: a kept message still shows as read");
        }
    }

    /// What waits in the driver stays there, and the next look for an account is due in a while.
    pub(super) fn account_keeps(&mut self) {
        self.driver.wait();
        self.account_look = Some(Instant::now() + LOOK);
    }

    /// Says how many messages wait and until when, in one line that is kept up to date, and saves it
    /// together with them: the next daemon keeps them as well.
    fn account_says(&mut self, d: &Daemon) {
        let mut held = self.driver.held_prompts();
        held.extend(self.resend.iter().cloned());
        let (n, now) = (held.len(), now_ms() / 1000);
        let text = if let Some((account, until)) = self.account_picked_fails(d) {
            picked_line(n, account, until, now)
        } else {
            wait_line(n, d.codex_accounts.soonest_reset().map(|r| r.1), now)
        };
        let was = self.saved.codex.waits.as_ref();
        let there = |s| {
            use SessionStatus::{Closed, Crashed, Failed};
            let gone = |s: Session| matches!(s.status, Closed | Failed | Crashed);
            d.session(s).is_ok_and(|s| !gone(s))
        };
        if self.account_picked_fails(d).is_none() && d.codex_accounts.runs_out(self.sid, there) {
            let until = d.codex_accounts.soonest_reset().map(|r| when(r.1));
            let until = until.map_or_else(String::new, |t| format!(" until {t}"));
            let text =
                format!("Every account is out of usage{until}. Messages wait and go on then.");
            d.notifier.tell_all("Codex is out of usage", &text, OUT_AT);
        }
        if was.is_some_and(|w| w.text == text) && held == self.saved.held {
            return;
        }
        let line = was.map_or_else(|| format!("x{}", Id::new()), |w| w.line.clone());
        self.saved.codex.waits = Some(Waits {
            line: line.clone(),
            text: text.clone(),
        });
        self.saved.held = held;
        self.save_state(d);
        self.account_line(d, line, &text);
    }

    fn account_line(&self, d: &Daemon, id: String, text: &str) {
        let item = event_item(self.sid, id, text, now_ms());
        let wrote =
            d.write_items(|tx, _, published| put(tx, self.sid, &Put::Done(item), published));
        if let Err(e) = wrote {
            tracing::warn!(sid = %self.sid, %e, "codex account: the line about waiting messages");
        }
    }

    /// Nothing waits for an account any more: the line about it is of the past.
    pub(super) fn account_waited(&mut self, d: &Daemon) {
        self.account_look = None;
        d.codex_accounts.waits_no_more(self.sid);
        (self.account_tried, self.account_told) = (false, false);
        if let Some(w) = self.saved.codex.waits.take() {
            self.save_state(d);
            self.account_line(d, w.line, WAITED);
        }
    }

    /// A process was started. What waits for an account goes on waiting in it; another engine needs none.
    pub(super) fn account_spawned(&mut self, d: &Daemon) {
        if self.agent != Agent::Codex {
            self.account_waited(d);
        } else if self.saved.codex.waits.is_some() {
            self.account_keeps();
        }
    }

    /// A message was just given while others wait. The user's own is tried at once, one from another chat
    /// waits, and so do both while the account the user picked fails here: answers whether it goes out.
    pub(super) async fn account_new_message(&mut self, d: &Daemon, text: &str) -> bool {
        if !self.driver.waits() {
            return true;
        }
        let may = !crate::org::waiting::from_chat(text) && self.account_picked_fails(d).is_none();
        if may && self.driver.try_last(&mut self.out) {
            self.account_tried = true;
            return true;
        }
        self.account_says(d);
        self.commit(d, Vec::new()).await;
        false
    }

    /// Messages wait: once an account has room the process moves to it, and they go on. A message that was
    /// tried meanwhile and did not end at a limit says that there is room.
    async fn account_look(&mut self, d: &Daemon) {
        self.account_look = Some(Instant::now() + LOOK);
        if std::mem::take(&mut self.account_tried) || self.driver.held_prompts().is_empty() {
            self.account_goes_on(d).await;
            return;
        }
        if self.saved.codex.open.as_ref().is_some_and(|o| !o.late) {
            return;
        }
        if self.account_own_room(d) {
            // the box stays where it is, for the other chats
            self.account_goes_on(d).await;
            return;
        }
        let keys = self.account_rest.keys();
        let rest: Vec<String> = keys
            .filter(|k| self.account_resting(d, k))
            .cloned()
            .collect();
        let ca = d.codex_accounts.clone();
        let t = match soon(async move { Ok(ca.room(&rest).await) }).await {
            Ok(Some(t)) => t,
            // the time that is left has changed
            Ok(None) => return self.account_says(d),
            Err(e) => {
                tracing::warn!(sid = %self.sid, %e, "codex account: no look for an account with room");
                return;
            }
        };
        if self.saved.account.as_deref() == Some(t.key().as_str()) || !self.account_may_switch() {
            self.account_goes_on(d).await;
            return;
        }
        match self.account_give(d, &t).await {
            Ok(()) => self.recover = Some(t.number),
            Err(e) => tracing::warn!(sid = %self.sid, %e, "codex account not switched"),
        }
    }

    /// The account the user holds by hand, when it is another than the process's and failed this chat a
    /// short while ago: its number, and when the hold ends.
    fn account_picked_fails(&self, d: &Daemon) -> Option<(u32, i64)> {
        let (n, key, until) = d.codex_accounts.picked()?;
        let other = self.saved.account.as_deref() != Some(key.as_str());
        (other && self.account_resting(d, &key)).then_some((n, until))
    }

    /// Whether the message of a turn that failed is not lost: it waits for an account, or for the switch to
    /// one, and is run again.
    pub(super) fn account_runs_again(&self) -> bool {
        self.saved.codex.waits.is_some() || self.driver.parked()
    }

    /// The switch to another account is over, whatever came of it: whether there was one.
    fn account_moved(&mut self) -> bool {
        self.saved.codex.moves = false;
        self.recover.take().is_some()
    }

    /// The last daemon ended in the middle of a switch, and the message that was to go again after it is
    /// not known any more: the chat says so, and somebody hears of it.
    pub(super) fn account_cut_off(&mut self, d: &Daemon) {
        if self.recover.is_some() || !std::mem::take(&mut self.saved.codex.moves) {
            return;
        }
        self.save_state(d);
        if self.saved.codex.waits.is_none() {
            let text = "usage limit reached; FEMME was restarted before the account was switched: \
                        send the message again";
            self.event(d, text);
            self.tell_given_up(d, self.waiting.failed_others());
        }
    }

    /// The chat gives up while messages wait for an account, which are lost with it: whether all are
    /// others' messages, none of the user's among them.
    pub(super) fn account_loses(&self) -> Option<bool> {
        self.saved.codex.waits.as_ref()?;
        let held = self.driver.held_prompts();
        let mut all = held.iter().chain(&self.resend);
        Some(!all.any(|h| crate::org::waiting::users(&h.text)))
    }

    /// See [`Daemon::waits_for_account`].
    pub(super) fn account_waits(&self, d: &Daemon) -> Option<String> {
        if self.saved.codex.waits.is_none() && !self.driver.parked() {
            // with room again they go one after the other: one that is still held runs here too
            let held = !self.driver.held_prompts().is_empty() || !self.resend.is_empty();
            return held.then(String::new);
        }
        let picked = self.account_picked_fails(d).map(|p| p.1);
        let until = picked.or_else(|| d.codex_accounts.soonest_reset().map(|r| r.1));
        Some(until.map(when).unwrap_or_default())
    }

    /// Whether the account the process is on has room, and did not just fail. Not when the user holds
    /// another.
    fn account_own_room(&self, d: &Daemon) -> bool {
        let own = self.saved.account.as_deref();
        let picked = d.codex_accounts.picked();
        if picked.is_some_and(|(_, key, _)| own != Some(key.as_str())) {
            return false;
        }
        own.is_some_and(|key| !self.account_resting(d, key) && d.codex_accounts.may_run(key))
    }

    /// Whether account `key` failed this chat a short while ago, and was not signed in anew since.
    fn account_resting(&self, d: &Daemon, key: &str) -> bool {
        let rest = self.account_rest.get(key);
        rest.is_some_and(|r| r.until > Instant::now() && r.signs == d.codex_accounts.signs(key))
    }

    /// What waited goes on, in its order.
    async fn account_goes_on(&mut self, d: &Daemon) {
        let mut held = self.driver.held_prompts().into_iter();
        let own = held.any(|h| crate::org::waiting::users(&h.text));
        if d.codex_accounts.runs_again(self.sid, own) {
            let text = "An account has room again: your message is being answered.";
            d.notifier.tell_all("Codex works again", text, OUT_AT);
        }
        self.account_waited(d);
        if !self.driver.held_prompts().is_empty() {
            self.event(
                d,
                "an account has usage again: the messages that waited go on",
            );
        }
        self.driver.go_on(&mut self.out);
        self.flush().await;
    }

    /// Asks the process to take an account that has room: its number, or why it stays.
    async fn account_move(&mut self, d: &Daemon) -> Result<u32, Stays> {
        // Not known: nobody is blamed, and a limit on the active account is that account's.
        let from = self.saved.codex.turn.clone();
        let may = self.account_may_switch();
        let ca = d.codex_accounts.clone();
        let moved = match from {
            Some(id) => soon(async move { Ok(ca.on_usage_limit(&id).await) }).await,
            None if may => soon(async move { Ok(ca.active_tokens().await.ok()) }).await,
            None => Ok(None),
        };
        if !may {
            return Err(Stays::Why(
                "usage limit reached. Codex has not answered an earlier account switch, or \
                        was started by an older FEMME: this chat changes its account when Codex \
                        starts anew (after the chat has slept). The message was not sent again"
                    .to_owned(),
            ));
        }
        let t = moved.map_err(|e| {
            tracing::warn!(sid = %self.sid, %e, "codex account: a usage limit was not handled");
            // the move itself goes on, and the chat follows it
            Stays::Why(
                "usage limit reached; switching the account takes long: send the message again in a \
                 moment"
                    .to_owned(),
            )
        })?;
        let t = t.ok_or(Stays::Out)?;
        match self.account_give(d, &t).await {
            Ok(()) => Ok(t.number),
            Err(e) => Err(Stays::Why(format!(
                "usage limit reached; the account could not be switched ({e})"
            ))),
        }
    }
}

/// A reset time for a notice: `14:05 UTC on Thu 18 Dec`.
fn when(unix: i64) -> String {
    DateTime::from_timestamp(unix, 0).map_or_else(
        || "at an unknown time".to_owned(),
        |t| t.format("%H:%M UTC on %a %d %b").to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reset_time_says_the_day_and_the_hour() {
        const TS: i64 = 1_797_343_200;
        assert_eq!(when(TS), "14:00 UTC on Tue 15 Dec");
    }

    #[test]
    fn the_line_says_how_many_wait_and_until_when() {
        const TS: i64 = 1_797_343_200;
        let one = "every account is out of usage: 1 message waits until 14:00 UTC on Tue 15 Dec, \
                   in about 4 hours";
        assert_eq!(wait_line(1, Some(TS), TS - 4 * 3600 - 900), one);
        let more = wait_line(3, None, TS);
        assert_eq!(
            more,
            "every account is out of usage: 3 messages wait until one has room"
        );
        assert!(is_wait_line(one) && is_wait_line(&more));
        let picked = picked_line(2, 1, TS, TS - 7200);
        let says =
            "account 1, picked by hand, does not work in this chat now: 2 messages wait for it";
        assert!(
            picked.starts_with(says) && is_wait_line(&picked),
            "{picked}"
        );
        assert!(picked.ends_with("in about 2 hours; pick another account to send sooner"));
        assert!(!is_wait_line(WAITED));
        let old = "every account is out of usage: account 1 resets first, 17:02 UTC on Fri 25 Dec";
        assert!(!is_wait_line(old));
    }

    #[test]
    fn a_distance_is_said_in_words() {
        for (secs, words) in [
            (-5, "in a minute"),
            (89, "in a minute"),
            (90, "in about 2 minutes"),
            (3569, "in about 59 minutes"),
            (3570, "in about 1 hour"),
            (3 * 3600 + 1800, "in about 4 hours"),
            (47 * 3600, "in about 47 hours"),
            (4 * 86_400, "in about 4 days"),
        ] {
            assert_eq!(distance(secs), words, "{secs}");
        }
    }

    #[test]
    fn the_tokens_debug_shows_no_token() {
        let t = ChatgptTokens {
            access_token: "AT-secret".into(),
            account_id: "acc-2".into(),
            plan: None,
        };
        assert!(!format!("{t:?}").contains("AT-secret"));
    }
}
