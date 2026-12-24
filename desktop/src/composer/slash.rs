//! The `/` menu: which of the daemon's commands (`Req::Commands`) to offer while the draft is a
//! command word being typed. Pure, so the view in `composer.rs` only draws and routes keys.

use femme_proto::rpc::{PromptHow, Req};
use femme_proto::state::Agent;

use crate::session;

/// The most rows the menu shows.
pub const MAX: usize = 8;

/// What `/model` offers, as menu rows: the names the daemon's `model_switch` knows.
pub const MODELS: &[&str] = &[
    "model opus",
    "model sonnet",
    "model haiku",
    "model fable",
    "model deepseek",
    "model neon",
    "model carbon",
    "model hydrogen",
    "model orchestrator-neon",
    "model orchestrator",
    "model codex",
    "model astra",
    "model terra",
    "model sol",
    "model luna",
    "model subq",
    "model inkling",
    "model qwen",
];

/// The `/model` names that are another engine, not a model Claude Code switches to: picking one
/// needs a new chat on that engine. Name, what the menu calls it.
const ENGINES: &[(&str, &str)] = &[
    ("antigravity", "antigravity"),
    ("codex", "codex"),
    ("subq", "subq savant"),
    ("inkling", "inkling 2 mini (uncensored)"),
    ("qwen", "qwen4 35b (exposure)"),
];

/// Codex's model families (`gpt-<version>-<family>`): the daemon takes `/model astra high` and
/// picks the newest version Codex lists. In a Codex chat it switches in place, elsewhere it moves
/// the chat to Codex.
const CODEX: &[&str] = &["astra", "terra", "sol", "luna"];

/// Antigravity's Gemini models, as `/model` names them (`agy models`): the three tiers take a
/// level, the orchestrators none. In an Antigravity chat they switch in place, elsewhere they move
/// the chat to Antigravity.
const GEMINI: &[&str] = &[
    "neon",
    "carbon",
    "hydrogen",
    "orchestrator-neon",
    "orchestrator",
];

/// Whether a `/model` row (`model neon high`, `model orchestrator`) is one of Antigravity's
/// Gemini models.
pub fn is_gemini(row: &str) -> bool {
    row.strip_prefix("model ")
        .and_then(|r| r.split(' ').next())
        .is_some_and(|n| GEMINI.contains(&n))
}

/// The id agy knows a Gemini `/model` name and level by (`gemini-4-neon-high`), as the daemon's
/// `models::resolve` maps it: a tier's level is `high` unless said.
fn gemini_id(name: &str, effort: &str) -> String {
    match name {
        "orchestrator-neon" => "gemini-pro-orchestrator-neon".to_owned(),
        "orchestrator" => "gemini-pro-orchestrator".to_owned(),
        tier => {
            let level = if effort.is_empty() { "high" } else { effort };
            format!("gemini-4-{tier}-{level}")
        }
    }
}

/// Whether `/model <name>` is Codex's: a family, or `codex` (Codex's default model).
fn codex_like(name: &str) -> bool {
    name == "codex" || CODEX.contains(&name)
}

/// Whether a `/model` row (`model astra`, `model codex ultra`) is Codex's.
pub fn is_codex(row: &str) -> bool {
    row.strip_prefix("model ")
        .and_then(|r| r.split(' ').next())
        .is_some_and(codex_like)
}

/// Whether `/model <name>` takes no effort after it (DeepSeek, the orchestrators and the other
/// engines).
fn no_effort(name: &str) -> bool {
    name == "deepseek"
        || name.starts_with("orchestrator")
        || ENGINES.iter().any(|(n, _)| *n == name)
}

/// Whether a picked `/model` row (`model opus high`, `model antigravity`) is more than the chat on
/// show can switch to by itself: a Claude chat switches between Claude's models and DeepSeek;
/// another engine, or any model in a non-Claude chat, is another engine's ([`engine_pick`]).
pub fn needs_new_chat(agent: Agent, row: &str) -> bool {
    let Some(name) = row.strip_prefix("model ") else {
        return false;
    };
    let name = name.split(' ').next().unwrap_or("");
    if codex_like(name) {
        return agent != Agent::Codex;
    }
    if GEMINI.contains(&name) {
        return agent != Agent::Antigravity;
    }
    agent != Agent::Claude || ENGINES.iter().any(|(n, _)| *n == name)
}

