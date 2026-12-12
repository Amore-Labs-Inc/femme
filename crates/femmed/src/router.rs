//! The router: which model and effort a piece of work runs on.
//!
//! The first piece is a subagent's. Claude Code runs `femmed route spawn` before every `Agent`
//! tool call (a `PreToolUse` hook in the `--settings` the daemon launches it with, see
//! `femme_agents::claude`). The brief goes to a decision model ([`jev`]), which names the kind of
//! work; [`decide`] turns that into a model and an effort, and the hook's answer rewrites the
//! call. `route launched` and `route done` (`PostToolUse`, `SubagentStop`) write down what became
//! of the run. Every line lands in `<state>/router/spawns.jsonl`, which `femmed speed` reads.
//!
//! What it may do is narrow on purpose:
//! - It only lowers. The effort never goes above the chat's own, nor the model above the chat's.
//! - A brief it calls hard, or is not sure about, runs as it would have without the router.
//! - What the parent set itself (a `model` or an `effort` on the call) stays.
//! - No key, an error or a slow answer: nothing is changed. A hook that fails must not stop a
//!   spawn.
//! - One spawn in five (`explore`) runs one effort step lower than the pick and is marked, so the
//!   log can say whether less would also have done.
//!
//! `<state>/router.json` (all optional): `{"spawn": "on" | "log" | "off", "explore": 0.2,
//! "sure": 0.6, "endpoint": "...", "model": "..."}`. `log` asks and writes down but changes
//! nothing.

pub(crate) mod jev;
pub(crate) mod speed;

use std::io::Write as _;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::config::Config;

/// The settings' name in the state dir.
pub(crate) const CONFIG: &str = "router.json";
/// The log's name in the state dir.
pub(crate) const LOG: &str = "router/spawns.jsonl";
/// The most of a brief the decision model reads: it gets worse as the state fills up.
const BRIEF_MAX: usize = 4000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl Effort {
    pub(crate) fn parse(s: &str) -> Option<Effort> {
        serde_json::from_value(Value::String(s.to_owned())).ok()
    }

    fn lower(self) -> Option<Effort> {
        match self {
            Effort::Low => None,
            Effort::Medium => Some(Effort::Low),
            Effort::High => Some(Effort::Medium),
            Effort::Xhigh => Some(Effort::High),
            Effort::Max => Some(Effort::Xhigh),
        }
    }
}

/// The kinds of brief, most demanding first: the decision model leans to the first option, and
/// the lean should be to the careful side.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Hard,
    Implement,
    Review,
    Read,
    Web,
    Lookup,
}

const KINDS: [(Kind, &str); 6] = [
    (Kind::Hard, "Design or architecture, the root cause of a subtle bug, or other work where deep reasoning decides the outcome."),
    (Kind::Implement, "Write or change code or files: build a feature, fix a bug, refactor, write tests."),
    (Kind::Review, "Review, verify or test existing work and report the problems found."),
    (Kind::Read, "Read code or documents and explain, map or summarize how something works. No files are changed."),
    (Kind::Web, "Search the web or fetch pages and report facts or sources."),
    (Kind::Lookup, "Find or list something specific and report it: where a symbol, file, setting or usage is. No judgment beyond finding it."),
];

/// What a kind of brief runs on, before the caps. Nothing for a hard one: it runs as the chat does.
fn table(kind: Kind) -> Option<(&'static str, Effort)> {
    match kind {
        Kind::Hard => None,
        Kind::Implement | Kind::Review => Some(("opus", Effort::High)),
        Kind::Read => Some(("opus", Effort::Medium)),
        Kind::Web => Some(("sonnet", Effort::Medium)),
        Kind::Lookup => Some(("haiku", Effort::Medium)),
    }
}

