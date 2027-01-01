//! Moving a chat to another engine with its history (`/model codex` in a chat that has run
//! turns). The chat stays one session: its row changes agent, its transcript goes on, and the new
//! engine runs in the same folder.
//!
//! What the new engine is given comes from FEMME's own store (the transcript every client
//! shows), as plain [`Turn`]s: what the user said and what the agent said, with past tool calls
//! as notes in the agent's text. A history bigger than the engine's window has its older part
//! summarized ([`fit`]); the newest turns stay as they were said.
//!
//! How it gets there depends on the engine:
//! - Claude Code, pi and Codex resume a conversation from a file: [`write`] makes one in the
//!   engine's own format (or adds to the one the chat already had on that engine), so the model
//!   reads real past turns.
//! - Antigravity and opencode keep theirs in a store of their own that nothing else may write:
//!   the history rides in front of the next message ([`preamble`]), and [`strip`] takes it off
//!   the engine's echo so the transcript shows the message as it was typed.

use std::collections::HashMap;
use std::time::Duration;

use femme_proto::state::{Agent, Item, ItemKind, ItemStatus};
use femme_proto::Sid;
use femme_store::items as store_items;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::daemon::Daemon;
use crate::session::{agent_label, find_on_path};

pub(crate) mod write;

/// One message of the conversation as the next engine reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Turn {
    /// The user's (or something said to the agent); else the agent's.
    pub user: bool,
    pub text: String,
}

impl Turn {
    fn user(text: impl Into<String>) -> Turn {
        Turn {
            user: true,
            text: text.into(),
        }
    }

    fn agent(text: impl Into<String>) -> Turn {
        Turn {
            user: false,
            text: text.into(),
        }
    }
}

/// An engine the chat ran on before, kept in `agent_state` so that moving back resumes its own
/// conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Engine {
    pub agent: Agent,
    /// Its conversation (`Session::agent_sid` while the chat ran on it).
    pub agent_sid: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// The transcript's highest `seq` when the chat left it: what came later it has not seen.
    pub upto: u64,
}

/// A session's transcript, oldest first, each item with its body as JSON (`Null` when it has
/// none or its blob is gone).
pub(crate) fn items(d: &Daemon, sid: Sid) -> Vec<(Item, Value)> {
    let read = d.store.read(|c| {
        let mut items = store_items::page_items(c, sid, None, usize::MAX)?;
        items.reverse();
        items
            .into_iter()
            .map(|i| {
                let raw = match (&i.body, i.blob_hash) {
                    (Some(b), _) => Some(b.clone()),
                    (None, Some(h)) => store_items::get_blob(c, &h)?
                        .map(|b| String::from_utf8_lossy(&b).into_owned()),
                    (None, None) => None,
                };
                let b = raw.and_then(|r| serde_json::from_str(&r).ok());
                Ok((i, b.unwrap_or(Value::Null)))
            })
            .collect()
    });
    read.unwrap_or_else(|e| {
        tracing::warn!(%sid, %e, "hand-off: the transcript was not read");
        Vec::new()
    })
}

/// The most of a tool call's input, and of its output, that goes into the history.
const INPUT_MAX: usize = 600;
const OUTPUT_MAX: usize = 2000;

/// Claude Code's compaction hand-off, stored as a user message: a summary of turns the store
/// still holds whole.
fn is_compaction(text: &str) -> bool {
    text.trim_start()
        .starts_with("This session is being continued from a previous conversation")
}

/// `s` cut to `max` bytes at a character, saying how much was left out.
fn cut(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}… ({} more bytes)", &s[..end], s.len() - end)
}

