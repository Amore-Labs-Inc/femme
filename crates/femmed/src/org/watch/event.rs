//! What a watched chat does, and what of it is news. Read from what the chat has stored, so a restart
//! of the daemon loses nothing: what happened meanwhile stands there too.

use femme_proto::state::{Agent, Item, ItemKind, ItemStatus, Session, SessionStatus};
use femme_proto::Sid;
use femme_store::items;

use crate::daemon::Daemon;
use crate::headless::codex_account::is_wait_line;
use crate::org::turns::{body, end_of, End};
use crate::org::waiting;

/// How a watched chat stands, in the words the apps show.
pub(super) const WORKING: &str = "working";
pub(super) const IDLE: &str = "idle";
pub(super) const ASKS: &str = "asks";
pub(super) const STOPPED: &str = "stopped";
pub(super) const OUT: &str = "out";

/// How much of a chat's own words goes into a line.
const SAID_MAX: usize = 200;
/// How far back a turn is read for what it said and was asked.
const TURN_MAX: usize = 2000;
/// How many of the newest events are looked through for the line about waiting messages.
const LINES: usize = 40;

/// Something a watching chat is told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Event {
    /// What it is told once by: the item it comes from.
    pub key: String,
    /// The turn's end it is about: what stands up to there is no news any more.
    pub seq: u64,
    /// What follows the chat's name.
    pub what: String,
    /// More than the ordinary end of a turn.
    pub trouble: bool,
    /// FEMME may be about to go on by itself (another account): it is looked at for longer first.
    pub slow: bool,
}

impl Event {
    fn new(kind: &str, item: &str, trouble: bool, what: impl Into<String>) -> Event {
        Event {
            key: format!("{kind}:{item}"),
            seq: 0,
            what: what.into(),
            trouble,
            slow: false,
        }
    }

    /// Whether it still is so while the chat stands at `state`: a question that was answered and a
    /// limit that is over are no news any more.
    pub(super) fn holds(key: &str, state: &str) -> bool {
        match key.split(':').next() {
            Some(ASKS) => state == ASKS,
            Some(OUT) => state == OUT,
            _ => true,
        }
    }
}

/// How chat `s` stands, and what happened last in it after item `since`.
pub(super) fn read(d: &Daemon, s: &Session, since: u64) -> (&'static str, Option<Event>) {
    use SessionStatus::{Blocked, Closed, Crashed, Failed, Idle, Interrupted, Paused};
    let newest = |kinds: &[ItemKind], n| {
        let all = d.store.read(|c| items::newest_of(c, s.id, kinds, n));
        all.unwrap_or_default()
    };
    let down = |what: &str| {
        let at = newest(&[ItemKind::TurnEnd, ItemKind::UserMessage], 1);
        let at = at.first().map_or("", |i| &i.item_id);
        (STOPPED, Some(Event::new("down", at, true, what)))
    };
    match s.status {
        SessionStatus::Starting | SessionStatus::Working => (WORKING, None),
        Blocked => {
            let q = newest(&[ItemKind::Question, ItemKind::Plan], 1).pop();
            (ASKS, q.map(|q| asks(&q)))
        }
        Closed => (STOPPED, None),
        Crashed => down("crashed"),
        Failed => down("gave up: its agent ended and did not start again"),
        Interrupted => down("was interrupted: FEMME cannot reach its agent"),
        Idle | Paused => rests(d, s, since, newest),
    }
}

fn asks(q: &Item) -> Event {
    let what = match short(&q.preview) {
        words if words.is_empty() => "waits for an answer of the user's".to_owned(),
        words => format!("waits for an answer of the user's: “{words}”"),
    };
    Event::new(ASKS, &q.item_id, true, what)
}

