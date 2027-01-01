//! The archive (docs/org.md): the chats the lists of the apps put away, so that what is left there is
//! what the user is at. One rule, here, so that every app says the same. Nothing is closed or
//! deleted by it: a chat in the archive opens, answers and is found as before, and is back on the
//! list as soon as the rule holds again.
//!
//! Nothing is kept about when the user wrote where: that stands in the chats, and their messages
//! have an index of their own. Their answers to questions have none, so the time of those is kept
//! ([`answered`]); and the outcome is, so that the apps hear of a change of it and of nothing else.

use std::collections::BTreeSet;
use std::sync::Mutex;
use std::time::Duration;

use femme_proto::state::{
    Attention, GoalState, Item, ItemKind, ItemStatus, Mode, Row, Session, SessionStatus,
};
use femme_proto::Sid;
use femme_store::{items, sessions};
use rusqlite::Connection;
use serde_json::Value;

use super::{waiting, State};
use crate::daemon::{now_ms, Daemon};

const HOUR: i64 = 3_600_000;
/// How long a chat stays on the list after the user wrote in it.
pub(super) const WROTE: i64 = 72 * HOUR;
/// How long after anything happened in it: a worker that is done does not vanish at once.
pub(super) const QUIET: i64 = 6 * HOUR;
/// How often all chats are looked at, for those that only time moves.
const TICK: Duration = Duration::from_secs(60);

/// The chats something happened to since the last look.
#[derive(Default)]
pub(crate) struct News {
    chats: Mutex<BTreeSet<Sid>>,
    wake: tokio::sync::Notify,
}

impl News {
    pub(crate) fn add(&self, more: BTreeSet<Sid>) {
        if !more.is_empty() {
            let mut chats = self.chats.lock().unwrap_or_else(|e| e.into_inner());
            chats.extend(more);
            self.wake.notify_one();
        }
    }

