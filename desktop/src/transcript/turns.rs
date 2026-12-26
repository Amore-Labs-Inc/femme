//! Which rows the list shows for the items held: tool results folded into their calls, and the
//! work of a finished turn (thinking, tool calls) collapsed into one thin line that opens on a
//! click. Pure: the view feeds it the items and the set of things the user opened.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use femme_proto::state::{ItemKind, ItemStatus};

use super::body::{Parsed, Stop, PUSH_SENT, PUSH_TOOL};
use super::items::{Entry, Items};
use super::rating::Rating;

/// What a list row stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// The header above the oldest item held while older ones may exist.
    More,
    /// One item, by its `seq`.
    Item(u64),
    /// A tool call by its `seq`, its result (the item `<id>:result`) shown in the same row.
    Tool(u64),
    /// The work of a finished turn, by the `seq` of its `TurnEnd`.
    Fold(u64),
}

/// One row of the list: what it shows (`key`) and which state of it (`ver`): rows whose `ver`
/// changed have to be measured again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// What the row stands for.
    pub key: Key,
    /// Changes when anything the row shows changes.
    pub ver: u64,
}

/// What a fold line says about the work it hides.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoldInfo {
    /// Tool calls.
    pub tools: usize,
    /// Of those, the ones that failed.
    pub failed: usize,
    /// Thinking blocks.
    pub thoughts: usize,
    /// How long the turn ran.
    pub duration_ms: Option<u64>,
    /// A run of tool calls in a turn still going says what they did instead: "ran 5 commands".
    pub summary: Option<String>,
}

impl FoldInfo {
    /// The line: "worked for 3m · 12 tools", "thought for 5s".
    pub fn label(&self) -> String {
        if let Some(summary) = &self.summary {
            return summary.clone();
        }
        let how_long = self.duration_ms.map(duration);
        let mut out = match (self.tools, how_long) {
            (0, Some(d)) => format!("thought for {d}"),
            (0, None) => "thought".to_owned(),
            (_, Some(d)) => format!("worked for {d}"),
            (_, None) => "worked".to_owned(),
        };
        if self.tools > 0 {
            out.push_str(&format!(
                " · {} tool{}",
                self.tools,
                if self.tools == 1 { "" } else { "s" }
            ));
        }
        if self.failed > 0 {
            out.push_str(&format!(" · {} failed", self.failed));
        }
        out
    }
}

/// A span of time in the largest two units: `<1s`, `42s`, `3m`, `3m 12s`, `1h 5m`.
pub fn duration(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0 => "<1s".to_owned(),
        1..=59 => format!("{s}s"),
        60..=3599 => match s % 60 {
            0 => format!("{}m", s / 60),
            r => format!("{}m {r}s", s / 60),
        },
        _ => match s / 60 % 60 {
            0 => format!("{}h", s / 3600),
            m => format!("{}h {m}m", s / 3600),
        },
    }
}

/// The `open` key and fold key of a run of tool calls in a turn still going: its first item's
/// `seq` with the top bit set, so opening the run does not open that item.
pub const RUN: u64 = 1 << 63;

/// What a run of tool calls did, by tool, the way Claude Code says it: "ran 3 commands, read 2
/// files".
fn run_summary(names: &[String]) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for name in names {
        let verb = match name.as_str() {
            "Bash" | "shell" | "exec_command" => "ran",
            "Read" => "read",
            "Grep" | "Glob" | "WebSearch" => "searched",
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" | "apply_patch" => "edited",
            "WebFetch" => "fetched",
            _ => name.as_str(),
        };
        match counts.iter_mut().find(|(v, _)| *v == verb) {
            Some((_, n)) => *n += 1,
            None => counts.push((verb, 1)),
        }
    }
    let part = |(verb, n): (&str, usize)| {
        let s = if n == 1 { "" } else { "s" };
        match verb {
            "ran" => format!("ran {n} command{s}"),
            "read" | "edited" => format!("{verb} {n} file{s}"),
            "searched" => format!("searched {n} time{s}"),
            "fetched" => format!("fetched {n} page{s}"),
            name => format!("{n} {name} call{s}"),
        }
    };
    let mut out = counts.into_iter().map(part).collect::<Vec<_>>().join(", ");
    if let Some(first) = out.get(..1) {
        out.replace_range(..1, &first.to_uppercase());
    }
    out
}

/// The rows of the list, and what the fold lines among them say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    /// The rows, top to bottom.
    pub rows: Vec<Row>,
    /// The fold lines' details, by the `seq` of their `TurnEnd`.
    pub folds: HashMap<u64, FoldInfo>,
}

fn is_work(kind: ItemKind) -> bool {
    matches!(
        kind,
        ItemKind::Thinking | ItemKind::ToolCall | ItemKind::ToolResult
    )
}

fn mix(parts: &[u64]) -> u64 {
    let mut h = DefaultHasher::new();
    parts.hash(&mut h);
    h.finish()
}

/// The result item of a tool call: its id is `<call id>:result`.
pub fn result_of<'a>(items: &'a Items, call: &Entry) -> Option<&'a Entry> {
    items
        .by_id(&format!("{}:result", call.item.item_id))
        .filter(|r| r.item.kind == ItemKind::ToolResult)
}

