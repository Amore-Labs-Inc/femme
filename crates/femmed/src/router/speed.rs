//! `femmed speed`: what the router did with the subagents it saw, and how fast each setting ran.
//!
//! Reads `<state>/router/spawns.jsonl` (see the parent module). A run is three lines there: the
//! `spawn` (the brief's kind and the pick), the `launched` (which agent the call became) and the
//! `done` (what the agent's transcript adds up to). Runs are grouped by kind, by what they ran on
//! and by how that came about (`routed`, `explore`, or why the router left the call alone).
//!
//! Under it, the user's own turns from `<state>/router/turns.jsonl` ([`super::turns`]): by what
//! they ran on, how many, how long, how fast, and how many suggestions were shown and taken.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::io::ErrorKind;

use serde_json::Value;

use super::{Totals, LOG};
use crate::config::Config;

pub(crate) fn print(cfg: &Config, days: u64) -> anyhow::Result<String> {
    let file = cfg.state_path(LOG);
    let log = match std::fs::read_to_string(&file) {
        Ok(log) => log,
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(e) => anyhow::bail!("{}: {e}", file.display()),
    };
    let turns = std::fs::read_to_string(cfg.state_path(super::turns::LOG)).unwrap_or_default();
    let now = super::now_ms();
    Ok(report(&log, now, days) + &own_turns(&turns, now, days))
}

/// The user's own turns of the last `days` days, by what they ran on.
pub(crate) fn own_turns(log: &str, now_ms: u64, days: u64) -> String {
    let since = now_ms.saturating_sub(days * 86_400_000);
    // (model, effort) -> (wall times, output tokens)
    let mut by: BTreeMap<(String, String), (Vec<u64>, u64)> = BTreeMap::new();
    let (mut shown, mut taken) = (0u64, 0u64);
    for row in log
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|row| row["ts"].as_u64().is_some_and(|ts| ts >= since))
    {
        let Some(wall) = row["wall"].as_u64().or(row["ms"].as_u64()) else {
            continue;
        };
        let on = (
            short(row["model"].as_str().unwrap_or("?")).to_owned(),
            row["effort"].as_str().unwrap_or("?").to_owned(),
        );
        let cell = by.entry(on).or_default();
        cell.0.push(wall);
        cell.1 += row["out"].as_u64().unwrap_or(0);
        shown += u64::from(row["hint"]["effort"].is_string());
        taken += u64::from(row["hint"]["took"] == true);
    }
    if by.is_empty() {
        return String::new();
    }
    let mut out = format!(
        "\nyour own turns: {shown} sent with a suggestion on show, {taken} with it taken\n{:<10} {:<8} {:>5} {:>8} {:>6}\n",
        "model", "effort", "turns", "median", "tok/s"
    );
    for ((model, effort), (mut walls, tokens)) in by {
        let ms: u64 = walls.iter().sum();
        let _ = writeln!(
            out,
            "{model:<10} {effort:<8} {:>5} {:>8} {:>6.0}",
            walls.len(),
            clock(median(&mut walls)),
            if ms > 0 {
                tokens as f64 * 1000.0 / ms as f64
            } else {
                0.0
            },
        );
    }
    out
}

fn median(v: &mut [u64]) -> u64 {
    v.sort_unstable();
    v.get(v.len() / 2).copied().unwrap_or(0)
}