    fn take(&self) -> BTreeSet<Sid> {
        std::mem::take(&mut *self.chats.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// The user answered a question of chat `sid` at `now`: that is talking to it.
pub(crate) fn answered(d: &Daemon, sid: Sid, now: i64) {
    d.org.note(|st| {
        st.answered.retain(|_, at| *at > now - WROTE);
        st.answered.insert(sid, now);
    });
    d.org.news.add(BTreeSet::from([sid]));
}

/// The chats whose place a change of `rows` may move: another state, or a message.
pub(crate) fn touched(rows: &[Row]) -> BTreeSet<Sid> {
    let of = |r: &Row| match r {
        Row::Session(s) => Some(s.id),
        Row::Item(i) if i.kind == ItemKind::UserMessage => Some(i.sid),
        _ => None,
    };
    rows.iter().filter_map(of).collect()
}

/// Looks at all chats now, and from then on at each as something happens to it, and at all again
/// every minute.
pub(super) fn keep(d: &Daemon) {
    look(d, None, now_ms());
    let (me, news) = (d.me.clone(), d.org.news.clone());
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.tick().await; // the first one is due at once
        loop {
            let all = tokio::select! {
                _ = tick.tick() => true,
                _ = news.wake.notified() => false,
            };
            let Some(d) = me.upgrade() else { return };
            let some = news.take();
            look(&d, (!all).then_some(&some), now_ms());
        }
    });
}

/// Puts `some` chats, or all, where they belong at `now`. The apps hear of it when one moves.
pub(super) fn look(d: &Daemon, some: Option<&BTreeSet<Sid>>, now: i64) {
    let stay: BTreeSet<Sid> = d.org.read(|st| {
        let seats = st.people.iter().flat_map(|p| &p.seats);
        let answered = st.answered.iter().filter(|(_, at)| **at > now - WROTE);
        let answered = answered.map(|(sid, _)| *sid);
        seats.filter_map(|s| s.sid).chain(answered).collect()
    });
    let away = d.store.read(|c| {
        let chats = match some {
            None => sessions::list_sessions(c, false)?,
            Some(sids) => {
                let found = sids.iter().map(|s| sessions::get_session(c, *s));
                let found: Vec<_> = found.collect::<femme_store::Result<_>>()?;
                found.into_iter().flatten().collect()
            }
        };
        let mut away = BTreeSet::new();
        for s in chats {
            if s.closed.is_none() && !stay.contains(&s.id) && !listed(c, &s, now)? {
                away.insert(s.id);
            }
        }
        Ok(away)
    });
    let away = match away {
        Ok(a) => a,
        Err(e) => return tracing::warn!(%e, "the archive stays as it was"),
    };
    d.org.change_if(|st| {
        let mut all = match some {
            None => BTreeSet::new(),
            Some(sids) => &st.archive - sids,
        };
        all.extend(away);
        let moved = all != st.archive;
        st.archive = all;
        moved
    });
}

/// Whether the open chat `s`, which is no manager's own and where the user answered nothing, stands on the list at `now`.
fn listed(c: &Connection, s: &Session, now: i64) -> femme_store::Result<bool> {
    // What is typed in a terminal is not known here.
    if s.mode == Mode::Tui || at_work(s) {
        return Ok(true);
    }
    let pending = [ItemStatus::Pending];
    if !items::items_with_status(c, s.id, ItemKind::UserMessage, &pending)?.is_empty() {
        return Ok(true);
    }
    // newest first, so this costs one row
    let newest = items::newest_of(c, s.id, &HAPPENS, 1)?;
    if newest.first().map_or(s.created, |i| i.ts) > now - QUIET {
        return Ok(true);
    }
    wrote(c, s, now - WROTE)
}

/// What counts as something happening in a chat: not a note about it, which a restart of the daemon
/// may leave in many.
const HAPPENS: [ItemKind; 8] = [
    ItemKind::UserMessage,
    ItemKind::PeerMessage,
    ItemKind::AssistantMessage,
    ItemKind::ToolCall,
    ItemKind::ToolResult,
    ItemKind::Question,
    ItemKind::TurnStart,
    ItemKind::TurnEnd,
];

/// Whether `s` works, waits for the user's answer, or has something running that will wake it.
fn at_work(s: &Session) -> bool {
    use SessionStatus::{Blocked, Starting, Working};
    let goal = s.goal.as_ref().map(|g| g.state);
    matches!(s.status, Working | Starting | Blocked)
        || s.attention == Attention::Blocked
        || matches!(goal, Some(GoalState::Active | GoalState::NotMet))
        || !s.bg_tasks.is_empty()
}

/// Whether the user wrote in `s` after `since`, or a message of theirs is the last one and the agent
/// never got it.
fn wrote(c: &Connection, s: &Session, since: i64) -> femme_store::Result<bool> {
    // the work another chat started it with
    let brief = match s.parent {
        Some(_) => items::first_user_message(c, s.id)?,
        None => None,
    };
    let (mut found, mut newest) = (false, true);
    items::each_user_message(c, s.id, |i| {
        let unsent = std::mem::take(&mut newest) && i.status == ItemStatus::Failed;
        if i.ts <= since && !unsent {
            return Ok(false);
        }
        found = i.parent.is_none() && brief.as_ref() != Some(&i.item_id) && users(c, &i)?;
        Ok(!found)
    })?;
    Ok(found)
}

/// Whether the user wrote message `i`, as [`waiting`] tells it. That one takes a message for theirs
/// when in doubt, for a push too many is fine; here a client must have sent it too (it has the id of
/// that, which a timer's has not), and no teammate through a guest's chat.
fn users(c: &Connection, i: &Item) -> femme_store::Result<bool> {
    if !waiting::may_be_users(i) || crate::guest::is_theirs(&i.preview) {
        return Ok(false);
    }
    let body = match (&i.body, i.blob_hash) {
        (Some(b), _) => b.clone(),
        (None, Some(hash)) => {
            let long = items::get_blob(c, &hash)?.unwrap_or_default();
            String::from_utf8_lossy(&long).into_owned()
        }
        (None, None) => String::new(),
    };
    // one so long that it was cut off is no chat's and no machine's
    let Ok(body) = serde_json::from_str::<Value>(&body) else {
        return Ok(!body.is_empty());
    };
    let text = body["text"].as_str().unwrap_or_default();
    Ok(body["op"].is_string() && !crate::spawn::is_task(text))
}

/// The open chats of `chats` in the archive, as the apps read them. One that got a manager's seat
/// since the last look is not among them.
pub(super) fn shown(st: &State, chats: &[Session]) -> Vec<String> {
    let away = |s: &&Session| st.archive.contains(&s.id) && st.seat_of(s.id).is_none();
    chats
        .iter()
        .filter(away)
        .map(|s| s.id.to_string())
        .collect()
}