/// A chat in which nothing runs.
fn rests(
    d: &Daemon,
    s: &Session,
    since: u64,
    newest: impl Fn(&[ItemKind], usize) -> Vec<Item>,
) -> (&'static str, Option<Event>) {
    if s.agent == Agent::Codex {
        let lines = newest(&[ItemKind::Event], LINES);
        if let Some(l) = lines.iter().find(|i| is_wait_line(&i.preview)) {
            let what = format!(
                "hit a limit and no other account is free: {}",
                short(&l.preview)
            );
            return (OUT, Some(Event::new(OUT, &l.item_id, true, what)));
        }
    }
    let own = |i: &Item| i.parent.is_none();
    let end = newest(&[ItemKind::TurnEnd], 1).into_iter().find(own);
    let ended = end.as_ref().map_or(0, |e| e.seq);
    // what it was given after its last turn
    let given = newest(&[ItemKind::UserMessage], 1).into_iter().find(own);
    if let Some(m) = given.filter(|m| m.seq > ended.max(since) && m.status == ItemStatus::Failed) {
        let what = "did not get the last message sent to it";
        return (IDLE, Some(Event::new("missed", &m.item_id, true, what)));
    }
    let marks = newest(&[ItemKind::Event], LINES);
    let read = marks.iter().find(|i| crate::sent::read_row(i).is_some());
    if let Some(m) = read.filter(|m| m.seq > ended.max(since)) {
        let what = "stopped in the middle of a turn, without an answer";
        return (IDLE, Some(Event::new("off", &m.item_id, true, what)));
    }
    let Some(end) = end else {
        return (IDLE, None);
    };
    let how = end_of(&body(d, &end));
    let state = match &how {
        End::Error(e) if is_limit(e) => OUT,
        End::Error(_) | End::Stopped => STOPPED,
        End::Well => IDLE,
    };
    // a turn in which the chat only was set or compacted is none, and the one before it is the last
    let mut last = Some((end, how));
    while let Some((end, how)) = last.filter(|(e, _)| e.seq > since) {
        let turn = turn(d, s.id, &end);
        if let Some(event) = told(d, s, &end, how, &turn) {
            return (state, Some(event));
        }
        last = turn.before.map(|b| {
            let how = end_of(&body(d, &b));
            (b, how)
        });
    }
    (state, None)
}

/// What a chat did in one turn.
#[derive(Default)]
struct Turn {
    spoke: bool,
    worked: bool,
    /// The messages it read.
    asked: Vec<Item>,
    /// The end of the turn before it.
    before: Option<Item>,
}

fn turn(d: &Daemon, sid: Sid, end: &Item) -> Turn {
    let (mut t, mut at, mut read) = (Turn::default(), end.seq, 0);
    while read < TURN_MAX {
        let page = d.store.read(|c| items::page_items(c, sid, Some(at), 200));
        let page = page.unwrap_or_default();
        let Some(last) = page.last() else { break };
        at = last.seq;
        read += page.len();
        for i in page.into_iter().filter(|i| i.parent.is_none()) {
            match i.kind {
                ItemKind::TurnEnd => {
                    t.before = Some(i);
                    return t;
                }
                ItemKind::AssistantMessage => t.spoke |= !i.preview.trim().is_empty(),
                ItemKind::ToolCall | ItemKind::Plan | ItemKind::Question => t.worked = true,
                ItemKind::PeerMessage => t.asked.push(i),
                // one a client sent stands where it was sent; where it was read there is a mark
                ItemKind::UserMessage if i.status == ItemStatus::Completed => {
                    if body(d, &i)["read_at"].is_null() {
                        t.asked.push(i);
                    }
                }
                ItemKind::Event => {
                    let row = crate::sent::read_row(&i);
                    let row = row.and_then(|r| {
                        let row = d.store.read(|c| items::get_item(c, sid, &r));
                        row.ok().flatten()
                    });
                    t.asked.extend(row);
                }
                _ => {}
            }
        }
    }
    t
}

