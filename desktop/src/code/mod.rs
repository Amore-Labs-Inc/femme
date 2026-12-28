//! Coding mode: the code of a git repository on the box, beside the chat (docs/coding-mode.md). One
//! [`Panel`] per chat, beside it (`app/code_dock.rs`). It reads git and the disk through the
//! daemon, never what an agent said it changed.
//!
//! * [`model`]: what the daemon says; [`wire`]: how it is asked.
//! * [`text`], [`diff`]: a file's lines and the rows of two versions against each other.
//! * [`words`]: which words of a message open the panel.
//! * [`comments`]: the user's comments, and the one message they go to the chat in.
//! * [`saved`]: those that are not sent, on this disk between runs.
//! * [`versions`]: the versions of a file to step back to.
//! * [`panel`]: the state; [`view`] and [`rows`]: how it is drawn.

pub(crate) mod comments;
pub(crate) mod diff;
pub(crate) mod model;
pub(crate) mod names;
pub(crate) mod panel;
#[cfg(test)]
mod panel_tests;
mod rows;
pub(crate) mod saved;
pub(crate) mod text;
pub(crate) mod versions;
mod view;
pub(crate) mod wire;
pub(crate) mod words;

pub(crate) use panel::{Panel, ToApp};
pub(crate) use wire::Wire;
pub(crate) use words::{link_of_address, link_of_code, wanted};