/// A model's place among Anthropic's, cheapest first; nothing for another maker's.
fn tier(model: &str) -> Option<u8> {
    ["haiku", "sonnet", "opus", "fable"]
        .iter()
        .position(|name| model.contains(name))
        .map(|at| at as u8)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Off,
    Log,
    On,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub spawn: Mode,
    /// The share of routed spawns that run one effort step lower than the pick.
    pub explore: f64,
    /// The least probability of the chosen kind that is acted on.
    pub sure: f64,
    /// From this probability of "hard" on, a brief runs as the chat does.
    pub hard: f64,
    pub timeout_ms: u64,
    pub endpoint: String,
    pub model: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            spawn: Mode::On,
            explore: 0.2,
            sure: 0.6,
            hard: 0.5,
            timeout_ms: 1500,
            endpoint: jev::ENDPOINT.to_owned(),
            model: jev::MODEL.to_owned(),
        }
    }
}

impl Settings {
    /// `<state>/router.json`, or the defaults when it is missing or cannot be read as one.
    pub(crate) fn load(cfg: &Config) -> Settings {
        std::fs::read_to_string(cfg.state_path(CONFIG))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }
}

/// A subagent about to start, as the `PreToolUse` hook tells it.
#[derive(Clone, Debug, PartialEq)]
pub struct Spawn {
    pub id: String,
    pub session: String,
    pub agent_type: String,
    pub description: String,
    pub prompt: String,
    pub parent_model: String,
    pub parent_effort: Option<Effort>,
    /// The parent named a model, an effort, on the call itself.
    pub has_model: bool,
    pub has_effort: bool,
}

impl Spawn {
    /// Nothing unless `hook` is a `PreToolUse` of the `Agent` tool.
    pub(crate) fn parse(hook: &Value) -> Option<Spawn> {
        if hook["hook_event_name"] != "PreToolUse" || hook["tool_name"] != "Agent" {
            return None;
        }
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let input = &hook["tool_input"];
        Some(Spawn {
            id: text(&hook["tool_use_id"]),
            session: text(&hook["session_id"]),
            agent_type: text(&input["subagent_type"]),
            description: text(&input["description"]),
            prompt: text(&input["prompt"]),
            parent_model: text(&hook["model"]),
            parent_effort: hook["effort"]["level"].as_str().and_then(Effort::parse),
            has_model: input["model"].is_string(),
            has_effort: input["effort"].is_string(),
        })
    }

    /// What the decision model reads: the brief, cut and with credentials replaced.
    fn state(&self) -> Value {
        let brief: String = self.prompt.chars().take(BRIEF_MAX).collect();
        json!({
            "title": jev::redact(&self.description),
            "brief": jev::redact(&brief),
            "agent": self.agent_type,
        })
    }
}

/// The questions about a brief. Two, in one request: more questions cost no more time.
fn questions() -> Value {
    let criteria: serde_json::Map<String, Value> = KINDS
        .iter()
        .map(|(kind, what)| (name(kind), Value::String((*what).to_owned())))
        .collect();
    json!({
        "kind": {
            "type": "choice",
            "instructions": "What kind of work does this brief ask a coding sub-agent to do?",
            "criteria": criteria,
        },
        "hard": {
            "type": "noul",
            "instructions": "Doing this brief well needs deep, careful multi-step reasoning, or a mistake in it would be costly.",
        },
    })
}

fn name<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The decision model's reading of a brief.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub kind: Kind,
    /// The probability of `kind`.
    pub p: f64,
    /// The probability that it is hard.
    pub hard: f64,
}

impl Reading {
    pub(crate) fn parse(answers: &Value) -> Option<Reading> {
        let kind = &answers["kind"];
        let chosen = kind["choice"].as_str()?;
        Some(Reading {
            kind: serde_json::from_value(Value::String(chosen.to_owned())).ok()?,
            p: kind["probabilities"][chosen].as_f64()?,
            hard: answers["hard"]["noul"].as_f64()?,
        })
    }
}

/// What the router does with a spawn. `model` and `effort` are what it sets; nothing, and the
/// call stays as it was. `why` says which rule decided.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Decision {
    pub model: Option<&'static str>,
    pub effort: Option<Effort>,
    pub explore: bool,
    pub why: &'static str,
}

impl Decision {
    fn none(why: &'static str) -> Decision {
        Decision {
            model: None,
            effort: None,
            explore: false,
            why,
        }
    }

