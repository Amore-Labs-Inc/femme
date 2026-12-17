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
gemini 4 neon, carbon, hydrogen (Antigravity); deepseek, inkling (pi); codex";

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
    let effort = match effort.map(str::trim).filter(|e| !e.is_empty()) {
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
    } else if has("inkling") {
        // the local model, where one is served (the laptop): pi's `inkling` provider
        (
            Agent::Pi,
            Some("inkling/inkling-2-mini-sq-10".to_owned()),
            None,
        )
    } else if has("opus") {
        claude("claude-opus-5-5")
    } else if has("fable") {
        claude("claude-fable-5-2")
    } else if has("sonnet") {
        claude("claude-sonnet-5-5")
    } else if has("haiku") {
        claude("claude-haiku-5-5")
    } else if has("claude") {
        claude("claude-opus-5-5")
    } else if has("codex") || has("gpt") || has("openai") {
        (Agent::Codex, None, effort.map(str::to_owned))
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
    fn an_unknown_name_says_what_is_known() {
        let e = resolve("gemma 4 neonish", None);
        assert!(e.is_err());
        let e = resolve("llama 9", None).unwrap_err();
        assert!(e.contains("llama 9") && e.contains("subq savant"), "{e}");
    }
}
