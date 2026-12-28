//! Qwen Code driver: `exposure-qwen --acp`, Qwen Code's Agent Client Protocol server on stdio, as
//! Exposure's installer sets it up (`curl -fsSL https://exposureai.org/install-qwen.sh | sh -s --
//! exp_live_...`): Qwen Code 0.30.8 under `~/.local/share/exposure-qwen`, its own settings in
//! `~/.config/exposure/qwen`, signed in with the Exposure token, on `qwen4-35b-a3b` (Qwen4 35B A3B)
//! at exposureai.org/api/v1. The protocol is [`crate::acp`].
//!
//! As in opencode, the model and the approval mode are session config options (`model`, `mode`:
//! plan / default / auto-edit / auto / yolo; Exposure's default is auto-edit, so a shell command
//! comes to the user as a question). Checked by hand on 2026-12-20: `initialize`, `session/new`,
//! a prompt answered with `agent_thought_chunk`, `agent_message_chunk` and `usage_update`.

use femme_proto::state::Agent;

use crate::acp::{AcpDriver, Flavor};
use crate::{Launch, Spawn};

/// Program looked up on PATH (the installer's `~/.local/bin/exposure-qwen`).
pub const PROGRAM: &str = "exposure-qwen";

/// The Qwen Code [`Flavor`].
#[derive(Debug, Default)]
pub struct Qwen;

/// Driver for `exposure-qwen --acp` (see [`crate::acp`]).
pub type QwenDriver = AcpDriver<Qwen>;

impl Flavor for Qwen {
    const AGENT: Agent = Agent::Qwen;
    const NAME: &'static str = "qwen";
    const COMPACTION_NOTICE: bool = true;
    const EXITED: &'static str = "qwen has exited";
    const NOT_STARTED: &'static str = "the qwen session has not started";
    const CONFIG: bool = true;

    /// `exposure-qwen --acp`; a model other than Exposure's default goes through
    /// `session/set_config_option`.
    fn spawn(l: &Launch) -> Spawn {
        Spawn {
            cmd: vec![PROGRAM.to_owned(), "--acp".to_owned()],
            env: l.extra_env.clone(),
            cwd: l.cwd.clone(),
        }
    }

    /// `exposure-qwen [--resume <id>]`: the same session in Qwen Code's own TUI. It has no hooks.
    fn tui(l: &Launch) -> Option<Spawn> {
        let mut cmd = vec![PROGRAM.to_owned()];
        if let Some(r) = l.resume.as_deref().filter(|r| !r.is_empty()) {
            cmd.extend(["--resume".to_owned(), r.to_owned()]);
        }
        Some(Spawn {
            cmd,
            env: l.extra_env.clone(),
            cwd: l.cwd.clone(),
        })
    }
}
