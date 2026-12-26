//! Taking a sent message back, as Claude Code's terminal does, from the session's rows.
//!
//! A prompt that started its turn: while the session works and nothing of a reply has shown yet
//! (no assistant text, no tool row), Esc is `Req::TakeBack` and the prompt's text returns to the
//! input; later in the turn it is `Req::Interrupt`.
//!
//! A message sent into a running turn waits until Claude reads it. There Esc stops the turn (and
//! Claude reads the message at once), and Up on the input's first row is `Req::TakeBack`: only
//! that message comes back, the turn goes on. Once Claude has read it there is nothing to take.
//!
//! Plain data over the session's rows, tested without gpui.

use std::collections::{BTreeMap, BTreeSet};

use femme_proto::rpc::Req;
use femme_proto::state::{Item, ItemKind, ItemStatus};
use femme_proto::Sid;

/// What the placeholder says while Esc would take the prompt back.
pub const HINT: &str = "esc: take the message back to edit";

/// What the placeholder says while a message waits behind the running turn.
pub const WAITING_HINT: &str = "↑ take it back to edit · esc: stop, Claude reads it now";

/// What the user's newest message is to the turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Newest {
    /// There is none, a reply to it has shown, or Claude read it in the middle of a turn.
    #[default]
    Other,
    /// It started the turn and is still the newest row: nothing of a reply has shown.
    Prompt,
    /// It was sent into a running turn and Claude has not read it yet (`Pending`), whatever rows
    /// of the turn came after it.
    Waiting,
}

/// A top-level row of the transcript, as far as taking back cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    /// A turn's end.
    End,
    /// A message of the user's that the agent has or will get; `pending`: not read yet.
    Mine { pending: bool },
    /// A reply's row: text, thinking, a tool, a question, a peer's message.
    Reply,
}

/// The session's top-level rows from its last turn's end on, by `seq`: enough to say what the
/// user's newest message is ([`Fresh::newest`]).
#[derive(Debug, Default)]
pub struct Fresh {
    /// `seq` to the row's item id (a tombstone names it) and what it is. Nothing older than the
    /// newest turn's end is kept.
    rows: BTreeMap<u64, (String, Mark)>,
    /// The `seq`s of `rows` that are the user's messages.
    mine: BTreeSet<u64>,
}

impl Fresh {
    /// A row of the session's scope; whether [`Fresh::newest`] changed. Notes (`Event`) are not a
    /// reply: the daemon's "Claude read your message" follows every prompt.
    pub fn item(&mut self, item: &Item) -> bool {
        if item.parent.is_some() || matches!(item.kind, ItemKind::Event | ItemKind::TurnStart) {
            return false;
        }
        // older than the newest turn's end: an earlier turn's row
        if let Some((&seq, (_, Mark::End))) = self.rows.first_key_value() {
            if item.seq < seq {
                return false;
            }
        }
        let was = self.newest();
        let mark = match (item.kind, item.status) {
            // a message the agent did not get is not one to take back, and no row of the turn
            (ItemKind::UserMessage, ItemStatus::Failed) => {
                self.rows.remove(&item.seq);
                self.mine.remove(&item.seq);
                return was != self.newest();
            }
            (ItemKind::UserMessage, status) => Mark::Mine {
                pending: status == ItemStatus::Pending,
            },
            (ItemKind::TurnEnd, _) => Mark::End,
            _ => Mark::Reply,
        };
        if mark == Mark::End {
            self.rows = self.rows.split_off(&item.seq);
            self.mine = self.mine.split_off(&item.seq);
        }
        self.rows.insert(item.seq, (item.item_id.clone(), mark));
        match mark {
            Mark::Mine { .. } => self.mine.insert(item.seq),
            _ => self.mine.remove(&item.seq),
        };
        was != self.newest()
    }

    /// The row `item_id` left the transcript (a message taken back, a turn rewound); whether
    /// [`Fresh::newest`] changed.
    pub fn gone(&mut self, item_id: &str) -> bool {
        let found = self.rows.iter().rev().find(|(_, (id, _))| id == item_id);
        let Some(seq) = found.map(|(seq, _)| *seq) else {
            return false;
        };
        let was = self.newest();
        self.rows.remove(&seq);
        self.mine.remove(&seq);
        was != self.newest()
    }

    /// What the user's newest message is now. It started its turn when the row before it is a
    /// turn's end or there is none; else it was sent into a running turn.
    pub fn newest(&self) -> Newest {
        let Some(&seq) = self.mine.last() else {
            return Newest::Other;
        };
        let before = self.rows.range(..seq).next_back().map(|(_, row)| row.1);
        let started = matches!(before, None | Some(Mark::End));
        let last = self.rows.last_key_value().map(|(seq, _)| *seq) == Some(seq);
        let pending = matches!(self.rows.get(&seq), Some((_, Mark::Mine { pending: true })));
        match (started, last, pending) {
            (true, true, _) => Newest::Prompt,
            (false, _, true) => Newest::Waiting,
            _ => Newest::Other,
        }
    }
}

