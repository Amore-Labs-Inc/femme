//! The models a chat can be spawned on by the name a person says: "opus 5.5 max", "subq savant",
//! "gemini 4 neon", "deepseek". `femmed spawn` resolves each name here to the harness that runs
//! it, the model id that harness knows, and the effort, so the agent that spawns chats does not
//! have to know which CLI serves which maker.
//!
//! Everything has a default: a name with no effort runs at the harness's own, and the effort can
//! be the name's last word or given apart (`resolve("opus", Some("max"))`).

use femme_proto::state::Agent;

/// What a spoken model name comes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    /// The harness that runs it.
    pub agent: Agent,
    /// The model as that harness names it; `None` is the harness's default.
    pub model: Option<String>,
    /// Reasoning effort, where the harness takes one apart from the model (`None`: its default).
    pub effort: Option<String>,
    /// How the chat is titled in the sidebar until it titles itself: the name as asked.
    pub label: String,
}

/// The efforts a name may end in, weakest first. `highest` and `ultra` are said for `max`.
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// The names `resolve` knows, for the error that says so.
pub const KNOWN: &str = "opus, fable, sonnet, haiku (Claude Code); subq savant (opencode); \
gemini 4 neon, carbon, hydrogen, orchestrator (neon) (Antigravity); deepseek, inkling (pi); qwen (Qwen Code on Exposure Inference); codex, astra, terra, sol, luna \
(Codex, with a version: \"astra 6.3\")";

/// Each Claude family's model when `claude-models.json` has none; keep in step with
/// `server/claude-models.sh`.
const BUILT_IN: [(&str, &str); 4] = [
    ("opus", "claude-opus-5-6"),
    ("sonnet", "claude-sonnet-5-6"),
    ("haiku", "claude-haiku-5-5"),
    ("fable", "claude-fable-5-2"),
];

/// The newest model of each Claude family, as `state`'s `claude-models.json` names it (written
/// by the nightly `server/claude-models.sh`); the built-in id for a family the file does not
/// name, names wrongly (another family's id), or when there is no readable file.
pub(crate) fn claude_models(state: &std::path::Path) -> [(&'static str, String); 4] {
    let found = std::fs::read_to_string(state.join("claude-models.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .unwrap_or_default();
    BUILT_IN.map(|(family, built_in)| {
        let id = found[family]
            .as_str()
            .filter(|id| id.starts_with(&format!("claude-{family}-")));
        (family, id.unwrap_or(built_in).to_owned())
    })
}

/// `GET /api/models`, the list the apps label their model menus from:
/// `{"claude":{"opus":"claude-opus-5-6",...}}`.
pub(crate) fn claude_models_json(state: &std::path::Path) -> serde_json::Value {
    let claude: serde_json::Map<_, _> = claude_models(state)
        .into_iter()
        .map(|(family, id)| (family.to_owned(), id.into()))
        .collect();
    serde_json::json!({ "claude": claude })
}

/// The newest model of a Claude family (`opus`, `sonnet`, `haiku`, `fable`) as `state` has it
/// ([`claude_models`]); Opus's for a family nobody knows.
pub(crate) fn claude_latest_in(state: &std::path::Path, family: &str) -> String {
    let models = claude_models(state);
    let pick = |f: &str| models.iter().find(|m| m.0 == f).map(|m| m.1.clone());
    pick(family).or_else(|| pick("opus")).unwrap_or_default()
}

/// [`claude_latest_in`] the state directory of the environment (`FEMME_STATE`, else
/// `~/.local/state/femme`), for a caller with no `Config` at hand.
pub(crate) fn claude_latest(family: &str) -> String {
    // (tests stay on the built-in ids, whatever this machine's state says)
    let state = match std::env::var("FEMME_STATE") {
        _ if cfg!(test) => std::path::PathBuf::new(),
        Ok(s) if !s.is_empty() => std::path::PathBuf::from(s),
        _ => std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default())
            .join(".local/state/femme"),
    };
    claude_latest_in(&state, family)
}

/// Codex's model families: `gpt-<version>-<family>`.
const CODEX_FAMILIES: [&str; 5] = ["astra", "terra", "sol", "luna", "reserve"];

/// The models Codex last listed (`~/.codex/models_cache.json`): each slug with its levels.
/// Asked of `codex debug models` first (0.04 s): the cache file is rewritten by whichever Codex
/// ran last, and an older one lists fewer models.
fn codex_cache() -> Vec<(String, Vec<String>)> {
    if let Ok(out) = std::process::Command::new("codex")
        .args(["debug", "models"])
        .output()
    {
        let listed = codex_models(&String::from_utf8_lossy(&out.stdout));
        if !listed.is_empty() {
            return listed;
        }
    }
    let home = std::env::var("CODEX_HOME")
        .unwrap_or_else(|_| format!("{}/.codex", std::env::var("HOME").unwrap_or_default()));
    std::fs::read_to_string(format!("{home}/models_cache.json"))
        .map(|t| codex_models(&t))
        .unwrap_or_default()
}

/// The slugs and levels in a `models_cache.json`.
fn codex_models(text: &str) -> Vec<(String, Vec<String>)> {
    let v: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    v["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let levels = m["supported_reasoning_levels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| l["effort"].as_str().map(str::to_owned))
                .collect();
            Some((m["slug"].as_str()?.to_owned(), levels))
        })
        .collect()
}

