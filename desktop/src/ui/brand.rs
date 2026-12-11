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
    /// A terminal: no model.
    Shell,
    /// A model of a maker this table does not know.
    Other,
}

impl Brand {
    /// Every brand, in the order the style sheet shows them.
    pub const ALL: [Brand; 8] = [
        Brand::Claude,
        Brand::DeepSeek,
        Brand::OpenAi,
        Brand::Gemini,
        Brand::Inkling,
        Brand::SubQ,
        Brand::Shell,
        Brand::Other,
    ];

    /// The brand of a session: read from the model's name (`claude-opus-5-5`, `Fable 5.1`,
    /// `opengateway/deepseek/deepseek-v4.1-flash-ultrafast`, `gpt-5.2-codex`, `gemini-3-pro`,
    /// `inkling/inkling-2-mini-sq-10`), else what the agent runs when it has not named one yet.
    pub fn of(agent: Agent, model: Option<&str>) -> Brand {
        let m = model.unwrap_or_default().to_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| m.contains(w));
        if agent == Agent::Shell {
            Brand::Shell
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
        } else {
            match agent {
                Agent::Claude => Brand::Claude,
                Agent::Codex => Brand::OpenAi,
                Agent::Antigravity => Brand::Gemini,
                Agent::Pi | Agent::Opencode | Agent::Shell => Brand::Other,
            }
        }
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
            Brand::Shell | Brand::Other => return None,
        })
    }

    /// What a tile without a mark says.
    fn letter(self) -> &'static str {
        match self {
            Brand::Shell => ">",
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