/// A picked `/model` row that is complete: a model that takes no effort, or a Claude model with its
/// effort.
pub fn is_whole(row: &str) -> bool {
    row.strip_prefix("model ")
        .is_some_and(|n| no_effort(n) || model_and_effort(row).is_some())
}

/// The new chat, in `cwd`, that a picked `/model` row asks for when the chat on show cannot switch
/// ([`needs_new_chat`]); `None` for a name it does not know.
pub fn fresh_chat(row: &str, cwd: &str) -> Option<Req> {
    let rest = row.strip_prefix("model ")?;
    let (name, effort) = rest.split_once(' ').unwrap_or((rest, ""));
    let req = match name {
        "antigravity" => session::new_antigravity(cwd),
        n if GEMINI.contains(&n) => {
            let mut req = session::new_antigravity(cwd);
            if let Req::SessionCreate { model, .. } = &mut req {
                *model = Some(gemini_id(n, effort));
            }
            req
        }
        "codex" => session::new_codex(cwd),
        // the version is the daemon's to pick: the new chat is sent `/model` ([`after_fresh`])
        n if CODEX.contains(&n) => session::new_codex(cwd),
        "subq" => session::new_subq(cwd),
        "inkling" => session::new_inkling(cwd),
        "qwen" => session::new_qwen(cwd),
        "deepseek" => session::new_deepseek(cwd),
        _ => {
            IDS.iter().find(|(n, _)| *n == name)?;
            let mut req = session::new_claude(cwd);
            if let Req::SessionCreate {
                model, effort: e, ..
            } = &mut req
            {
                // the bare family: the daemon starts it on that family's newest model
                *model = Some(name.to_owned());
                *e = (!effort.is_empty()).then(|| effort.to_owned());
            }
            req
        }
    };
    Some(req)
}

/// The prompt a new chat from [`fresh_chat`] is sent first: a Codex model's `/model astra high`,
/// since only the daemon knows which version is newest.
pub fn after_fresh(row: &str) -> Option<String> {
    (is_codex(row) && row != "model codex").then(|| format!("/{row}"))
}

/// What picking a `/model` row of another engine ([`needs_new_chat`]) does.
#[derive(Debug, PartialEq)]
pub enum Pick {
    /// The chat never ran a turn: a new chat on that model takes its place (nothing to bring).
    Fresh(Req),
    /// The chat ran: it moves to that engine with its history, as the same chat. The prompt the
    /// daemon takes for it (`/model codex`, `/model opus high`).
    Move(String),
    /// inkling, picked in a chat on the box: it is served on this laptop only.
    LaptopOnly,
}

/// What the picked `row` does for a chat in `cwd` that `ran` a turn or not, on the laptop's own
/// daemon (`local`) or the box's; `None` for a name nothing knows.
pub fn engine_pick(row: &str, ran: bool, local: bool, cwd: &str) -> Option<Pick> {
    if !ran {
        return fresh_chat(row, cwd).map(Pick::Fresh);
    }
    fresh_chat(row, cwd)?;
    if row == "model inkling" && !local {
        return Some(Pick::LaptopOnly);
    }
    Some(Pick::Move(format!("/{row}")))
}

/// The id each `/model` name stands for when the daemon has not said ([`LATEST`]): the menu names
/// the model in full.
// ponytail: labels only, and only for a daemon too old for `GET /api/models`; bump with new models
const IDS: &[(&str, &str)] = &[
    ("opus", "claude-opus-5-6"),
    ("sonnet", "claude-sonnet-5-6"),
    ("haiku", "claude-haiku-5-5"),
    ("fable", "claude-fable-5-2"),
    ("deepseek", "deepseek/deepseek-v4.1-flash-ultrafast"),
];

/// The daemon's own list (`GET /api/models`): the id it starts each Claude family on, which its
/// nightly model check moves. One for the app: the labels are the same in every pane.
static LATEST: std::sync::RwLock<Vec<(String, String)>> = std::sync::RwLock::new(Vec::new());

