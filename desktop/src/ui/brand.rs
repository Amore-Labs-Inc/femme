//! Whose model a chat runs on, as the sidebar shows it: a small ruled tile in the maker's colour
//! with the maker's mark (`assets/brands/`), or a letter where there is no mark.
//!
//! The brand comes from the session's model first and its agent second: one harness runs several
//! makers' models (pi runs DeepSeek and Inkling, Claude Code runs DeepSeek through a gateway), and
//! a `/model` switch mid-chat changes the model on the session row, so the tile follows it.

use std::sync::{Arc, OnceLock};

use femme_proto::state::Agent;
use gpui::{
    div, img, linear_color_stop, linear_gradient, px, rgb, Background, Div, FontWeight, Image,
    ImageFormat, ParentElement as _, Styled as _,
};

use super::ruled;
use crate::theme::FONT_MONO;

/// The maker of a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Brand {
    /// Anthropic's Claude.
    Claude,
    /// DeepSeek, whichever harness or gateway runs it.
    DeepSeek,
    /// OpenAI: Codex and the GPT models.
    OpenAi,
    /// Google's Gemini: what Antigravity runs.
    Gemini,
    /// Thinking Machines Lab's Inkling: the model the laptop serves itself.
    Inkling,
    /// Subquadratic's SubQ models (`subq-savant-1.4`).
    SubQ,
    /// xAI's Grok.
    Xai,
    /// MiniMax (`MiniMax-M4`).
    MiniMax,
    /// Moonshot AI's Kimi.
    Kimi,
    /// Z.ai (Zhipu): the GLM models.
    Zai,
    /// Alibaba's Qwen.
    Qwen,
    /// Amazon (`ergo-1.0`, Nova).
    Amazon,
    /// Sionic AI.
    Sionic,
    /// Exposure Inference: Qwen Code chats (`exposure-qwen`), whatever model it names.
    Exposure,
    /// A terminal: no model.
    Shell,
    /// A model of a maker this table does not know.
    Other,
}

impl Brand {
    /// Every brand, in the order the style sheet shows them.
    pub const ALL: [Brand; 16] = [
        Brand::Claude,
        Brand::DeepSeek,
        Brand::OpenAi,
        Brand::Gemini,
        Brand::Inkling,
        Brand::SubQ,
        Brand::Xai,
        Brand::MiniMax,
        Brand::Kimi,
        Brand::Zai,
        Brand::Qwen,
        Brand::Amazon,
        Brand::Sionic,
        Brand::Exposure,
        Brand::Shell,
        Brand::Other,
    ];