/// Whether a `TurnEnd` is worth a row of its own: a normal end is not (the fold line, or the
/// answer itself, says it).
pub fn is_notable_end(items: &Items, e: &Entry) -> bool {
    !matches!(
        items.parsed(e),
        Parsed::TurnEnd(t) if t.stop == Stop::EndTurn
    )
}

/// What a notable `TurnEnd` says.
pub fn end_text(items: &Items, e: &Entry) -> String {
    match items.parsed(e) {
        Parsed::TurnEnd(t) => match &t.stop {
            Stop::EndTurn => "turn ended".to_owned(),
            Stop::MaxTokens => "stopped: output limit reached".to_owned(),
            Stop::Interrupted => "interrupted".to_owned(),
            Stop::Error(m) => format!("turn failed: {m}"),
            Stop::Other(m) => format!("turn ended: {m}"),
        },
        _ => "turn ended".to_owned(),
    }
}

/// What a tool row says while it is folded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolLine {
    /// The tool's name.
    pub name: String,
    /// What it was asked to do: the command, the path, the pattern.
    pub hint: String,
    /// The first line of its answer; `None` while it has not answered.
    pub result: Option<String>,
    /// The call or its result failed.
    pub failed: bool,
    /// It has not answered yet and the daemon still says the call is running.
    pub running: bool,
    /// It runs as a task the turn waits for: `Req::Background` can move it to the background.
    pub backgroundable: bool,
    /// Its task was moved to the background and has not reported its end (an `Event` naming the
    /// call) yet.
    pub in_background: bool,
    /// The hint is a link: the claude.ai page of an `Artifact` call.
    pub link: Option<String>,
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_owned()
}

/// The folded line of a tool call, with its result when it has one. A call whose body is not at
/// hand (still arriving, or a blob) is read from its preview, which is `<name> <hint>`.
pub fn tool_line(items: &Items, call: &Entry) -> ToolLine {
    let mut push = None;
    let (name, mut hint, task) = match items.parsed(call) {
        Parsed::ToolCall(t) => {
            push = t.push.clone();
            (t.name.clone(), first_line(&t.hint()), t.task.clone())
        }
        _ => {
            let preview = call.item.preview.trim();
            match preview.split_once(char::is_whitespace) {
                Some((name, hint)) => (name.to_owned(), first_line(hint), None),
                None => (preview.to_owned(), String::new(), None),
            }
        }
    };
    // Claude's push to the phone is one readable line: `🔔 push · <what it says>`.
    let is_push = name == PUSH_TOOL;
    if let (true, Parsed::ToolCall(t)) = (is_push, items.parsed(call)) {
        let message = t.input.as_ref().and_then(|i| i["message"].as_str());
        hint = message
            .map(|m| format!("· {}", first_line(m)))
            .unwrap_or(hint);
    }
    let result = result_of(items, call);
    let (answer, answer_failed, page) = match result {
        None => (None, false, None),
        Some(r) => match items.parsed(r) {
            Parsed::ToolResult(t) => (Some(first_line(&t.output)), t.is_error, t.link.clone()),
            _ => (Some(first_line(&r.item.preview)), false, None),
        },
    };
    let failed = answer_failed
        || call.item.status == ItemStatus::Failed
        || result.is_some_and(|r| r.item.status == ItemStatus::Failed);
    let running = result.is_none() && call.item.status == ItemStatus::InProgress;
    // ponytail: a scan of the events per backgrounded row; an index if transcripts get long
    let ended = || {
        items.iter().any(|e| {
            e.item.kind == ItemKind::Event
                && super::agents::task_end(items, e).as_deref() == Some(call.item.item_id.as_str())
        })
    };
    let mut line = ToolLine {
        name,
        hint,
        running,
        backgroundable: running && task.as_deref() == Some("foreground"),
        in_background: task.as_deref() == Some("background") && !ended(),
        result: answer,
        failed,
        link: None,
    };
    // An Artifact call is one readable line: `artifact · <title> ↗`, the title opens the page.
    if let Some(p) = page.filter(|_| !failed) {
        line.name = "artifact".into();
        line.hint = format!("· {} ↗", p.title);
        line.result = match p.version {
            Some(v) if p.updated => Some(format!("updated · v{v}")),
            _ => None,
        };
        line.link = Some(p.url);
    }
    if is_push {
        line.name = "🔔 push".into();
        // femmed sent it itself: its word stands for Claude Code's "Mobile push not sent (Remote
        // Control inactive)."; a call femmed left alone keeps Claude Code's answer
        match push.as_deref() {
            Some(PUSH_SENT) => line.result = Some("sent to your phone".into()),
            Some(why) => line.result = Some(format!("not sent: {why}")),
            None => {}
        }
    }
    line
}