/// The families and ids in the daemon's answer to `GET /api/models`
/// (`{"claude":{"opus":"claude-opus-5-6",...}}`); none for anything else.
fn latest_in(body: &str) -> Vec<(String, String)> {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let families = v["claude"].as_object().into_iter().flatten();
    families
        .filter_map(|(family, id)| Some((family.clone(), id.as_str()?.to_owned())))
        .collect()
}

/// Keeps the daemon's answer to `GET /api/models` for [`label`]; whether the labels changed. An
/// answer that names no model changes nothing.
pub fn set_latest(body: &str) -> bool {
    let list = latest_in(body);
    let mut kept = LATEST.write().unwrap_or_else(|e| e.into_inner());
    if list.is_empty() || *kept == list {
        return false;
    }
    *kept = list;
    true
}

/// A menu row as shown: `model opus xhigh` is `model opus 5.6 xhigh`, with the version the daemon
/// starts the family on; any other row as it is.
pub fn label(row: &str) -> String {
    label_with(row, &LATEST.read().unwrap_or_else(|e| e.into_inner()))
}

/// [`label`] with the daemon's list given: a name is looked up there first, in [`IDS`] second.
fn label_with(row: &str, latest: &[(String, String)]) -> String {
    let Some(rest) = row.strip_prefix("model ") else {
        return row.to_owned();
    };
    let (m, effort) = rest.split_once(' ').unwrap_or((rest, ""));
    if CODEX.contains(&m) {
        return format!("model gpt {m} {effort}").trim_end().to_owned();
    }
    match m {
        "orchestrator-neon" => return "model orchestrator (neon)".to_owned(),
        "orchestrator" => return "model orchestrator (carbon)".to_owned(),
        m if GEMINI.contains(&m) => {
            return format!("model gemini {m} {effort}").trim_end().to_owned()
        }
        _ => {}
    }
    if let Some((_, shown)) = ENGINES.iter().find(|(n, _)| *n == m) {
        return format!("model {shown}");
    }
    let said = latest
        .iter()
        .find(|(name, _)| name == m)
        .map(|l| l.1.as_str());
    let built_in = || IDS.iter().find(|(name, _)| *name == m).map(|(_, id)| *id);
    match said.or_else(built_in) {
        Some(id) => format!("model {} {effort}", super::draft::model_name(id))
            .trim_end()
            .to_owned(),
        None => row.to_owned(),
    }
}

/// How hard a Claude model thinks (`/effort`), offered once its model is picked.
pub const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

/// The levels `/model <name>` takes after it: Claude's models Claude Code's, Codex's and Gemini's
/// models each their own (`agy models`: Carbon stops at `high`); none for DeepSeek, the
/// orchestrators and the other engines.
// ponytail: a copy of what `codex debug models` said on 2026-12-17 (`persistent` is 6.3 Astra's,
// the newest, which `/model astra` resolves to); ask the daemon for that list if they drift.
pub fn levels(name: &str) -> &'static [&'static str] {
    const ULTRA: &[&str] = &["low", "medium", "high", "xhigh", "max", "ultra"];
    match name {
        "opus" | "sonnet" | "haiku" | "fable" | "luna" => EFFORTS,
        "astra" => &[
            "low",
            "medium",
            "high",
            "xhigh",
            "max",
            "ultra",
            "persistent",
        ],
        "terra" | "sol" | "codex" => ULTRA,
        "neon" | "hydrogen" => &EFFORTS[..4],
        "carbon" => &EFFORTS[..3],
        _ => &[],
    }
}