    /// The brand of a session: read from the model's name (`claude-opus-5-5`, `Fable 5.1`,
    /// `opengateway/deepseek/deepseek-v4.1-flash-ultrafast`, `gpt-5.2-codex`, `gemini-3-pro`,
    /// `inkling/inkling-2-mini-sq-10`), else what the agent runs when it has not named one yet.
    ///
    /// A maker before the model (`opengateway/sionic-ai/qwen3-tts-1.7b` is Sionic's) decides
    /// first; then words in the name. Short words (`glm`, `grok`, `ergo`) must start a word of
    /// the name, so they do not match inside another one.
    pub fn of(agent: Agent, model: Option<&str>) -> Brand {
        let m = model.unwrap_or_default().to_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| m.contains(w));
        let words = || m.split(|c: char| !c.is_ascii_alphanumeric());
        let starts = |heads: &[&str]| words().any(|t| heads.iter().any(|h| t.starts_with(h)));
        let segments: Vec<&str> = m.split('/').collect();
        let maker = segments[..segments.len() - 1]
            .iter()
            .rev()
            .find_map(|s| Brand::of_maker(s));
        if agent == Agent::Shell {
            Brand::Shell
        } else if agent == Agent::Qwen {
            // its model reads `qwen4-35b-a3b(openai)`: the harness, not a maker, decides
            Brand::Exposure
        } else if let Some(b) = maker {
            b
        } else if has(&["deepseek"]) {
            Brand::DeepSeek
        } else if has(&["claude", "fable", "opus", "sonnet", "haiku", "mythos"]) {
            Brand::Claude
        } else if has(&["gpt", "codex", "openai"]) {
            Brand::OpenAi
        } else if has(&["gemini"]) {
            Brand::Gemini
        } else if has(&["inkling"]) {
            Brand::Inkling
        } else if has(&["subq", "savant", "subquadratic"]) {
            Brand::SubQ
        } else if has(&["minimax"]) {
            Brand::MiniMax
        } else if has(&["kimi", "moonshot"]) {
            Brand::Kimi
        } else if has(&["qwen", "qwq"]) {
            Brand::Qwen
        } else if has(&["zhipu", "chatglm"]) || starts(&["glm"]) {
            Brand::Zai
        } else if starts(&["grok", "xai"]) {
            Brand::Xai
        } else if has(&["sionic"]) {
            Brand::Sionic
        } else if has(&["amazon"]) || words().any(|t| t == "ergo") {
            Brand::Amazon
        } else {
            match agent {
                Agent::Claude => Brand::Claude,
                Agent::Codex => Brand::OpenAi,
                Agent::Antigravity => Brand::Gemini,
                Agent::Qwen => Brand::Exposure,
                Agent::Pi | Agent::Opencode | Agent::Shell => Brand::Other,
            }
        }
    }

    /// The brand a gateway's maker segment names (`x-ai` in `opengateway/x-ai/grok-4.7`).
    fn of_maker(maker: &str) -> Option<Brand> {
        Some(match maker {
            "anthropic" => Brand::Claude,
            "openai" => Brand::OpenAi,
            "google" => Brand::Gemini,
            "deepseek" | "deepseek-ai" => Brand::DeepSeek,
            "inkling" => Brand::Inkling,
            "subq" => Brand::SubQ,
            "x-ai" | "xai" => Brand::Xai,
            "minimax" | "minimaxai" => Brand::MiniMax,
            "moonshotai" | "moonshot" => Brand::Kimi,
            "z-ai" | "zai" | "zai-org" | "zhipu" | "zhipuai" => Brand::Zai,
            "qwen" | "alibaba" => Brand::Qwen,
            "amazon" => Brand::Amazon,
            "sionic-ai" | "sionic" => Brand::Sionic,
            _ => return None,
        })
    }

    /// The brand in words, for a tooltip and the style sheet.
    pub fn name(self) -> &'static str {
        match self {
            Brand::Claude => "claude",
            Brand::DeepSeek => "deepseek",
            Brand::OpenAi => "openai",
            Brand::Gemini => "gemini",
            Brand::Inkling => "inkling",
            Brand::SubQ => "subq",
            Brand::Xai => "xai",
            Brand::MiniMax => "minimax",
            Brand::Kimi => "kimi",
            Brand::Zai => "z.ai",
            Brand::Qwen => "qwen",
            Brand::Amazon => "amazon",
            Brand::Sionic => "sionic",
            Brand::Exposure => "exposure",
            Brand::Shell => "shell",
            Brand::Other => "model",
        }
    }

    /// The tile's fill: the colour of the maker's logo, or the ground the maker puts a coloured logo
    /// on. Gemini's is its blue running into its purple. The same in both palettes, as a logo is; the
    /// tile's ink rule keeps a dark one apart from dark paper.
    pub fn fill(self) -> Background {
        let solid = |c: u32| Background::from(rgb(c));
        match self {
            Brand::Claude => solid(0xD97757),
            Brand::DeepSeek => solid(0x4D6BFE),
            Brand::OpenAi => solid(0x10A37F),
            Brand::Gemini => linear_gradient(
                135.,
                linear_color_stop(rgb(0x4285F4), 0.),
                linear_color_stop(rgb(0x9B72CB), 1.),
            ),
            Brand::Inkling => solid(0xFFFFFF),
            Brand::SubQ => solid(0xF4F1EC),
            Brand::Xai => solid(0x000000),
            Brand::MiniMax => solid(0xE73562),
            Brand::Kimi => solid(0x000000),
            Brand::Zai => solid(0x2D2D2D),
            Brand::Qwen => solid(0x6950EF),
            Brand::Amazon => solid(0x232F3E),
            Brand::Sionic => solid(0x00304B),
            Brand::Exposure => solid(0xFFFFFF),
            Brand::Shell => solid(0x1B1B1F),
            Brand::Other => solid(0x6F6F78),
        }
    }

    /// The maker's mark in the colours it is drawn in (white, or the maker's own), decoded once. `None`: the tile shows [`Self::letter`].
    fn mark(self) -> Option<Arc<Image>> {
        macro_rules! mark {
            ($file:literal) => {{
                static MARK: OnceLock<Arc<Image>> = OnceLock::new();
                let bytes = include_bytes!(concat!("../../assets/brands/", $file));
                MARK.get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec())))
                    .clone()
            }};
        }
        Some(match self {
            Brand::Claude => mark!("claude.svg"),
            Brand::DeepSeek => mark!("deepseek.svg"),
            Brand::OpenAi => mark!("openai.svg"),
            Brand::Gemini => mark!("gemini.svg"),
            Brand::Inkling => mark!("inkling.svg"),
            Brand::SubQ => mark!("subq.svg"),
            Brand::Xai => mark!("grok.svg"),
            Brand::MiniMax => mark!("minimax.svg"),
            Brand::Kimi => mark!("kimi.svg"),
            Brand::Zai => mark!("zai.svg"),
            Brand::Qwen => mark!("qwen.svg"),
            Brand::Sionic => mark!("sionic.svg"),
            Brand::Exposure => mark!("exposure.svg"),
            Brand::Amazon | Brand::Shell | Brand::Other => return None,
        })
    }

    /// What a tile without a mark says.
    fn letter(self) -> &'static str {
        match self {
            Brand::Shell => ">",
            Brand::Amazon => "a",
            _ => "?",
        }
    }
}