/// The chat's transcript (its items oldest first, with their bodies) as turns: messages whole,
/// each tool call and its result as a note in the agent's text, a question with its answer.
/// Subagents' items, thinking, status lines and messages the agent never got are left out;
/// neighbours of one speaker are one turn.
pub(crate) fn turns(items: &[(Item, Value)]) -> Vec<Turn> {
    let mut out: Vec<Turn> = Vec::new();
    let mut tools: HashMap<String, String> = HashMap::new();
    let mut say = |user: bool, text: String| {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        match out.last_mut() {
            Some(last) if last.user == user => {
                last.text.push_str("\n\n");
                last.text.push_str(text);
            }
            _ => out.push(Turn {
                user,
                text: text.to_owned(),
            }),
        }
    };
    for (i, b) in items.iter().filter(|(i, _)| i.parent.is_none()) {
        let s = |k: &str| b[k].as_str().unwrap_or("");
        match i.kind {
            ItemKind::UserMessage => {
                if i.status != ItemStatus::Failed && !is_compaction(s("text")) {
                    say(true, s("text").to_owned());
                }
            }
            ItemKind::PeerMessage => say(
                true,
                format!("[message from the chat {}]\n{}", s("from"), s("text")),
            ),
            ItemKind::AssistantMessage | ItemKind::Plan => say(false, s("text").to_owned()),
            ItemKind::ToolCall => {
                tools.insert(s("call_id").to_owned(), s("name").to_owned());
                let input = match &b["input"] {
                    Value::Null => String::new(),
                    v => cut(&v.to_string(), INPUT_MAX),
                };
                say(false, format!("(tool call {}: {input})", s("name")));
            }
            ItemKind::ToolResult => {
                let name = tools.get(s("call_id")).map_or("", String::as_str);
                let how = if b["is_error"].as_bool() == Some(true) {
                    "failed"
                } else {
                    "said"
                };
                say(
                    false,
                    format!(
                        "(tool {name} {how}: {})",
                        cut(s("output").trim(), OUTPUT_MAX)
                    ),
                );
            }
            ItemKind::Question => {
                say(false, format!("(asked the user: {})", s("prompt")));
                let options: Vec<String> = b["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|o| o.as_str().map(str::to_owned))
                    .collect();
                if let Ok(a) = serde_json::from_value(b["answered"].clone()) {
                    say(
                        true,
                        format!("(answered: {})", super::answer_text(&a, &options)),
                    );
                }
            }
            ItemKind::Thinking | ItemKind::Event | ItemKind::TurnStart | ItemKind::TurnEnd => {}
        }
    }
    out
}

fn size(turns: &[Turn]) -> usize {
    turns.iter().map(|t| t.text.len() + 16).sum()
}

/// `turns` as one text, each under its speaker.
pub(crate) fn render(turns: &[Turn]) -> String {
    let mut s = String::new();
    for t in turns {
        s.push_str(if t.user { "User:\n" } else { "Assistant:\n" });
        s.push_str(&t.text);
        s.push_str("\n\n");
    }
    s
}

/// The history bytes an engine is given at most: about half its window (a token is some three
/// bytes of such text), so the chat has room to go on. `FEMME_HANDOFF_BUDGET` overrides it.
// ponytail: one size for every model of an engine, from the smallest window it is run with here
// (Claude 200k, Codex 272k, Gemini 1M, DeepSeek 128k); read pi's models.json and the model ids
// when a small local model (inkling) or a 1M one should get its own.
pub(crate) fn budget(agent: Agent, model: Option<&str>) -> usize {
    if let Some(n) = std::env::var("FEMME_HANDOFF_BUDGET")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return n;
    }
    match (agent, model) {
        // the laptop's local model: a 32k window
        (Agent::Pi, Some(m)) if m.starts_with("inkling/") => 40_000,
        (Agent::Pi, _) => 180_000,
        _ => 300_000,
    }
}

/// Splits `turns` where the newest of them fit in half of `budget` bytes: the older part (to
/// be summarized) and the newest (kept as said, starting with a user's turn when there is one).
/// All of it is "newest" when it fits `budget`. A single turn bigger than the half is cut.
pub(crate) fn split(mut turns: Vec<Turn>, budget: usize) -> (Vec<Turn>, Vec<Turn>) {
    if fits(&turns, budget) {
        return (Vec::new(), turns);
    }
    let half = budget / 2;
    let (mut at, mut kept) = (turns.len(), 0);
    while at > 0 && kept + turns[at - 1].text.len() + 16 <= half {
        kept += turns[at - 1].text.len() + 16;
        at -= 1;
    }
    if at == turns.len() {
        // the last turn alone is too big: its end is what the chat goes on from
        let last = turns.len() - 1;
        let text = &turns[last].text;
        let mut from = text.len() - half.min(text.len());
        while !text.is_char_boundary(from) {
            from += 1;
        }
        turns[last].text = format!("(the start of this message is left out)…{}", &text[from..]);
        at = last;
    }
    // an agent's turn with no message before it reads as an answer to the summary
    while at < turns.len() - 1 && !turns[at].user {
        at += 1;
    }
    let recent = turns.split_off(at);
    (turns, recent)
}

