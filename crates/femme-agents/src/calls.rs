//! How long each model call took, read from the agent's own lines: one [`Call`] per request to the
//! model, with its first and last token and the tokens it wrote. The speeds FEMME shows rest on these
//! (docs/throughput.md); the transcript's items cannot give them, since an item is stamped when it
//! opens and a turn holds many calls, tools and waits.
//!
//! A [`Meter`] reads beside the [`crate::Driver`] and changes nothing in it. It has no clock: the daemon
//! passes the time a line came. Only live lines may be fed: a replay after a restart comes all at once,
//! so a call that was under way then is lost, not guessed ([`Meter::new`] again for the live ones).
//!
//! What each agent says, checked against its wire (fixtures/speed):
//!
//! | agent | request sent | first token | last token | tokens |
//! |---|---|---|---|---|
//! | Claude | `system/status` `requesting` | first `content_block_start` | last content event | `message_delta` |
//! | Codex | the message or the tool result it answers | first `reasoning` or `agentMessage` | the message's end, or the tool's start | `thread/tokenUsage/updated`, after the tool |
//! | pi | `turn_start` | first `message_update` | `message_end` | `message_end` |
//! | Antigravity | the turn's marker or the last tool result | first text chunk | `usage_update` | its `turnUsage`, summed over the turn |
//! | Qwen Code | `executionLifecycle` `started` | first chunk | `_meta.usage` | `_meta.usage` |
//! | opencode | the turn's marker or the last tool result | first text chunk | a tool call or the turn's end | the turn's end: one record a turn |

mod acp;
mod claude;
pub mod codex;
pub mod pi;

use femme_proto::state::Agent;
use serde_json::Value;

/// One request to the model (opencode: the requests of one turn), measured.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Call {
    /// Names the call wherever it is read: the live stream and the agent's own transcript give the
    /// same one, so a call counts once.
    pub id: String,
    /// When the last token came, unix ms.
    pub at: i64,
    /// The model, when the line says it.
    pub model: Option<String>,
    /// How many requests this is.
    pub calls: u32,
    /// From the request to the last token; `None` when it is not known when the request went out.
    pub api_ms: Option<u64>,
    /// From the request to the first token that can be seen.
    pub ttft_ms: Option<u64>,
    /// The tokens written between the first token that can be seen and the last, and that time.
    pub decode: Option<Decode>,
    /// Every token the model wrote, thinking included.
    pub output: u64,
    /// The thinking among them, when the agent says.
    pub thinking: Option<u64>,
    /// Tokens read that were in no cache.
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

/// Tokens and the time they took, both from the first token seen to the last. An agent that keeps its
/// thinking to itself (Antigravity, opencode) has only the text in both.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Decode {
    pub tokens: u64,
    pub ms: u64,
}

/// Reads the calls of one agent process from its lines.
#[derive(Debug)]
pub struct Meter(Kind);

#[derive(Debug)]
enum Kind {
    Claude(claude::Meter),
    Codex(codex::Meter),
    Pi(pi::Meter),
    Acp(Box<acp::Meter>),
}

impl Meter {
    /// A meter for `agent`'s lines; `None` for one with no model calls to read. `scope` (the session's
    /// id) is put before the ids of agents whose calls have no name of their own.
    pub fn new(agent: Agent, scope: &str) -> Option<Meter> {
        Some(Meter(match agent {
            Agent::Claude => Kind::Claude(claude::Meter::default()),
            Agent::Codex => Kind::Codex(codex::Meter::default()),
            Agent::Pi => Kind::Pi(pi::Meter::default()),
            Agent::Antigravity | Agent::Opencode | Agent::Qwen => {
                Kind::Acp(Box::new(acp::Meter::new(agent, scope)))
            }
            Agent::Shell => return None,
        }))
    }

    /// One complete stdout line that came at `now` (unix ms), at `offset` in the spool. `main` is the
    /// agent's own id of the conversation, when known: Codex's subagents write on the same stream.
    /// Returns the call it ends, if one.
    pub fn line(&mut self, now: i64, offset: u64, line: &[u8], main: Option<&str>) -> Option<Call> {
        match &mut self.0 {
            Kind::Claude(m) => m.line(now, line),
            Kind::Codex(m) => m.line(now, line, main),
            Kind::Pi(m) => m.line(now, line),
            Kind::Acp(m) => m.line(now, offset, line),
        }
    }
}

/// Whether `line` holds `key` as JSON text. Inside a string value its quotes would be escaped, so a
/// match is a real key or value of the message.
fn has(line: &[u8], key: &str) -> bool {
    memchr::memmem::find(line, key.as_bytes()).is_some()
}

fn json(line: &[u8]) -> Option<Value> {
    serde_json::from_slice(line).ok()
}

fn num(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

/// The time from `a` to `b`, never below 0.
fn span(a: i64, b: i64) -> u64 {
    u64::try_from(b - a).unwrap_or(0)
}
