//! Codex accounts on the box: several ChatGPT logins stored by the daemon, the one codex runs on
//! switched by usage caps, and every running Codex chat moved to it live (see `docs/accounts.md`).
//!
//! The daemon owns the refresh tokens. [`store`] keeps them in private files, [`usage`] and
//! [`refresh`] talk to ChatGPT through the [`remote::Remote`] trait, [`rotate`] picks the account,
//! [`login`] runs the device sign-in into a scratch home.

mod remote;
mod store;
mod usage;