/// What the summarizer is asked, before the conversation (`{part}`: which piece of it this is,
/// `{words}`: how long its answer may be).
const SUMMARIZE: &str = "Below is {part} of a conversation between a user and a coding agent, \
which is being handed to another agent that cannot read it. Write the summary that agent needs to \
go on: what the user wants and has decided, facts and names they gave (keep them exact), what was \
done (files, commands, results), what is unfinished, and anything the user asked to remember. \
Plain text, no preamble, at most {words} words.";

/// The most of the older part one summarizing call reads: under Haiku's window whatever the
/// text (a token is 2.5 bytes of it at the least).
const CHUNK: usize = 360_000;
/// Pieces summarized at most, all at once: older ones are left out.
// ponytail: a chat with more than ~2 MB of older text (the longest here had 1.9 MB at 34,000
// items) loses its oldest part from the summary; summarize without the tool notes if one does
const CHUNKS: usize = 6;
/// The longest the summary step takes: its pieces are summarized side by side, and one that is
/// not done by then is left out.
pub(crate) const SUMMARY_MAX: Duration = Duration::from_secs(120);

/// `text` in pieces of at most `max` bytes, cut at a line when one is near.
fn pieces(text: &str, max: usize) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while rest.len() > max {
        let mut end = max;
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        if let Some(nl) = rest[..end].rfind('\n').filter(|nl| *nl > end / 2) {
            end = nl + 1;
        }
        out.push(&rest[..end]);
        rest = &rest[end..];
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// What the summarizer is asked for piece `i` (from 0) of `n`, with `words` to answer in.
fn ask_for(i: usize, n: usize, words: usize, piece: &str) -> String {
    let part = if n == 1 {
        "the older part".to_owned()
    } else {
        format!("part {} of {n} of the older part", i + 1)
    };
    let ask = SUMMARIZE
        .replace("{part}", &part)
        .replace("{words}", &words.to_string());
    format!("{ask}\n\n--- the conversation ---\n\n{piece}")
}

/// The pieces' summaries as one text, oldest first; `None` when none was made.
fn joined(parts: Vec<Option<String>>) -> Option<String> {
    let n = parts.len();
    if parts.iter().all(Option::is_none) {
        return None;
    }
    if n == 1 {
        return parts.into_iter().next().flatten();
    }
    let mut out = String::new();
    for (i, p) in parts.into_iter().enumerate() {
        out += &format!("Part {} of {n}:\n", i + 1);
        out += p
            .as_deref()
            .map_or("(no summary of this part could be made)", str::trim);
        out += "\n\n";
    }
    Some(out)
}

/// A summary of `older` in at most `max` bytes by Claude's small model (as the daemon compacts a
/// chat), `None` when it could not be made: no `claude`, or it failed or took too long. A long
/// one is summarized in pieces side by side, so the step takes [`SUMMARY_MAX`] at most.
async fn summarize(d: &Daemon, cwd: &str, older: &[Turn], max: usize) -> Option<String> {
    let path = d.sessions.path(&d.cfg);
    let claude = find_on_path("claude", &path)?;
    let env = d.sessions.child_env(&d.cfg, &path);
    let text = render(older);
    let mut all = pieces(&text, CHUNK);
    if all.len() > CHUNKS {
        all.drain(..all.len() - CHUNKS);
    }
    let n = all.len();
    // a word is some seven bytes
    let words = (max / 7 / n.max(1)).clamp(100, 800);
    let runs = all.into_iter().enumerate().map(|(i, piece)| {
        let ask = ask_for(i, n, words, piece);
        let mut cmd = tokio::process::Command::new(&claude);
        cmd.args([
            "-p",
            "--output-format=json",
            "--no-session-persistence",
            "--tools=",
            "--model=claude-haiku-5-5",
        ])
        .current_dir(cwd)
        .envs(env.clone())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
        let run = async move {
            use tokio::io::AsyncWriteExt as _;
            let mut child = cmd.spawn().ok()?;
            let mut stdin = child.stdin.take()?;
            stdin.write_all(ask.as_bytes()).await.ok()?;
            drop(stdin);
            let out = child.wait_with_output().await.ok()?;
            super::btw::answer_of(&out.stdout).filter(|s| !s.trim().is_empty())
        };
        async move { tokio::time::timeout(SUMMARY_MAX, run).await.ok().flatten() }
    });
    let summary = joined(futures::future::join_all(runs).await)?;
    Some(cut(&summary, max))
}

/// The turns the summary stands in for: said by the user, taken by the agent.
fn summary_turns(summary: Option<String>, left_out: usize) -> [Turn; 2] {
    let text = match summary {
        Some(s) => format!(
            "[The conversation so far was too long to bring along whole. A summary of its \
             older part ({left_out} messages):]\n\n{}",
            s.trim()
        ),
        None => format!(
            "[The conversation so far was too long to bring along whole: its {left_out} oldest \
             messages are left out, and no summary of them could be made.]"
        ),
    };
    [Turn::user(text), Turn::agent("Understood.")]
}

/// How much of the conversation a moved chat brought along.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Brought {
    /// All of it, as it was said.
    Whole,
    /// Its newest turns as said, the older part as a summary.
    Summary,
    /// Its newest turns only: no summary of the older part could be made.
    Cut,
}

