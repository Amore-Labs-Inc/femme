//! What is still to be handed to a co-lead's chat.
//!
//! A message is owed from the change that made it until the chat has it, or will not take it. The
//! list is part of the state: a daemon that stops in between (every deploy stops one) leaves it on
//! the disk, and the next one goes on where it was. One message at a time per chat, oldest first.
//!
//! Sent exactly once: a message leaves a row in its chat, under the id it was sent with, before
//! the agent gets it. Where the old daemon had begun to hand one over, that row says how far it
//! came. A `/` command leaves none, and neither does a chat shown as a terminal: there nobody can
//! tell, so it is not sent again and the user is asked to.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use femme_proto::rpc::Attachment;
use femme_proto::state::{Item, ItemKind, ItemStatus, Mode, SessionStatus};
use femme_proto::{OpId, Sid};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::oneshot;

use super::rounds;
use super::solo::{self, deliver, plain, Doing, Talk};
use super::turns::body;
use super::State;
use crate::daemon::Daemon;

/// How often a chat is looked at after a restart for a message that was on its way.
const LOOK: Duration = Duration::from_millis(250);
/// The same while the chat is at work: that can take minutes.
const LOOK_BUSY: Duration = Duration::from_secs(1);
/// So many looks until a chat that is back and at rest has said what it did not get: 10 s.
const SETTLED: u32 = 40;
/// So many looks until a chat is no longer expected back: 2 minutes.
const AWAY: u32 = if cfg!(test) { 60 } else { 480 };
/// So many looks at one it did not get until that is sure: 3 s.
const ECHOED: u32 = 12;
/// So many looks while the chat is at work: 10 minutes. What comes after the message waits behind it
/// so long, and a row can stay at work for good.
const BUSY: u32 = if cfg!(test) { 16 } else { 600 };
/// Why a message stands as not sent, for the user.
const UNSURE: &str = "FEMME restarted while it was being sent: it may have arrived";
const ASKS: &str =
    "FEMME restarted while it was being sent, and the chat waits for your answer to a \
     question: it may read the message after that";
const NEVER_SENT: &str = "FEMME restarted before it was sent";
const GONE: &str = "its message is gone from its chat";
const TAKEN_BACK: &str = "the message was taken back in its own chat";

