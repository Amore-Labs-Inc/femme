//! opencode driver: `opencode acp`, opencode's Agent Client Protocol server on stdio. Verified
//! against opencode 2.5.1; findings in the "Opencode" section of `NOTES.md`, fixtures in
//! `fixtures/opencode/` (captured by `scripts/capture-opencode.py`), a fake for daemon tests in
//! `fixtures/opencode/fake-opencode.py`. The protocol is [`crate::acp`]; this is what is opencode's
//! own.
//!
//! `opencode acp` takes no flags that matter here: the model, the reasoning effort and the agent
//! mode are **session config options** (`configOptions` in the `session/new` answer, ids `model`,
//! `effort` and `mode`), switched with `session/set_config_option {sessionId, configId, value}`,
//! whose answer carries every option again. So [`Launch::model`] (`provider/model`, e.g.
//! `subq/subq-savant-1.4`) is set right after the session starts unless it is already the
//! current one, and [`Launch::effort`] (`minimal`, `low`, `medium`, `high`, `xhigh`, `max`) only
//! when the session's `effort` option lists it. opencode keeps a session's model, effort and mode:
//! `session/resume` answers with them. opencode runs its tools without asking (no
//! `session/request_permission` was seen); should it ask, the question goes to the user as in agy.

use femme_proto::state::Agent;

use crate::acp::{AcpDriver, Flavor};
use crate::{Launch, Spawn};

/// Program looked up on PATH.
pub const PROGRAM: &str = "opencode";

/// The opencode [`Flavor`].
#[derive(Debug, Default)]
pub struct Opencode;

/// Driver for `opencode acp` (see [`crate::acp`]).
pub type OpencodeDriver = AcpDriver<Opencode>;

impl Flavor for Opencode {
    const AGENT: Agent = Agent::Opencode;
    const NAME: &'static str = "opencode";
    const EXITED: &'static str = "opencode has exited";
    const NOT_STARTED: &'static str = "the opencode session has not started";
    const NO_STEER: &'static str = "steering a running opencode turn";
    const CONFIG: bool = true;

    /// `opencode acp`; the model and effort go through `session/set_config_option`.
    fn spawn(l: &Launch) -> Spawn {
        Spawn {
            cmd: vec![PROGRAM.to_owned(), "acp".to_owned()],
            env: l.extra_env.clone(),
            cwd: l.cwd.clone(),
        }
    }

    /// `opencode [--session <id>]`: the same session in opencode's TUI (it has no model flag: the
    /// session keeps its own). opencode has no hooks.
    fn tui(l: &Launch) -> Option<Spawn> {
        let mut cmd = vec![PROGRAM.to_owned()];
        if let Some(r) = l.resume.as_deref().filter(|r| !r.is_empty()) {
            cmd.extend(["--session".to_owned(), r.to_owned()]);
        }
        Some(Spawn {
            cmd,
            env: l.extra_env.clone(),
            cwd: l.cwd.clone(),
        })
    }
}