/// The rows for one thread of `items` (see [`Items::view`]). `open` holds the `seq`s the user
/// opened: a thinking row, a tool row, a fold line. `ratings` are the user's words on finished
/// turns, by the item id of their `TurnEnd` ([`super::rating`]): a fold line shows them.
pub fn layout(
    items: &Items,
    view: Option<&str>,
    open: &HashSet<u64>,
    ratings: &HashMap<String, Rating>,
) -> Layout {
    let entries: Vec<&Entry> = items.view(view).collect();
    let n = entries.len();

    // A result whose call is held is part of the call's row.
    let mut merged = vec![false; n];
    let index: HashMap<&str, usize> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.item.item_id.as_str(), i))
        .collect();
    for e in &entries {
        if e.item.kind == ItemKind::ToolCall {
            if let Some(&r) = index.get(format!("{}:result", e.item.item_id).as_str()) {
                if entries[r].item.kind == ItemKind::ToolResult {
                    merged[r] = true;
                }
            }
        }
    }

    // A turn ends at its `TurnEnd` and starts after the previous end or at a `TurnStart`. Its
    // work is folded into a line standing where the first of it was.
    struct Fold {
        /// Its `open` key and fold key: the `seq` of its `TurnEnd`, or [`RUN`] and its first item.
        key: u64,
        work: Vec<usize>,
    }
    let mut folds_at: HashMap<usize, Fold> = HashMap::new();
    let mut hidden = vec![false; n];
    let mut folds: HashMap<u64, FoldInfo> = HashMap::new();
    let mut start = 0;
    for (j, end) in entries.iter().enumerate() {
        match end.item.kind {
            ItemKind::TurnStart => start = j + 1,
            ItemKind::TurnEnd => {
                let work: Vec<usize> = (start..j)
                    .filter(|&i| is_work(entries[i].item.kind) && !merged[i])
                    .collect();
                if let Some(&first) = work.first() {
                    let mut info = FoldInfo::default();
                    for &i in &work {
                        let e = entries[i];
                        match e.item.kind {
                            ItemKind::Thinking => info.thoughts += 1,
                            ItemKind::ToolCall => {
                                info.tools += 1;
                                let result_failed = result_of(items, e).is_some_and(|r| {
                                    matches!(items.parsed(r), Parsed::ToolResult(t) if t.is_error)
                                        || r.item.status == ItemStatus::Failed
                                });
                                info.failed += usize::from(
                                    result_failed || e.item.status == ItemStatus::Failed,
                                );
                            }
                            // A result whose call is older than what is held.
                            _ => {
                                info.tools += 1;
                                info.failed += usize::from(
                                    matches!(items.parsed(e), Parsed::ToolResult(t) if t.is_error),
                                );
                            }
                        }
                        hidden[i] = true;
                    }
                    info.duration_ms = match items.parsed(end) {
                        Parsed::TurnEnd(t) => t.duration_ms,
                        _ => None,
                    }
                    .or_else(|| {
                        u64::try_from(end.item.ts.saturating_sub(entries[first].item.ts)).ok()
                    });
                    folds.insert(end.item.seq, info);
                    folds_at.insert(
                        first,
                        Fold {
                            key: end.item.seq,
                            work,
                        },
                    );
                }
                start = j + 1;
            }
            _ => {}
        }
    }

    // In the turn still going, each run of tool calls folds into a line saying what it did, as
    // Claude Code does; the last call of the run at the end stays a row, so what runs now shows.
    let mut i = start;
    while i < n {
        let is_tool = |k: usize| {
            matches!(
                entries[k].item.kind,
                ItemKind::ToolCall | ItemKind::ToolResult
            ) || merged[k]
        };
        if !is_tool(i) {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < n && is_tool(j) {
            j += 1;
        }
        let mut work: Vec<usize> = (i..j).filter(|&k| !merged[k]).collect();
        if j == n {
            work.pop();
        }
        if let Some(&first) = work.first() {
            let names: Vec<String> = work
                .iter()
                .map(|&k| match entries[k].item.kind {
                    ItemKind::ToolCall => tool_line(items, entries[k]).name,
                    _ => "tool".to_owned(),
                })
                .collect();
            let info = FoldInfo {
                tools: work.len(),
                failed: work
                    .iter()
                    .filter(|&&k| match entries[k].item.kind {
                        ItemKind::ToolCall => tool_line(items, entries[k]).failed,
                        _ => {
                            matches!(items.parsed(entries[k]), Parsed::ToolResult(t) if t.is_error)
                        }
                    })
                    .count(),
                summary: Some(run_summary(&names)),
                ..FoldInfo::default()
            };
            for &k in &work {
                hidden[k] = true;
            }
            let key = RUN | entries[first].item.seq;
            folds.insert(key, info);
            folds_at.insert(first, Fold { key, work });
        }
        i = j;
    }

    let item_row = |i: usize| -> Option<Row> {
        let e = entries[i];
        let seq = e.item.seq;
        let opened = u64::from(open.contains(&seq));
        match e.item.kind {
            ItemKind::TurnStart => None,
            ItemKind::TurnEnd if !is_notable_end(items, e) => None,
            ItemKind::ToolCall => Some(Row {
                key: Key::Tool(seq),
                ver: mix(&[e.ver, result_of(items, e).map_or(0, |r| r.ver), opened]),
            }),
            _ => Some(Row {
                key: Key::Item(seq),
                ver: mix(&[e.ver, opened]),
            }),
        }
    };

    // The latest finished turn's line offers the ratings: which one that is changes its look.
    let latest = super::rating::latest_finished(&folds);
    let rating = |seq: u64| {
        let r = items
            .get(seq)
            .and_then(|e| ratings.get(&e.item.item_id).copied());
        Rating::code(r)
    };

    let mut rows = Vec::with_capacity(n + 1);
    if items.older().is_some() {
        rows.push(Row {
            key: Key::More,
            ver: 0,
        });
    }
    for i in 0..n {
        if let Some(fold) = folds_at.get(&i) {
            let seq = fold.key;
            let opened = open.contains(&seq);
            let info = &folds[&seq];
            rows.push(Row {
                key: Key::Fold(seq),
                ver: mix(&[
                    info.tools as u64,
                    info.failed as u64,
                    info.thoughts as u64,
                    info.duration_ms.unwrap_or(u64::MAX),
                    u64::from(opened),
                    u64::from(latest == Some(seq)),
                    rating(seq),
                ]),
            });
            if opened {
                rows.extend(fold.work.iter().filter_map(|&w| item_row(w)));
            }
        } else if !hidden[i] && !merged[i] {
            rows.extend(item_row(i));
        }
    }
    Layout { rows, folds }
}