/// What a message is, for what comes of it once it is handed over or not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum What {
    /// The user's words to one lead alone.
    Talk { id: String },
    /// A round's message, or a fight's, to one side.
    Side { round: String, seat: String },
    /// To the one who runs a round.
    Run { round: String },
    /// To the one who looks at what came out.
    Check { round: String, checker: String },
    /// What that one found, to the one who ran it.
    Found {
        round: String,
        checker: String,
        found: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Owed {
    /// What it is sent under: its row in the chat has it too.
    pub op: String,
    pub sid: Sid,
    pub text: String,
    #[serde(default)]
    pub blobs: Vec<Attachment>,
    pub what: What,
    /// Handing it over has begun.
    #[serde(default)]
    pub begun: bool,
    /// The user said it again: a chat that gave up is started for it, once.
    #[serde(default)]
    pub again: bool,
}

impl State {
    /// Puts a message on the list; [`post`] sends it once this change is made.
    pub(super) fn owe(
        &mut self,
        sid: Sid,
        text: String,
        blobs: Vec<Attachment>,
        what: What,
    ) -> String {
        let op = OpId::new().to_string();
        if let What::Talk { id } = &what {
            if let Some(t) = self.talk_mut(id) {
                t.op = Some(op.clone());
            }
        }
        self.owed.push(Owed {
            op: op.clone(),
            sid,
            text,
            blobs,
            what,
            begun: false,
            again: false,
        });
        op
    }

    /// [`State::owe`] for a message the user says again.
    pub(super) fn owe_again(&mut self, sid: Sid, text: String, blobs: Vec<Attachment>, what: What) {
        self.owe(sid, text, blobs, what);
        if let Some(o) = self.owed.last_mut() {
            o.again = true;
        }
    }
}

impl State {
    /// The messages of a round that is gone are not sent any more.
    pub(super) fn not_owed(&mut self, round: &str) {
        let of_it = |o: &Owed| matches!(&o.what, What::Side { round: r, .. } if r == round);
        self.owed.retain(|o| !of_it(o));
    }
}

/// Who waits to hear how handing a message over went.
pub(super) type Outcomes = Mutex<HashMap<String, oneshot::Sender<Result<(), String>>>>;

/// How handing over the message `op` goes; asked in the change that puts it on the list.
pub(super) fn outcome(d: &Daemon, op: &str) -> oneshot::Receiver<Result<(), String>> {
    let (tell, told) = oneshot::channel();
    let mut all = d.org.outcomes.lock().unwrap_or_else(|e| e.into_inner());
    all.insert(op.to_owned(), tell);
    told
}

/// Hands over what is owed to a chat, on a task of its own: a chat that is just starting takes a
/// while.
pub(super) fn post(d: &Daemon, sid: Sid) {
    let me = d.me.clone();
    tokio::spawn(async move {
        let Some(d) = me.upgrade() else { return };
        let lane = d.org.lane(sid);
        let _alone = lane.lock().await;
        let next = || {
            d.org
                .read(|st| st.owed.iter().find(|o| o.sid == sid).cloned())
        };
        while let Some(o) = next() {
            let sent = hand_over(&d, &o).await;
            settle(&d, &o, sent);
        }
    });
}

/// Whether the message under `op` is still on the list: then nothing is lost yet.
pub(super) fn is_owed(st: &State, op: Option<&str>) -> bool {
    op.is_some_and(|op| st.owed.iter().any(|o| o.op == op))
}

async fn hand_over(d: &Daemon, o: &Owed) -> Result<(), String> {
    let op = o.op.parse::<OpId>().map_err(|e| e.to_string())?;
    // begun by a daemon that is gone: this one hands over one at a time
    if o.begun {
        if came(d, o.sid, &o.op) {
            match fared(d, o).await {
                Fared::Got => return Ok(()),
                Fared::Unsure(why) => return Err(why.to_owned()),
                Fared::Missed => {}
            }
        } else if !d
            .session(o.sid)
            .is_ok_and(|s| crate::sent::saves(d, &s, &o.text))
        {
            return Err(UNSURE.to_owned());
        }
    }
    // a chat whose holder is slow after a restart: kept on the list until it is back
    for _ in 0..AWAY {
        if !d.not_back(o.sid) {
            break;
        }
        tokio::time::sleep(LOOK).await;
    }
    let mut owed = false;
    d.org.change_if(|st| {
        let mine = st.owed.iter_mut().find(|x| x.op == o.op);
        owed = mine.is_some();
        mine.is_some_and(|x| !std::mem::replace(&mut x.begun, true))
    });
    if !owed {
        // the user went elsewhere with it while the chat was looked at
        return Err(NEVER_SENT.to_owned());
    }
    if o.again {
        let started = d.start_again(o.sid).await;
        started.map_err(|e| plain(d, o.sid, &e))?;
    }
    deliver(d, o.sid, &o.text, &o.blobs, op)
        .await
        .map_err(|e| plain(d, o.sid, &e))
}

/// What became of a message the chat has a row of.
enum Fared {
    /// The agent has it.
    Got,
    /// It never got it, and the row is gone: the message can be sent anew.
    Missed,
    /// Nobody can tell, and why. Rather once with a button than twice.
    Unsure(&'static str),
}

/// How the message fared that the last daemon had begun to hand over. The chat says so once it rests
/// ([`crate::sent::settle`]): at once when it is back, or, where a turn or a compaction still runs,
/// at its end. Until it is back nothing it said counts, and no time runs. An agent that did get the
/// message reads it within a moment, and then it was got after all. A chat that waits for the user's
/// answer is at rest here: that can take days, and what comes after the message would wait as long.
async fn fared(d: &Daemon, o: &Owed) -> Fared {
    let Some((first, _)) = row_of(d, o.sid, &o.op) else {
        return Fared::Got;
    };
    // that one row from here on: a chat can hold thousands
    let row = || {
        let item = |c: &_| femme_store::items::get_item(c, o.sid, &first.item_id);
        d.store.read(item).ok().flatten()
    };
    let (mut away, mut waits, mut missed, mut busy) = (0, 0, 0, 0);
    while away < AWAY && waits < SETTLED && busy < BUSY {
        let mut look = LOOK;
        let Some(i) = row() else { return Fared::Got };
        match i.status {
            ItemStatus::Pending | ItemStatus::Failed if is_busy(d, o.sid) => {
                (waits, busy, look) = (0, busy + 1, LOOK_BUSY);
            }
            ItemStatus::Pending | ItemStatus::Failed if !d.org.has_come_back(o.sid) => away += 1,
            ItemStatus::Pending => waits += 1,
            ItemStatus::Failed if missed < ECHOED => missed += 1,
            ItemStatus::Failed if d.forget_missed(o.sid, &i.item_id) => return Fared::Missed,
            _ => return Fared::Got,
        }
        tokio::time::sleep(look).await;
    }
    match d.session(o.sid).map(|s| s.status) {
        Ok(SessionStatus::Blocked) => Fared::Unsure(ASKS),
        _ => Fared::Unsure(UNSURE),
    }
}

/// Something still runs in the chat.
fn is_busy(d: &Daemon, sid: Sid) -> bool {
    use SessionStatus::{Starting, Working};
    let status = d.session(sid).map(|s| s.status);
    matches!(status, Ok(Starting | Working))
}

/// Whether the chat has the message sent under `op`, read or not.
pub(super) fn came(d: &Daemon, sid: Sid, op: &str) -> bool {
    row_of(d, sid, op).is_some()
}

/// The message a chat was sent under `op`, with its body.
pub(super) fn row_of(d: &Daemon, sid: Sid, op: &str) -> Option<(Item, Value)> {
    let mut all = rows(d, sid).map(|i| {
        let b = body(d, &i);
        (i, b)
    });
    all.find(|(_, b)| b["op"].as_str() == Some(op))
}

/// The messages a chat was sent, newest first.
fn rows(d: &Daemon, sid: Sid) -> impl Iterator<Item = Item> {
    let all = [
        ItemStatus::Pending,
        ItemStatus::Failed,
        ItemStatus::Completed,
    ];
    let rows = d
        .store
        .read(|c| femme_store::items::items_with_status(c, sid, ItemKind::UserMessage, &all));
    rows.unwrap_or_default().into_iter().rev()
}

/// It is off the list, and what it was for knows how it went: one change, so that no restart falls
/// in between.
fn settle(d: &Daemon, o: &Owed, sent: Result<(), String>) {
    let command = crate::sent::is_command(d, &o.text);
    let next = d.org.change(|st| {
        st.owed.retain(|x| x.op != o.op);
        if sent.is_err() {
            st.untold(o.sid, &o.op);
        }
        went(st, o, command, &sent)
    });
    if let Some(sid) = next {
        post(d, sid);
    }
    if let What::Side { round, .. } = &o.what {
        rounds::settle(d, round);
    }
    // taken back before it was off the list
    let row = sent.is_ok()
        && d.session(o.sid)
            .is_ok_and(|s| crate::sent::saves(d, &s, &o.text));
    if row && !came(d, o.sid, &o.op) {
        taken_back(d, o.sid);
    }
    let mut waits = d.org.outcomes.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(tell) = waits.remove(&o.op) {
        let _ = tell.send(sent);
    }
    drop(waits);
    solo::hear(d, o.sid);
}

/// What comes of a message that was handed over, or was not; the chat that is owed one for it.
fn went(st: &mut State, o: &Owed, command: bool, sent: &Result<(), String>) -> Option<Sid> {
    match (&o.what, sent) {
        (What::Talk { id }, sent) => {
            let mine = |t: &&mut Talk| t.op.as_ref() == Some(&o.op);
            let t = st.talk_mut(id).filter(mine)?;
            match sent {
                Err(why) => (t.state, t.why) = (Doing::Failed, Some(why.clone())),
                // the agent's own business: nothing in the chat answers it
                Ok(()) if command => t.state = Doing::Done,
                Ok(()) => {}
            }
        }
        (What::Side { round, seat }, Err(why)) => st.round_mut(round)?.no_answer(seat, why),
        (What::Run { round }, Ok(())) => st.runs(round),
        (What::Run { round }, Err(_)) => st.not_run(round),
        (What::Check { round, checker }, Err(why)) => {
            tracing::warn!(why, round, checker, "nobody checks this round");
            let r = st.round_mut(round)?.clone();
            if st.alone(&r.person) == r.winner.as_deref() {
                return st.tell_runner(&r, checker, format!("It was not checked: {why}."));
            }
        }
        (
            What::Found {
                round,
                checker,
                found,
            },
            Err(why),
        ) => {
            tracing::warn!(why, round, "the finding stands under the round");
            st.note_found(round, checker, found);
        }
        (What::Side { .. } | What::Check { .. } | What::Found { .. }, Ok(())) => {}
    }
    None
}

/// The daemon has started: what the one before it left is handed over.
pub(super) fn resume(d: &Daemon) {
    let waits = |s| {
        if s == Doing::Waiting {
            NEVER_SENT
        } else {
            GONE
        }
    };
    forsaken(d, None, |s| (Doing::Failed, waits(s)));
    let mut sids: Vec<Sid> = d.org.read(|st| st.owed.iter().map(|o| o.sid).collect());
    sids.sort_unstable();
    sids.dedup();
    for sid in sids {
        post(d, sid);
    }
}

/// The user took back a message in the lead's own chat, right after it was sent: it is gone there,
/// and nothing will answer it.
pub(super) fn taken_back(d: &Daemon, sid: Sid) {
    forsaken(d, Some(sid), |_| (Doing::Stopped, TAKEN_BACK));
}

/// Looks for messages that something waits on though they are neither on the list nor in their chat
/// (`only` that one, when given): nothing will come of them, and they say so. Not sent by
/// themselves: an older daemon kept no list, so they may be days old. The user has the button. A chat
/// shown as a terminal keeps no rows, so there a talk without one may well have been read: it is
/// left as it is.
fn forsaken(d: &Daemon, only: Option<Sid>, ends: impl Fn(Doing) -> (Doing, &'static str)) {
    let terminal = |sid| d.session(sid).is_ok_and(|s| s.mode == Mode::Tui);
    let (talks, sides) = d.org.read(|st| (talks_on(st, only), sides_on(st, only)));
    for (id, op, sid, state) in talks {
        if sid.is_some_and(|sid| terminal(sid) || came(d, sid, &op)) {
            continue;
        }
        let (state, why) = ends(state);
        d.org.change(|st| {
            // typed into that chat: the words are back in its input
            let typed = |t: &Talk| state == Doing::Stopped && t.items.first() == Some(&t.id);
            for all in st.talks.values_mut() {
                all.retain(|t| t.id != id || !typed(t));
            }
            if let Some(t) = st.talk_mut(&id) {
                (t.state, t.why) = (state, Some(why.to_owned()));
                t.said.clear();
            }
        });
    }
    for (round, seat, mark, sid) in sides {
        if sid.is_some_and(|sid| rows(d, sid).any(|i| i.preview.starts_with(&mark))) {
            continue;
        }
        let (_, why) = ends(Doing::Waiting);
        d.org.change(|st| {
            if let Some(r) = st.round_mut(&round) {
                r.no_answer(&seat, why);
            }
        });
        rounds::settle(d, &round);
    }
}

/// The talks that wait for an answer and are not on the list: the talk, what it was sent under, the
/// chat and how it stands.
fn talks_on(st: &State, only: Option<Sid>) -> Vec<(String, String, Option<Sid>, Doing)> {
    let mut out = Vec::new();
    for (p, t) in st
        .talks
        .iter()
        .flat_map(|(p, all)| all.iter().map(move |t| (p, t)))
    {
        let (Some(op), Doing::Waiting | Doing::Working) = (&t.op, t.state) else {
            continue;
        };
        let sid = st.chat_of(p, &t.seat);
        let listed = st.owed.iter().any(|o| o.op == *op);
        if !listed && t.asked() && (only.is_none() || sid == only) {
            out.push((t.id.clone(), op.clone(), sid, t.state));
        }
    }
    out
}

/// The same for the sides of the rounds: the round, the seat, the mark of its message and the chat.
fn sides_on(st: &State, only: Option<Sid>) -> Vec<(String, String, String, Option<Sid>)> {
    let mut out = Vec::new();
    for r in st.rounds.values().flatten() {
        let (seats, mark) = r.waits_for();
        for seat in seats {
            let sid = st.chat_of(&r.person, &seat);
            let what = What::Side {
                round: r.id.clone(),
                seat: seat.clone(),
            };
            let listed = st.owed.iter().any(|o| o.what == what);
            if !listed && (only.is_none() || sid == only) {
                out.push((r.id.clone(), seat, mark.clone(), sid));
            }
        }
    }
    out
}
