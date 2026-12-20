//! The `/model` picker: a popup above the input, grouped by engine, that picks a model and then
//! (for one that takes it) its effort. Pure, so the view in `composer.rs` only draws and routes
//! keys; what a pick sends is [`super::slash`]'s, as the rows of the `/` menu had it.

use femme_proto::state::Agent;

/// The engines, each with its `/model` names, in the picker's order.
pub const GROUPS: &[(&str, &[&str])] = &[
    ("Claude", &["opus", "sonnet", "haiku", "fable"]),
    ("Codex", &["astra", "terra", "sol", "luna", "codex"]),
    (
        "Gemini",
        &[
            "neon",
            "carbon",
            "hydrogen",
            "orchestrator-neon",
            "orchestrator",
        ],
    ),
    ("Others", &["deepseek", "qwen", "subq", "inkling"]),
];

/// Where the picker is: the models, or the efforts of the model picked.
#[derive(Debug, Clone, PartialEq)]
pub struct Picker {
    /// The model picked (`opus`), once the efforts are shown.
    pub model: Option<&'static str>,
    /// The lit row of the step on show.
    pub lit: usize,
}

/// What a key did to the picker.
#[derive(Debug, PartialEq)]
pub enum Key {
    /// It moved or stepped: draw again.
    Moved,
    /// A whole `/model` row was picked (`model opus high`, `model antigravity`): send it.
    Pick(String),
    /// Close the picker.
    Close,
    /// Not the picker's key.
    No,
}

/// The `/model` names in order, as the model step lists them.
pub fn models() -> Vec<&'static str> {
    GROUPS
        .iter()
        .flat_map(|(_, names)| names.iter().copied())
        .collect()
}

/// The efforts `name` takes ([`super::slash::levels`]): none for DeepSeek, the orchestrators and
/// the engines.
pub fn efforts(name: &str) -> &'static [&'static str] {
    super::slash::levels(name)
}

/// The `/model` name the chat runs on now, to mark: Claude's by its id, Codex's by its family
/// (`gpt-6.1-terra`), Gemini's by its tier (`gemini-4-neon-high`; agy's default is Neon), the
/// other engines by what they are.
pub fn current(agent: Agent, model: Option<&str>) -> Option<&'static str> {
    let m = model.unwrap_or("").to_lowercase();
    let has = |n: &str| m.contains(n);
    match agent {
        Agent::Claude if has("deepseek") => Some("deepseek"),
        Agent::Claude => GROUPS[0].1.iter().copied().find(|n| has(n)),
        Agent::Codex => GROUPS[1].1[..4]
            .iter()
            .copied()
            .find(|n| has(n))
            .or(Some("codex")),
        Agent::Antigravity if has("orchestrator") && has("neon") => Some("orchestrator-neon"),
        Agent::Antigravity if has("orchestrator") => Some("orchestrator"),
        Agent::Antigravity => GROUPS[2].1[..3]
            .iter()
            .copied()
            .find(|n| has(n))
            .or(Some("neon")),
        Agent::Opencode if has("subq") || has("savant") => Some("subq"),
        Agent::Pi if has("inkling") => Some("inkling"),
        Agent::Pi if has("qwen") => Some("qwen"),
        Agent::Pi if has("deepseek") => Some("deepseek"),
        _ => None,
    }
}

impl Picker {
    /// The picker as `/model` opens it, on the chat's own model.
    pub fn open(on: Option<&str>) -> Self {
        let lit = on
            .and_then(|n| models().iter().position(|m| *m == n))
            .unwrap_or(0);
        Picker { model: None, lit }
    }

    /// How many rows the step on show has.
    pub fn len(&self) -> usize {
        match self.model {
            Some(m) => efforts(m).len(),
            None => models().len(),
        }
    }

    /// Picks row `ix` of the step on show: a model that takes an effort shows its efforts, any
    /// other pick is whole.
    pub fn choose(&mut self, ix: usize) -> Key {
        match self.model {
            Some(m) => match efforts(m).get(ix) {
                Some(e) => Key::Pick(format!("model {m} {e}")),
                None => Key::No,
            },
            None => {
                let Some(&m) = models().get(ix) else {
                    return Key::No;
                };
                if efforts(m).is_empty() {
                    return Key::Pick(format!("model {m}"));
                }
                self.model = Some(m);
                self.lit = efforts(m).iter().position(|e| *e == "high").unwrap_or(0);
                Key::Moved
            }
        }
    }

    /// Back from the efforts to the models, on the model that was picked.
    pub fn back(&mut self) -> bool {
        let Some(m) = self.model.take() else {
            return false;
        };
        self.lit = models().iter().position(|n| *n == m).unwrap_or(0);
        true
    }

