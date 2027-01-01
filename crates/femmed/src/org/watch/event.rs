//! What a watched chat does, and what of it is news. Read from what the chat has stored, so a restart
//! of the daemon loses nothing: what happened meanwhile stands there too.

use femme_proto::state::{Agent, Item, ItemKind, ItemStatus, Session, SessionStatus};
use femme_proto::Sid;
use femme_store::items;

use crate::daemon::{now_ms, Daemon};
use crate::headless::codex_account::is_wait_line;
use crate::org::turns::{body, end_of, text_of, End};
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
    /// When it happened, unix ms.
    pub at: i64,
    /// What follows the chat's name.
    pub what: String,
    /// More than the ordinary end of a turn.
    pub trouble: bool,
    /// The chat may go on by itself (FEMME moves it to another account): it is looked at for longer
    /// first.
    pub slow: bool,
}

impl Event {
    fn new(kind: &str, item: &Item, trouble: bool, what: impl Into<String>) -> Event {
        Event {
            key: format!("{kind}:{}", item.item_id),
            seq: 0,
            at: item.ts,
            what: what.into(),
            trouble,
            slow: false,
        }
    }

    /// Whether the chat with this news stands still for want of tokens.
    pub(super) fn is_out(key: &str) -> bool {
        key.split(':').next() == Some(OUT)
    }

    /// What follows the chat's name in a few words: the beginning, without the agent's own words.
    pub(super) fn short(&self) -> String {
        if Self::is_out(&self.key) {
            return "ran out of tokens".to_owned();
        }
        let head = self.what.split([':', ';', '.', '(']).next();
        let head = head.unwrap_or_default().trim_end();
        head.trim_end_matches(" of the user's").to_owned()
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
        let last = newest(&[ItemKind::TurnEnd, ItemKind::UserMessage], 1).pop();
        // when its agent went is not stored: it is seen at once
        let event = |i: Item| Event {
            at: now_ms(),
            ..Event::new("down", &i, true, what)
        };
        (STOPPED, last.map(event))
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
    Event::new(ASKS, q, true, what)
}

/// A chat in which nothing runs.
fn rests(
    d: &Daemon,
    s: &Session,
    since: u64,
    newest: impl Fn(&[ItemKind], usize) -> Vec<Item>,
) -> (&'static str, Option<Event>) {
    let own = |i: &Item| i.parent.is_none();
    let end = newest(&[ItemKind::TurnEnd], 1).into_iter().find(own);
    let ended = end.as_ref().map_or(0, |e| e.seq);
    if s.agent == Agent::Codex {
        let lines = newest(&[ItemKind::Event], LINES);
        if let Some(l) = lines.iter().find(|i| is_wait_line(&i.preview)) {
            let what = format!("is out of tokens and stands still: {}", short(&l.preview));
            // with it the turn that ended at the limit is told
            let event = Event::new(OUT, l, true, what);
            return (
                OUT,
                Some(Event {
                    seq: ended,
                    ..event
                }),
            );
        }
    }
    // what it was given after its last turn
    let given = newest(&[ItemKind::UserMessage], 1).into_iter().find(own);
    if let Some(m) = given.filter(|m| m.seq > ended.max(since) && m.status == ItemStatus::Failed) {
        let what = "did not get the last message sent to it";
        return (IDLE, Some(Event::new("missed", &m, true, what)));
    }
    let marks = newest(&[ItemKind::Event], LINES);
    let read = marks.iter().find(|i| crate::sent::read_row(i).is_some());
    if let Some(m) = read.filter(|m| m.seq > ended.max(since)) {
        let what = "stopped in the middle of a turn, without an answer";
        return (IDLE, Some(Event::new("off", m, true, what)));
    }
    let Some(end) = end else {
        return (IDLE, None);
    };
    let how = how_of(d, s, &end);
    let state = match &how {
        End::Error(e) if is_limit(e) => OUT,
        End::Error(_) | End::Stopped => STOPPED,
        End::Well if cut_off(d, &end) => STOPPED,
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
            let how = how_of(d, s, &b);
            (b, how)
        });
    }
    (state, None)
}