/// Whether `turns` go to an engine with `budget` whole ([`fit`] summarizes nothing).
pub(crate) fn fits(turns: &[Turn], budget: usize) -> bool {
    size(turns) <= budget
}

/// `turns` as the engine can take them: whole when they fit its window, else a summary of the
/// older part (in a quarter of `budget` at most) and the newest turns as they were said.
pub(crate) async fn fit(
    d: &Daemon,
    cwd: &str,
    turns: Vec<Turn>,
    budget: usize,
) -> (Vec<Turn>, Brought) {
    let (older, recent) = split(turns, budget);
    if older.is_empty() {
        return (recent, Brought::Whole);
    }
    let summary = summarize(d, cwd, &older, budget / 4).await;
    let brought = if summary.is_some() {
        Brought::Summary
    } else {
        tracing::warn!("hand-off: the older part was not summarized, it is left out");
        Brought::Cut
    };
    let mut out = summary_turns(summary, older.len()).to_vec();
    out.extend(recent);
    (out, brought)
}

/// What a moved chat's history opens with: the engine is told where the turns come from, and
/// that the tool notes in them are records, not a way to call tools.
pub(crate) fn opening(from: Agent) -> [Turn; 2] {
    [
        Turn::user(format!(
            "[FEMME moved this chat here from {}. The conversation so far follows as it was \
             said. Tool calls made back then are shown as notes in parentheses: they are a \
             record of what happened, not a syntax. Use your own tools as usual.]",
            agent_label(from)
        )),
        Turn::agent("Understood."),
    ]
}

/// What the turns a chat gained elsewhere open with, when it comes back to an engine it ran on
/// before (`from`: the engine it comes from).
pub(crate) fn since(from: Agent) -> Turn {
    Turn::user(format!(
        "[FEMME: since your last message this chat went on on another engine (last: {}). What \
         was said there follows; tool calls made there are shown as notes in parentheses.]",
        agent_label(from)
    ))
}

/// `turns` with neighbours of one speaker made one turn: a conversation file takes them in
/// turns.
pub(crate) fn merged(turns: Vec<Turn>) -> Vec<Turn> {
    let mut out: Vec<Turn> = Vec::new();
    for t in turns {
        match out.last_mut() {
            Some(last) if last.user == t.user => {
                last.text.push_str("\n\n");
                last.text.push_str(&t.text);
            }
            _ => out.push(t),
        }
    }
    out
}

/// The line that ends a [`preamble`]: the user's own message comes after it.
const END: &str = "=== end of the earlier conversation: the user's new message follows ===";

/// The history as the head of the next message, for an engine whose conversations cannot be
/// written: `turns` under their speakers, then [`END`].
pub(crate) fn preamble(from: Agent, back: bool, turns: &[Turn]) -> String {
    let head = if back {
        since(from).text
    } else {
        opening(from)[0].text.clone()
    };
    format!("{head}\n\n{}{END}\n\n", render(turns))
}

/// How a record of what was said elsewhere starts and ends (docs/org.md: a co-lead who was not in
/// the conversation is caught up with its next message). It rides like a [`preamble`], after one.
pub(crate) const RECORD: &str = "=== FEMME: a record of what was said without you ===";
pub(crate) const RECORD_END: &str = "=== end of the record: the new message to you follows ===";