    /// A key while the picker is open: arrows move (left goes back), Enter and Tab pick, Esc
    /// closes.
    pub fn key(&mut self, key: &str) -> Key {
        let last = self.len().saturating_sub(1);
        match key {
            "down" => self.lit = (self.lit + 1).min(last),
            "up" => self.lit = self.lit.saturating_sub(1),
            "left" | "backspace" => {
                if !self.back() {
                    return Key::No;
                }
            }
            "enter" | "tab" | "right" => return self.choose(self.lit),
            "escape" => return Key::Close,
            _ => return Key::No,
        }
        Key::Moved
    }
}

/// How a row of the model step reads: `gpt astra`, `subq savant`, `opus 5.5`.
pub fn shown(name: &str) -> String {
    let label = super::slash::label(&format!("model {name}"));
    label.trim_start_matches("model ").to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_claude_model_asks_for_its_effort_and_an_engine_is_picked_at_once() {
        let mut p = Picker::open(None);
        assert_eq!(p.lit, 0);
        assert_eq!(p.key("enter"), Key::Moved, "opus shows its efforts");
        assert_eq!(p.model, Some("opus"));
        assert_eq!(p.len(), 5);
        assert_eq!(p.key("down"), Key::Moved);
        assert_eq!(p.key("enter"), Key::Pick("model opus xhigh".into()));
        assert!(p.back());
        assert_eq!((p.model, p.lit), (None, 0));
        let subq = models().iter().position(|m| *m == "subq").unwrap();
        assert_eq!(p.choose(subq), Key::Pick("model subq".into()));
        assert_eq!(p.key("escape"), Key::Close);
        assert_eq!(p.key("x"), Key::No);
    }

    #[test]
    fn codex_models_offer_ultra_and_the_chats_own_model_is_lit() {
        let mut p = Picker::open(current(Agent::Codex, Some("gpt-6.1-terra")));
        assert_eq!(models()[p.lit], "terra");
        assert_eq!(p.key("enter"), Key::Moved);
        assert_eq!(efforts("terra").last(), Some(&"ultra"));
        for _ in 0..9 {
            p.key("down");
        }
        assert_eq!(p.key("enter"), Key::Pick("model terra ultra".into()));
        assert_eq!(shown("astra"), "gpt astra");
        assert_eq!(shown("subq"), "subq savant");
        assert!(efforts("deepseek").is_empty() && efforts("subq").is_empty());
        assert_eq!(efforts("codex").last(), Some(&"ultra"));
        assert_eq!(efforts("astra").last(), Some(&"persistent"));
        let mut p = Picker::open(Some("astra"));
        assert_eq!(p.key("enter"), Key::Moved);
        assert_eq!(p.choose(6), Key::Pick("model astra persistent".into()));
        assert_eq!(efforts("luna").last(), Some(&"max"), "luna has no ultra");
        assert_eq!(current(Agent::Codex, None), Some("codex"));
        assert_eq!(
            current(Agent::Claude, Some("claude-opus-5-5")),
            Some("opus")
        );
        assert_eq!(current(Agent::Pi, Some("inkling-2-mini")), Some("inkling"));
        assert_eq!(
            current(Agent::Pi, Some("exposure/qwen4-35b-a3b")),
            Some("qwen")
        );
        assert_eq!(shown("qwen"), "qwen4 35b (exposure)");
    }

    #[test]
    fn gemini_has_its_tiers_and_orchestrators() {
        assert_eq!(GROUPS[2].0, "Gemini");
        assert!(!models().contains(&"antigravity"));
        assert_eq!(shown("neon"), "gemini neon");
        assert_eq!(shown("orchestrator-neon"), "orchestrator (neon)");
        assert_eq!(shown("orchestrator"), "orchestrator (carbon)");
        assert_eq!(efforts("neon"), ["low", "medium", "high", "xhigh"]);
        assert_eq!(efforts("hydrogen").last(), Some(&"xhigh"));
        assert_eq!(efforts("carbon"), ["low", "medium", "high"]);
        assert!(efforts("orchestrator").is_empty());
        // a tier asks for its level, lit on high; an orchestrator is picked at once
        let mut p = Picker::open(Some("neon"));
        assert_eq!(p.key("enter"), Key::Moved);
        assert_eq!(efforts("neon")[p.lit], "high");
        assert_eq!(p.key("enter"), Key::Pick("model neon high".into()));
        let mut p = Picker::open(Some("orchestrator-neon"));
        assert_eq!(p.key("enter"), Key::Pick("model orchestrator-neon".into()));
        // the chat's own model, by agy's id
        let on = |m: &str| current(Agent::Antigravity, Some(m));
        assert_eq!(on("gemini-4-neon-high"), Some("neon"));
        assert_eq!(on("gemini-4-carbon-low"), Some("carbon"));
        assert_eq!(on("gemini-4-hydrogen-xhigh"), Some("hydrogen"));
        assert_eq!(
            on("gemini-pro-orchestrator-neon"),
            Some("orchestrator-neon")
        );
        assert_eq!(on("gemini-pro-orchestrator"), Some("orchestrator"));
        assert_eq!(current(Agent::Antigravity, None), Some("neon"));
    }
}
