//! When an ACP agent compacts its conversation. This file is the one place that knows how each says it:
//!
//! - opencode: `session_info_update` with `_meta["opencode/compaction"]`, `started`, then `completed` or
//!   `failed`. A client that declares it can gets `compaction_update` instead; both are read.
//! - Qwen Code: a typed `/compress` marks its text chunks (`_meta.contextCompression.phase`); by itself
//!   it says nothing at the start and puts a notice with both counts into the chat at the end.
//! - Antigravity ([`Flavor::COMPACTS_SILENTLY`]): nothing. The start of a typed `/compact` is ours to know.
//!   One by itself shows only in the counts: the call that writes the summary is counted without a word in
//!   the chat, and the next count is a fraction of it. So there is an end and no start, and none is made
//!   up. An agy that says more one day: read it in [`AcpDriver::compaction_said`], which also ends the
//!   reading of the counts.

use serde_json::Value;

use super::wire::str_of;
use super::{AcpDriver, Flavor};
use crate::AgentEvent;

/// A fall in the count by less than this is no compaction, whatever share of it that is.
const FALL: u64 = 10_000;

/// What is known of the compaction that runs, and the counts of an agent that says nothing.
#[derive(Debug, Default)]
pub(super) struct Compaction {
    /// A start was said, and no end yet.
    open: bool,
    /// The running turn is a typed `/compact`.
    asked: bool,
    /// The agent says itself when it compacts: its counts are not read.
    says: bool,
    /// The last count.
    used: Option<u64>,
    /// The agent wrote something since the last count.
    spoke: bool,
    /// The last count came without a word before it.
    silent: bool,
    /// The counts of this turn may fall for another reason: a `/clear`, or a subagent at work.
    unsure: bool,
}

/// `/compact`, with or without something after it.
fn is_compact(text: &str) -> bool {
    text.split_whitespace().next() == Some("/compact")
}

/// The two counts of Qwen Code's notice about a compaction it did by itself.
fn notice(text: &str) -> Option<(Option<u64>, Option<u64>)> {
    let text = text.trim_start();
    if !text.starts_with("IMPORTANT: This conversation ") {
        return None;
    }
    let (_, counts) = text.split_once("(compressed from: ")?;
    let (from, to) = counts.split_once(" tokens)")?.0.split_once(" to ")?;
    let count = |s: &str| s.trim_start_matches('~').parse().ok();
    Some((count(from), count(to)))
}

impl<F: Flavor> AcpDriver<F> {
    fn compact_start(&mut self, offset: u64, ev: &mut Vec<AgentEvent>) {
        if !std::mem::replace(&mut self.compaction.open, true) {
            ev.push(AgentEvent::Compacting {
                id: format!("o{offset}-compacting"),
            });
        }
    }

    fn compact_done(
        &mut self,
        offset: u64,
        pre_tokens: Option<u64>,
        post_tokens: Option<u64>,
        ev: &mut Vec<AgentEvent>,
    ) {
        self.compaction.open = false;
        self.compaction.asked = false;
        // the next count is not measured against the one before
        self.compaction.used = post_tokens;
        self.compaction.silent = false;
        ev.push(AgentEvent::Compacted {
            id: format!("o{offset}-compacted"),
            pre_tokens,
            post_tokens,
        });
    }

    fn compact_failed(&mut self, offset: u64, why: Option<String>, ev: &mut Vec<AgentEvent>) {
        self.compaction.open = false;
        self.compaction.asked = false;
        ev.push(AgentEvent::CompactFailed {
            id: format!("o{offset}-compacted"),
            why,
        });
    }

    /// The running turn answers the prompt `text`.
    pub(super) fn compact_turn(&mut self, offset: u64, text: &str, ev: &mut Vec<AgentEvent>) {
        if F::COMPACTS_SILENTLY && !self.compaction.says && is_compact(text) {
            self.compaction.asked = true;
            self.compaction.spoke = false;
            self.compact_start(offset, ev);
        }
        if matches!(
            text.split_whitespace().next(),
            Some("/clear" | "/new" | "/reset")
        ) {
            self.compaction.unsure = true;
        }
    }

    /// The agent uses the tool `name`. No count of a subagent's was ever seen in its parent's chat
    /// (agy 1.6.4), but a wrong "compacted" is worse than none: that turn's counts are not read.
    pub(super) fn compact_tool(&mut self, name: &str) {
        self.compaction.unsure |= name == "invoke_subagent";
    }

    /// The turn is over: a compaction still open did not come to its end.
    pub(super) fn compact_turn_over(&mut self, ev: &mut Vec<AgentEvent>) {
        self.compaction.asked = false;
        if std::mem::take(&mut self.compaction.unsure) {
            self.compaction.used = None;
            self.compaction.silent = false;
        }
        if self.compaction.open {
            self.compact_failed(self.next_line, None, ev);
        }
    }

    /// The agent wrote something, or thought aloud.
    pub(super) fn compact_spoke(&mut self) {
        self.compaction.spoke = true;
    }

    /// What the update `u` says about a compaction. `true`: it says nothing else.
    pub(super) fn compaction_said(
        &mut self,
        offset: u64,
        u: &Value,
        text: &str,
        ev: &mut Vec<AgentEvent>,
    ) -> bool {
        if self.loading {
            return false;
        }
        let opencode = &u["_meta"]["opencode/compaction"];
        let by_name = str_of(u, "sessionUpdate") == "compaction_update";
        if by_name || opencode.is_object() {
            self.compaction.says = true;
            let said = if by_name { u } else { opencode };
            match str_of(said, "status") {
                "started" | "in_progress" => self.compact_start(offset, ev),
                "completed" => self.compact_done(offset, self.compaction.used, None, ev),
                "cancelled" => self.compact_failed(offset, Some("stopped".into()), ev),
                "failed" => {
                    let error = &said["error"];
                    let why = error.as_str().unwrap_or(str_of(error, "message"));
                    let why = if why.is_empty() {
                        "no reason given"
                    } else {
                        why
                    };
                    self.compact_failed(offset, Some(why.to_owned()), ev);
                }
                _ => {}
            }
            return true;
        }
        let qwen = &u["_meta"]["contextCompression"];
        match str_of(qwen, "phase") {
            "progress" => self.compact_start(offset, ev),
            "done" => {
                let count = |k: &str| qwen[k].as_u64();
                let (pre, post) = (count("originalTokenCount"), count("newTokenCount"));
                self.compact_done(offset, pre, post, ev);
            }
            // its text says why
            "noop" => self.compact_failed(offset, None, ev),
            _ if F::COMPACTION_NOTICE && str_of(u, "sessionUpdate") == "agent_message_chunk" => {
                if let Some((pre, post)) = notice(text) {
                    self.compact_done(offset, pre, post, ev);
                    return true;
                }
            }
            _ => {}
        }
        false
    }

    /// The context now holds `used` tokens.
    pub(super) fn compact_counted(&mut self, offset: u64, used: u64, ev: &mut Vec<AgentEvent>) {
        if self.loading || used == 0 {
            return;
        }
        let c = &mut self.compaction;
        let silent = !std::mem::take(&mut c.spoke);
        let was_silent = std::mem::replace(&mut c.silent, silent);
        let before = c.used.replace(used);
        if !F::COMPACTS_SILENTLY || c.says {
            return;
        }
        if c.asked && silent {
            self.compact_done(offset, Some(used), None, ev);
        } else if let Some(before) = before.filter(|_| was_silent && !c.unsure) {
            if used < before / 2 && before - used >= FALL {
                self.compact_done(offset, Some(before), Some(used), ev);
            }
        }
    }
}
