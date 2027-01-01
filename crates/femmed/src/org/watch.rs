//! Watchdogs (docs/org.md): a chat keeps an eye on another one and is woken when something happens
//! there. `femmed watch` sets one that lasts, over turns, compactions and restarts, until it is taken
//! away or one of the two chats is closed; a `femmed wait` that runs in a chat shows as one while it
//! runs. The apps show both above the message box of the chat that watches.
//!
//! What happened is read from what the watched chat has stored ([`event`]), never from a hook in
//! memory. Each watch keeps what it has told, so one event wakes once, over a restart too. While the
//! watching chat works its news wait, and go as one message when it rests. They are FEMME's words,
//! marked as its other notes are: nobody takes them for the user's.

mod event;
#[cfg(test)]
mod tests;

pub(crate) mod cli;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::time::Duration;

use femme_proto::state::{ItemKind, ItemStatus, Mode, Row, Session, SessionStatus};
use femme_proto::{OpId, Sid};
use femme_store::sessions;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::time::Instant;

use super::{bad, field, new_id, outbox, rounds, sid_in, Said, State};
use crate::core::CoreError;
use crate::daemon::{now_ms, Daemon};
use crate::headless::handoff::{RECORD, RECORD_END};
use event::{Event, OUT, WORKING};

/// How long a chat has to rest before what happened counts: one that goes on with the next message, or
/// with a turn of its own, has not stopped.
const CALM: Duration = Duration::from_millis(if cfg!(test) { 60 } else { 3000 });
/// The same at a limit: FEMME may move the chat to another account.
const CALM_LIMIT: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 20_000 });
/// Changes that come together are looked at once.
const TOGETHER: Duration = Duration::from_millis(if cfg!(test) { 5 } else { 250 });
/// How often everything is looked at without a change.
const TICK: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 60 });
/// How long a `femmed wait` is shown after it last said that it runs.
const LEASE: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 12_000 });
/// Watches one chat may have.
const MOST: usize = 20;
/// How much of a note is kept.
const NOTE_MAX: usize = 300;
/// What a watch remembers of what it told: the kinds alternate, and an old one is never met again.
const TOLD_KEPT: usize = 12;
/// News of one watch that wait for the watching chat to rest.
const NEWS_KEPT: usize = 5;
/// How often a message that does not arrive is sent.
const TRIES: u32 = 5;

/// One chat that keeps an eye on another.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Watch {
    pub id: String,
    /// Who watches, and whom.
    pub by: Sid,
    pub on: Sid,
    /// Why, in the watching chat's words: it may have been compacted since.
    pub note: String,
    /// The ordinary end of a turn is left out.
    pub trouble: bool,
    pub at: i64,
    /// The last item of the watched chat that is no news any more.
    pub seq: u64,
    /// The keys of what was told ([`Event::key`]).
    pub told: Vec<String>,
    /// What is still to be told.
    pub news: Vec<News>,
    /// It was told that the watched chat is out of tokens: when that one goes on, it is told too, as
    /// the watching chat may have taken over.
    pub out: bool,
    /// The watched chat was closed: gone once that is told.
    pub over: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct News {
    pub key: String,
    /// The line, with the watched chat's name.
    pub line: String,
    /// When it happened, unix ms: it may be read much later.
    #[serde(default)]
    pub at: i64,
    /// The same in a few words, for the apps.
    #[serde(default)]
    pub short: String,
}

impl News {
    /// The line with its time, as read at `now`.
    fn told(&self, now: i64) -> String {
        const DAY: i64 = 86_400_000;
        let form = match self.at / DAY == now / DAY {
            true => "%H:%M UTC",
            false => "%H:%M UTC on %a %d %b",
        };
        match chrono::DateTime::from_timestamp_millis(self.at) {
            Some(at) => format!("at {} {}", at.format(form), self.line),
            None => self.line.clone(),
        }
    }
}