#[cfg(test)]
mod tests {
    use super::*;
    use femme_proto::state::{Item, Row as ProtoRow};
    use femme_proto::{Id, Sid};
    use serde_json::json;

    const SID: Sid = Id(3);

    struct Build {
        items: Items,
        seq: u64,
        ts: i64,
    }

    impl Build {
        fn new() -> Self {
            Self {
                items: Items::new(Some(SID)),
                seq: 0,
                ts: 1_000_000,
            }
        }

        fn add(&mut self, kind: ItemKind, status: ItemStatus, id: &str, body: serde_json::Value) {
            self.seq += 1;
            self.ts += 1_000;
            self.items.apply_rows(&[ProtoRow::Item(Item {
                sid: SID,
                item_id: id.into(),
                seq: self.seq,
                rev: self.seq, // a row sent again (same id) wins by its newer rev
                kind,
                status,
                preview: String::new(),
                body: Some(body.to_string()),
                blob_hash: None,
                parent: None,
                ts: self.ts,
            })]);
        }

        fn user(&mut self, id: &str) {
            self.add(
                ItemKind::UserMessage,
                ItemStatus::Completed,
                id,
                json!({"text": "hi"}),
            );
        }

        fn say(&mut self, id: &str) {
            self.add(
                ItemKind::AssistantMessage,
                ItemStatus::Completed,
                id,
                json!({"text": "ok"}),
            );
        }

        fn think(&mut self, id: &str) {
            self.add(
                ItemKind::Thinking,
                ItemStatus::Completed,
                id,
                json!({"text": "hmm"}),
            );
        }

        fn call(&mut self, id: &str) {
            self.add(
                ItemKind::ToolCall,
                ItemStatus::Completed,
                id,
                json!({"name":"Bash","input":{"command":"ls"},"call_id":id}),
            );
        }

        fn result(&mut self, call: &str, is_error: bool) {
            self.add(
                ItemKind::ToolResult,
                ItemStatus::Completed,
                &format!("{call}:result"),
                json!({"call_id":call,"output":"out","is_error":is_error}),
            );
        }

        fn end(&mut self, id: &str, stop: serde_json::Value, ms: Option<u64>) {
            self.add(
                ItemKind::TurnEnd,
                ItemStatus::Completed,
                id,
                json!({"stop": stop, "usage": null, "duration_ms": ms}),
            );
        }
    }

    fn keys(l: &Layout) -> Vec<Key> {
        l.rows.iter().map(|r| r.key).collect()
    }

    fn none() -> HashSet<u64> {
        HashSet::new()
    }

    /// Claude retracts the reply its model's safeguards refused: the daemon deletes the item, and
    /// the turn reads "the user's message, the fallback note, the other model's answer".
    #[test]
    fn a_retracted_item_is_not_laid_out() {
        let mut b = Build::new();
        b.user("u");
        b.say("partial");
        b.add(
            ItemKind::Event,
            ItemStatus::Completed,
            "u-f",
            json!({"text":"fable 5.2 → opus 4.8 · safeguards flagged this message (cyber)","warning":true}),
        );
        b.say("answer");
        assert_eq!(
            layout(&b.items, None, &none(), &HashMap::new()).rows.len(),
            4
        );
        b.items.apply_rows(&[ProtoRow::Tombstone {
            entity: femme_proto::state::Entity::Item,
            id: format!("{SID}/partial"),
            rev: 9,
        }]);
        assert_eq!(
            keys(&layout(&b.items, None, &none(), &HashMap::new())),
            [Key::Item(1), Key::Item(3), Key::Item(4)]
        );
    }

    #[test]
    fn a_result_shares_the_row_of_its_call() {
        let mut b = Build::new();
        b.user("u");
        b.call("t1");
        b.result("t1", false);
        let l = layout(&b.items, None, &none(), &HashMap::new());
        assert_eq!(
            keys(&l),
            [Key::Item(1), Key::Tool(2)],
            "the last call of a turn still going is a row; its result is not a row of its own"
        );
        assert!(l.folds.is_empty());
    }

