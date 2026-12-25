//! A lead's chat read as turns: each message it was given, what it said to that one, and how the
//! turn ended. Everything the org knows of a chat comes from here.
//!
//! A message a client sends is stored when it is sent, and an `Event` marks where the agent read it
//! (`crate::sent`). A message that waited for the turn before it to end therefore stands *above*
//! that turn's answer: what is said is the answer to the newest message *read* before it.

use femme_proto::state::{Item, ItemKind, ItemStatus, SessionStatus};
use femme_proto::Sid;
use femme_store::items::{get_item, page_items};
use serde_json::Value;

use super::filing::unmarked;
use crate::daemon::Daemon;

/// How far back a chat is read.
const LOOK: usize = 6000;

/// What a message to a lead is. The tag is the end of a round's id, as in `[round k3f9ab]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Asked {
    Round(String),
    Fight(String),
    Run(String),
    /// The other lead's work, to be checked.
    Check(String),
    /// What the other lead found, for the one who ran it.
    Checked(String),
    /// Not the user's: a worker's report, a note of FEMME's.
    Report,
    /// `/compact` and the like.
    Command,
    /// The user's own words.
    User,
}

impl Asked {
    pub(super) fn of(text: &str, peer: bool) -> Asked {
        let ours = ["[from FEMME chat ", "(FEMME:", "<task-notification>"];
        if peer || ours.iter().any(|o| text.starts_with(o)) {
            return Asked::Report;
        }
        if text.starts_with('/') {
            return Asked::Command;
        }
        let marked = text
            .strip_prefix('[')
            .and_then(|t| t.split_once(']'))
            .and_then(|(mark, _)| mark.split_once(' '))
            .filter(|(_, tag)| tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_alphanumeric()));
        let Some((what, tag)) = marked else {
            return Asked::User;
        };
        let tag = tag.to_owned();
        match what {
            "round" => Asked::Round(tag),
            "fight" => Asked::Fight(tag),
            "run" => Asked::Run(tag),
            "check" => Asked::Check(tag),
            "checked" => Asked::Checked(tag),
            _ => Asked::User,
        }
    }
}

/// How a turn ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum End {
    Well,
    /// The user stopped it.
    Stopped,
    /// A limit, a login that ran out, a server that did not answer: in the agent's words.
    Error(String),
}

/// One message of the agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Line {
    pub item: String,
    pub seq: u64,
    pub text: String,
    pub at: i64,
}

/// One message a chat was given and what it said to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Turn {
    /// The message's item.
    pub item: String,
    /// The id it was sent under, when a client or the org sent it.
    pub op: Option<String>,
    pub asked: String,
    pub kind: Asked,
    pub at: i64,
    /// Where in the chat the agent read it; `None` while it waits.
    pub read: Option<u64>,
    /// The agent never got it.
    pub failed: bool,
    /// Oldest first.
    pub said: Vec<Line>,
    pub end: Option<End>,
    /// Nothing more will be said to it: the turn ended, a newer message was read, or the chat rests.
    pub over: bool,
}

impl Turn {
    /// The last thing said: the answer, where the rest was on the way to it.
    pub(super) fn answer(&self) -> Option<&Line> {
        self.said.last()
    }

    /// Why there is no answer, in words for the user.
    pub(super) fn why(&self) -> String {
        match &self.end {
            _ if self.failed => "it did not get the message".to_owned(),
            Some(End::Error(e)) => e.clone(),
            Some(End::Stopped) => "it was stopped".to_owned(),
            _ => "it ended its turn without a word".to_owned(),
        }
    }

    /// The user's words, without a round's mark.
    pub(super) fn words(&self) -> &str {
        unmarked(&self.asked)
    }

    /// The last item that is part of it.
    pub(super) fn last_seq(&self) -> u64 {
        let said = self.said.last().map_or(0, |l| l.seq);
        said.max(self.read.unwrap_or(0))
    }
}

/// An item's body as JSON, from its blob when it is long.
fn body(d: &Daemon, i: &Item) -> Value {
    let raw = match (&i.body, i.blob_hash) {
        (Some(b), _) => b.clone().into_bytes(),
        (None, Some(h)) => d.store.get_blob(&h).ok().flatten().unwrap_or_default(),
        _ => Vec::new(),
    };
    serde_json::from_slice(&raw).unwrap_or(Value::Null)
}

fn text_in(b: &Value, i: &Item) -> String {
    b["text"]
        .as_str()
        .map_or_else(|| i.preview.clone(), str::to_owned)
}