/// A message without the [`preamble`] and the [`RECORD`] in front of it: what the user typed.
/// `None` when it has neither.
pub(crate) fn strip(text: &str) -> Option<&str> {
    let own = text.split_once(END).map(|(_, own)| own.trim_start());
    let (mut rest, mut met) = (own.unwrap_or(text), own.is_some());
    // one may stand before another: what a lead missed, and what FEMME had to tell
    while let Some((_, said)) = rest
        .starts_with(RECORD)
        .then(|| rest.split_once(RECORD_END))
        .flatten()
    {
        (rest, met) = (said.trim_start(), true);
    }
    met.then_some(rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use femme_proto::Id;
    use serde_json::json;

    fn item(kind: ItemKind, b: Value) -> (Item, Value) {
        let i = Item {
            sid: Id(1),
            item_id: String::new(),
            seq: 0,
            rev: 0,
            kind,
            status: ItemStatus::Completed,
            preview: String::new(),
            body: None,
            blob_hash: None,
            ts: 0,
            parent: None,
        };
        (i, b)
    }

    #[test]
    fn a_record_comes_off_alone_and_after_a_preamble() {
        let record = format!("{RECORD}\n\n[The user]\nhi\n\n{RECORD_END}\n\n");
        assert_eq!(strip(&format!("{record}go on")), Some("go on"));
        assert_eq!(strip(&format!("{record}{record}go on")), Some("go on"));
        let both = format!("{}{record}go on", preamble(Agent::Claude, false, &[]));
        assert_eq!(strip(&both), Some("go on"));
        assert_eq!(strip("go on"), None);
        // somebody writes about the mark: that is their message
        let about = format!("what does {RECORD_END} mean?");
        assert_eq!(strip(&about), None);
    }

    #[test]
    fn a_transcript_becomes_turns_with_tool_calls_as_notes() {
        let mut failed = item(ItemKind::UserMessage, json!({"text": "never got"}));
        failed.0.status = ItemStatus::Failed;
        let mut sub = item(ItemKind::AssistantMessage, json!({"text": "a subagent's"}));
        sub.0.parent = Some("call9".into());
        let items = vec![
            item(
                ItemKind::UserMessage,
                json!({"text": "the secret word is KIWI"}),
            ),
            item(ItemKind::Event, json!({"read": "x"})),
            item(ItemKind::TurnStart, Value::Null),
            item(ItemKind::Thinking, json!({"text": "hm"})),
            item(ItemKind::AssistantMessage, json!({"text": "Noted."})),
            item(
                ItemKind::ToolCall,
                json!({"name": "Bash", "input": {"command": "ls"}, "call_id": "c1"}),
            ),
            item(
                ItemKind::ToolResult,
                json!({"call_id": "c1", "output": "a.txt\n", "is_error": false}),
            ),
            sub,
            item(ItemKind::AssistantMessage, json!({"text": "One file."})),
            item(ItemKind::TurnEnd, json!({"stop": "EndTurn"})),
            failed,
            item(
                ItemKind::Question,
                json!({"request_id": "q", "prompt": "A or B?", "options": ["A", "B"],
                       "multi": false, "free_text": false, "answered": {"Option": 1}}),
            ),
            item(
                ItemKind::UserMessage,
                json!({"text": "This session is being continued from a previous conversation…"}),
            ),
            item(
                ItemKind::PeerMessage,
                json!({"from": "ab12", "text": "ping"}),
            ),
        ];
        let t = turns(&items);
        assert_eq!(
            t,
            vec![
                Turn::user("the secret word is KIWI"),
                Turn::agent(
                    "Noted.\n\n(tool call Bash: {\"command\":\"ls\"})\n\n(tool Bash said: a.txt)\n\n\
                     One file.\n\n(asked the user: A or B?)"
                ),
                Turn::user("(answered: B)\n\n[message from the chat ab12]\nping"),
            ]
        );
    }

    #[test]
    fn a_long_tool_output_is_cut_at_a_character() {
        let out = "é".repeat(2000);
        let c = cut(&out, 1001);
        assert!(c.starts_with(&"é".repeat(500)));
        assert!(c.ends_with("… (3000 more bytes)"), "{c}");
    }

    #[test]
    fn a_history_that_fits_is_kept_whole_and_a_long_one_keeps_its_newest_turns() {
        let conv = |n: usize| -> Vec<Turn> {
            (0..n)
                .map(|i| Turn {
                    user: i % 2 == 0,
                    text: format!("{i} {}", "x".repeat(82)),
                })
                .collect()
        };
        let (older, recent) = split(conv(10), 10_000);
        assert!(older.is_empty());
        assert_eq!(recent.len(), 10);
        // 100 bytes a turn with the overhead: half of 900 holds four, and the newest part
        // starts at a user's turn
        let (older, recent) = split(conv(10), 900);
        assert_eq!((older.len(), recent.len()), (6, 4));
        assert!(recent[0].user);
        assert!(recent[0].text.starts_with("6 "));
        assert_eq!(older.last().unwrap().text.chars().next(), Some('5'));
    }

    #[test]
    fn one_turn_bigger_than_the_window_keeps_its_end() {
        let turns = vec![
            Turn::user("q"),
            Turn::agent(format!("{}END", "é".repeat(5000))),
        ];
        let (older, recent) = split(turns, 1000);
        assert_eq!(older, vec![Turn::user("q")]);
        assert_eq!(recent.len(), 1);
        assert!(recent[0].text.ends_with("END"));
        assert!(recent[0].text.len() < 600, "{}", recent[0].text.len());
    }

    #[test]
    fn the_older_part_is_cut_into_pieces_at_lines() {
        let text = "aaaa\nbbbb\ncccc\n";
        assert_eq!(pieces(text, 11), vec!["aaaa\nbbbb\n", "cccc\n"]);
        assert_eq!(pieces(text, 100), vec![text]);
        assert_eq!(pieces("ééé", 3), vec!["é", "é", "é"]);
    }

    #[test]
    fn a_long_older_part_is_asked_for_in_parts_and_their_summaries_are_joined_in_order() {
        let one = ask_for(0, 1, 800, "User:\nhi");
        assert!(
            one.starts_with("Below is the older part of a conversation"),
            "{one}"
        );
        assert!(
            one.contains("at most 800 words") && one.ends_with("User:\nhi"),
            "{one}"
        );
        let third = ask_for(2, 6, 150, "x");
        assert!(
            third.starts_with("Below is part 3 of 6 of the older part"),
            "{third}"
        );
        assert!(third.contains("at most 150 words"), "{third}");

        assert_eq!(joined(vec![Some("all of it".into())]).unwrap(), "all of it");
        assert_eq!(
            joined(vec![Some("first".into()), None, Some(" third\n".into())]).unwrap(),
            "Part 1 of 3:\nfirst\n\nPart 2 of 3:\n(no summary of this part could be made)\n\n\
             Part 3 of 3:\nthird\n\n"
        );
        assert_eq!(joined(vec![None, None]), None);
        assert_eq!(joined(vec![None]), None);
    }

    #[test]
    fn a_summary_stands_in_for_the_older_part_and_its_absence_is_said() {
        let [u, a] = summary_turns(Some(" the word is KIWI \n".into()), 12);
        assert!(u.user && !a.user);
        assert!(u.text.contains("(12 messages)") && u.text.ends_with("the word is KIWI"));
        let [u, _] = summary_turns(None, 3);
        assert!(u.text.contains("3 oldest messages are left out"));
    }

    #[test]
    fn the_history_in_front_of_a_message_comes_off_its_echo() {
        let turns = vec![Turn::user("the word is KIWI"), Turn::agent("Noted.")];
        let p = preamble(Agent::Claude, false, &turns);
        assert!(p.starts_with("[FEMME moved this chat here from Claude."));
        assert!(p.contains("User:\nthe word is KIWI\n\nAssistant:\nNoted.\n\n"));
        let sent = format!("{p}what is the word?");
        assert_eq!(strip(&sent), Some("what is the word?"));
        assert_eq!(strip("what is the word?"), None);
        let back = preamble(Agent::Codex, true, &turns);
        assert!(back.starts_with(
            "[FEMME: since your last message this chat went on on another engine (last: Codex)."
        ));
        let m = merged(vec![
            since(Agent::Pi),
            Turn::user("a"),
            Turn::agent("b"),
            Turn::agent("c"),
        ]);
        assert_eq!(m.len(), 2);
        assert!(m[0].text.ends_with("parentheses.]\n\na"));
        assert_eq!(m[1], Turn::agent("b\n\nc"));
    }
}