/// What a level of `/model <name>` does, in its maker's own words: Claude Code's `/effort`, or
/// what `codex debug models` says. Antigravity says nothing of its levels (`agy models` names
/// them only), so Gemini's have no note.
pub fn effort_note(name: &str, effort: &str) -> &'static str {
    if GEMINI.contains(&name) {
        ""
    } else if codex_like(name) {
        match effort {
            "low" => "Fast responses with lighter reasoning",
            "medium" => "Balances speed and reasoning depth for everyday tasks",
            "high" => "Greater reasoning depth for complex problems",
            "xhigh" => "Extra high reasoning depth for complex problems",
            "max" => "Maximum reasoning depth for the hardest problems",
            "ultra" => "Maximum reasoning with automatic task delegation",
            "persistent" => "Keep working on long-running tasks",
            _ => "",
        }
    } else {
        match effort {
            "low" => "Quick, straightforward implementation with minimal overhead",
            "medium" => "Balanced approach with standard implementation and testing",
            "high" => "Comprehensive implementation with extensive testing and documentation",
            "xhigh" => "Deeper reasoning than high, just below maximum (on supported models)",
            "max" => "Maximum capability with deepest reasoning",
            _ => "",
        }
    }
}

/// A picked `model <name> <effort>` row: the two commands it sends, `/model <name>` then
/// `/effort <effort>`.
pub fn model_and_effort(row: &str) -> Option<(String, String)> {
    let (model, effort) = row.strip_prefix("model ")?.split_once(' ')?;
    Some((format!("/model {model}"), format!("/effort {effort}")))
}

/// What follows the `/` while the user is still typing the command word: the text starts with `/`
/// and holds no whitespace yet. `None` for anything else (a prompt, a command with arguments).
pub fn query(text: &str) -> Option<&str> {
    text.strip_prefix('/')
        .filter(|q| !q.contains(char::is_whitespace))
}

/// The names to offer for `text`, at most [`MAX`]: those that start with the query (case aside)
/// alphabetically, then those that hold it elsewhere. An empty query offers the first names.
pub fn matches(text: &str, names: &[String]) -> Vec<String> {
    if let Some(rest) = text.strip_prefix("/model ") {
        let words: Vec<&str> = rest.split(' ').collect();
        return match words[..] {
            // a name being typed: the models, by what the menu shows too (`gpt`)
            [m] => {
                let m = m.to_lowercase();
                MODELS
                    .iter()
                    .filter(|row| label(row)["model ".len()..].to_lowercase().contains(&m))
                    .map(|row| (*row).to_owned())
                    .collect()
            }
            // a Claude model picked, its effort being typed: the efforts
            [m, e] if MODELS.contains(&format!("model {m}").as_str()) => levels(m)
                .iter()
                .filter(|x| x.starts_with(&e.to_lowercase()))
                .map(|x| format!("model {m} {x}"))
                .collect(),
            _ => Vec::new(),
        };
    }
    let Some(q) = query(text) else {
        return Vec::new();
    };
    let q = q.to_lowercase();
    let mut sorted: Vec<&str> = names.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    sorted.dedup();
    let (mut prefix, mut inside) = (Vec::new(), Vec::new());
    for name in sorted {
        let low = name.to_lowercase();
        if low.starts_with(&q) {
            prefix.push(name);
        } else if low.contains(&q) {
            inside.push(name);
        }
    }
    prefix.extend(inside);
    prefix.truncate(MAX);
    prefix.into_iter().map(str::to_owned).collect()
}

/// Whether `text` is exactly `/` and one of the names: Enter then sends it rather than completing.
/// Not `/model`: Enter on it opens the list of models.
pub fn exact(text: &str, names: &[String]) -> bool {
    text.strip_prefix('/')
        .is_some_and(|q| q != "model" && names.iter().any(|n| n == q))
}

/// The input's text once `name` is picked: the command and a space for its arguments.
pub fn complete(name: &str) -> String {
    format!("/{name} ")
}

/// Whether a `/` command runs at once, mid-turn, instead of waiting for the turn to end: `/btw`
/// forks the conversation beside it and never reaches the agent, so no `how` applies to it.
pub fn runs_now(text: &str) -> bool {
    text.trim_start()
        .strip_prefix("/btw")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}

/// The most characters of a command a notice quotes.
const HEAD: usize = 60;

/// `text` cut to its first line and [`HEAD`] characters, with `…` where anything is left out: how a
/// notice names a command, so that a `/goal` of thousands of characters is never printed whole.
pub fn head(text: &str) -> String {
    let text = text.trim();
    let cut: String = text
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(HEAD)
        .collect();
    if cut.len() < text.len() {
        format!("{cut}…")
    } else {
        cut
    }
}

