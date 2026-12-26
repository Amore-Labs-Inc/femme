//! The subagents on show: the `Agent` calls of the main thread since the last turn ended, plus
//! the ones an earlier turn left running in the background, one chip each in the strip under
//! the transcript. A chip opens the subagent's own view (its items are the ones whose `parent`
//! is the call's id). Next to them, one chip per background shell or Monitor of the session
//! (Claude Code 2.1.327's list of live background tasks), which stay across turns.
//!
//! A stop of the turn ends none of the background work, so each piece has a `✕` of its own: a
//! shell's or Monitor's chip, and the chip of a background agent that still runs ([`stops`]).

use femme_proto::state::{BgTask, ItemKind, ItemStatus};

use super::body::{Parsed, ToolCall};
use super::items::{Entry, Items};
use super::turns;

/// One subagent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chip {
    /// The `Agent` call's id: the `parent` of the subagent's items.
    pub id: String,
    /// What it was asked to do (the call's `description`), else its kind.
    pub label: String,
    /// Still at work: its call has no result yet, or it runs in the background and the agent
    /// has not said it stopped.
    pub running: bool,
    /// Unix ms of the call.
    pub since: i64,
    /// Claude's task id of a background agent (the `agentId` of its launch result): what
    /// `Req::TaskStop` names. `None` for a foreground agent.
    pub task: Option<String>,
    /// Launched in the background: its result came at once and its items follow on their own.
    background: bool,
    /// Called by a turn that has ended: it goes as soon as it stops.
    earlier: bool,
}

/// Tools that spawn a subagent (Claude Code: `Agent`, called `Task` before 2.0).
fn spawns(name: &str) -> bool {
    matches!(name, "Agent" | "Task")
}

/// What the result of a background `Agent` call says (Claude Code): the agent goes on working.
/// `Some` then, with the agent's task id when the result names one ([`agent_id`]).
fn launched(items: &Items, result: &Entry) -> Option<Option<String>> {
    if result.item.status == ItemStatus::Failed {
        return None;
    }
    match items.parsed(result) {
        Parsed::ToolResult(r) if !r.is_error && r.output.starts_with("Async agent launched") => {
            Some(agent_id(&r.output))
        }
        _ => None,
    }
}

/// The task id in a background agent's launch result, which reads
/// `Async agent launched successfully. agentId: a55886d605955716e (internal ID - …)`: the word
/// after `agentId: `. It is the `task_id` of the agent's `local_agent` entry in the session's
/// background task list.
fn agent_id(output: &str) -> Option<String> {
    let rest = output.split_once("agentId: ")?.1;
    let id: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    (!id.is_empty()).then_some(id)
}

/// The task a chip's `✕` stops, with `tasks` the session's live background tasks: its own, when
/// it runs in the background and Claude lists it as an agent's task. `None` (no `✕`) for a
/// foreground agent, which only a stop of the turn ends, for one that has finished, and for one
/// Claude does not list (it has ended, or its list has not come yet).
pub fn stops(chip: &Chip, tasks: &[BgTask]) -> Option<String> {
    let id = chip.task.as_ref()?;
    (chip.running
        && chip.background
        && tasks
            .iter()
            .any(|t| t.task_type == "local_agent" && t.task_id == *id))
    .then(|| id.clone())
}

/// The call an event line says stopped (`femme_agents::items::TaskEnd`).
pub(super) fn task_end(items: &Items, e: &Entry) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(items.json(e)?).ok()?;
    v["task"]["call"].as_str().map(str::to_owned)
}