    fn changes(&self) -> bool {
        self.model.is_some() || self.effort.is_some()
    }
}

/// A number in 0..1 that is the same for the same spawn: which spawns explore can be told again.
fn draw(id: &str) -> f64 {
    let hash = Sha256::digest(id.as_bytes());
    let mut first = [0u8; 8];
    first.copy_from_slice(&hash[..8]);
    u64::from_be_bytes(first) as f64 / u64::MAX as f64
}

pub fn decide(spawn: &Spawn, read: &Reading, s: &Settings) -> Decision {
    // A fork is the chat itself going on: it keeps the chat's model whatever is asked.
    if spawn.agent_type == "fork" {
        return Decision::none("fork");
    }
    if read.kind == Kind::Hard || read.hard >= s.hard {
        return Decision::none("hard");
    }
    if read.p < s.sure {
        return Decision::none("unsure");
    }
    let Some((model, effort)) = table(read.kind) else {
        return Decision::none("hard");
    };
    // Only ever down: never above what the chat itself runs on.
    let mut effort = spawn.parent_effort.map_or(effort, |own| effort.min(own));
    let explore = draw(&spawn.id) < s.explore;
    if explore {
        effort = effort.lower().unwrap_or(effort);
    }
    let lower_or_same = matches!(
        (tier(model), tier(&spawn.parent_model)),
        (Some(pick), Some(own)) if pick <= own
    );
    let d = Decision {
        model: (lower_or_same && !spawn.has_model).then_some(model),
        effort: (!spawn.has_effort).then_some(effort),
        explore: explore && !spawn.has_effort,
        why: "routed",
    };
    if d.changes() {
        d
    } else {
        Decision::none("pinned")
    }
}

/// The hook's answer that rewrites the call: the input as it was, with the picks set. No
/// `permissionDecision`: whether the call may run is not the router's to say.
fn rewrite(hook: &Value, d: &Decision) -> Value {
    let mut input = hook["tool_input"].clone();
    if let Some(model) = d.model {
        input["model"] = json!(model);
    }
    if let Some(effort) = d.effort {
        input["effort"] = json!(effort);
    }
    json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "updatedInput": input}})
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// One line more in the log. A line that cannot be written is lost: the spawn matters more.
fn log(cfg: &Config, mut row: Value) {
    row["ts"] = json!(now_ms());
    let path = cfg.state_path(LOG);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{row}");
    }
}

/// `femmed route <event>` without the process around it: `text` is the hook's JSON, and what is
/// returned is what the hook prints (only `spawn` ever prints, and only when it changes the call).
pub async fn hook(event: &str, cfg: &Config, text: &str) -> Option<String> {
    let s = Settings::load(cfg);
    if s.spawn == Mode::Off {
        return None;
    }
    let hook: Value = serde_json::from_str(text).ok()?;
    match event {
        "spawn" => spawn_hook(cfg, &s, &hook).await,
        "launched" => {
            launched(cfg, &hook);
            None
        }
        "done" => {
            done(cfg, &hook);
            None
        }
        _ => None,
    }
}

async fn spawn_hook(cfg: &Config, s: &Settings, hook: &Value) -> Option<String> {
    let spawn = Spawn::parse(hook)?;
    let key = jev::key(&cfg.home)?;
    let t0 = Instant::now();
    let answers = jev::ask(
        &s.endpoint,
        &s.model,
        &key,
        &spawn.state(),
        questions(),
        Duration::from_millis(s.timeout_ms),
    )
    .await;
    let asked_ms = t0.elapsed().as_millis() as u64;
    let mut row = json!({
        "ev": "spawn",
        "id": spawn.id,
        "session": spawn.session,
        "agent_type": spawn.agent_type,
        "title": jev::redact(&spawn.description),
        "chars": spawn.prompt.chars().count(),
        "parent_model": spawn.parent_model,
        "parent_effort": spawn.parent_effort,
        "mode": s.spawn,
        "asked_ms": asked_ms,
    });
    let read = match answers.as_ref().map(Reading::parse) {
        Ok(Some(read)) => read,
        Ok(None) => {
            row["error"] = json!("an answer that is not a reading");
            log(cfg, row);
            return None;
        }
        Err(e) => {
            row["error"] = json!(e);
            log(cfg, row);
            return None;
        }
    };
    let d = decide(&spawn, &read, s);
    row["kind"] = json!(read.kind);
    row["p"] = json!(read.p);
    row["hard"] = json!(read.hard);
    row["pick"] = json!(d);
    log(cfg, row);
    (s.spawn == Mode::On && d.changes()).then(|| rewrite(hook, &d).to_string())
}

