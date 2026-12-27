//! The daemon's start: every open session goes back to its holder, which outlived the last daemon.
//!
//! No holder can keep the daemon from starting. Each one is asked in a task of its own, the start
//! waits for it only so long, and the task goes on: a holder that was slow is taken over when it
//! answers. It is never stopped for being slow, since its chat may be in the middle of a turn.

use std::collections::HashSet;
use std::sync::Weak;
use std::time::Duration;

use femme_proto::state::{Agent, Mode, Session, SessionStatus};
use femme_proto::Sid;
use femme_store::sessions;
use tokio::time::timeout;

use super::{interrupted, sweepable, MAIN};
use crate::daemon::Daemon;
use crate::headless;
use crate::holder_client::{stop_deaf, Dirs, Holder, SHUTDOWN_WAIT};

/// How long the start waits for one holder.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long for each one more, once [`MANY`] have not answered in that time: systemd gives the whole
/// start 90 s.
const LITTLE: Duration = Duration::from_millis(200);
const MANY: u32 = 4;
/// When a session whose holder still says nothing is called interrupted. Until then its row stays as
/// it was: a queued issue is given up over an interrupted session, and a holder may only be slow.
pub(crate) const LOST: Duration = Duration::from_secs(300);

impl Daemon {
    /// Reattaches every open session to its holder. No holder → `Interrupted`; holder but a
    /// dead main pane → closed; a holder no open session claims → stopped. One that does not answer
    /// is waited for beside the start.
    pub async fn reconcile(&self) {
        let open = self
            .store
            .read(|c| sessions::list_sessions(c, false))
            .unwrap_or_default();
        let claimed: HashSet<Sid> = open.iter().map(|s| s.id).collect();
        let mut late = 0;
        for s in open {
            // Born headless (it has attach state): its actor takes it over, whatever mode it is in now.
            let managed = s.agent != Agent::Shell
                && self
                    .store
                    .read(|c| sessions::agent_state(c, s.id))
                    .ok()
                    .flatten()
                    .is_some();
            if managed && s.status == SessionStatus::Failed {
                continue; // nothing runs until the next message to it
            }
            let sid = s.id;
            let job = tokio::spawn(take_over(self.me.clone(), s, managed, LOST));
            if timeout(patience(late), job).await.is_err() {
                late += 1;
                tracing::warn!(%sid, "holder does not answer yet; the start goes on without it");
            }
        }
        for sid in self.sessions.dirs.live_sockets() {
            if claimed.contains(&sid) {
                continue; // reattached above
            }
            // A read error counts as unknown: leaving a holder up is recoverable, stopping it is not.
            let known = matches!(
                self.store.read(|c| sessions::get_session(c, sid)),
                Ok(Some(_))
            );
            if !sweepable(known, claimed.contains(&sid)) {
                tracing::info!(%sid, "holder of a session this store never had; leaving it alone");
                continue;
            }
            let job = tokio::spawn(sweep(self.sessions.dirs.clone(), sid));
            if timeout(patience(late), job).await.is_err() {
                late += 1;
            }
        }
    }
}

impl Daemon {
    /// The chat `sid` is open and nothing here drives it yet: its holder has not answered since the
    /// daemon started. False for one that was given up.
    pub(crate) fn not_back(&self, sid: Sid) -> bool {
        use SessionStatus::{Blocked, Idle, Paused, Starting, Working};
        self.session(sid).is_ok_and(|s| {
            matches!(s.status, Starting | Idle | Working | Blocked | Paused)
                && match s.mode {
                    Mode::Headless => self.sessions.head(sid).is_none(),
                    Mode::Tui => self.sessions.live(sid).is_err(),
                }
        })
    }
}

/// How long the start waits for the next holder after `late` have let it wait in vain.
fn patience(late: u32) -> Duration {
    if late < MANY {
        PATIENCE
    } else {
        LITTLE
    }
}

/// Stops the holder of a closed session, whether it answers or not.
async fn sweep(dirs: Dirs, sid: Sid) {
    match timeout(SHUTDOWN_WAIT, Holder::connect(&dirs, sid)).await {
        Ok(Ok(h)) => {
            tracing::warn!(%sid, "holder of no open session; stopping it");
            let _ = h.shutdown().await;
        }
        Ok(Err(_)) => {}
        Err(_) => stop_deaf(sid, None).await,
    }
}

/// Takes the open session `s` over from its holder, however long that takes to answer. After `lost`
/// its row says interrupted, until it does.
pub(crate) async fn take_over(me: Weak<Daemon>, s: Session, managed: bool, lost: Duration) {
    let Some(dirs) = me.upgrade().map(|d| d.sessions.dirs.clone()) else {
        return;
    };
    let sid = s.id;
    let mut asked = std::pin::pin!(Holder::connect(&dirs, sid));
    let (found, was_lost) = match timeout(lost, &mut asked).await {
        Ok(found) => (found, false),
        Err(_) => {
            {
                let Some(d) = me.upgrade() else { return };
                let _ = d.update(sid, interrupted);
                tracing::warn!(%sid, "holder still silent; session interrupted");
            }
            (asked.await, true)
        }
    };
    let Some(d) = me.upgrade() else { return };
    // as it is now: it may have been closed, or renamed, while its holder was silent
    let mut now = match d.store.read(|c| sessions::get_session(c, sid)) {
        Ok(Some(now)) if now.closed.is_none() => now,
        Ok(_) => return,
        Err(_) => s.clone(),
    };
    if was_lost && found.is_ok() {
        let back = d.update(sid, |now| {
            // a terminal's hooks write its row without the holder: what they said since counts
            if now.status == SessionStatus::Interrupted {
                now.status = s.status;
                now.attention = s.attention;
                now.bg_tasks = s.bg_tasks.clone();
            }
        });
        now = back.unwrap_or(now);
    }
    match found {
        Ok(h) if managed => match headless::reattach(&d, &now, h).await {
            Ok(()) => tracing::info!(%sid, "headless session reattached"),
            Err(e) => {
                // No actor will drive it: its row must not go on saying `working`.
                let _ = d.update(sid, interrupted);
                tracing::warn!(%sid, %e, "headless session not reattached");
            }
        },
        Ok(h) if h.info.panes.iter().any(|p| p.no == MAIN && p.alive) => {
            match d.adopt(h, sid).await {
                Ok(()) => tracing::info!(%sid, "session reattached"),
                Err(e) => tracing::warn!(%sid, %e, "session not reattached"),
            }
        }
        Ok(h) => {
            let _ = h.shutdown().await;
            let _ = d.write(|tx, at| tx.close_session(sid, at));
            tracing::info!(%sid, "session's pane had exited; closed");
        }
        Err(_) if now.status != SessionStatus::Interrupted => {
            let _ = d.update(sid, interrupted);
            tracing::warn!(%sid, "no holder; session interrupted");
        }
        Err(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// However many holders are deaf, the start is through before systemd ends it.
    #[test]
    fn a_start_with_every_holder_deaf_ends_in_time() {
        let all: Duration = (0..150).map(patience).sum();
        assert!(all < Duration::from_secs(60), "{all:?}");
    }
}