/// What Esc sends for `sid`: nothing unless the session works; `TakeBack` for a Claude session
/// whose prompt started the turn and has no reply yet, else `Interrupt` (which, with a message
/// waiting, has Claude read it at once).
pub fn esc(sid: Sid, working: bool, claude: bool, newest: Newest) -> Option<Req> {
    match (working, claude && newest == Newest::Prompt) {
        (false, _) => None,
        (true, true) => Some(Req::TakeBack { sid }),
        (true, false) => Some(Req::Interrupt { sid }),
    }
}

/// What Up on the input's first row sends for `sid` before it browses the history: `TakeBack`
/// while a message waits behind a Claude session's running turn, else nothing.
pub fn up(sid: Sid, working: bool, claude: bool, newest: Newest) -> Option<Req> {
    (working && claude && newest == Newest::Waiting).then_some(Req::TakeBack { sid })
}

/// The placeholder while a message can be taken back, by Esc ([`HINT`]) or by Up
/// ([`WAITING_HINT`]).
pub fn hint(working: bool, claude: bool, newest: Newest) -> Option<&'static str> {
    match newest {
        _ if !(working && claude) => None,
        Newest::Prompt => Some(HINT),
        Newest::Waiting => Some(WAITING_HINT),
        Newest::Other => None,
    }
}

/// The line shown when `req` failed with `why`: a take-back that did not happen says so in its
/// own words (`not taken back: Claude has read it already`). The daemon's refusal comes as
/// `Conflict: <its words>` (the client's `RequestError`): only the words are shown.
pub fn failed(req: &Req, why: &str) -> String {
    match req {
        Req::TakeBack { .. } => {
            let why = why.strip_prefix("Conflict: ").unwrap_or(why);
            format!("not taken back: {why}")
        }
        _ => format!("interrupt failed: {why}"),
    }
}