/// A message about watched chats on its way to the one that watches. It stands in that chat under
/// `op`, so the next daemon can tell whether it arrived.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Letter {
    pub op: String,
    pub text: String,
    /// What the apps show of it, and when that happened ([`short`]).
    #[serde(default)]
    pub short: String,
    #[serde(default)]
    pub at: i64,
    /// The chat took it.
    #[serde(default)]
    pub sent: bool,
    #[serde(default)]
    pub tries: u32,
}

/// A `femmed wait` that runs in chat `by`.
struct Wait {
    id: String,
    by: Sid,
    /// When it was first heard of, in milliseconds.
    at: i64,
    on: Vec<Seen>,
    until: Instant,
}

/// A watched chat as the apps show it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Seen {
    chat: Sid,
    name: String,
    state: String,
}

/// What is known only while the daemon runs.
#[derive(Default)]
pub(crate) struct Live {
    st: Mutex<Now>,
    wake: tokio::sync::Notify,
}

#[derive(Default)]
struct Now {
    waits: Vec<Wait>,
    seen: BTreeMap<Sid, Seen>,
    /// The chats a change of which is looked at.
    of_interest: BTreeSet<Sid>,
    /// What is waited out, and since when.
    calm: BTreeMap<String, Instant>,
    /// Chats a letter is being handed to.
    handing: BTreeSet<Sid>,
}