    #[test]
    fn parallel_calls_pair_by_id_not_by_position() {
        let mut b = Build::new();
        b.call("t1");
        b.call("t2");
        b.result("t2", false);
        b.result("t1", false);
        let l = layout(&b.items, None, &HashSet::from([RUN | 1]), &HashMap::new());
        assert_eq!(keys(&l), [Key::Fold(RUN | 1), Key::Tool(1), Key::Tool(2)]);
    }

    #[test]
    fn a_result_without_its_call_is_a_row_of_its_own() {
        let mut b = Build::new();
        b.result("gone", false);
        assert_eq!(
            keys(&layout(&b.items, None, &none(), &HashMap::new())),
            [Key::Item(1)]
        );
    }

    #[test]
    fn a_finished_turn_folds_its_work_into_one_line_where_the_work_began() {
        let mut b = Build::new();
        b.user("u");
        b.think("th");
        b.call("t1");
        b.result("t1", false);
        b.say("note");
        b.call("t2");
        b.result("t2", true);
        b.say("final");
        b.end("e", json!("EndTurn"), Some(192_000));
        let l = layout(&b.items, None, &none(), &HashMap::new());
        // user, fold (standing for thinking, both tools), then the messages in order; the normal
        // end has no row.
        assert_eq!(
            keys(&l),
            [Key::Item(1), Key::Fold(9), Key::Item(5), Key::Item(8)]
        );
        let info = &l.folds[&9];
        assert_eq!(
            info,
            &FoldInfo {
                tools: 2,
                failed: 1,
                thoughts: 1,
                duration_ms: Some(192_000),
                summary: None
            }
        );
        assert_eq!(info.label(), "worked for 3m 12s · 2 tools · 1 failed");
    }

    #[test]
    fn a_rating_or_a_newer_turn_redraws_the_fold_line() {
        let mut b = Build::new();
        b.user("u");
        b.think("th");
        b.say("final");
        b.end("e", json!("EndTurn"), None);
        let ver = |l: &Layout, key: Key| l.rows.iter().find(|r| r.key == key).unwrap().ver;
        let plain = layout(&b.items, None, &none(), &HashMap::new());
        let rated = HashMap::from([("e".to_owned(), Rating::Good)]);
        let good = layout(&b.items, None, &none(), &rated);
        let bad = layout(
            &b.items,
            None,
            &none(),
            &HashMap::from([("e".to_owned(), Rating::Bad)]),
        );
        assert_ne!(ver(&plain, Key::Fold(4)), ver(&good, Key::Fold(4)));
        assert_ne!(ver(&good, Key::Fold(4)), ver(&bad, Key::Fold(4)));
        // a later turn ends: the first is no longer the latest, its line changes
        b.user("u2");
        b.think("th2");
        b.end("e2", json!("EndTurn"), None);
        let later = layout(&b.items, None, &none(), &rated);
        assert_ne!(ver(&good, Key::Fold(4)), ver(&later, Key::Fold(4)));
    }

    #[test]
    fn opening_a_fold_lists_its_work_under_it() {
        let mut b = Build::new();
        b.user("u");
        b.think("th");
        b.call("t1");
        b.result("t1", false);
        b.say("final");
        b.end("e", json!("EndTurn"), None);
        let closed = layout(&b.items, None, &none(), &HashMap::new());
        let open = layout(&b.items, None, &HashSet::from([6]), &HashMap::new());
        assert_eq!(keys(&closed), [Key::Item(1), Key::Fold(6), Key::Item(5)]);
        assert_eq!(
            keys(&open),
            [
                Key::Item(1),
                Key::Fold(6),
                Key::Item(2),
                Key::Tool(3),
                Key::Item(5)
            ]
        );
        assert_ne!(
            closed.rows[1].ver, open.rows[1].ver,
            "the fold line changed"
        );
        // No duration from the agent: from the items' own times (first work to the end).
        assert_eq!(closed.folds[&6].duration_ms, Some(4_000));
    }

    #[test]
    fn a_turn_in_progress_shows_everything() {
        let mut b = Build::new();
        b.user("u1");
        b.call("t1");
        b.result("t1", false);
        b.say("a1");
        b.end("e1", json!("EndTurn"), Some(5_000));
        b.user("u2");
        b.think("th");
        b.call("t2");
        let l = layout(&b.items, None, &none(), &HashMap::new());
        assert_eq!(
            keys(&l),
            [
                Key::Item(1),
                Key::Fold(5),
                Key::Item(4),
                Key::Item(6),
                Key::Item(7),
                Key::Tool(8)
            ],
            "the first turn folds; the second has no end yet"
        );
        assert_eq!(l.folds.len(), 1);
    }

    #[test]
    fn turns_fold_separately() {
        let mut b = Build::new();
        for t in 0..2 {
            b.user(&format!("u{t}"));
            b.call(&format!("c{t}"));
            b.result(&format!("c{t}"), false);
            b.say(&format!("a{t}"));
            b.end(&format!("e{t}"), json!("EndTurn"), Some(1_000));
        }
        let l = layout(&b.items, None, &none(), &HashMap::new());
        assert_eq!(
            keys(&l),
            [
                Key::Item(1),
                Key::Fold(5),
                Key::Item(4),
                Key::Item(6),
                Key::Fold(10),
                Key::Item(9)
            ]
        );
        assert_eq!(l.folds[&5].tools, 1);
        assert_eq!(l.folds[&10].tools, 1);
    }

