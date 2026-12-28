//! The user's notes on a chat (docs/notes.md): the button of the right strip and its panel.
//!
//! | file | holds |
//! |---|---|
//! | `text.rs` | what a note's text says: lines, marks, styles, links |
//! | `doc.rs` | the text while it is written in: caret, lists, undo |
//! | `change.rs` | what another device changed in it |
//! | `page.rs` | the text laid out, and places on the page |
//! | `editor.rs` | the keyboard, the mouse and the drawing of one note |
//! | `model.rs` | the daemon's requests and answers |
//! | `outbox.rs` | what was typed and is not at the daemon yet |
//! | `panel.rs`, `view.rs` | the panel: what it does, and how it looks |
#![allow(missing_docs)]

pub mod change;
pub mod doc;
pub mod editor;
pub mod model;
pub mod outbox;
pub mod page;
pub mod panel;
pub mod text;
mod view;

pub use panel::{Closed, Notes, OpenChat, Wire};