impl Live {
    fn with<T>(&self, f: impl FnOnce(&mut Now) -> T) -> T {
        f(&mut self.st.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Rows changed: whoever watches looks again when they are about a chat of a watch.
    pub(crate) fn stir(&self, rows: &[Row]) {
        let of = |r: &Row| match r {
            Row::Session(s) => Some(s.id),
            Row::Item(i) => match i.kind {
                ItemKind::TurnEnd
                | ItemKind::UserMessage
                | ItemKind::Question
                | ItemKind::Event => Some(i.sid),
                _ => None,
            },
            _ => None,
        };
        let known = |n: &mut Now| {
            let mut all = rows.iter().filter_map(of);
            !n.of_interest.is_empty() && all.any(|s| n.of_interest.contains(&s))
        };
        if self.with(known) {
            self.wake.notify_one();
        }
    }
}

impl Now {
    /// Whether `key` has stood for `long`; `due` is when it will have.
    fn calm(
        &mut self,
        key: &str,
        long: Duration,
        due: &mut Instant,
        met: &mut BTreeSet<String>,
    ) -> bool {
        let now = Instant::now();
        let since = *self.calm.entry(key.to_owned()).or_insert(now);
        met.insert(key.to_owned());
        let done = now >= since + long;
        if !done {
            *due = (*due).min(since + long);
        }
        done
    }
}

/// Looks at the watched chats now, and from then on whenever something happens in one.
pub(super) fn keep(d: &Daemon) {
    let me = d.me.clone();
    tokio::spawn(async move {
        loop {
            let Some(d) = me.upgrade() else { return };
            let (due, live) = (look(&d), d.org.live.clone());
            drop(d);
            let _ = tokio::time::timeout_at(due, live.wake.notified()).await;
            tokio::time::sleep(TOGETHER).await;
        }
    });
}

fn chat(d: &Daemon, sid: Sid) -> Option<Session> {
    open(d, sid).ok().flatten()
}

/// The chat `sid`, `None` when it is closed. One that cannot be read now is not closed.
fn open(d: &Daemon, sid: Sid) -> Result<Option<Session>, CoreError> {
    match d.session(sid) {
        Ok(s) => Ok(Some(s)),
        Err(CoreError::NotFound) => Ok(None),
        Err(e) => Err(e),
    }
}

/// What a chat is called: its name, or its handle.
fn name(s: &Session) -> String {
    let label = s.label.as_deref().map(str::trim).unwrap_or_default();
    match label.is_empty() {
        true => s.handle.clone(),
        false => event::short(label),
    }
}

/// The chat in a line to an agent: its name, and what it goes by in a command.
fn called(s: &Session) -> String {
    match name(s) {
        n if n == s.handle => n,
        n => format!("{n} ({})", s.handle),
    }
}

/// Looks at every watched chat: notes what is news, tells the apps what changed, and hands over what
/// can go. When to look again at the latest.
fn look(d: &Daemon) -> Instant {
    let mut due = Instant::now() + TICK;
    let mut met = BTreeSet::new();
    let watches = d.org.read(|st| st.watches.clone());
    let (waited, expired) = d.org.live.with(|n| {
        let (had, now) = (n.waits.len(), Instant::now());
        n.waits.retain(|w| w.until > now);
        due = n.waits.iter().map(|w| w.until).fold(due, Instant::min);
        let waited: Vec<(Sid, Sid)> = n
            .waits
            .iter()
            .flat_map(|w| w.on.iter().map(|s| (w.by, s.chat)))
            .collect();
        (waited, had != n.waits.len())
    });
    if watches.is_empty() && waited.is_empty() {
        d.org.live.with(|n| n.seen.clear());
        if expired {
            d.org.change(|_| ());
        }
        letters(d, &mut due, &mut met);
        settle(d, &waited, &met);
        return due;
    }
    let mut seen: BTreeMap<Sid, Seen> = BTreeMap::new();
    let mut next = Vec::new();
    for w in &watches {
        let on = match (open(d, w.by), open(d, w.on)) {
            (Ok(None), _) => continue,
            (Ok(Some(_)), Ok(on)) => on,
            // it stays as it is, and is looked at again
            (Err(e), _) | (_, Err(e)) => {
                tracing::warn!(error = ?e, "a watched chat could not be read");
                due = due.min(Instant::now() + CALM);
                let was = d.org.live.with(|n| n.seen.get(&w.on).cloned());
                seen.extend(was.map(|s| (w.on, s)));
                next.push(w.clone());
                continue;
            }
        };
        let mut w = w.clone();
        match on {
            _ if w.over => {}
            None => {
                let what = seen_name(d, w.on);
                w.news.push(News {
                    key: "closed".into(),
                    line: format!("{what} was closed: your watch on it is over"),
                    at: now_ms(),
                    short: format!("{what} was closed"),
                });
                w.over = true;
            }
            // what it says counts once it is back from a restart
            Some(s) if d.not_back(s.id) => {
                due = due.min(Instant::now() + CALM);
                let was = d.org.live.with(|n| n.seen.get(&s.id).cloned());
                let now = was.unwrap_or_else(|| seen_of(d, &s, w.seq).0);
                seen.insert(s.id, now);
            }
            Some(s) => {
                let (now, event) = seen_of(d, &s, w.seq);
                if w.out && now.state == WORKING {
                    // a try that fails at the same limit is over sooner
                    let key = format!("{}/again", w.id);
                    if d.org
                        .live
                        .with(|n| n.calm(&key, CALM_LIMIT, &mut due, &mut met))
                    {
                        w.goes_on(&s);
                    }
                }
                // it stood like this when the watch was set, maybe by a daemon from before `out`
                let fresh = event.as_ref().is_some_and(|e| !w.told.contains(&e.key));
                let unheard = w.news.iter().any(|n| Event::is_out(&n.key));
                if now.state == OUT && !fresh && !unheard {
                    w.out = true;
                }
                seen.insert(s.id, now);
                if let Some(e) = event.filter(|e| !w.told.contains(&e.key)) {
                    let long = if e.slow { CALM_LIMIT } else { CALM };
                    let key = format!("{}/{}", w.id, e.key);
                    if d.org.live.with(|n| n.calm(&key, long, &mut due, &mut met)) {
                        w.hear(&s, e);
                    }
                }
            }
        }
        next.push(w);
    }
    for (_, on) in &waited {
        if let (false, Some(s)) = (seen.contains_key(on), chat(d, *on)) {
            seen.insert(*on, seen_of(d, &s, u64::MAX).0);
        }
    }
    let shown = d.org.live.with(|n| {
        let changed = n.seen != seen;
        n.seen = seen;
        changed
    });
    let gone = next.len() != watches.len() || next.iter().any(|w| w.over);
    // what came or went while this looked is not touched
    let put = |st: &mut State| {
        st.watches.retain(|w| {
            let looked = watches.iter().any(|o| o.id == w.id);
            !looked || next.iter().any(|n| n.id == w.id)
        });
        for w in &mut st.watches {
            if let Some(n) = next.iter().find(|n| n.id == w.id) {
                (w.seq, w.over, w.out) = (n.seq, n.over, n.out);
                (w.told, w.news) = (n.told.clone(), n.news.clone());
            }
        }
    };
    if shown || gone || expired {
        d.org.change(put);
    } else if next != watches {
        d.org.note(put);
    }
    letters(d, &mut due, &mut met);
    settle(d, &waited, &met);
    due
}

/// What the next look needs: which chats it is about, and what is still waited out.
fn settle(d: &Daemon, waited: &[(Sid, Sid)], met: &BTreeSet<String>) {
    d.org.read(|st| {
        let chats = st.watches.iter().flat_map(|w| [w.by, w.on]);
        let chats = chats.chain(waited.iter().flat_map(|(by, on)| [*by, *on]));
        let chats = chats.chain(st.letters.keys().copied()).collect();
        d.org.live.with(|n| {
            n.of_interest = chats;
            n.calm.retain(|k, _| met.contains(k));
        });
    });
}

/// What a chat that is closed by now was called.
fn seen_name(d: &Daemon, sid: Sid) -> String {
    let row = d.store.read(|c| sessions::get_session(c, sid));
    row.ok()
        .flatten()
        .map_or_else(|| sid.to_string(), |s| called(&s))
}

fn seen_of(d: &Daemon, s: &Session, since: u64) -> (Seen, Option<Event>) {
    let (state, event) = event::read(d, s, since);
    let now = Seen {
        chat: s.id,
        name: name(s),
        state: state.to_owned(),
    };
    (now, event)
}

impl Watch {
    /// The event `e` of the watched chat `s`.
    fn hear(&mut self, s: &Session, e: Event) {
        self.seq = self.seq.max(e.seq);
        self.told.push(e.key.clone());
        let over = self.told.len().saturating_sub(TOLD_KEPT);
        self.told.drain(..over);
        if !e.trouble {
            // it had tokens for a whole turn
            if std::mem::take(&mut self.out) && self.trouble {
                self.goes_on(s);
            }
            if self.trouble {
                return;
            }
        }
        if Event::is_out(&e.key) {
            // a try that failed at the same limit says nothing new of a chat that stands still
            if self.out {
                return;
            }
            self.news.retain(|n| !Event::is_out(&n.key));
        }
        let (short, line) = (e.short(), format!("{} {}", called(s), e.what));
        self.say(e.key, format!("{} {short}", name(s)), line, e.at);
    }

    /// The watched chat `s` was out of tokens, and works again.
    fn goes_on(&mut self, s: &Session) {
        self.out = false;
        // a long try that ends at the same limit after all is news again
        self.told.retain(|k| !Event::is_out(k));
        let line = format!("{} has tokens again and works", called(s));
        let short = format!("{} has tokens again", name(s));
        self.say("again".into(), short, line, now_ms());
    }

    fn say(&mut self, key: String, short: String, line: String, at: i64) {
        // the same again, unheard: once is enough
        self.news.retain(|n| n.line != line);
        self.news.push(News {
            key,
            line,
            at,
            short,
        });
        let over = self.news.len().saturating_sub(NEWS_KEPT);
        self.news.drain(..over);
    }
}

/// Writes a letter to each chat that rests and has news, and sees each one on its way through.
fn letters(d: &Daemon, due: &mut Instant, met: &mut BTreeSet<String>) {
    let waiting: BTreeSet<Sid> = d.org.read(|st| {
        let news = st.watches.iter().filter(|w| !w.news.is_empty());
        news.map(|w| w.by)
            .chain(st.letters.keys().copied())
            .collect()
    });
    for by in waiting {
        let s = match open(d, by) {
            Ok(Some(s)) => s,
            Ok(None) => {
                d.org.note(|st| {
                    st.letters.remove(&by);
                });
                continue;
            }
            Err(_) => {
                *due = (*due).min(Instant::now() + CALM);
                continue;
            }
        };
        if d.not_back(by) {
            *due = (*due).min(Instant::now() + CALM);
            continue;
        }
        if d.org.live.with(|n| n.handing.contains(&by)) {
            continue;
        }
        let letter = d.org.read(|st| st.letters.get(&by).cloned());
        let letter = match letter {
            Some(l) => match arrived(d, &s, &l, due, met) {
                Arrived::Yes => {
                    d.org.note(|st| {
                        st.letters.remove(&by);
                    });
                    // what came since goes with the next look
                    d.org.live.wake.notify_one();
                    continue;
                }
                Arrived::Wait => continue,
                Arrived::No => l,
            },
            None if !rests(&s) => continue,
            None => match write(d, by) {
                Some(l) => l,
                None => continue,
            },
        };
        hand(d, by, letter);
    }
}

fn rests(s: &Session) -> bool {
    use SessionStatus::{Blocked, Starting, Working};
    !matches!(s.status, Starting | Working | Blocked)
}

enum Arrived {
    Yes,
    /// It is on its way, or nobody can tell yet.
    Wait,
    /// It is to be sent, maybe again.
    No,
}

fn arrived(
    d: &Daemon,
    s: &Session,
    l: &Letter,
    due: &mut Instant,
    met: &mut BTreeSet<String>,
) -> Arrived {
    let row = outbox::row_of(d, s.id, &l.op).map(|(i, _)| i);
    match row {
        // taken back by the user, or a terminal: it keeps no rows
        None if l.sent => Arrived::Yes,
        None if l.tries >= TRIES => {
            tracing::warn!(sid = %s.id, "news of a watched chat did not arrive");
            Arrived::Yes
        }
        None if l.tries > 0 => {
            // not taken: again in a while
            let key = format!("again:{}:{}", l.op, l.tries);
            let long = CALM_LIMIT * 3u32.pow(l.tries.min(TRIES));
            match d.org.live.with(|n| n.calm(&key, long, due, met)) {
                true => Arrived::No,
                false => Arrived::Wait,
            }
        }
        None => Arrived::No,
        Some(i) if i.status == ItemStatus::Failed && rests(s) => {
            // an agent that has it after all says so within a moment
            let key = format!("missed:{}:{}", l.op, l.tries);
            if !d.org.live.with(|n| n.calm(&key, CALM, due, met)) {
                return Arrived::Wait;
            }
            match l.tries < TRIES && d.forget_missed(s.id, &i.item_id) {
                true => Arrived::No,
                // it stands in the chat as not got, with its button
                false => Arrived::Yes,
            }
        }
        Some(i) if matches!(i.status, ItemStatus::Pending | ItemStatus::Failed) => Arrived::Wait,
        Some(_) => Arrived::Yes,
    }
}

/// The letter to chat `by`, out of the news of its watches, which are told with it: one change, so
/// that no restart falls in between.
fn write(d: &Daemon, by: Sid) -> Option<Letter> {
    let seen = d.org.live.with(|n| n.seen.clone());
    let on = d.org.read(|st| {
        let of = st
            .watches
            .iter()
            .filter(|w| w.by == by && !w.news.is_empty());
        of.map(|w| w.on).collect::<Vec<_>>()
    });
    // a chat that is closed has nothing to be read with
    let open: Vec<String> = on
        .iter()
        .filter_map(|s| Some(chat(d, *s)?.handle))
        .collect();
    let mut out = None;
    d.org.note(|st| {
        let mut lines = Vec::new();
        let (mut last, mut chats) = ((String::new(), 0), BTreeSet::new());
        for w in st.watches.iter_mut().filter(|w| w.by == by) {
            let state = seen.get(&w.on).map_or("", |s| &s.state);
            let news = std::mem::take(&mut w.news);
            w.out |= news.iter().any(|n| Event::is_out(&n.key) && state == OUT);
            let (news, past): (Vec<_>, Vec<_>) =
                news.into_iter().partition(|n| Event::holds(&n.key, state));
            // a try that runs now may fail at the same limit, which is told then
            let again = |k: &String| Event::is_out(k) && past.iter().any(|n| n.key == *k);
            w.told.retain(|k| !again(k));
            for n in news {
                let note = match w.note.is_empty() {
                    true => String::new(),
                    false => format!(" (you watch it for: {})", w.note),
                };
                lines.push(format!("{}{note}", n.told(now_ms())));
                chats.insert(w.on);
                if n.at >= last.1 {
                    last = (n.short, n.at);
                }
            }
        }
        st.watches.retain(|w| !(w.by == by && w.over));
        if lines.is_empty() {
            return;
        }
        let letter = Letter {
            op: OpId::new().to_string(),
            text: told(&lines, &open),
            short: match chats.len() {
                1 => last.0,
                n => format!("{n} chats have news"),
            },
            at: last.1,
            sent: false,
            tries: 0,
        };
        st.letters.insert(by, letter.clone());
        out = Some(letter);
    });
    out
}

/// What the apps show of the message that goes to chat `by` under `op`, and when that happened, when
/// it is one about its watches.
pub(crate) fn short(d: &Daemon, by: Sid, op: OpId) -> Option<(String, i64)> {
    let op = op.to_string();
    let l = d
        .org
        .read(|st| st.letters.get(&by).filter(|l| l.op == op).cloned())?;
    (!l.short.is_empty()).then_some((l.short, l.at))
}

/// What the watching chat reads; `open`: the handles of the chats it can read more in. It begins as
/// all notes of FEMME's do ([`super::waiting`]).
fn told(lines: &[String], open: &[String]) -> String {
    let read = match open {
        [] => String::new(),
        [one] => format!(" `femmed read {one}` shows what was said there."),
        _ => " `femmed read <chat>` shows what was said in one.".to_owned(),
    };
    match lines {
        [one] => format!("(FEMME: from your watch: {one}.{read})"),
        many => format!(
            "(FEMME: from your watches:\n- {}\n{})",
            many.join("\n- "),
            read.trim()
        ),
    }
}

/// Hands `l` to chat `by`, on a task of its own: a chat that is just starting takes a while.
fn hand(d: &Daemon, by: Sid, l: Letter) {
    d.org.live.with(|n| n.handing.insert(by));
    let me = d.me.clone();
    tokio::spawn(async move {
        let Some(d) = me.upgrade() else { return };
        let sent = match l.op.parse::<OpId>() {
            Ok(op) => rounds::send(&d, by, &l.text, &[], Some(op), None).await,
            Err(_) => Ok(()),
        };
        if let Err(e) = &sent {
            tracing::info!(sid = %by, %e, "news of a watched chat not taken yet");
        }
        d.org.note(|st| {
            if let Some(x) = st.letters.get_mut(&by).filter(|x| x.op == l.op) {
                x.tries += 1;
                x.sent = sent.is_ok();
            }
        });
        d.org.live.with(|n| n.handing.remove(&by));
        d.org.live.wake.notify_one();
    });
}

/// Whether somebody should look at a chat in this state. Those are shown first, so that they are
/// not in what an app has no room for; the others keep their place between working and idle.
fn is_trouble(state: &str) -> bool {
    ["out", "stopped", "asks"].contains(&state)
}

/// The watches as the apps show them, by the chat that watches: the lasting ones and what a running
/// `femmed wait` waits for, those in trouble first, and in both groups by when each was set.
pub(super) fn shown(d: &Daemon, st: &State, chats: &[Session]) -> Value {
    let open = |sid: Sid| chats.iter().any(|s| s.id == sid);
    let mut all: BTreeMap<String, Vec<(i64, Value)>> = BTreeMap::new();
    d.org.live.with(|n| {
        for w in st.watches.iter().filter(|w| !w.over && open(w.by)) {
            let seen = n.seen.get(&w.on);
            let called = || chats.iter().find(|s| s.id == w.on).map(name);
            let name = seen.map(|s| s.name.clone()).or_else(called);
            let v = json!({
                "id": w.id, "chat": w.on.to_string(), "name": name.unwrap_or_default(),
                "state": seen.map_or("", |s| &s.state), "note": w.note, "trouble": w.trouble,
            });
            all.entry(w.by.to_string()).or_default().push((w.at, v));
        }
        for w in n.waits.iter().filter(|w| open(w.by)) {
            let of = all.entry(w.by.to_string()).or_default();
            for s in &w.on {
                let chat = s.chat.to_string();
                if of.iter().any(|(_, v)| v["chat"] == *chat) {
                    continue;
                }
                let s = n.seen.get(&s.chat).unwrap_or(s);
                let v = json!({
                    "id": format!("{}:{chat}", w.id), "chat": chat, "name": s.name,
                    "state": s.state, "note": "", "wait": true,
                });
                of.push((w.at, v));
            }
        }
    });
    let sorted = all.into_iter().map(|(by, mut of)| {
        of.sort_by_key(|(at, v)| (!is_trouble(v["state"].as_str().unwrap_or_default()), *at));
        (by, of.into_iter().map(|(_, v)| v).collect())
    });
    json!(sorted.collect::<BTreeMap<String, Vec<Value>>>())
}

/// Whether a watch of `on` by `by` would close a ring: the chats from `on` on, each watching the
/// next, lead back to `by`.
fn ring(st: &State, by: Sid, on: Sid) -> bool {
    let (mut met, mut next) = (BTreeSet::new(), vec![on]);
    while let Some(at) = next.pop() {
        if at == by {
            return true;
        }
        if met.insert(at) {
            let of = st.watches.iter().filter(|w| w.by == at && !w.over);
            next.extend(of.map(|w| w.on));
        }
    }
    false
}

/// `POST /api/org/watch`: `{by, on, note?, trouble?}`. Set again, it is the same watch with the new
/// note.
pub(super) fn add(d: &Daemon, v: &Value) -> Said {
    let (by, on) = (sid_in(v, "by")?, sid_in(v, "on")?);
    let open = |sid| chat(d, sid).ok_or((404, format!("{sid}: no open chat")));
    let (_, s) = (open(by)?, open(on)?);
    if by == on {
        return bad("a chat cannot watch itself");
    }
    if s.mode == Mode::Tui {
        return bad(format!(
            "{} runs as a terminal: FEMME does not see its turns there",
            called(&s)
        ));
    }
    let note = event::short(v["note"].as_str().unwrap_or_default());
    let note: String = note.chars().take(NOTE_MAX).collect();
    let trouble = v["trouble"].as_bool().unwrap_or(false);
    // what stands there now is no news: whoever sets the watch is told how the chat stands
    let seq = event::now(d, on);
    let (now, event) = seen_of(d, &s, seq);
    let w = Watch {
        id: new_id(),
        by,
        on,
        note,
        trouble,
        at: now_ms(),
        seq,
        told: event.into_iter().map(|e| e.key).collect(),
        // it may go on before the first look
        out: now.state == OUT,
        ..Watch::default()
    };
    let mut said = Ok(());
    let mut id = w.id.clone();
    d.org.change_if(|st| {
        if let Some(old) = st
            .watches
            .iter_mut()
            .find(|o| (o.by, o.on) == (by, on) && !o.over)
        {
            id = old.id.clone();
            (old.note, old.trouble) = (w.note.clone(), trouble);
            return true;
        }
        if ring(st, by, on) {
            said = Err(format!(
                "{} watches you already, itself or through others: two chats that watch each other \
                 would wake each other without end",
                called(&s)
            ));
            return false;
        }
        if st.watches.iter().filter(|o| o.by == by).count() >= MOST {
            said = Err(format!("you watch {MOST} chats, more is not possible"));
            return false;
        }
        d.org.live.with(|n| {
            n.seen.insert(on, now.clone());
            n.of_interest.extend([by, on]);
        });
        st.watches.push(w);
        true
    });
    said.map_err(|why| (409, why))?;
    d.org.live.wake.notify_one();
    Ok(json!({ "id": id, "name": called(&s), "state": now.state }))
}

/// `POST /api/org/unwatch`: `{id}` is the user's ✕, and the chat hears of it with its next turn;
/// `{by, on}` is the chat's own word.
pub(super) fn remove(d: &Daemon, v: &Value) -> Said {
    if v["id"].is_string() {
        let id = field(v, "id")?;
        let on = d.org.read(|st| {
            let w = st.watches.iter().find(|w| w.id == id);
            w.map(|w| w.on)
        });
        let Some(on) = on else {
            return Ok(json!({ "gone": false }));
        };
        let line = format!(
            "The user took your watch on {} away. You hear nothing of that chat any more; do not set \
             the watch again unless they ask.",
            seen_name(d, on)
        );
        d.org.change(|st| {
            let Some(at) = st.watches.iter().position(|w| w.id == id) else {
                return;
            };
            let w = st.watches.remove(at);
            st.later.entry(w.by).or_default().push(line);
        });
        d.org.live.wake.notify_one();
        return Ok(json!({ "gone": true }));
    }
    let (by, on) = (sid_in(v, "by")?, sid_in(v, "on")?);
    let mut gone = false;
    d.org.change_if(|st| {
        let had = st.watches.len();
        st.watches.retain(|w| (w.by, w.on) != (by, on));
        gone = st.watches.len() != had;
        gone
    });
    d.org.live.wake.notify_one();
    match gone {
        true => Ok(json!({ "gone": true })),
        false => Err((404, format!("you do not watch {}", seen_name(d, on)))),
    }
}

/// `POST /api/org/waits`: the `femmed wait` with the number `id` runs in chat `by` and waits for
/// `chats`; those of another machine come with their name and state. None left: it ended.
pub(super) fn waits(d: &Daemon, v: &Value) -> Said {
    let (id, by) = (field(v, "id")?, sid_in(v, "by")?);
    let mut on = Vec::new();
    for c in v["chats"].as_array().into_iter().flatten() {
        let chat = sid_in(c, "chat")?;
        if chat == by {
            continue;
        }
        on.push(match self::chat(d, chat) {
            Some(s) => seen_of(d, &s, u64::MAX).0,
            None => Seen {
                chat,
                name: event::short(c["name"].as_str().unwrap_or_default()),
                state: c["state"].as_str().unwrap_or_default().to_owned(),
            },
        });
    }
    let until = Instant::now() + LEASE;
    let changed = d.org.live.with(|n| {
        n.of_interest.extend(on.iter().map(|s| s.chat));
        let Some(at) = n.waits.iter().position(|w| w.id == id) else {
            let new = !on.is_empty();
            let id = id.to_owned();
            let at = now_ms();
            n.waits.extend(new.then_some(Wait {
                id,
                by,
                at,
                on,
                until,
            }));
            return new;
        };
        let changed = n.waits[at].on != on;
        match on.is_empty() {
            true => drop(n.waits.remove(at)),
            false => (n.waits[at].on, n.waits[at].until) = (on, until),
        }
        changed
    });
    if changed {
        d.org.change(|_| ());
    }
    d.org.live.wake.notify_one();
    Ok(json!({}))
}

/// What chat `sid` is told in front of its next message: that the user took a watch away. It is off
/// the list with this; [`untold`] puts it back.
pub(crate) fn later(d: &Daemon, sid: Sid) -> Option<String> {
    if !d.org.read(|st| st.later.contains_key(&sid)) {
        return None;
    }
    let mut lines = None;
    d.org.note(|st| lines = st.later.remove(&sid));
    lines.map(|l| format!("{RECORD}\n{}\n{RECORD_END}\n\n", l.join("\n")))
}

/// The message that [`later`] was for did not go out.
pub(crate) fn untold(d: &Daemon, sid: Sid, later: &str) {
    let line = later.trim_start_matches(RECORD).trim();
    let line = line.trim_end_matches(RECORD_END).trim().to_owned();
    d.org
        .note(|st| st.later.entry(sid).or_default().insert(0, line));
}

/// How a state reads in words.
pub(crate) fn words(state: &str) -> &str {
    match state {
        OUT => "out of tokens",
        event::ASKS => "waits for an answer",
        "" => "not known",
        other => other,
    }
}