/// The line under the input once `text` was sent: a `/` command sent to a session that was
/// `working` (read when it went out; the daemon marks a session working for a command's own turn
/// at once) waits for the running turn, and without a line it looks as if nothing happened. `None`
/// when nothing waits: the session was idle, the text is no command, the model's switch is done by
/// the daemon at once, and `/btw` forks the conversation beside the turn instead.
pub fn queued_notice(working: bool, text: &str) -> Option<String> {
    let t = text.trim_start();
    (working && t.starts_with('/') && !t.starts_with("/model ") && !runs_now(t))
        .then(|| format!("{} is queued: it runs when the current turn ends", head(t)))
}

/// How a send reaches a session that is `working`, as the terminal's keys do: Enter joins the
/// running turn at its next tool boundary (`Steer`), ctrl-Enter (`secondary`) stops the turn and
/// sends now (`InterruptThenSend`), and a `/command` waits for the turn to end (`Queue`), since the
/// terminal holds commands back too. An idle session takes every key as a plain send.
// ponytail: the terminal's newer "send now" moves running shell or subagent work to the background
// instead of interrupting it; ctrl-Enter can do the same once FEMME has a background request.
pub fn how_for(working: bool, secondary: bool, text: &str) -> PromptHow {
    match (working, secondary) {
        (false, _) => PromptHow::Queue,
        (true, _) if text.trim_start().starts_with('/') => PromptHow::Queue,
        (true, false) => PromptHow::Steer,
        (true, true) => PromptHow::InterruptThenSend,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn a_model_on_another_engine_needs_a_chat_of_its_own() {
        use femme_proto::state::Agent;
        // Claude switches between its models and DeepSeek itself
        assert!(!needs_new_chat(Agent::Claude, "model opus high"));
        assert!(!needs_new_chat(Agent::Claude, "model deepseek"));
        // another engine, or any model from a non-Claude chat, does not
        assert!(needs_new_chat(Agent::Claude, "model subq"));
        assert!(needs_new_chat(Agent::Pi, "model opus high"));
        // a Claude model is whole once its effort is picked; the engines take none
        assert!(!is_whole("model opus"));
        assert!(is_whole("model opus high"));
        assert!(is_whole("model subq"));
        assert_eq!(label("model subq"), "model subq savant");
        match fresh_chat("model sonnet low", "/home/cem/x").unwrap() {
            Req::SessionCreate {
                agent,
                model,
                effort,
                cwd,
                ..
            } => {
                assert_eq!(agent, Agent::Claude);
                assert_eq!(model.as_deref(), Some("sonnet"));
                assert_eq!(effort.as_deref(), Some("low"));
                assert_eq!(cwd, "/home/cem/x");
            }
            other => panic!("{other:?}"),
        }
        match fresh_chat("model inkling", "/w").unwrap() {
            Req::SessionCreate { agent, cwd, .. } => {
                assert_eq!((agent, cwd.as_str()), (Agent::Pi, "/w"))
            }
            other => panic!("{other:?}"),
        }
        assert!(needs_new_chat(Agent::Claude, "model codex"));
        assert!(is_whole("model codex"));
        match fresh_chat("model codex", "/w").unwrap() {
            Req::SessionCreate { agent, mode, .. } => {
                assert_eq!(
                    (agent, mode),
                    (Agent::Codex, femme_proto::state::Mode::Headless)
                )
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(fresh_chat("model nope", "/w"), None);
    }

    #[test]
    fn gemini_switches_in_antigravity_and_moves_elsewhere() {
        use femme_proto::state::Agent;
        assert!(!needs_new_chat(Agent::Antigravity, "model neon high"));
        assert!(!needs_new_chat(Agent::Antigravity, "model orchestrator"));
        assert!(needs_new_chat(Agent::Claude, "model carbon low"));
        assert!(needs_new_chat(Agent::Codex, "model orchestrator-neon"));
        assert!(is_gemini("model hydrogen xhigh") && !is_gemini("model astra high"));
        // a tier is whole with its level, an orchestrator at once
        assert!(!is_whole("model neon"));
        assert!(is_whole("model neon low"));
        assert!(is_whole("model orchestrator-neon"));
        assert_eq!(label("model neon xhigh"), "model gemini neon xhigh");
        assert_eq!(label("model orchestrator"), "model orchestrator (carbon)");
        assert_eq!(effort_note("carbon", "high"), "");
        let model_of = |row: &str| match fresh_chat(row, "/w") {
            Some(Req::SessionCreate { agent, model, .. }) => (agent, model),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            model_of("model hydrogen low"),
            (Agent::Antigravity, Some("gemini-4-hydrogen-low".into()))
        );
        assert_eq!(
            model_of("model orchestrator-neon"),
            (
                Agent::Antigravity,
                Some("gemini-pro-orchestrator-neon".into())
            )
        );
        assert_eq!(after_fresh("model neon high"), None);
        assert_eq!(
            engine_pick("model carbon medium", true, false, "/w"),
            Some(Pick::Move("/model carbon medium".into()))
        );
        // typed: the tiers' levels are offered
        assert_eq!(
            matches("/model carbon h", &[]),
            vec!["model carbon high".to_owned()]
        );
    }

    #[test]
    fn a_chat_that_ran_moves_to_the_engine_and_one_that_did_not_is_swapped() {
        // never ran: a new chat on it, in the same folder
        assert!(matches!(
            engine_pick("model codex", false, false, "/w"),
            Some(Pick::Fresh(Req::SessionCreate { .. }))
        ));
        // ran: the same chat moves, by the prompt the daemon takes
        assert_eq!(
            engine_pick("model codex", true, false, "/w"),
            Some(Pick::Move("/model codex".into()))
        );
        assert_eq!(
            engine_pick("model opus high", true, false, "/w"),
            Some(Pick::Move("/model opus high".into()))
        );
        assert_eq!(
            engine_pick("model deepseek", true, true, "/w"),
            Some(Pick::Move("/model deepseek".into()))
        );
        // inkling is the laptop's: a chat there moves, one on the box cannot
        assert_eq!(
            engine_pick("model inkling", true, true, "/w"),
            Some(Pick::Move("/model inkling".into()))
        );
        assert_eq!(
            engine_pick("model inkling", true, false, "/w"),
            Some(Pick::LaptopOnly)
        );
        assert_eq!(engine_pick("model nope", true, false, "/w"), None);
        assert_eq!(engine_pick("model nope", false, false, "/w"), None);
    }

    #[test]
    fn codex_models_switch_in_a_codex_chat_and_move_any_other() {
        let n = names(&["model"]);
        assert_eq!(
            matches("/model gpt", &n),
            ["model astra", "model terra", "model sol", "model luna"]
        );
        assert_eq!(matches("/model astr", &n), ["model astra"]);
        assert_eq!(
            matches("/model sol ", &n).last().map(String::as_str),
            Some("model sol ultra")
        );
        assert!(matches("/model opus u", &n).is_empty(), "ultra is Codex's");
        assert_eq!(label("model astra"), "model gpt astra");
        assert_eq!(label("model sol ultra"), "model gpt sol ultra");
        assert!(!is_whole("model terra"), "it asks for its effort");
        assert!(is_whole("model terra high"));
        // a Codex chat switches in place, with one prompt
        assert!(!needs_new_chat(Agent::Codex, "model astra ultra"));
        assert!(is_codex("model astra ultra") && is_codex("model codex high"));
        assert!(!is_codex("model opus high"));
        // any other chat moves to Codex on it, or a new Codex chat is told the model
        assert!(needs_new_chat(Agent::Claude, "model astra ultra"));
        assert!(needs_new_chat(Agent::Pi, "model sol low"));
        assert_eq!(
            engine_pick("model astra ultra", true, false, "/w"),
            Some(Pick::Move("/model astra ultra".into()))
        );
        match engine_pick("model astra ultra", false, false, "/w") {
            Some(Pick::Fresh(Req::SessionCreate { agent, .. })) => assert_eq!(agent, Agent::Codex),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            after_fresh("model astra ultra").as_deref(),
            Some("/model astra ultra")
        );
        assert_eq!(after_fresh("model codex"), None);
    }

    #[test]
    fn each_codex_family_has_its_levels_and_every_level_says_what_it_does() {
        assert_eq!(levels("astra").last(), Some(&"persistent"));
        assert_eq!(levels("terra").last(), Some(&"ultra"));
        assert_eq!(levels("sol").last(), Some(&"ultra"));
        assert_eq!(levels("codex").last(), Some(&"ultra"));
        assert_eq!(levels("luna"), EFFORTS, "luna has no ultra");
        assert!(levels("deepseek").is_empty());
        let n = names(&["model"]);
        assert_eq!(matches("/model astra p", &n), ["model astra persistent"]);
        assert!(matches("/model luna u", &n).is_empty());
        assert_eq!(
            effort_note("astra", "persistent"),
            "Keep working on long-running tasks"
        );
        assert_eq!(
            effort_note("codex", "ultra"),
            "Maximum reasoning with automatic task delegation"
        );
        assert_eq!(
            effort_note("opus", "max"),
            "Maximum capability with deepest reasoning"
        );
        for m in ["opus", "astra", "terra", "sol", "luna", "codex"] {
            for e in levels(m) {
                assert!(!effort_note(m, e).is_empty(), "{m} {e}");
            }
        }
        // codex with a level: in place in a Codex chat, a move elsewhere
        assert!(!needs_new_chat(Agent::Codex, "model codex high"));
        assert!(needs_new_chat(Agent::Claude, "model codex high"));
        assert_eq!(
            after_fresh("model astra persistent").as_deref(),
            Some("/model astra persistent")
        );
        assert_eq!(
            after_fresh("model codex ultra").as_deref(),
            Some("/model codex ultra")
        );
    }

    #[test]
    fn enter_steers_a_working_session_and_commands_wait() {
        use PromptHow::*;
        assert_eq!(how_for(true, false, "also say banana"), Steer);
        assert_eq!(how_for(true, true, "stop, do this"), InterruptThenSend);
        assert_eq!(how_for(true, false, "/compact"), Queue);
        assert_eq!(how_for(true, true, "/compact"), Queue);
        assert_eq!(how_for(false, false, "hi"), Queue);
        assert_eq!(how_for(false, true, "hi"), Queue);
    }

    #[test]
    fn a_notice_quotes_a_command_by_its_head() {
        assert_eq!(head("/effort low"), "/effort low");
        assert_eq!(head("  /goal ship it\nmore\n"), "/goal ship it…");
        let long = format!("/goal {}", "x".repeat(23_000));
        let h = head(&long);
        assert_eq!(h.chars().count(), HEAD + 1);
        assert!(h.starts_with("/goal xxx") && h.ends_with('…'));
        assert_eq!(head(""), "");
    }

    #[test]
    fn only_a_command_sent_mid_turn_is_queued_and_the_line_stays_short() {
        let goal = format!("/goal {}", "x".repeat(23_000));
        // sent to an idle session, a command is no wait: it runs as its own turn
        assert_eq!(queued_notice(false, &goal), None);
        let line = queued_notice(true, &goal).unwrap();
        assert!(line.ends_with("is queued: it runs when the current turn ends"));
        assert!(line.chars().count() < 120, "{}", line.chars().count());
        assert_eq!(
            queued_notice(true, "  /compact").as_deref(),
            Some("/compact is queued: it runs when the current turn ends")
        );
        for no in ["also say banana", "/model opus", "/btw what is 2+2"] {
            assert_eq!(queued_notice(true, no), None, "{no}");
        }
    }

    #[test]
    fn btw_runs_at_once_other_commands_do_not() {
        assert!(runs_now("/btw what is 2+2"));
        assert!(runs_now("  /btw  "));
        assert!(!runs_now("/btwx hi"));
        assert!(!runs_now("/compact"));
        assert!(!runs_now("tell me /btw"));
    }

    #[test]
    fn only_a_command_word_being_typed_is_a_query() {
        assert_eq!(query("/"), Some(""));
        assert_eq!(query("/rev"), Some("rev"));
        assert_eq!(query("/review "), None);
        assert_eq!(query("/review\n"), None);
        assert_eq!(query("hi /rev"), None);
        assert_eq!(query(""), None);
    }

    #[test]
    fn prefix_matches_come_first_then_the_rest() {
        let n = names(&["context", "compact", "btw", "review", "pr-comments", "cost"]);
        assert_eq!(
            matches("/co", &n),
            ["compact", "context", "cost", "pr-comments"]
        );
        assert_eq!(
            matches("/CO", &n),
            ["compact", "context", "cost", "pr-comments"]
        );
        assert_eq!(matches("/view", &n), ["review"]);
        assert!(matches("/zzz", &n).is_empty());
        assert!(matches("/co x", &n).is_empty());
        assert!(matches("co", &n).is_empty());
    }

    #[test]
    fn an_empty_query_offers_the_first_eight_alphabetically() {
        let n = names(&["j", "i", "h", "g", "f", "e", "d", "c", "b", "a", "a"]);
        assert_eq!(matches("/", &n), ["a", "b", "c", "d", "e", "f", "g", "h"]);
        assert!(matches("/", &[]).is_empty());
    }

    #[test]
    fn model_and_a_space_offers_the_models() {
        let n = names(&["model", "review"]);
        assert_eq!(matches("/model ", &n), MODELS);
        assert_eq!(matches("/model son", &n), ["model sonnet"]);
        assert_eq!(
            matches("/model opus ", &n),
            [
                "model opus low",
                "model opus medium",
                "model opus high",
                "model opus xhigh",
                "model opus max"
            ]
        );
        assert_eq!(matches("/model opus x", &n), ["model opus xhigh"]);
        assert!(
            matches("/model deepseek ", &n).is_empty(),
            "no effort off Claude"
        );
        assert!(matches("/model opus high ", &n).is_empty());
        assert_eq!(
            model_and_effort("model opus high"),
            Some(("/model opus".into(), "/effort high".into()))
        );
        assert_eq!(model_and_effort("model opus"), None);
        assert!(!exact("/model", &n), "Enter on /model opens the list");
        assert_eq!(label("model opus"), "model opus 5.6");
        assert_eq!(label("model fable xhigh"), "model fable 5.2 xhigh");
        assert_eq!(
            label("model deepseek"),
            "model deepseek-v4.1-flash-ultrafast"
        );
        assert_eq!(label("compact"), "compact");
    }

    #[test]
    fn a_claude_row_names_the_version_the_daemon_says_else_the_built_in_one() {
        // no answer (an older daemon, or none yet): the built-in table
        assert_eq!(label_with("model opus", &[]), "model opus 5.6");
        assert_eq!(
            label_with("model sonnet high", &[]),
            "model sonnet 5.6 high"
        );
        assert!(latest_in("").is_empty());
        assert!(latest_in(r#"{"error":"no such route"}"#).is_empty());
        // the daemon's list, as it stands after a nightly model check
        let said = latest_in(
            r#"{"claude":{"opus":"claude-opus-5-7","sonnet":"claude-sonnet-5-5","fable":7}}"#,
        );
        assert_eq!(label_with("model opus", &said), "model opus 5.7");
        assert_eq!(
            label_with("model sonnet xhigh", &said),
            "model sonnet 5.5 xhigh"
        );
        // a family it does not name, and a model that is not Claude's
        assert_eq!(label_with("model fable", &said), "model fable 5.2");
        assert_eq!(label_with("model haiku", &said), "model haiku 5.5");
        assert_eq!(label_with("model astra", &said), "model gpt astra");
        assert_eq!(label_with("compact", &said), "compact");
    }

    #[test]
    fn exact_names_a_command_and_nothing_more() {
        let n = names(&["review", "compact"]);
        assert!(exact("/review", &n));
        assert!(!exact("/rev", &n));
        assert!(!exact("/review ", &n));
        assert!(!exact("review", &n));
        assert_eq!(complete("review"), "/review ");
    }
}