/// `PostToolUse` of `Agent`: which run the spawn became, and, for one that was waited for, its totals.
fn launched(cfg: &Config, hook: &Value) {
    if hook["tool_name"] != "Agent" {
        return;
    }
    let r = &hook["tool_response"];
    log(
        cfg,
        json!({
            "ev": "launched",
            "id": hook["tool_use_id"],
            "agent": r["agentId"],
            "status": r["status"],
            "model": r["resolvedModel"],
            "effort": hook["tool_input"]["effort"],
        }),
    );
}

/// `SubagentStop`: how long the run took and what it did, read from its own transcript.
fn done(cfg: &Config, hook: &Value) {
    let Some(agent) = hook["agent_id"].as_str() else {
        return;
    };
    let totals = hook["agent_transcript_path"]
        .as_str()
        .and_then(|p| std::fs::read_to_string(Path::new(p)).ok())
        .map(|text| Totals::of(&text))
        .unwrap_or_default();
    log(
        cfg,
        json!({
            "ev": "done",
            "agent": agent,
            "agent_type": hook["agent_type"],
            "model": hook["model"],
            "effort": hook["effort"]["level"],
            "run": totals,
        }),
    );
}

/// What a subagent's transcript adds up to.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Totals {
    /// First line to last, in milliseconds.
    pub ms: u64,
    /// Output tokens, thinking included.
    pub out: u64,
    /// Requests to the model.
    pub calls: u64,
    pub tools: u64,
    /// Of the tools, the ones that change files, and the ones that go to the web: what the run
    /// really was, to hold against the kind the brief was read as.
    pub edits: u64,
    pub web: u64,
}