/// The text that goes back into the input: `typed` (what this composer sent, as it was typed)
/// when `taken`, the daemon's copy, is that prompt (`body`: what went out, to which the daemon
/// adds an `Attached:` line per file); else the daemon's copy, sent from somewhere else. What is
/// in the input already (`current`) stays, after it.
pub fn restored(taken: &str, sent: Option<(&str, &str)>, current: &str) -> (String, bool) {
    let (text, mine) = match sent {
        Some((body, typed)) if taken.starts_with(body) => (typed, true),
        _ => (taken, false),
    };
    let text = match current.is_empty() {
        true => text.to_owned(),
        false => format!("{text}\n{current}"),
    };
    (text, mine)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SID: Sid = femme_proto::Id(7);
    const TAKE: Option<Req> = Some(Req::TakeBack { sid: SID });
    const STOP: Option<Req> = Some(Req::Interrupt { sid: SID });

    fn item(seq: u64, kind: ItemKind, status: ItemStatus) -> Item {
        Item {
            sid: SID,
            item_id: format!("i{seq}"),
            seq,
            rev: seq,
            kind,
            status,
            preview: String::new(),
            body: None,
            blob_hash: None,
            ts: 0,
            parent: None,
        }
    }

    fn esc_of(f: &Fresh) -> Option<Req> {
        esc(SID, true, true, f.newest())
    }

    fn up_of(f: &Fresh) -> Option<Req> {
        up(SID, true, true, f.newest())
    }

    /// A turn that ended, then a prompt that started the next one and a reply's first tool row.
    fn in_a_turn() -> Fresh {
        let mut f = Fresh::default();
        f.item(&item(1, ItemKind::TurnEnd, ItemStatus::Completed));
        f.item(&item(2, ItemKind::UserMessage, ItemStatus::Completed));
        f.item(&item(3, ItemKind::ToolCall, ItemStatus::InProgress));
        f
    }

    /// The hand-off's rule: Esc with a pending turn and no reply rows sends TakeBack; Esc after
    /// an assistant row sends Interrupt.
    #[test]
    fn esc_takes_the_prompt_back_until_a_reply_row_shows() {
        let mut f = Fresh::default();
        assert_eq!(esc_of(&f), STOP);
        assert!(f.item(&item(4, ItemKind::UserMessage, ItemStatus::Pending)));
        assert_eq!(esc_of(&f), TAKE);
        assert_eq!(hint(true, true, f.newest()), Some(HINT));
        // Up is not its key: it browses the history
        assert_eq!(up_of(&f), None);
        // the daemon's "read" note and the message turning `Completed` are no reply
        assert!(!f.item(&item(5, ItemKind::Event, ItemStatus::Completed)));
        assert!(!f.item(&item(4, ItemKind::UserMessage, ItemStatus::Completed)));
        assert_eq!(esc_of(&f), TAKE);
        assert!(f.item(&item(6, ItemKind::AssistantMessage, ItemStatus::InProgress)));
        assert_eq!(esc_of(&f), STOP);
        assert_eq!(hint(true, true, f.newest()), None);
        // an older row's later revision does not bring the prompt back to the front
        assert!(!f.item(&item(4, ItemKind::UserMessage, ItemStatus::Completed)));
        assert_eq!(f.newest(), Newest::Other);
    }

    #[test]
    fn a_prompt_after_a_turns_end_is_the_users_own_and_esc_takes_it_back() {
        let mut f = in_a_turn();
        f.item(&item(4, ItemKind::AssistantMessage, ItemStatus::Completed));
        f.item(&item(5, ItemKind::TurnEnd, ItemStatus::Completed));
        assert!(f.item(&item(7, ItemKind::UserMessage, ItemStatus::Pending)));
        assert_eq!(f.newest(), Newest::Prompt);
        assert_eq!(esc_of(&f), TAKE);
        assert_eq!(up_of(&f), None);
        // the turn's start is a note, not a row before the prompt
        assert!(!f.item(&item(6, ItemKind::TurnStart, ItemStatus::Completed)));
        assert_eq!(f.newest(), Newest::Prompt);
        // an earlier turn's row, come late, changes nothing
        assert!(!f.item(&item(3, ItemKind::ToolCall, ItemStatus::Completed)));
        assert_eq!(f.newest(), Newest::Prompt);
    }

    #[test]
    fn a_message_sent_into_a_running_turn_waits_esc_stops_and_up_takes_it_back() {
        let mut f = in_a_turn();
        assert_eq!((esc_of(&f), up_of(&f)), (STOP, None));
        assert!(f.item(&item(4, ItemKind::UserMessage, ItemStatus::Pending)));
        assert_eq!(f.newest(), Newest::Waiting);
        assert_eq!(esc_of(&f), STOP);
        assert_eq!(up_of(&f), TAKE);
        assert_eq!(hint(true, true, f.newest()), Some(WAITING_HINT));
        assert_eq!(
            WAITING_HINT,
            "\u{2191} take it back to edit \u{b7} esc: stop, Claude reads it now"
        );
    }

    #[test]
    fn a_message_still_waits_when_tool_rows_came_after_it() {
        let mut f = in_a_turn();
        f.item(&item(4, ItemKind::UserMessage, ItemStatus::Pending));
        assert!(!f.item(&item(5, ItemKind::ToolCall, ItemStatus::InProgress)));
        assert!(!f.item(&item(6, ItemKind::AssistantMessage, ItemStatus::Completed)));
        assert!(!f.item(&item(3, ItemKind::ToolCall, ItemStatus::Completed)));
        assert_eq!(f.newest(), Newest::Waiting);
        assert_eq!((esc_of(&f), up_of(&f)), (STOP, TAKE));
        // sent right behind a prompt that has no reply yet, it waits too: Esc is no take-back
        let mut f = Fresh::default();
        f.item(&item(1, ItemKind::UserMessage, ItemStatus::Completed));
        f.item(&item(2, ItemKind::UserMessage, ItemStatus::Pending));
        assert_eq!((esc_of(&f), up_of(&f)), (STOP, TAKE));
    }

    #[test]
    fn a_message_claude_has_read_is_not_taken_back() {
        let mut f = in_a_turn();
        f.item(&item(4, ItemKind::UserMessage, ItemStatus::Pending));
        f.item(&item(5, ItemKind::ToolCall, ItemStatus::Completed));
        // read: the message turns `Completed`, and the daemon's note says where
        assert!(f.item(&item(4, ItemKind::UserMessage, ItemStatus::Completed)));
        f.item(&item(6, ItemKind::Event, ItemStatus::Completed));
        assert_eq!(f.newest(), Newest::Other);
        assert_eq!((esc_of(&f), up_of(&f)), (STOP, None));
        assert_eq!(hint(true, true, f.newest()), None);
        // also when it is the turn's newest row
        let mut f = in_a_turn();
        f.item(&item(4, ItemKind::UserMessage, ItemStatus::Completed));
        assert_eq!((esc_of(&f), up_of(&f)), (STOP, None));
    }

    #[test]
    fn up_takes_the_waiting_messages_newest_first_then_browses() {
        let mut f = in_a_turn();
        f.item(&item(4, ItemKind::UserMessage, ItemStatus::Pending));
        f.item(&item(5, ItemKind::ToolCall, ItemStatus::Completed));
        f.item(&item(6, ItemKind::UserMessage, ItemStatus::Pending));
        assert_eq!(up_of(&f), TAKE);
        // the newest came back: its row left, the one before it still waits
        assert!(!f.gone("i6"));
        assert_eq!(up_of(&f), TAKE);
        assert!(f.gone("i4"));
        // none waits: Up is the history's, Esc stops the turn
        assert_eq!(f.newest(), Newest::Other);
        assert_eq!((esc_of(&f), up_of(&f)), (STOP, None));
        // a row this does not hold (a note, a subagent's) changes nothing
        assert!(!f.gone("i99"));
    }

    #[test]
    fn a_waiting_message_taken_back_leaves_the_prompt_before_it() {
        let mut f = Fresh::default();
        f.item(&item(1, ItemKind::TurnEnd, ItemStatus::Completed));
        f.item(&item(2, ItemKind::UserMessage, ItemStatus::Pending));
        f.item(&item(3, ItemKind::UserMessage, ItemStatus::Pending));
        assert_eq!(f.newest(), Newest::Waiting);
        // the waiting one taken back, the prompt is the newest row again: Esc takes it back
        assert!(f.gone("i3"));
        assert_eq!(f.newest(), Newest::Prompt);
        assert!(f.gone("i2"));
        assert_eq!(f.newest(), Newest::Other);
        assert!(f.item(&item(4, ItemKind::UserMessage, ItemStatus::Pending)));
        assert_eq!(f.newest(), Newest::Prompt);
    }

    #[test]
    fn a_tool_row_a_turn_end_or_a_subagent_decide_as_a_reply_does() {
        for kind in [ItemKind::ToolCall, ItemKind::Thinking, ItemKind::TurnEnd] {
            let mut f = Fresh::default();
            f.item(&item(1, ItemKind::UserMessage, ItemStatus::Pending));
            assert!(f.item(&item(2, kind, ItemStatus::Completed)), "{kind:?}");
            assert_eq!(f.newest(), Newest::Other);
        }
        // a subagent's prompt is not the user's, and its rows are not the main thread's reply
        let mut f = Fresh::default();
        f.item(&item(1, ItemKind::UserMessage, ItemStatus::Pending));
        let mut sub = item(2, ItemKind::AssistantMessage, ItemStatus::Completed);
        sub.parent = Some("toolu_1".into());
        assert!(!f.item(&sub));
        assert_eq!(f.newest(), Newest::Prompt);
        // a message the agent did not get is not one to take back
        assert!(f.item(&item(1, ItemKind::UserMessage, ItemStatus::Failed)));
        assert_eq!(f.newest(), Newest::Other);
    }

    #[test]
    fn esc_is_left_alone_when_idle_and_interrupts_other_agents() {
        assert_eq!(esc(SID, false, true, Newest::Prompt), None);
        assert_eq!(esc(SID, true, false, Newest::Prompt), STOP);
        // Up takes nothing back from an idle session or another agent's, and no hint says so
        for (working, claude) in [(false, true), (true, false)] {
            assert_eq!(up(SID, working, claude, Newest::Waiting), None);
            assert_eq!(hint(working, claude, Newest::Waiting), None);
            assert_eq!(hint(working, claude, Newest::Prompt), None);
        }
    }

    #[test]
    fn a_take_back_that_failed_says_so_in_its_own_words() {
        assert_eq!(
            failed(&Req::TakeBack { sid: SID }, "Claude has read it already"),
            "not taken back: Claude has read it already"
        );
        // as the client hands a daemon's refusal on
        let refused = femme_client::RequestError::Server {
            code: femme_proto::rpc::ErrCode::Conflict,
            msg: "Claude has read it already".into(),
        };
        assert_eq!(
            failed(&Req::TakeBack { sid: SID }, &refused.to_string()),
            "not taken back: Claude has read it already"
        );
        assert_eq!(
            failed(&Req::Interrupt { sid: SID }, "no link"),
            "interrupt failed: no link"
        );
    }

    #[test]
    fn the_typed_text_comes_back_when_the_prompt_is_this_composers() {
        let sent = Some(("fix it", "fix it  "));
        assert_eq!(
            restored("fix it\nAttached: /u/a.png", sent, ""),
            ("fix it  ".into(), true)
        );
        assert_eq!(
            restored("something else", sent, ""),
            ("something else".into(), false)
        );
        assert_eq!(
            restored("a", None, "typed since"),
            ("a\ntyped since".into(), false)
        );
    }
}