    #[test]
    fn a_turn_without_work_has_no_fold() {
        let mut b = Build::new();
        b.user("u");
        b.say("a");
        b.end("e", json!("EndTurn"), Some(2_000));
        let l = layout(&b.items, None, &none(), &HashMap::new());
        assert_eq!(keys(&l), [Key::Item(1), Key::Item(2)]);
        assert!(l.folds.is_empty());
    }

    #[test]
    fn a_turn_that_did_not_end_normally_says_so() {
        let mut b = Build::new();
        b.user("u");
        b.call("t1");
        b.end("e", json!("Interrupted"), Some(2_000));
        b.user("u2");
        b.end("e2", json!({"Error": "boom"}), None);
        let l = layout(&b.items, None, &none(), &HashMap::new());
        assert_eq!(
            keys(&l),
            [
                Key::Item(1),
                Key::Fold(3),
                Key::Item(3),
                Key::Item(4),
                Key::Item(5)
            ]
        );
        let e = b.items.get(3).unwrap();
        assert_eq!(end_text(&b.items, e), "interrupted");
        assert_eq!(
            end_text(&b.items, b.items.get(5).unwrap()),
            "turn failed: boom"
        );
    }

    #[test]
    fn a_turn_start_begins_the_span_of_the_next_end() {
        let mut b = Build::new();
        // An earlier turn that never ended: its work stays on show.
        b.call("old");
        b.add(ItemKind::TurnStart, ItemStatus::Completed, "s", json!({}));
        b.call("t1");
        b.say("a");
        b.end("e", json!("EndTurn"), None);
        let l = layout(&b.items, None, &none(), &HashMap::new());
        assert_eq!(keys(&l), [Key::Tool(1), Key::Fold(5), Key::Item(4)]);
        assert_eq!(l.folds[&5].tools, 1);
    }

    #[test]
    fn older_history_gets_a_header_row() {
        let mut b = Build::new();
        b.say("a");
        let mut items = Items::new(Some(SID));
        items.apply_rows(&[ProtoRow::Item(Item {
            sid: SID,
            item_id: "late".into(),
            seq: 50,
            rev: 1,
            kind: ItemKind::UserMessage,
            status: ItemStatus::Completed,
            preview: "x".into(),
            body: None,
            blob_hash: None,
            parent: None,
            ts: 0,
        })]);
        assert_eq!(
            keys(&layout(&items, None, &none(), &HashMap::new())),
            [Key::More, Key::Item(50)]
        );
        assert_eq!(
            keys(&layout(&b.items, None, &none(), &HashMap::new())),
            [Key::Item(1)]
        );
    }

    #[test]
    fn a_turn_still_going_folds_each_run_of_calls_but_the_one_running() {
        let mut b = Build::new();
        b.user("u");
        b.call("t1");
        b.result("t1", false);
        b.call("t2");
        b.result("t2", true);
        b.say("note");
        b.call("t3");
        b.result("t3", false);
        b.call("t4");
        let l = layout(&b.items, None, &none(), &HashMap::new());
        assert_eq!(
            keys(&l),
            [
                Key::Item(1),
                Key::Fold(RUN | 2),
                Key::Item(6),
                Key::Fold(RUN | 7),
                Key::Tool(9)
            ]
        );
        assert_eq!(l.folds[&(RUN | 2)].label(), "Ran 2 commands");
        assert_eq!(l.folds[&(RUN | 2)].failed, 1);
        assert_eq!(l.folds[&(RUN | 7)].label(), "Ran 1 command");
        assert_eq!(
            run_summary(&["Read".into(), "Bash".into(), "Read".into(), "Grep".into()]),
            "Read 2 files, ran 1 command, searched 1 time"
        );
    }

    #[test]
    fn a_rows_version_moves_only_when_it_changed() {
        let mut b = Build::new();
        b.user("u");
        b.call("t1");
        let before = layout(&b.items, None, &none(), &HashMap::new());
        assert_eq!(
            before,
            layout(&b.items, None, &none(), &HashMap::new()),
            "same input, same rows"
        );
        // The result of the call arrives: its row changed, the others did not.
        b.result("t1", false);
        let after = layout(&b.items, None, &none(), &HashMap::new());
        assert_eq!(keys(&before), keys(&after));
        assert_eq!(before.rows[0], after.rows[0]);
        assert_ne!(before.rows[1].ver, after.rows[1].ver);
        // Opening a row changes its version, and only its.
        let opened = layout(&b.items, None, &HashSet::from([2]), &HashMap::new());
        assert_ne!(after.rows[1].ver, opened.rows[1].ver);
        assert_eq!(after.rows[0], opened.rows[0]);
    }

    #[test]
    fn fold_labels() {
        let info = |tools, failed, thoughts, ms| FoldInfo {
            tools,
            failed,
            thoughts,
            duration_ms: ms,
            summary: None,
        };
        assert_eq!(
            info(12, 0, 3, Some(180_000)).label(),
            "worked for 3m · 12 tools"
        );
        assert_eq!(info(1, 0, 0, Some(8_000)).label(), "worked for 8s · 1 tool");
        assert_eq!(info(0, 0, 2, Some(5_000)).label(), "thought for 5s");
        assert_eq!(info(0, 0, 1, None).label(), "thought");
        assert_eq!(info(3, 0, 0, None).label(), "worked · 3 tools");
    }