/// The newest `gpt-<version>-<family>` in `models` (highest version).
fn codex_newest(family: &str, models: &[(String, Vec<String>)]) -> Option<String> {
    let version = |slug: &str| -> Option<Vec<u32>> {
        let v = slug
            .strip_prefix("gpt-")?
            .strip_suffix(&format!("-{family}"))?;
        v.split('.').map(|n| n.parse().ok()).collect()
    };
    models
        .iter()
        .filter_map(|(slug, _)| Some((version(slug)?, slug)))
        .max()
        .map(|(_, slug)| slug.clone())
}

/// The Codex model and effort for the words said: a family with its version (`astra 6.3`,
/// `gpt-6-astra`), else the family's newest Codex knows, else Codex's default. `special` is a
/// level above the common five: `ultra` (said "ultra", "highest" or "maximum"; `max` on a model
/// without it), or `persistent` (6.3 Astra's: it keeps working until the task is done).
fn codex(
    words: &[&str],
    effort: Option<&'static str>,
    special: Option<&str>,
    models: &[(String, Vec<String>)],
) -> Result<(Option<String>, Option<String>), String> {
    let model = match CODEX_FAMILIES.iter().find(|f| words.contains(f)) {
        None => None,
        Some(family) => {
            let version = words.iter().find(|w| {
                w.split('.')
                    .all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            });
            Some(match version {
                Some(v) => format!("gpt-{v}-{family}"),
                None => codex_newest(family, models)
                    .ok_or_else(|| format!("{family}: say its version (\"{family} 6.1\")"))?,
            })
        }
    };
    // an unlisted model (a version Codex has not said) is taken to have the level
    let has = |level: &str| {
        model
            .as_ref()
            .and_then(|m| models.iter().find(|(s, _)| s == m))
            .is_none_or(|(_, levels)| levels.iter().any(|l| l == level))
    };
    let effort = match special {
        Some("persistent") if has("persistent") => Some("persistent".to_owned()),
        Some("persistent") => {
            return Err(format!(
                "persistent: {} has no persistent level (6.3 Astra has)",
                model.as_deref().unwrap_or("Codex's default model")
            ))
        }
        Some(_) => Some(if has("ultra") { "ultra" } else { "max" }.to_owned()),
        None => effort.map(str::to_owned),
    };
    Ok((model, effort))
}

fn effort_word(w: &str) -> Option<&'static str> {
    match w {
        "highest" | "ultra" | "maximum" => Some("max"),
        "med" => Some("medium"),
        w => EFFORTS.iter().copied().find(|e| *e == w),
    }
}