/// The side of a [`brand_tile`].
pub const BRAND_TILE: f32 = 18.;

/// The model tile of a row: an 18 px ruled square in the brand's colour with its mark.
pub fn brand_tile(brand: Brand) -> Div {
    let tile = ruled(
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(BRAND_TILE))
            .bg(brand.fill()),
    );
    match brand.mark() {
        Some(mark) => tile.child(img(mark).flex_none().size(px(12.))),
        None => tile.child(
            div()
                .flex_none()
                .font_family(FONT_MONO)
                .font_weight(FontWeight::BOLD)
                .text_size(px(11.))
                .line_height(px(12.))
                .text_color(rgb(0xFFFFFF))
                .child(brand.letter()),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_model_names_the_brand_and_the_agent_only_fills_in() {
        let of = |agent, model: &str| Brand::of(agent, Some(model));
        assert_eq!(of(Agent::Claude, "claude-opus-5-5"), Brand::Claude);
        assert_eq!(of(Agent::Claude, "Fable 5.1"), Brand::Claude);
        // Claude Code switched to the gateway model with `/model deepseek`.
        assert_eq!(
            of(Agent::Claude, "deepseek/deepseek-v4.1-flash-ultrafast"),
            Brand::DeepSeek
        );
        assert_eq!(
            of(
                Agent::Pi,
                "opengateway/deepseek/deepseek-v4.1-flash-ultrafast"
            ),
            Brand::DeepSeek
        );
        assert_eq!(
            of(Agent::Pi, "inkling/inkling-2-mini-sq-10"),
            Brand::Inkling
        );
        // SubQ, whatever harness and provider carry it.
        assert_eq!(
            of(Agent::Pi, "opencode-go/subq-savant-1.4-free"),
            Brand::SubQ
        );
        assert_eq!(of(Agent::Codex, "gpt-5.2-codex"), Brand::OpenAi);
        assert_eq!(of(Agent::Antigravity, "gemini-3-pro"), Brand::Gemini);
        // No model yet (the agent is starting): what the agent runs.
        assert_eq!(Brand::of(Agent::Claude, None), Brand::Claude);
        assert_eq!(Brand::of(Agent::Codex, None), Brand::OpenAi);
        assert_eq!(Brand::of(Agent::Antigravity, None), Brand::Gemini);
        assert_eq!(Brand::of(Agent::Pi, None), Brand::Other);
        assert_eq!(Brand::of(Agent::Opencode, None), Brand::Other);
        assert_eq!(of(Agent::Opencode, "subq/subq-savant-1.4"), Brand::SubQ);
        assert_eq!(of(Agent::Pi, "somebody/new-model"), Brand::Other);
        // OpenGateway's `maker/model` ids: the maker decides.
        let gw = |model: &str| of(Agent::Pi, &format!("opengateway/{model}"));
        assert_eq!(gw("anthropic/claude-opus-5-5"), Brand::Claude);
        assert_eq!(gw("openai/o3"), Brand::OpenAi);
        assert_eq!(gw("google/gemini-4-neon"), Brand::Gemini);
        assert_eq!(gw("x-ai/grok-4.7"), Brand::Xai);
        assert_eq!(gw("minimax/MiniMax-M4"), Brand::MiniMax);
        assert_eq!(gw("moonshotai/kimi-k3"), Brand::Kimi);
        assert_eq!(gw("z-ai/glm-5.4"), Brand::Zai);
        assert_eq!(gw("z-ai/glm-5.3-flash-ultrafast"), Brand::Zai);
        assert_eq!(gw("qwen/qwen3.8-max"), Brand::Qwen);
        assert_eq!(gw("amazon/ergo-1.0-ultrafast"), Brand::Amazon);
        assert_eq!(gw("sionic-ai/jev-omni"), Brand::Sionic);
        assert_eq!(gw("sionic-ai/sensenova"), Brand::Sionic);
        // Sionic serves a Qwen model: still Sionic's.
        assert_eq!(gw("sionic-ai/qwen3-tts-1.7b"), Brand::Sionic);
        assert_eq!(
            gw("deepseek/deepseek-v4.1-flash-ultrafast"),
            Brand::DeepSeek
        );
        // Without a maker, the name alone.
        assert_eq!(of(Agent::Opencode, "grok-4.7"), Brand::Xai);
        assert_eq!(of(Agent::Opencode, "glm-5.4"), Brand::Zai);
        assert_eq!(of(Agent::Opencode, "kimi-k3"), Brand::Kimi);
        assert_eq!(of(Agent::Opencode, "MiniMax-M4"), Brand::MiniMax);
        assert_eq!(of(Agent::Opencode, "qwen3.8-max"), Brand::Qwen);
        assert_eq!(of(Agent::Qwen, "qwen4-35b-a3b(openai)"), Brand::Exposure);
        // Short words do not match inside other words.
        assert_eq!(of(Agent::Pi, "someone/hexglmx-1"), Brand::Other);
        assert_eq!(of(Agent::Pi, "someone/agrokx"), Brand::Other);
        assert_eq!(of(Agent::Pi, "someone/max-xl"), Brand::Other);
        assert_eq!(of(Agent::Pi, "someone/ergonomic-7b"), Brand::Other);
        // A terminal has no model, whatever the row says.
        assert_eq!(of(Agent::Shell, "claude-opus-5-5"), Brand::Shell);
    }

    #[test]
    fn every_brand_has_a_name_and_a_mark_or_a_letter() {
        for b in Brand::ALL {
            assert!(!b.name().is_empty());
            assert!(b.mark().is_some() || !b.letter().is_empty(), "{b:?}");
        }
        // The marks are the bundled files, not empty ones.
        assert!(Brand::Claude.mark().is_some_and(|m| m.bytes().len() > 300));
    }
}