    #[test]
    fn durations_read_in_two_units() {
        assert_eq!(duration(0), "<1s");
        assert_eq!(duration(999), "<1s");
        assert_eq!(duration(1_000), "1s");
        assert_eq!(duration(59_999), "59s");
        assert_eq!(duration(60_000), "1m");
        assert_eq!(duration(192_000), "3m 12s");
        assert_eq!(duration(3_600_000), "1h");
        assert_eq!(duration(3_900_000), "1h 5m");
    }

    #[test]
    fn a_folded_tool_line_has_the_name_the_hint_and_the_first_line_of_the_answer() {
        let mut b = Build::new();
        b.call("t1");
        b.add(
            ItemKind::ToolResult,
            ItemStatus::Completed,
            "t1:result",
            json!({"call_id":"t1","output":"\nfirst\nsecond","is_error":false}),
        );
        let call = b.items.get(1).unwrap();
        assert_eq!(
            tool_line(&b.items, call),
            ToolLine {
                name: "Bash".into(),
                hint: "ls".into(),
                result: Some("first".into()),
                failed: false,
                running: false,
                backgroundable: false,
                in_background: false,
                link: None,
            }
        );
    }

    /// A call the agent runs as a foreground task offers the background; once moved it says so
    /// until the task's end event names the call.
    #[test]
    fn a_foreground_task_offers_the_background_and_a_moved_one_says_so_until_its_end() {
        let mut b = Build::new();
        b.add(
            ItemKind::ToolCall,
            ItemStatus::InProgress,
            "t1",
            json!({"name":"Bash","input":{"command":"sleep 45"},"call_id":"t1","task":"foreground"}),
        );
        let line = tool_line(&b.items, b.items.by_id("t1").unwrap());
        assert!(line.running && line.backgroundable && !line.in_background);

        b.add(
            ItemKind::ToolCall,
            ItemStatus::Completed,
            "t1",
            json!({"name":"Bash","input":{"command":"sleep 45"},"call_id":"t1","task":"background"}),
        );
        b.result("t1", false);
        let line = tool_line(&b.items, b.items.by_id("t1").unwrap());
        assert!(!line.running && !line.backgroundable && line.in_background);

        b.add(
            ItemKind::Event,
            ItemStatus::Completed,
            "e1",
            json!({"text":"Sleep: completed","task":{"call":"t1","status":"completed"}}),
        );
        let line = tool_line(&b.items, b.items.by_id("t1").unwrap());
        assert!(!line.in_background);
    }

    #[test]
    fn a_push_call_is_one_line_with_what_femmed_did_with_it() {
        let mut b = Build::new();
        let call = |push: Option<&str>| {
            let mut v = json!({"name":"PushNotification","call_id":"t1",
                "input":{"message":"tests green\nall 12","status":"proactive"}});
            if let Some(p) = push {
                v["push"] = json!(p);
            }
            v
        };
        let read = |b: &Build| {
            let l = tool_line(&b.items, b.items.by_id("t1").unwrap());
            (l.name, l.hint, l.result)
        };
        // femmed sent it: Claude Code's own answer is not the row's
        b.add(
            ItemKind::ToolCall,
            ItemStatus::Completed,
            "t1",
            call(Some("sent")),
        );
        b.add(
            ItemKind::ToolResult,
            ItemStatus::Completed,
            "t1:result",
            json!({"call_id":"t1","is_error":false,
                "output":"Mobile push not sent (Remote Control inactive)."}),
        );
        assert_eq!(
            read(&b),
            (
                "🔔 push".into(),
                "· tests green".into(),
                Some("sent to your phone".into())
            )
        );
        // femmed could not: why
        b.add(
            ItemKind::ToolCall,
            ItemStatus::Completed,
            "t1",
            call(Some("no phone registered")),
        );
        assert_eq!(read(&b).2.as_deref(), Some("not sent: no phone registered"));
        // femmed left it alone (a terminal's own push): Claude Code's answer
        b.add(ItemKind::ToolCall, ItemStatus::Completed, "t1", call(None));
        assert_eq!(
            read(&b).2.as_deref(),
            Some("Mobile push not sent (Remote Control inactive).")
        );
    }