/// The spec of `name` ("Claude Code Opus 5.5 max", "subQ savant", "deepseek highest reasoning"),
/// with `effort` when it is given apart from the name (it wins over one in the name). `Err` says
/// which names are known.
pub fn resolve(name: &str, effort: Option<&str>) -> Result<Spec, String> {
    let lower = name.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !(c.is_alphanumeric() || c == '.'))
        .filter(|w| !w.is_empty())
        .collect();
    let has = |w: &str| words.contains(&w);
    let said = words.iter().rev().find_map(|w| effort_word(w));
    let given = effort.map(|e| e.trim().to_lowercase());
    // Codex's own top levels, given apart, are read in its branch
    let codex_level = |e: &str| e == "persistent";
    let effort = match effort
        .map(str::trim)
        .filter(|e| !e.is_empty() && !codex_level(&e.to_lowercase()))
    {
        Some(e) => Some(
            effort_word(&e.to_lowercase())
                .ok_or_else(|| format!("{e}: not an effort (low, medium, high, xhigh, max)"))?,
        ),
        None => said,
    };
    let claude = |model: &str| {
        (
            Agent::Claude,
            Some(model.to_owned()),
            effort.map(str::to_owned),
        )
    };
    let (agent, model, effort) = if has("subq") || has("savant") || has("subquadratic") {
        (
            Agent::Opencode,
            Some("subq/subq-savant-1.4".to_owned()),
            effort.map(str::to_owned),
        )
    } else if has("orchestrator") {
        // Antigravity's orchestrators take no effort: Carbon's unless Neon's is said
        let model = if has("neon") {
            "gemini-pro-orchestrator-neon"
        } else {
            "gemini-pro-orchestrator"
        };
        (Agent::Antigravity, Some(model.to_owned()), None)
    } else if let Some(tier) = ["neon", "carbon", "hydrogen"].into_iter().find(|t| has(t)) {
        // Antigravity has the effort in the model's id, and no `max` (carbon stops at `high`).
        let top = if tier == "carbon" { "high" } else { "xhigh" };
        let level = match effort.unwrap_or("high") {
            "max" | "xhigh" => top,
            e => e,
        };
        (
            Agent::Antigravity,
            Some(format!("gemini-4-{tier}-{level}")),
            None,
        )
    } else if has("gemini") || has("antigravity") {
        // a bare "gemini" is Neon, the middle of the family
        return resolve(&format!("{name} neon"), effort).map(|s| Spec {
            label: name.trim().to_owned(),
            ..s
        });
    } else if has("deepseek") || has("pi") {
        // The gateway's DeepSeek has no thinking levels: it runs as it is, whatever was asked.
        // (`pi` alone is the harness by its name: a Claude chat's `/model deepseek` stays in
        // Claude Code, `/model pi` moves it.)
        (
            Agent::Pi,
            Some("opengateway/deepseek/deepseek-v4.1-flash-ultrafast".to_owned()),
            None,
        )
    } else if has("qwen") || has("exposure") {
        // Exposure's own Qwen4 35B in Qwen Code (`exposure-qwen --acp`, from exposureai.org's
        // install-qwen.sh), on its one model; its servers start on demand (~1 min cold).
        (Agent::Qwen, None, None)
    } else if has("inkling") {
        // the local model, where one is served (the laptop): pi's `inkling` provider
        (
            Agent::Pi,
            Some("inkling/inkling-2-mini-sq-10".to_owned()),
            None,
        )
    } else if let Some(fam) = ["opus", "fable", "sonnet", "haiku", "claude"]
        .into_iter()
        .find(|f| has(f))
    {
        let fam = if fam == "claude" { "opus" } else { fam };
        // a version said ("opus 5.5") is that model; none is the family's newest
        let said = words.iter().find(|w| {
            w.split_once('.')
                .is_some_and(|(a, b)| a.parse::<u8>().is_ok() && b.parse::<u8>().is_ok())
        });
        claude(&match said {
            Some(v) => format!("claude-{fam}-{}", v.replace('.', "-")),
            None => claude_latest(fam),
        })
    } else if has("codex") || has("gpt") || has("openai") || CODEX_FAMILIES.iter().any(|f| has(f)) {
        let said = |w: &str| has(w) || given.as_deref() == Some(w);
        let special = if said("persistent") {
            Some("persistent")
        } else if ["ultra", "highest", "maximum"].iter().any(|w| said(w)) {
            Some("ultra")
        } else {
            None
        };
        let (model, effort) = codex(&words, effort, special, &codex_cache())?;
        (Agent::Codex, model, effort)
    } else {
        return Err(format!("{name}: not a model I can start. Known: {KNOWN}"));
    };
    Ok(Spec {
        agent,
        model,
        effort,
        label: name.trim().to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(name: &str) -> (Agent, Option<String>, Option<String>) {
        let s = resolve(name, None).unwrap();
        (s.agent, s.model, s.effort)
    }

    #[test]
    fn a_bare_family_is_its_newest_model_and_a_version_said_is_that_one() {
        assert_eq!(of("opus").1.as_deref(), Some("claude-opus-5-6"));
        assert_eq!(of("sonnet high").1.as_deref(), Some("claude-sonnet-5-6"));
        assert_eq!(of("opus 5.5").1.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(claude_latest("nobody"), "claude-opus-5-6");
    }

    #[test]
    fn the_list_is_what_the_state_directory_says_else_built_in() {
        let tmp = tempfile::tempdir().unwrap();
        let list = || claude_models(tmp.path()).map(|(_, id)| id);
        let built_in = [
            "claude-opus-5-6",
            "claude-sonnet-5-6",
            "claude-haiku-5-5",
            "claude-fable-5-2",
        ];
        // no file
        assert_eq!(list(), built_in);
        let write = |text: &str| std::fs::write(tmp.path().join("claude-models.json"), text);
        // a broken one
        write("{\"opus\":").unwrap();
        assert_eq!(list(), built_in);
        // what it says; a family it names by another family's id, or not at all, is built in
        write(
            r#"{"opus":"claude-opus-5-7","sonnet":"claude-opus-5-7","fable":"claude-fable-6-0"}"#,
        )
        .unwrap();
        assert_eq!(
            list(),
            [
                "claude-opus-5-7",
                "claude-sonnet-5-6",
                "claude-haiku-5-5",
                "claude-fable-6-0"
            ]
        );
        assert_eq!(
            claude_models_json(tmp.path()),
            serde_json::json!({"claude": {
                "opus": "claude-opus-5-7",
                "sonnet": "claude-sonnet-5-6",
                "haiku": "claude-haiku-5-5",
                "fable": "claude-fable-6-0",
            }})
        );
    }

    #[test]
    fn the_four_the_user_asked_for() {
        assert_eq!(
            of("subQ savant"),
            (Agent::Opencode, Some("subq/subq-savant-1.4".into()), None)
        );
        assert_eq!(
            of("gemini 4 neon"),
            (Agent::Antigravity, Some("gemini-4-neon-high".into()), None)
        );
        assert_eq!(
            of("claude code opus 5.5 max"),
            (
                Agent::Claude,
                Some("claude-opus-5-5".into()),
                Some("max".into())
            )
        );
        assert_eq!(
            of("deepseek highest reasoning"),
            (
                Agent::Pi,
                Some("opengateway/deepseek/deepseek-v4.1-flash-ultrafast".into()),
                None
            )
        );
    }

    #[test]
    fn the_engines_the_model_menu_names() {
        assert_eq!(of("codex"), (Agent::Codex, None, None));
        assert_eq!(of("qwen"), (Agent::Qwen, None, None));
        assert_eq!(
            of("inkling"),
            (Agent::Pi, Some("inkling/inkling-2-mini-sq-10".into()), None)
        );
        assert_eq!(of("pi"), of("deepseek"));
        assert_eq!(of("antigravity").0, Agent::Antigravity);
        assert_eq!(of("subq").0, Agent::Opencode);
    }

    #[test]
    fn effort_has_a_default_and_can_be_given_apart() {
        // none said: the harness's own
        assert_eq!(of("opus").2, None);
        assert_eq!(of("Fable 5.2 xhigh").2.as_deref(), Some("xhigh"));
        // given apart, it wins over the name's
        let s = resolve("opus low", Some("max")).unwrap();
        assert_eq!(s.effort.as_deref(), Some("max"));
        assert!(resolve("opus", Some("enormous")).is_err());
        // Antigravity carries it in the model id and tops out below `max`
        assert_eq!(
            of("gemini neon max").1.as_deref(),
            Some("gemini-4-neon-xhigh")
        );
        assert_eq!(
            of("gemini 4 carbon max").1.as_deref(),
            Some("gemini-4-carbon-high")
        );
        assert_eq!(of("gemini low").1.as_deref(), Some("gemini-4-neon-low"));
        // the version's digits are not an effort, and the label is the name as asked
        assert_eq!(resolve(" Opus 5.5 ", None).unwrap().label, "Opus 5.5");
    }

    #[test]
    fn every_model_agy_lists() {
        for tier in ["neon", "hydrogen"] {
            for level in ["low", "medium", "high", "xhigh"] {
                assert_eq!(
                    of(&format!("{tier} {level}")),
                    (
                        Agent::Antigravity,
                        Some(format!("gemini-4-{tier}-{level}")),
                        None
                    )
                );
            }
        }
        assert_eq!(
            of("carbon medium").1.as_deref(),
            Some("gemini-4-carbon-medium")
        );
        assert_eq!(
            of("gemini 4 hydrogen").1.as_deref(),
            Some("gemini-4-hydrogen-high")
        );
        // the orchestrators: no effort, Carbon's by default
        let orch = |name: &str| (Agent::Antigravity, Some(name.to_owned()), None);
        assert_eq!(of("orchestrator"), orch("gemini-pro-orchestrator"));
        assert_eq!(of("orchestrator carbon"), orch("gemini-pro-orchestrator"));
        assert_eq!(
            of("orchestrator-neon"),
            orch("gemini-pro-orchestrator-neon")
        );
        assert_eq!(
            of("Orchestrator (Neon) high"),
            orch("gemini-pro-orchestrator-neon")
        );
        assert_eq!(
            resolve("orchestrator", Some("max"))
                .unwrap()
                .model
                .as_deref(),
            Some("gemini-pro-orchestrator")
        );
    }

    #[test]
    fn a_gemini_pick_switches_an_antigravity_chat_in_place() {
        use crate::headless::{model_ask, ModelAsk};
        let same = |m: &str| Some(ModelAsk::Same(m.to_owned()));
        assert_eq!(
            model_ask(Agent::Antigravity, "/model neon high"),
            same("gemini-4-neon-high")
        );
        assert_eq!(
            model_ask(Agent::Antigravity, "/model orchestrator-neon"),
            same("gemini-pro-orchestrator-neon")
        );
        // elsewhere it moves the chat to Antigravity
        assert!(matches!(
            model_ask(Agent::Claude, "/model carbon low"),
            Some(ModelAsk::Move(s)) if s.model.as_deref() == Some("gemini-4-carbon-low")
        ));
    }

    #[test]
    fn codex_models_by_family_and_version() {
        let cache = codex_models(
            r#"{"models": [
                {"slug": "gpt-6-astra", "supported_reasoning_levels": [{"effort": "max"}, {"effort": "ultra"}]},
                {"slug": "gpt-6.3-astra", "supported_reasoning_levels": [{"effort": "ultra"}, {"effort": "persistent"}]},
                {"slug": "gpt-6.1-terra", "supported_reasoning_levels": []},
                {"slug": "gpt-5.6-luna", "supported_reasoning_levels": [{"effort": "max"}]},
                {"slug": "gpt-6-luna", "supported_reasoning_levels": [{"effort": "max"}]},
                {"slug": "codex-auto-review"}
            ]}"#,
        );
        let c = |name: &str, top: bool| {
            let lower = name.to_lowercase();
            let words: Vec<&str> = lower
                .split(|c: char| !(c.is_alphanumeric() || c == '.'))
                .filter(|w| !w.is_empty())
                .collect();
            codex(&words, None, top.then_some("ultra"), &cache)
        };
        assert_eq!(
            c("codex astra 6.3", true).unwrap(),
            (Some("gpt-6.3-astra".into()), Some("ultra".into()))
        );
        assert_eq!(
            c("gpt-6-astra", false).unwrap(),
            (Some("gpt-6-astra".into()), None)
        );
        assert_eq!(
            c("astra 6", true).unwrap(),
            (Some("gpt-6-astra".into()), Some("ultra".into()))
        );
        // the newest, by version, and `max` where the model has no `ultra`
        assert_eq!(
            c("luna", true).unwrap(),
            (Some("gpt-6-luna".into()), Some("max".into()))
        );
        assert!(
            c("sol", false).is_err(),
            "a family Codex does not list needs its version"
        );
        assert_eq!(c("codex", false).unwrap(), (None, None));
        // 6.3 Astra's persistent level, and only where the model has it
        let p = |name: &str| {
            let words: Vec<&str> = name.split(' ').collect();
            codex(&words, None, Some("persistent"), &cache)
        };
        assert_eq!(
            p("astra").unwrap(),
            (Some("gpt-6.3-astra".into()), Some("persistent".into()))
        );
        assert!(p("astra 6").is_err());
        // through `resolve`: the engine, and "ultra" kept for Codex
        let s = resolve("codex astra 6.3 ultra", None).unwrap();
        assert_eq!(
            (s.agent, s.model.as_deref(), s.effort.as_deref()),
            (Agent::Codex, Some("gpt-6.3-astra"), Some("ultra"))
        );
        assert_eq!(
            resolve("codex", Some("ultra")).unwrap().effort.as_deref(),
            Some("ultra")
        );
    }

    #[test]
    fn an_unknown_name_says_what_is_known() {
        let e = resolve("gemma 4 neonish", None);
        assert!(e.is_err());
        let e = resolve("llama 9", None).unwrap_err();
        assert!(e.contains("llama 9") && e.contains("subq savant"), "{e}");
    }
}
