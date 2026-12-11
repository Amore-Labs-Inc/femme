//! Antigravity driver: `agy acp`, Google's Antigravity CLI as an Agent Client Protocol server on
//! stdio. Verified against agy 1.5.20; findings in the "Antigravity" section of `NOTES.md`,
//! fixtures in `fixtures/agy/` (captured by `scripts/capture-agy.py`), a fake for daemon tests in
//! `fixtures/agy/fake-agy.py`. The protocol is [`crate::acp`]; this is what is agy's own.
//!
//! [`AgyDriver`] spawns `agy acp --dangerously-skip-permissions`: agy runs every tool without
//! asking, as FEMME's Claude chats do, so a turn never hangs on a permission prompt nobody sees.
//! The model is switched with `session/set_model` (agy does not keep a session's model: a resumed
//! session is back on the default, so the launch's model is set again), the mode with
//! `session/set_mode`. agy's `ask_question` tool becomes questions answered with a prompt (see
//! [`crate::acp`]).

use femme_proto::state::Agent;

use crate::acp::{AcpDriver, Flavor};
use crate::{Launch, Spawn};

pub use crate::acp::MARK;

/// Program looked up on PATH.
pub const PROGRAM: &str = "agy";

/// The agy [`Flavor`].
#[derive(Debug, Default)]
pub struct Agy;

/// Driver for `agy acp` (see [`crate::acp`]).
pub type AgyDriver = AcpDriver<Agy>;

impl Flavor for Agy {
    const AGENT: Agent = Agent::Antigravity;
    const NAME: &'static str = "agy";
    const EXITED: &'static str = "agy has exited";
    const NOT_STARTED: &'static str = "the agy session has not started";
    const NO_STEER: &'static str = "steering a running agy turn";
    const CONFIG: bool = false;

    /// `agy acp --dangerously-skip-permissions`; the model goes through `session/set_model`.
    fn spawn(l: &Launch) -> Spawn {
        Spawn {
            cmd: vec![
                PROGRAM.to_owned(),
                "acp".to_owned(),
                "--dangerously-skip-permissions".to_owned(),
            ],
            env: l.extra_env.clone(),
            cwd: l.cwd.clone(),
        }
    }

    /// `agy [--conversation <id>] [--model <m>]`: the same conversation in agy's TUI. agy has no
    /// hooks.
    fn tui(l: &Launch) -> Option<Spawn> {
        let mut cmd = vec![PROGRAM.to_owned()];
        if let Some(r) = l.resume.as_deref().filter(|r| !r.is_empty()) {
            cmd.extend(["--conversation".to_owned(), r.to_owned()]);
        }
        if let Some(m) = l.model.as_deref().filter(|m| !m.is_empty()) {
            cmd.extend(["--model".to_owned(), m.to_owned()]);
        }
        Some(Spawn {
            cmd,
            env: l.extra_env.clone(),
            cwd: l.cwd.clone(),
        })
    }
}