/// A message's text.
pub(super) fn text_of(d: &Daemon, i: &Item) -> String {
    text_in(&body(d, i), i)
}

/// The id a stored message was sent under.
pub(super) fn op_of(d: &Daemon, i: &Item) -> Option<String> {
    body(d, i)["op"].as_str().map(str::to_owned)
}

fn end_of(b: &Value) -> End {
    match (&b["stop"], b["stop"]["Error"].as_str()) {
        (_, Some(e)) => End::Error(e.to_owned()),
        (Value::String(s), _) if s == "Interrupted" => End::Stopped,
        _ => End::Well,
    }
}

/// The newest turns of a chat, oldest first: at least `want` of them, and all with anything after
/// `since`. The first may have begun before that.
pub(super) fn turns(d: &Daemon, sid: Sid, want: usize, since: u64) -> Vec<Turn> {
    // newest first while reading
    let mut out: Vec<Turn> = Vec::new();
    let (mut said, mut end) = (Vec::<Line>::new(), None);
    let (mut before, mut read) = (None, 0);
    'pages: while read < LOOK {
        let page = d
            .store
            .read(|c| page_items(c, sid, before, 300))
            .unwrap_or_default();
        let Some(last) = page.last() else { break };
        before = Some(last.seq);
        read += page.len();
        for i in page.iter().filter(|i| i.parent.is_none()) {
            let done = out.iter().filter(|t| t.read.is_some()).count();
            if done >= want && out.last().is_some_and(|t| t.read.unwrap_or(0) <= since) {
                break 'pages;
            }
            match i.kind {
                ItemKind::AssistantMessage if i.status == ItemStatus::Completed => {
                    let text = text_of(d, i);
                    if !text.trim().is_empty() {
                        said.push(Line {
                            item: i.item_id.clone(),
                            seq: i.seq,
                            text,
                            at: i.ts,
                        });
                    }
                }
                // one with something said after it is an older turn's: the chat went on by itself
                ItemKind::TurnEnd if said.is_empty() && end.is_none() => {
                    end = Some(end_of(&body(d, i)));
                }
                ItemKind::Event => {
                    let Some(row) = crate::sent::read_row(i) else {
                        continue;
                    };
                    let row = d.store.read(|c| get_item(c, sid, &row)).ok().flatten();
                    if let Some(row) = row {
                        let taken = (std::mem::take(&mut said), end.take());
                        out.push(turn(d, &row, Some(i.seq), taken));
                    }
                }
                ItemKind::UserMessage | ItemKind::PeerMessage => {
                    let b = body(d, i);
                    let waits = matches!(i.status, ItemStatus::Pending | ItemStatus::Failed);
                    // a compaction's summary is no message, and one with a mark was met there
                    let summary = text_in(&b, i).starts_with("This session is being continued");
                    if summary || (!waits && !b["read_at"].is_null()) {
                        continue;
                    }
                    let (at, taken) = match waits {
                        true => (None, Default::default()),
                        false => (Some(i.seq), (std::mem::take(&mut said), end.take())),
                    };
                    out.push(turn(d, i, at, taken));
                }
                _ => {}
            }
        }
    }
    let rests = d.session(sid).map_or(true, |s| {
        !matches!(
            s.status,
            SessionStatus::Working | SessionStatus::Starting | SessionStatus::Blocked
        )
    });
    let mut newer = false;
    for t in &mut out {
        t.over = t.failed || t.read.is_some() && (t.end.is_some() || newer || rests);
        newer |= t.read.is_some();
    }
    // the waiting ones stand where they were sent: they are read after everything else
    let (waiting, mut all): (Vec<Turn>, Vec<Turn>) = out
        .into_iter()
        .rev()
        .partition(|t| t.read.is_none() && !t.failed);
    all.extend(waiting);
    all
}

fn turn(
    d: &Daemon,
    i: &Item,
    read: Option<u64>,
    (mut said, end): (Vec<Line>, Option<End>),
) -> Turn {
    said.reverse();
    let b = body(d, i);
    let asked = text_in(&b, i);
    Turn {
        item: i.item_id.clone(),
        op: b["op"].as_str().map(str::to_owned),
        kind: Asked::of(&asked, i.kind == ItemKind::PeerMessage),
        asked,
        at: i.ts,
        read,
        failed: i.status == ItemStatus::Failed,
        said,
        end,
        over: false,
    }
}