impl Totals {
    pub(crate) fn of(transcript: &str) -> Totals {
        let mut t = Totals::default();
        let (mut first, mut last) = (None, None);
        // One request is several lines (a block each) that repeat its usage: the largest counts.
        let mut out_of: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
        for line in transcript.lines() {
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let at = v["timestamp"]
                .as_str()
                .and_then(|ts| chrono::DateTime::parse_from_rfc3339(ts).ok())
                .map(|ts| ts.timestamp_millis());
            if let Some(at) = at {
                first = first.or(Some(at));
                last = Some(at);
            }
            if v["type"] != "assistant" {
                continue;
            }
            let message = &v["message"];
            if let Some(id) = message["id"].as_str() {
                let out = message["usage"]["output_tokens"].as_u64().unwrap_or(0);
                let seen = out_of.entry(id.to_owned()).or_default();
                *seen = (*seen).max(out);
            }
            for block in message["content"].as_array().into_iter().flatten() {
                if block["type"] != "tool_use" {
                    continue;
                }
                t.tools += 1;
                match block["name"].as_str().unwrap_or_default() {
                    "Edit" | "Write" | "NotebookEdit" => t.edits += 1,
                    "WebSearch" | "WebFetch" => t.web += 1,
                    _ => {}
                }
            }
        }
        t.calls = out_of.len() as u64;
        t.out = out_of.values().sum();
        t.ms = match (first, last) {
            (Some(a), Some(b)) => (b - a).max(0) as u64,
            _ => 0,
        };
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spawn(agent_type: &str, model: &str, effort: Option<Effort>) -> Spawn {
        Spawn {
            id: "toolu_1".into(),
            session: "s".into(),
            agent_type: agent_type.into(),
            description: "d".into(),
            prompt: "p".into(),
            parent_model: model.into(),
            parent_effort: effort,
            has_model: false,
            has_effort: false,
        }
    }

    fn read(kind: Kind, p: f64, hard: f64) -> Reading {
        Reading { kind, p, hard }
    }

    /// No exploring, so a pick is the table's.
    fn steady() -> Settings {
        Settings {
            explore: 0.0,
            ..Settings::default()
        }
    }

    #[test]
    fn a_spawn_is_read_from_the_hook_and_nothing_else_is() {
        let hook = json!({
            "hook_event_name": "PreToolUse", "tool_name": "Agent", "tool_use_id": "toolu_9",
            "session_id": "abc", "model": "claude-fable-5-2", "effort": {"level": "max"},
            "tool_input": {"description": "Find the config", "prompt": "Where is X set?",
                           "subagent_type": "general-purpose", "effort": "low"},
        });
        let s = Spawn::parse(&hook).unwrap();
        assert_eq!(s.id, "toolu_9");
        assert_eq!(s.parent_model, "claude-fable-5-2");
        assert_eq!(s.parent_effort, Some(Effort::Max));
        assert!(s.has_effort && !s.has_model);
        let mut other = hook.clone();
        other["tool_name"] = json!("Bash");
        assert_eq!(Spawn::parse(&other), None);
        other["tool_name"] = json!("Agent");
        other["hook_event_name"] = json!("PostToolUse");
        assert_eq!(Spawn::parse(&other), None);
    }

    #[test]
    fn a_reading_is_the_chosen_kind_with_its_own_probability() {
        let answers = json!({
            "kind": {"type": "choice", "choice": "read", "confidence": 0.5,
                     "probabilities": {"read": 0.81, "lookup": 0.19}},
            "hard": {"type": "noul", "noul": 0.12},
        });
        assert_eq!(Reading::parse(&answers), Some(read(Kind::Read, 0.81, 0.12)));
        assert_eq!(Reading::parse(&json!({"kind": {"choice": "poetry"}})), None);
        assert_eq!(Reading::parse(&json!({})), None);
    }

    #[test]
    fn every_kind_is_offered_to_the_model_under_the_name_it_answers_with() {
        let q = questions();
        let offered = q["kind"]["criteria"].as_object().unwrap();
        assert_eq!(offered.len(), KINDS.len());
        for (kind, _) in KINDS {
            let key = name(&kind);
            assert!(offered.contains_key(&key), "{key}");
            assert_eq!(
                serde_json::from_value::<Kind>(json!(key)).unwrap(),
                kind,
                "the answer reads back as the kind"
            );
        }
    }

    #[test]
    fn a_lookup_from_a_chat_at_max_runs_on_haiku_at_medium() {
        let d = decide(
            &spawn("general-purpose", "claude-fable-5-2", Some(Effort::Max)),
            &read(Kind::Lookup, 0.9, 0.1),
            &steady(),
        );
        assert_eq!(
            (d.model, d.effort, d.why),
            (Some("haiku"), Some(Effort::Medium), "routed")
        );
    }

    #[test]
    fn the_effort_never_goes_above_the_chats_own_nor_the_model() {
        // implement asks for opus at high: a sonnet chat at low keeps both
        let d = decide(
            &spawn("general-purpose", "claude-sonnet-5-5", Some(Effort::Low)),
            &read(Kind::Implement, 0.9, 0.1),
            &steady(),
        );
        assert_eq!((d.model, d.effort), (None, Some(Effort::Low)));
        // and a chat on another maker's model is only given an effort
        let d = decide(
            &spawn(
                "general-purpose",
                "deepseek/deepseek-v4.1-flash-ultrafast",
                Some(Effort::High),
            ),
            &read(Kind::Lookup, 0.9, 0.1),
            &steady(),
        );
        assert_eq!((d.model, d.effort), (None, Some(Effort::Medium)));
    }

    #[test]
    fn hard_unsure_and_forked_spawns_run_as_they_would_have() {
        let own = spawn("general-purpose", "claude-opus-5-5", Some(Effort::Max));
        let s = steady();
        assert_eq!(
            decide(&own, &read(Kind::Hard, 0.9, 0.2), &s),
            Decision::none("hard")
        );
        assert_eq!(
            decide(&own, &read(Kind::Read, 0.9, 0.7), &s),
            Decision::none("hard")
        );
        assert_eq!(
            decide(&own, &read(Kind::Read, 0.4, 0.1), &s),
            Decision::none("unsure")
        );
        let fork = spawn("fork", "claude-opus-5-5", Some(Effort::Max));
        assert_eq!(
            decide(&fork, &read(Kind::Lookup, 0.9, 0.1), &s),
            Decision::none("fork")
        );
    }

    #[test]
    fn what_the_parent_set_on_the_call_stays() {
        let mut own = spawn("general-purpose", "claude-opus-5-5", Some(Effort::Max));
        own.has_model = true;
        let d = decide(&own, &read(Kind::Lookup, 0.9, 0.1), &steady());
        assert_eq!((d.model, d.effort), (None, Some(Effort::Medium)));
        own.has_effort = true;
        assert_eq!(
            decide(&own, &read(Kind::Lookup, 0.9, 0.1), &steady()),
            Decision::none("pinned")
        );
    }

    #[test]
    fn about_one_spawn_in_five_explores_one_step_lower_and_says_so() {
        let s = Settings::default();
        let mut explored = 0;
        for i in 0..1000 {
            let mut own = spawn("general-purpose", "claude-opus-5-5", Some(Effort::Max));
            own.id = format!("toolu_{i}");
            let d = decide(&own, &read(Kind::Implement, 0.9, 0.1), &s);
            let again = decide(&own, &read(Kind::Implement, 0.9, 0.1), &s);
            assert_eq!(d, again, "the same spawn draws the same");
            if d.explore {
                explored += 1;
                assert_eq!(d.effort, Some(Effort::Medium));
            } else {
                assert_eq!(d.effort, Some(Effort::High));
            }
        }
        assert!((150..250).contains(&explored), "{explored}");
    }

    #[test]
    fn the_rewrite_keeps_the_call_and_sets_only_the_picks() {
        let hook =
            json!({"tool_input": {"description": "d", "prompt": "p", "subagent_type": "Explore"}});
        let d = Decision {
            model: Some("haiku"),
            effort: Some(Effort::Medium),
            explore: false,
            why: "routed",
        };
        let out = rewrite(&hook, &d);
        let input = &out["hookSpecificOutput"]["updatedInput"];
        assert_eq!(input["prompt"], "p");
        assert_eq!(input["subagent_type"], "Explore");
        assert_eq!(input["model"], "haiku");
        assert_eq!(input["effort"], "medium");
        assert_eq!(out["hookSpecificOutput"]["hookEventName"], "PreToolUse");
        assert!(out["hookSpecificOutput"]["permissionDecision"].is_null());
    }

    #[test]
    fn a_transcript_adds_up_to_its_time_tokens_and_tools() {
        let line = |ts: &str, id: &str, out: u64, tool: Option<&str>| {
            let content = match tool {
                Some(name) => json!([{"type": "tool_use", "name": name}]),
                None => json!([{"type": "text", "text": "x"}]),
            };
            json!({"type": "assistant", "timestamp": ts,
                   "message": {"id": id, "usage": {"output_tokens": out}, "content": content}})
            .to_string()
        };
        let text = [
            json!({"type": "user", "timestamp": "2026-12-12T10:00:00.000Z"}).to_string(),
            line("2026-12-12T10:00:02.000Z", "m1", 10, Some("Read")),
            // the same request's second block repeats a larger usage
            line("2026-12-12T10:00:03.000Z", "m1", 40, Some("Edit")),
            line("2026-12-12T10:00:09.500Z", "m2", 5, Some("WebFetch")),
            "not json".to_owned(),
        ]
        .join("\n");
        assert_eq!(
            Totals::of(&text),
            Totals {
                ms: 9500,
                out: 45,
                calls: 2,
                tools: 3,
                edits: 1,
                web: 1
            }
        );
        assert_eq!(Totals::of(""), Totals::default());
    }
}