/// The subagents on show, oldest first: the `Agent` calls of the current turn, and the
/// background ones of earlier turns until the agent says they stopped (an `Event` naming the
/// call).
pub fn chips(items: &Items) -> Vec<Chip> {
    let mut out: Vec<Chip> = Vec::new();
    for e in items.iter() {
        if let Some(parent) = e.item.parent.as_deref() {
            // Its items keep coming: a background agent at work (or started again).
            if let Some(c) = out.iter_mut().find(|c| c.background && c.id == parent) {
                c.running = true;
            }
            continue;
        }
        match e.item.kind {
            ItemKind::TurnEnd => {
                out.retain(|c| c.running);
                out.iter_mut().for_each(|c| c.earlier = true);
            }
            ItemKind::ToolCall => {
                let line = turns::tool_line(items, e);
                if !spawns(&line.name) {
                    continue;
                }
                let label = match items.parsed(e) {
                    Parsed::ToolCall(ToolCall {
                        input: Some(input), ..
                    }) => input["description"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| input["subagent_type"].as_str())
                        .unwrap_or("agent")
                        .to_owned(),
                    // A long prompt makes the body a blob: the preview is `Agent <description>`.
                    _ => Some(line.hint.as_str())
                        .filter(|h| !h.is_empty())
                        .unwrap_or("agent")
                        .to_owned(),
                };
                out.push(Chip {
                    id: e.item.item_id.clone(),
                    label,
                    running: line.running
                        || (line.result.is_none() && e.item.status != ItemStatus::Failed),
                    since: e.item.ts,
                    task: None,
                    background: false,
                    earlier: false,
                });
            }
            ItemKind::ToolResult => {
                let Some(call) = e.item.item_id.strip_suffix(":result") else {
                    continue;
                };
                if let Some(c) = out.iter_mut().find(|c| c.id == call) {
                    let launch = launched(items, e);
                    c.background = launch.is_some();
                    c.running = c.background;
                    c.task = launch.flatten();
                }
            }
            ItemKind::Event => {
                if let Some(call) = task_end(items, e) {
                    if let Some(i) = out.iter().position(|c| c.id == call) {
                        if out[i].earlier {
                            out.remove(i);
                        } else {
                            out[i].running = false;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// One background shell or Monitor on the strip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskChip {
    /// Claude's task id: what `Req::TaskOutput` and `Req::TaskStop` name.
    pub id: String,
    /// `⟳ <description>` for a shell, `◷ <description>` for a Monitor, cut to [`TASK_LABEL`].
    pub label: String,
    /// The whole description, for the tooltip.
    pub tip: String,
    /// Unix ms when the daemon first saw the task.
    pub since: i64,
}

/// How many characters of a task's description its chip shows.
const TASK_LABEL: usize = 40;

/// The chips of the session's background tasks, in Claude's order. A `local_agent` task has
/// none: it is a subagent, which [`chips`] already shows (with the `✕` that stops it,
/// [`stops`]).
pub fn task_chips(tasks: &[BgTask]) -> Vec<TaskChip> {
    tasks
        .iter()
        .filter(|t| t.task_type != "local_agent")
        .map(|t| {
            let mark = if t.task_type.starts_with("monitor") {
                '◷'
            } else {
                '⟳'
            };
            let text = t
                .description
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let text = if text.is_empty() {
                t.task_type.clone()
            } else {
                text
            };
            let label = if text.chars().count() > TASK_LABEL {
                let cut: String = text.chars().take(TASK_LABEL).collect();
                format!("{mark} {}…", cut.trim_end())
            } else {
                format!("{mark} {text}")
            };
            TaskChip {
                id: t.task_id.clone(),
                label,
                tip: t.description.clone(),
                since: t.since,
            }
        })
        .collect()
}

/// The last `n` lines of a task's output, for the panel under the strip.
pub fn last_lines(output: &str, n: usize) -> Vec<String> {
    let lines: Vec<&str> = output.trim_end().lines().collect();
    lines[lines.len().saturating_sub(n)..]
        .iter()
        .map(|l| (*l).to_owned())
        .collect()
}

/// `1m 12s` since `since` at `now` (both unix ms).
pub fn elapsed(since: i64, now: i64) -> String {
    let s = ((now - since) / 1000).max(0);
    if s < 60 {
        format!("{s}s")
    } else {
        format!("{}m {:02}s", s / 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use femme_proto::state::{Item, Row};
    use femme_proto::Id;

    fn bg(id: &str, task_type: &str, description: &str) -> BgTask {
        BgTask {
            task_id: id.into(),
            task_type: task_type.into(),
            description: description.into(),
            since: 0,
        }
    }

    /// A background shell gets a chip of its own; an agent's task does not (its subagent chip
    /// covers it); no tasks, no chips.
    #[test]
    fn a_background_shell_or_monitor_gets_a_chip_and_an_agent_does_not() {
        let shell = bg(
            "bzt5ke571",
            "local_bash",
            "Save a room snapshot now and every 3 minutes until 21:20",
        );
        let chips = task_chips(std::slice::from_ref(&shell));
        assert_eq!(chips.len(), 1);
        assert_eq!(chips[0].id, "bzt5ke571");
        assert!(
            chips[0].label.starts_with("⟳ Save a room snapshot"),
            "{}",
            chips[0].label
        );
        assert!(chips[0].label.ends_with('…') && chips[0].label.chars().count() <= 43);
        assert_eq!(chips[0].tip, shell.description);

        let monitor = task_chips(&[bg("m1", "monitor_mcp", "errors in\nthe log")]);
        assert_eq!(monitor[0].label, "◷ errors in the log");

        assert!(task_chips(&[bg("a1", "local_agent", "Explore the repo")]).is_empty());
        assert!(task_chips(&[]).is_empty());
        // an agent's task among others: only the others
        let mixed = task_chips(&[bg("a1", "local_agent", "x"), shell]);
        assert_eq!(mixed.len(), 1);
    }

    #[test]
    fn the_output_panel_shows_the_last_lines() {
        assert_eq!(
            last_lines("tick 1\ntick 2\ntick 3\n", 2),
            ["tick 2", "tick 3"]
        );
        assert_eq!(last_lines("tick 1", 12), ["tick 1"]);
        assert!(last_lines("", 12).is_empty());
    }

    fn item(seq: u64, kind: ItemKind, id: &str, preview: &str, body: Option<&str>) -> Row {
        child(seq, kind, id, preview, body, None)
    }

    fn child(
        seq: u64,
        kind: ItemKind,
        id: &str,
        preview: &str,
        body: Option<&str>,
        parent: Option<&str>,
    ) -> Row {
        Row::Item(Item {
            sid: Id(1),
            item_id: id.into(),
            seq,
            rev: 1,
            kind,
            status: ItemStatus::Completed,
            preview: preview.into(),
            body: body.map(Into::into),
            blob_hash: None,
            ts: seq as i64 * 1000,
            parent: parent.map(Into::into),
        })
    }

    fn call(seq: u64, id: &str, desc: &str) -> Row {
        item(
            seq,
            ItemKind::ToolCall,
            id,
            &format!("Agent {desc}"),
            Some(&format!(
                r#"{{"name":"Agent","input":{{"description":"{desc}","prompt":"…"}},"call_id":"{id}"}}"#
            )),
        )
    }

    fn result(seq: u64, id: &str, output: &str) -> Row {
        item(
            seq,
            ItemKind::ToolResult,
            &format!("{id}:result"),
            output,
            Some(&format!(
                r#"{{"call_id":"{id}","output":"{output}","is_error":false}}"#
            )),
        )
    }

    fn ended(seq: u64, call: &str) -> Row {
        item(
            seq,
            ItemKind::Event,
            &format!("n{seq}"),
            "done: completed",
            Some(&format!(
                r#"{{"text":"done: completed","task":{{"call":"{call}","status":"completed"}}}}"#
            )),
        )
    }

    fn on(c: &[Chip]) -> Vec<(&str, bool)> {
        c.iter().map(|c| (c.id.as_str(), c.running)).collect()
    }

    #[test]
    fn the_turns_agent_calls_are_chips_until_the_turn_ends() {
        use ItemKind::*;
        let mut it = Items::new(Some(Id(1)));
        it.apply_rows(&[
            call(1, "t1", "old"),
            result(2, "t1", "done"),
            item(3, TurnEnd, "e1", "", Some(r#"{"stop":"done"}"#)),
            item(4, UserMessage, "u2", "go", Some(r#"{"text":"go"}"#)),
            call(5, "t2", "bench the strip"),
            result(6, "t2", "done"),
            // A big prompt: no body at hand, read from the preview.
            item(7, ToolCall, "t3", "Agent review the diff", None),
            item(
                8,
                ToolCall,
                "t4",
                "Bash ls",
                Some(r#"{"name":"Bash","input":{},"call_id":"t4"}"#),
            ),
        ]);
        let c = chips(&it);
        assert_eq!(
            c.iter()
                .map(|c| (c.id.as_str(), c.label.as_str(), c.running))
                .collect::<Vec<_>>(),
            vec![
                ("t2", "bench the strip", false),
                ("t3", "review the diff", true)
            ]
        );
        assert_eq!(c[0].since, 5000);
        assert_eq!(elapsed(5000, 77_500), "1m 12s");
        assert_eq!(elapsed(5000, 9000), "4s");
    }

    #[test]
    fn a_background_agent_stays_on_show_until_the_agent_says_it_stopped() {
        use ItemKind::*;
        let mut it = Items::new(Some(Id(1)));
        it.apply_rows(&[
            call(1, "b1", "bench in the background"),
            result(2, "b1", "Async agent launched successfully"),
            call(3, "f1", "in the foreground"),
            child(4, UserMessage, "f1u", "…", None, Some("f1")),
            result(5, "f1", "done"),
            item(6, TurnEnd, "e1", "", Some(r#"{"stop":"done"}"#)),
            // the next turn: the background agent is still at work
            item(7, UserMessage, "u2", "go", Some(r#"{"text":"go"}"#)),
            child(8, ToolCall, "b1c", "Bash ls", None, Some("b1")),
        ]);
        assert_eq!(on(&chips(&it)), vec![("b1", true)]);
        // it stops: the chip goes at once, its turn being over
        it.apply_rows(&[ended(9, "b1")]);
        assert!(chips(&it).is_empty());
        // one launched and stopped in the same turn shows as done until the turn ends
        it.apply_rows(&[
            call(10, "b2", "again"),
            result(11, "b2", "Async agent launched successfully"),
            ended(12, "b2"),
        ]);
        assert_eq!(on(&chips(&it)), vec![("b2", false)]);
        it.apply_rows(&[item(13, TurnEnd, "e2", "", Some(r#"{"stop":"done"}"#))]);
        assert!(chips(&it).is_empty());
    }

    /// What Claude Code answers a background `Agent` call with.
    const LAUNCH: &str = "Async agent launched successfully. The agent is working in the \
        background. agentId: a55886d605955716e (internal ID - do not mention to user)";

    #[test]
    fn the_launch_result_names_the_agents_task() {
        assert_eq!(agent_id(LAUNCH).as_deref(), Some("a55886d605955716e"));
        assert_eq!(
            agent_id("agentId: fix-43_b\nmore").as_deref(),
            Some("fix-43_b")
        );
        assert_eq!(agent_id("Async agent launched successfully"), None);
        assert_eq!(agent_id("agentId: (none)"), None);
    }

    #[test]
    fn a_running_background_agents_chip_stops_its_own_task() {
        let mut it = Items::new(Some(Id(1)));
        it.apply_rows(&[
            call(1, "b1", "bench in the background"),
            result(2, "b1", LAUNCH),
            call(3, "b2", "a second one"),
            result(4, "b2", "Async agent launched successfully. agentId: a-2"),
        ]);
        let c = chips(&it);
        assert_eq!(c[0].task.as_deref(), Some("a55886d605955716e"));
        let tasks = [
            bg("sh1", "local_bash", "sleep"),
            bg(
                "a55886d605955716e",
                "local_agent",
                "bench in the background",
            ),
            bg("a-2", "local_agent", "a second one"),
        ];
        // each chip names its own task, not the other's
        assert_eq!(stops(&c[0], &tasks).as_deref(), Some("a55886d605955716e"));
        assert_eq!(stops(&c[1], &tasks).as_deref(), Some("a-2"));
    }

    #[test]
    fn a_foreground_agents_chip_has_no_stop() {
        let mut it = Items::new(Some(Id(1)));
        it.apply_rows(&[call(1, "f1", "in the foreground")]);
        let c = chips(&it);
        assert!(c[0].running);
        assert_eq!(c[0].task, None);
        let tasks = [bg("f1", "local_agent", "in the foreground")];
        assert_eq!(stops(&c[0], &tasks), None);
        // nor once it has answered, even if its answer happens to name an agent
        it.apply_rows(&[result(2, "f1", "done. agentId: f1")]);
        assert_eq!(stops(&chips(&it)[0], &tasks), None);
    }

    #[test]
    fn a_background_agent_claude_does_not_list_has_no_stop() {
        let mut it = Items::new(Some(Id(1)));
        it.apply_rows(&[call(1, "b1", "bench"), result(2, "b1", LAUNCH)]);
        let c = chips(&it);
        assert!(c[0].running);
        assert_eq!(stops(&c[0], &[]), None);
        assert_eq!(stops(&c[0], &[bg("other", "local_agent", "x")]), None);
        // a shell with the same id is not the agent's task
        assert_eq!(
            stops(&c[0], &[bg("a55886d605955716e", "local_bash", "x")]),
            None
        );
        // a launch result that names no agent: nothing to stop it by
        it.apply_rows(&[
            call(3, "b2", "old claude"),
            result(4, "b2", "Async agent launched successfully"),
        ]);
        let c = chips(&it);
        assert!(c[1].running && c[1].task.is_none());
        assert_eq!(stops(&c[1], &[bg("b2", "local_agent", "x")]), None);
    }

    #[test]
    fn a_finished_background_agents_chip_has_no_stop() {
        let mut it = Items::new(Some(Id(1)));
        it.apply_rows(&[
            call(1, "b1", "bench"),
            result(2, "b1", LAUNCH),
            ended(3, "b1"),
        ]);
        let c = chips(&it);
        assert!(!c[0].running);
        // even while Claude's list still has it
        let tasks = [bg("a55886d605955716e", "local_agent", "bench")];
        assert_eq!(stops(&c[0], &tasks), None);
    }
}