/// What is said of the turn `t` of chat `s` that ended with `end`; `None` for one that was no work.
fn told(d: &Daemon, s: &Session, end: &Item, how: End, t: &Turn) -> Option<Event> {
    let new = |trouble, what: String| {
        let e = Event::new("end", &end.item_id, trouble, what);
        Some(Event { seq: end.seq, ..e })
    };
    match how {
        End::Error(e) if is_limit(&e) => {
            let mut what = format!("hit a limit: {}", short(&e));
            what += match s.agent {
                Agent::Codex if d.codex_accounts.any_free() => " (another account is free)",
                Agent::Codex => " (no other account is free)",
                _ => " (it has no other account here)",
            };
            new(true, what).map(|e| Event { slow: true, ..e })
        }
        End::Error(e) => new(true, format!("failed: {}", short(&e))),
        End::Stopped => match died(d, s.id, end) {
            Some(how) => {
                let what = format!("broke off in the middle of a turn: its agent ended ({how})");
                new(true, what)
            }
            None => new(false, "was stopped in its turn".to_owned()),
        },
        End::Well if t.spoke => {
            let more = match s.bg_tasks.is_empty() {
                true => "",
                false => "; something it started still runs in the background",
            };
            new(false, format!("ended its turn{more}"))
        }
        End::Well => {
            let chore = |i: &Item| waiting::is_step(i) || i.preview.starts_with('/');
            let note = |i: &Item| i.preview.starts_with("<task-notification>");
            if t.asked.iter().all(chore) && !t.worked {
                return None;
            }
            // what it began by itself, or heard from its own background work, needs no answer
            if t.asked.iter().all(|i| chore(i) || note(i)) {
                return new(false, "ended its turn".to_owned());
            }
            new(true, "ended its turn without an answer".to_owned())
        }
    }
}

/// How the agent of chat `sid` ended, when that is what ended its last turn.
fn died(d: &Daemon, sid: Sid, end: &Item) -> Option<String> {
    let since = d
        .store
        .read(|c| items::newest_of(c, sid, &[ItemKind::Event], LINES));
    let since = since.unwrap_or_default();
    let mut lines = since.iter().filter(|i| i.seq > end.seq);
    lines.find_map(|i| crate::headless::exited(&i.preview).map(short))
}

/// Whether a turn's error says that the usage is used up, as the agents word it.
fn is_limit(e: &str) -> bool {
    let e = e.replace('’', "'").to_lowercase();
    let hit = e.starts_with("you've hit your") && e.contains("limit");
    hit || ["usage limit", "rate limit", "quota", "resource_exhausted"]
        .iter()
        .any(|w| e.contains(w))
}

/// A chat's own words on one line, cut short.
pub(super) fn short(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(SAID_MAX) {
        Some((at, _)) => format!("{}…", line[..at].trim_end()),
        None => line,
    }
}

/// The item a chat is at: what stands there already is no news.
pub(super) fn now(d: &Daemon, sid: Sid) -> u64 {
    let page = d.store.read(|c| items::page_items(c, sid, None, 1));
    page.unwrap_or_default().first().map_or(0, |i| i.seq)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_is_told_by_the_agents_words() {
        for e in [
            "You've hit your 5-hour limit · resets 6:50pm (UTC)",
            "You’ve hit your usage limit. Upgrade to Pro",
            "You've hit your Fable limit · resets 12am (UTC). Switch to another model",
            "429 RESOURCE_EXHAUSTED: Quota exceeded for quota metric",
        ] {
            assert!(is_limit(e), "{e}");
        }
        for e in [
            "Internal error",
            "Failed to authenticate: this login reached its time limit and cannot be used",
        ] {
            assert!(!is_limit(e), "{e}");
        }
    }

    #[test]
    fn words_go_on_one_line_and_not_for_long() {
        assert_eq!(short(" which\n one? "), "which one?");
        let long = short(&"ü".repeat(900));
        assert_eq!(long.chars().count(), SAID_MAX + 1);
    }

    #[test]
    fn a_question_answered_meanwhile_is_no_news() {
        assert!(Event::holds("asks:1", ASKS) && !Event::holds("asks:1", WORKING));
        assert!(Event::holds("out:1", OUT) && !Event::holds("out:1", IDLE));
        assert!(Event::holds("end:1", WORKING));
    }

    #[test]
    fn a_body_is_read_for_its_end() {
        let b = serde_json::json!({ "stop": { "Error": "x" } });
        assert_eq!(end_of(&b), End::Error("x".into()));
    }
}
