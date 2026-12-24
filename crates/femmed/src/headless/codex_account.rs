//! A Codex chat's account. Its process takes the account the daemon has made active, live, with
//! `account/login/start` (never during a running turn): when the daemon's accounts change, when the
//! turn ends, and before the chat's next message. A usage limit moves the chat to an account that
//! has room and sends its last message once more; when every account is out the chat says which
//! one resets first, and when, and waits ([`super::limit_wait`]): at that reset, or when the
//! daemon's active account changes, it sends its last message once more. The chat never waits for
//! a reset while an account has room.

use chrono::DateTime;
use femme_agents::{AgentStatus, ChatgptTokens, Error};
use femme_proto::rpc::PromptHow;
use femme_proto::state::Agent;
use femme_proto::Id;
use tokio::sync::watch;

use super::{Actor, Daemon};
use crate::codex_accounts::AccountTokens;

/// The process's tokens, as the driver takes them.
fn tokens_of(t: &AccountTokens) -> ChatgptTokens {
    ChatgptTokens {
        access_token: t.access_token.clone(),
        account_id: t.account_id.clone(),
        plan: t.plan.clone(),
    }
}

/// Resolves when the daemon's accounts changed; `false` once they cannot change any more. Pends
/// forever for a chat that has no accounts (not Codex; for Claude's usage, not Claude).
pub(super) async fn account_changed<T>(rx: &mut Option<watch::Receiver<T>>) -> bool {
    match rx {
        Some(rx) => rx.changed().await.is_ok(),
        None => std::future::pending().await,
    }
}

impl Actor {
    /// The process was started on the account the daemon had active at this moment (it reads
    /// `auth.json`), so the generation seen now is the one it is on.
    pub(super) fn account_begin(&mut self, d: &Daemon) {
        if self.driver.agent() != Agent::Codex {
            return;
        }
        let rx = d.codex_accounts.generation();
        self.account_gen = Some(*rx.borrow());
        self.account_rx = Some(rx);
    }

    /// Brings the process onto the daemon's active account when that moved since it last took
    /// one, and handles a usage limit that was waiting for the turn to end. Nothing happens while
    /// a turn runs; the turn's end calls this again.
    pub(super) async fn account_sync(&mut self, d: &Daemon) {
        if self.driver.agent() != Agent::Codex || self.driver.status() != AgentStatus::Idle {
            return;
        }
        if std::mem::take(&mut self.limit_pending) {
            self.account_limit(d).await;
        }
        let gen = *d.codex_accounts.generation().borrow();
        if self.account_gen == Some(gen) {
            return;
        }
        let t = match d.codex_accounts.active_tokens().await {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!(sid = %self.sid, %e, "codex account: no tokens to give");
                return;
            }
        };
        match self.driver.set_account(&tokens_of(&t), &mut self.out) {
            Ok(()) => {
                let moved = self.account_id.as_deref() != Some(t.account_id.as_str());
                self.account_gen = Some(gen);
                self.account_id = Some(t.account_id);
                self.flush().await;
                // another account: a chat that waited for usage goes on with it
                if moved {
                    self.limit_go(d).await;
                }
            }
            // not initialized yet: the next call tries again
            Err(Error::State(_)) => {}
            Err(e) => tracing::warn!(sid = %self.sid, %e, "codex account not switched"),
        }
    }

    /// The turn failed on its account's usage limit: move to an account that has room and send
    /// the chat's last message once more, or say which account resets first when none has room.
    async fn account_limit(&mut self, d: &Daemon) {
        let from = match self.account_id.clone() {
            Some(a) => a,
            None => match d.codex_accounts.active_tokens().await {
                Ok(t) => t.account_id,
                Err(_) => return,
            },
        };
        let text = match d.codex_accounts.on_usage_limit(&from).await {
            Some(t) => match self.driver.set_account(&tokens_of(&t), &mut self.out) {
                Ok(()) => {
                    self.account_gen = Some(*d.codex_accounts.generation().borrow());
                    self.account_id = Some(t.account_id.clone());
                    let mut text = format!(
                        "usage limit reached: switched to account {}; retrying",
                        t.number
                    );
                    if !self.limit_retry {
                        if let Some((last, _)) = self.last_prompt.clone() {
                            self.limit_retry = true;
                            if let Err(e) =
                                self.driver.prompt(&last, PromptHow::Queue, &mut self.out)
                            {
                                text =
                                    format!("usage limit reached: the retry did not start ({e})");
                            }
                        }
                    }
                    self.flush().await;
                    text
                }
                Err(e) => format!("usage limit reached; the account could not be switched ({e})"),
            },
            None => {
                let reset = d.codex_accounts.soonest_reset();
                let text = match reset {
                    Some((n, at)) => format!(
                        "every account is out of usage: account {n} resets first, {}",
                        when(at)
                    ),
                    None => "every account is out of usage".to_owned(),
                };
                self.event(d, &text);
                // the chat waits for that reset, or for another account, and goes on by itself
                let id = format!("x{}", Id::new());
                self.limit_stopped(d, &id, None, reset.map(|(_, at)| at));
                return;
            }
        };
        self.event(d, &text);
    }

    /// Notices that a usage limit was reached while a turn runs; handled once the turn is over.
    pub(super) fn account_limit_seen(&mut self) {
        self.limit_pending = true;
    }

    /// A message is about to start a turn: it is what a usage-limit retry sends again.
    pub(super) fn account_prompted(&mut self, text: &str, how: PromptHow) {
        self.last_prompt = Some((text.to_owned(), how));
        self.limit_retry = false;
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
    fn the_tokens_debug_shows_no_token() {
        let t = ChatgptTokens {
            access_token: "AT-secret".into(),
            account_id: "acc-2".into(),
            plan: None,
        };
        assert!(!format!("{t:?}").contains("AT-secret"));
    }
}