/// `1:05` for 65 s, `2:03:00` from an hour on.
fn clock(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn thousands(n: u64) -> String {
    if n >= 10_000 {
        format!("{}k", n / 1000)
    } else if n >= 1000 {
        format!("{:.1}k", n as f64 / 1000.0)
    } else {
        n.to_string()
    }
}

/// `claude-haiku-5-5` as `haiku`: the table is narrow.
fn short(model: &str) -> &str {
    ["haiku", "sonnet", "opus", "fable"]
        .into_iter()
        .find(|name| model.contains(name))
        .unwrap_or(model)
}

#[derive(Default)]
struct Group {
    ms: Vec<u64>,
    out: Vec<u64>,
    edits: u64,
    web: u64,
}

pub(crate) fn report(log: &str, now_ms: u64, days: u64) -> String {
    let since = now_ms.saturating_sub(days * 86_400_000);
    let rows: Vec<Value> = log
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|row| row["ts"].as_u64().is_some_and(|ts| ts >= since))
        .collect();
    let of = |ev: &'static str| rows.iter().filter(move |row| row["ev"] == ev);
    // agent id -> what its transcript added up to, with what it ran on
    let done: HashMap<&str, &Value> = of("done")
        .filter_map(|row| Some((row["agent"].as_str()?, row)))
        .collect();
    // tool use id -> agent id
    let agent_of: HashMap<&str, &str> = of("launched")
        .filter_map(|row| Some((row["id"].as_str()?, row["agent"].as_str()?)))
        .collect();

    let (mut seen, mut asked) = (0u64, Vec::new());
    let mut how_many: BTreeMap<String, u64> = BTreeMap::new();
    let mut groups: BTreeMap<(String, String, String), Group> = BTreeMap::new();
    for spawn in of("spawn") {
        seen += 1;
        asked.extend(spawn["asked_ms"].as_u64());
        let pick = &spawn["pick"];
        let how = match (
            spawn["error"].is_string(),
            spawn["mode"].as_str(),
            pick["why"].as_str(),
        ) {
            (true, _, _) => "error",
            (_, Some("log"), _) => "log only",
            (_, _, Some("routed")) if pick["explore"] == true => "explore",
            (_, _, Some(why)) => why,
            _ => "?",
        };
        *how_many.entry(how.to_owned()).or_default() += 1;
        let Some(run) = spawn["id"]
            .as_str()
            .and_then(|id| agent_of.get(id))
            .and_then(|agent| done.get(agent))
        else {
            continue;
        };
        let Ok(totals) = serde_json::from_value::<Totals>(run["run"].clone()) else {
            continue;
        };
        let on = format!(
            "{} {}",
            short(run["model"].as_str().unwrap_or("?")),
            run["effort"].as_str().unwrap_or("?")
        );
        let kind = spawn["kind"].as_str().unwrap_or("?").to_owned();
        let g = groups.entry((kind, on, how.to_owned())).or_default();
        g.ms.push(totals.ms);
        g.out.push(totals.out);
        g.edits += u64::from(totals.edits > 0);
        g.web += u64::from(totals.web > 0);
    }

    if seen == 0 {
        return format!("no subagent seen by the router in the last {days} days\n");
    }
    let mut out = format!("{seen} subagents in the last {days} days:");
    for (how, n) in &how_many {
        let _ = write!(out, " {n} {how},");
    }
    out.pop();
    let _ = writeln!(
        out,
        "\nthe decision took {} ms (median)\n",
        median(&mut asked)
    );
    let _ = writeln!(
        out,
        "{:<10} {:<14} {:<9} {:>4} {:>8} {:>7} {:>6} {:>6} {:>4}",
        "kind", "ran on", "how", "runs", "median", "tokens", "tok/s", "edited", "web"
    );
    for ((kind, on, how), mut g) in groups {
        let (ms, tokens): (u64, u64) = (g.ms.iter().sum(), g.out.iter().sum());
        let _ = writeln!(
            out,
            "{:<10} {:<14} {:<9} {:>4} {:>8} {:>7} {:>6.0} {:>6} {:>4}",
            kind,
            on,
            how,
            g.ms.len(),
            clock(median(&mut g.ms)),
            thousands(median(&mut g.out)),
            if ms > 0 {
                tokens as f64 * 1000.0 / ms as f64
            } else {
                0.0
            },
            g.edits,
            g.web,
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn runs_are_joined_grouped_and_counted_and_old_ones_left_out() {
        let day = 86_400_000u64;
        let now = 100 * day;
        let spawn = |id: &str, ts: u64, kind: &str, why: &str, explore: bool| {
            json!({"ev": "spawn", "id": id, "ts": ts, "kind": kind, "mode": "on", "asked_ms": 160,
                   "pick": {"why": why, "explore": explore}})
        };
        let launched =
            |id: &str, agent: &str| json!({"ev": "launched", "id": id, "agent": agent, "ts": now});
        let done = |agent: &str, model: &str, effort: &str, ms: u64, out: u64, edits: u64| {
            json!({"ev": "done", "agent": agent, "model": model, "effort": effort, "ts": now,
                   "run": {"ms": ms, "out": out, "calls": 3, "tools": 4, "edits": edits, "web": 0}})
        };
        let log = [
            spawn("t1", now - day, "lookup", "routed", false),
            launched("t1", "a1"),
            done("a1", "claude-haiku-5-5", "medium", 40_000, 4000, 0),
            spawn("t2", now - day, "lookup", "routed", false),
            launched("t2", "a2"),
            done("a2", "claude-haiku-5-5", "medium", 60_000, 6000, 1),
            spawn("t3", now - day, "implement", "routed", true),
            // still running: counted as seen, in no group
            spawn("t4", now - day, "hard", "hard", false),
            json!({"ev": "spawn", "id": "t5", "ts": now - day, "mode": "on", "asked_ms": 1500, "error": "timeout"}),
            // before the window
            spawn("t0", now - 40 * day, "read", "routed", false),
        ]
        .map(|row| row.to_string())
        .join("\n");
        let text = report(&log, now, 30);
        assert!(
            text.starts_with(
                "5 subagents in the last 30 days: 1 error, 1 explore, 1 hard, 2 routed\n"
            ),
            "{text}"
        );
        assert!(text.contains("the decision took 160 ms"), "{text}");
        let row = text.lines().find(|l| l.starts_with("lookup")).unwrap();
        let cells: Vec<&str> = row.split_whitespace().collect();
        // kind, ran on (two words), how, runs, median, tokens, tok/s, edited, web
        assert_eq!(
            cells,
            ["lookup", "haiku", "medium", "routed", "2", "1:00", "6.0k", "100", "1", "0"]
        );
        assert_eq!(
            text.lines()
                .filter(|l| l.contains("medium") || l.contains("high"))
                .count(),
            1
        );
        assert_eq!(
            report("", now, 30),
            "no subagent seen by the router in the last 30 days\n"
        );
    }

    #[test]
    fn the_users_own_turns_are_grouped_by_what_they_ran_on() {
        let day = 86_400_000u64;
        let now = 100 * day;
        let turn = |model: &str, effort: &str, wall: u64, out: u64, hint: Value| {
            json!({"ev": "turn", "ts": now - day, "model": model, "effort": effort,
                   "wall": wall, "out": out, "hint": hint})
            .to_string()
        };
        let log = [
            turn("claude-opus-5-5", "medium", 20_000, 2000, json!({"read": "medium", "effort": "medium", "took": true})),
            turn("claude-opus-5-5", "medium", 40_000, 4000, json!({"read": "low", "effort": "medium"})),
            turn("claude-opus-5-5", "max", 90_000, 9000, json!({"read": "max"})),
            // before the window
            json!({"ev": "turn", "ts": now - 40 * day, "model": "claude-opus-5-5", "effort": "max", "wall": 1, "out": 1}).to_string(),
        ]
        .join("\n");
        let text = own_turns(&log, now, 30);
        assert!(
            text.contains("2 sent with a suggestion on show, 1 with it taken"),
            "{text}"
        );
        let cells = |start: &str| -> Vec<String> {
            let row = text.lines().find(|l| l.starts_with(start)).unwrap();
            row.split_whitespace().map(str::to_owned).collect()
        };
        assert_eq!(
            cells("opus       medium"),
            ["opus", "medium", "2", "0:40", "100"]
        );
        assert_eq!(cells("opus       max"), ["opus", "max", "1", "1:30", "100"]);
        assert_eq!(own_turns("", now, 30), "");
    }

    #[test]
    fn times_and_counts_read_short() {
        assert_eq!(clock(65_000), "1:05");
        assert_eq!(clock(7_380_000), "2:03:00");
        assert_eq!(thousands(950), "950");
        assert_eq!(thousands(52_300), "52k");
        assert_eq!(short("claude-opus-5-5[1m]"), "opus");
        assert_eq!(short("deepseek-v4"), "deepseek-v4");
    }
}
