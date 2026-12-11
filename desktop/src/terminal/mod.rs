//! Terminal rendering: glyph-run batching, the gpui grid element, synthetic sources (the row cache
//! is `femme_term::client::RowCache`).

pub mod bridge;
pub mod element;
pub mod input;
pub mod pane;
pub mod panel;
pub mod runs;
pub mod select;
pub mod synth;

pub use pane::{SourceKind, TerminalPane};