/// How the turn of chat `s` that `end` closes ended. Antigravity closes one that its quota broke off
/// like any other, and writes why as a message of its own behind everything else.
fn how_of(d: &Daemon, s: &Session, end: &Item) -> End {
    let b = body(d, end);
    let how = end_of(&b);
    // the chat may run on another engine by now
    let agy = match b["engine"].as_str() {
        Some(engine) => engine == "Antigravity",
        None => s.agent == Agent::Antigravity,
    };
    if !agy || !matches!(how, End::Well) {
        return how;
    }
    let page = d
        .store
        .read(|c| items::page_items(c, s.id, Some(end.seq), 20));
    let last = page.unwrap_or_default();
    let last = last.into_iter().find(|i| i.parent.is_none());
    let last = last.filter(|i| i.kind == ItemKind::AssistantMessage);
    match last.and_then(|i| agy_quota(&text_of(d, &i))) {
        Some(why) => End::Error(why),
        None => how,
    }
}

/// Whether the turn ended because one answer reached the most its model may write at once: pi, Claude
/// and the agents over ACP say so, Codex has no word for it.
fn cut_off(d: &Daemon, end: &Item) -> bool {
    body(d, end)["stop"] == "MaxTokens"
}

/// What agy says of a quota that is used up, when `text` is that message: agy writes each error of its
/// own as a line between two breaks with `⚠ ` in front (`⚠ Individual quota reached. Please upgrade
/// your subscription to increase your limits. Resets in 50h15m5s.`, and the same of a `Third-party
/// quota`). Without the advice: the watching chat cannot follow it.
fn agy_quota(text: &str) -> Option<String> {
    let said = text.strip_prefix("\n⚠ ")?.strip_suffix('\n')?;
    let (what, more) = said.split_once('.').unwrap_or((said, ""));
    // whose quota is one word, and nothing stands around it
    let (_, hit) = what.split_once(' ')?;
    if said.contains('\n') || hit != "quota reached" {
        return None;
    }
    let resets = more
        .find("Resets in ")
        .map(|at| more[at..].trim_end_matches('.'));
    Some(match resets {
        Some(resets) => format!("{what}. {resets}"),
        None => what.to_owned(),
    })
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
        let e = Event::new("end", end, trouble, what);
        Some(Event { seq: end.seq, ..e })
    };
    match how {
        End::Error(e) if is_limit(&e) => {
            let free = match s.agent {
                Agent::Codex => Some(d.codex_accounts.any_free()),
                Agent::Claude => d.claude_accounts.any_free(&e),
                _ => None,
            };
            let free = match free {
                Some(true) => ". Another account has room, but it does not go on by itself",
                Some(false) => ". No other account has room",
                None => "",
            };
            let what = format!("hit its limit and stands still: {}{free}", short(&e));
            let event = Event::new(OUT, end, true, what);
            Some(Event {
                seq: end.seq,
                slow: true,
                ..event
            })
        }
        End::Error(e) => new(true, format!("failed: {}", short(&e))),
        End::Stopped => match died(d, s.id, end) {
            Some(how) => {
                let what = format!("broke off in the middle of a turn: its agent ended ({how})");
                new(true, what)
            }
            None => new(false, "was stopped in its turn".to_owned()),
        },
        End::Well if cut_off(d, end) => new(
            true,
            format!(
                "was cut off in the middle, its answer got too long; `femmed send {} \"go on\"` \
                 continues it",
                s.handle
            ),
        ),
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
    fn agys_own_warning_is_told_from_words_about_it() {
        let advice = "Please upgrade your subscription to increase your limits.";
        let is = format!("\n⚠ Individual quota reached. {advice} Resets in 50h15m5s.\n");
        let said = agy_quota(&is).unwrap();
        assert_eq!(said, "Individual quota reached. Resets in 50h15m5s");
        assert!(is_limit(&said));
        let other = agy_quota("\n⚠ Third-party quota reached\n");
        assert_eq!(other.as_deref(), Some("Third-party quota reached"));
        let line = is.trim();
        for no in [
            line.to_owned(),
            format!("The other chat wrote:{is}"),
            format!("{is}That is what it says."),
            format!("\n⚠ The print shop says: individual quota reached. {advice}\nShall I?\n"),
            format!("`{line}`"),
            "\n⚠ The quota is nearly used up.\n".to_owned(),
            "\n⚠ Print shop: individual quota reached\n".to_owned(),
        ] {
            assert_eq!(agy_quota(&no), None, "{no:?}");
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