    #[test]
    fn an_artifact_call_is_one_line_with_its_page_as_link() {
        let mut b = Build::new();
        b.add(
            ItemKind::ToolCall,
            ItemStatus::Completed,
            "t1",
            json!({"name":"Artifact","input":{"file_path":"/tmp/x/page.html"},"call_id":"t1"}),
        );
        b.add(
            ItemKind::ToolResult,
            ItemStatus::Completed,
            "t1:result",
            json!({"call_id":"t1","is_error":false,
                "link":{"url":"https://claude.ai/artifact/AbC123","title":"FEMME artifact test","version":1},
                "output":"Published /tmp/x/page.html at https://claude.ai/artifact/AbC123 (Version 1, version id 1-1)"}),
        );
        let line = tool_line(&b.items, b.items.get(1).unwrap());
        assert_eq!(
            (
                line.name.as_str(),
                line.hint.as_str(),
                line.result.as_deref()
            ),
            ("artifact", "· FEMME artifact test ↗", None)
        );
        assert_eq!(
            line.link.as_deref(),
            Some("https://claude.ai/artifact/AbC123")
        );

        // a publish that changed an existing page says so
        b.add(
            ItemKind::ToolCall,
            ItemStatus::Completed,
            "t2",
            json!({"name":"Artifact","input":{"file_path":"/tmp/x/page.html"},"call_id":"t2"}),
        );
        b.add(
            ItemKind::ToolResult,
            ItemStatus::Completed,
            "t2:result",
            json!({"call_id":"t2","is_error":false,
                "link":{"url":"https://claude.ai/artifact/AbC123","title":"FEMME artifact test","version":2,"updated":true},
                "output":"Published …"}),
        );
        let line = tool_line(&b.items, b.items.get(3).unwrap());
        assert_eq!(line.result.as_deref(), Some("updated · v2"));

        // without a link (a list, a failure) the row is the plain tool row
        b.add(
            ItemKind::ToolCall,
            ItemStatus::Completed,
            "t3",
            json!({"name":"Artifact","input":{"action":"list"},"call_id":"t3"}),
        );
        b.result("t3", false);
        let line = tool_line(&b.items, b.items.get(5).unwrap());
        assert_eq!((line.name.as_str(), line.link), ("Artifact", None));
    }

    /// Claude Code's `claude-artifacts` MCP tools: the row comes from the result's link, whatever
    /// the tool is called.
    #[test]
    fn a_claude_artifacts_call_reads_as_an_artifact_row() {
        const PUBLISH: &str = "mcp__claude-artifacts__publish_files";
        let mut b = Build::new();
        b.user("u");
        let publish = |b: &mut Build, id: &str, link: serde_json::Value| {
            b.add(
                ItemKind::ToolCall,
                ItemStatus::Completed,
                id,
                json!({"name":PUBLISH,"input":{"files":[{"path":"/tmp/x/page.html"}]},"call_id":id}),
            );
            b.add(
                ItemKind::ToolResult,
                ItemStatus::Completed,
                &format!("{id}:result"),
                json!({"call_id":id,"is_error":false,"link":link,
                    "output":"{\"seq\":1,\"url\":\"https://claude.ai/artifact/AbC123\"}\nWhen you tell the user, ..."}),
            );
        };
        publish(
            &mut b,
            "t1",
            json!({"url":"https://claude.ai/artifact/AbC123","title":"FEMME artifact test","version":1}),
        );
        b.say("note");
        publish(
            &mut b,
            "t2",
            json!({"url":"https://claude.ai/artifact/AbC123","title":"FEMME artifact test","version":2,"updated":true}),
        );
        let line = tool_line(&b.items, b.items.get(2).unwrap());
        assert_eq!(
            (
                line.name.as_str(),
                line.hint.as_str(),
                line.result.as_deref(),
                line.link.as_deref()
            ),
            (
                "artifact",
                "· FEMME artifact test ↗",
                None,
                Some("https://claude.ai/artifact/AbC123")
            )
        );
        let line = tool_line(&b.items, b.items.get(5).unwrap());
        assert_eq!(
            (line.name.as_str(), line.result.as_deref()),
            ("artifact", Some("updated · v2"))
        );

        // the turn still runs: the line of the run of calls counts it as an artifact call
        b.call("t3");
        let l = layout(&b.items, None, &none(), &HashMap::new());
        assert_eq!(l.folds[&(RUN | 2)].label(), "1 artifact call");
    }

    #[test]
    fn a_call_without_answer_is_running_and_a_failed_result_marks_the_line() {
        let mut b = Build::new();
        b.add(
            ItemKind::ToolCall,
            ItemStatus::InProgress,
            "t1",
            json!({"name":"Read","input":{"file_path":"/a/b.rs"}}),
        );
        let line = tool_line(&b.items, b.items.get(1).unwrap());
        assert_eq!(
            (line.name.as_str(), line.hint.as_str()),
            ("Read", "/a/b.rs")
        );
        assert!(line.running && line.result.is_none() && !line.failed);

        b.call("t2");
        b.result("t2", true);
        let line = tool_line(&b.items, b.items.get(2).unwrap());
        assert!(line.failed && !line.running);
        assert_eq!(line.result.as_deref(), Some("out"));
    }

    #[test]
    fn a_call_whose_body_is_a_blob_is_read_from_its_preview() {
        let mut b = Build::new();
        b.items.apply_rows(&[ProtoRow::Item(Item {
            sid: SID,
            item_id: "big".into(),
            seq: 1,
            rev: 1,
            kind: ItemKind::ToolCall,
            status: ItemStatus::Completed,
            preview: "Write /tmp/x.txt".into(),
            body: None,
            blob_hash: Some([9; 32]),
            ts: 1,
            parent: None,
        })]);
        let line = tool_line(&b.items, b.items.get(1).unwrap());
        assert_eq!(
            (line.name.as_str(), line.hint.as_str()),
            ("Write", "/tmp/x.txt")
        );
    }
}
