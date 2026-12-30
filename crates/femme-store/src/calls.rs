//! One row per model call: when it ended, how long it took, what it wrote (docs/throughput.md). The
//! speeds on the leaderboard are worked out from these.
//!
//! A row only says what was measured; estimates are made when it is read. Rows come from the live
//! stream, and for calls from before that from the agents' own transcripts, which do not say when the
//! first token came. Both give a call the same `id`, so it counts once and the live one stays.

use femme_proto::Sid;
use rusqlite::{params, Connection, Row};

use crate::enums::agent_str;
use crate::{all, blob_id, id_blob, Result, Tx};

pub use femme_proto::state::Agent;

/// One model call (opencode: the calls of one turn).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelCall {
    /// Names the call, the same in the live stream and in the agent's transcript.
    pub id: String,
    /// The chat it was made for.
    pub sid: Sid,
    /// When its last token came, unix ms.
    pub at: i64,
    /// Read from the stream as it came (else from a transcript, afterwards).
    pub live: bool,
    /// The engine that made it, as `sessions.agent` names it.
    pub engine: String,
    /// The model, as the engine names it.
    pub model: String,
    /// The thinking effort it was asked for, where the agent says it.
    pub effort: Option<String>,
    /// How many requests the row holds.
    pub calls: u32,
    /// Request to last token.
    pub api_ms: Option<u64>,
    /// Request to first token.
    pub ttft_ms: Option<u64>,
    /// First token to last.
    pub decode_ms: Option<u64>,
    /// The tokens written in that time.
    pub decode_tokens: Option<u64>,
    /// Every token it wrote, thinking included.
    pub output: u64,
    /// How many of `output` were thinking, where the agent says it.
    pub thinking: Option<u64>,
    /// The tokens it was sent that no cache held.
    pub input: u64,
    /// The tokens it was sent from the cache.
    pub cache_read: u64,
    /// The tokens it put in the cache.
    pub cache_write: u64,
}

/// `agent` as the `engine` of a [`ModelCall`].
pub fn engine(agent: Agent) -> &'static str {
    agent_str(agent)
}

const COLS: &str = "id, session_id, at, live, engine, model, effort, calls, api_ms, ttft_ms, \
     decode_ms, decode_tokens, output, thinking, input, cache_read, cache_write";

fn from_row(r: &Row<'_>) -> Result<ModelCall> {
    Ok(ModelCall {
        id: r.get(0)?,
        sid: blob_id(r.get(1)?),
        at: r.get(2)?,
        live: r.get(3)?,
        engine: r.get(4)?,
        model: r.get(5)?,
        effort: r.get(6)?,
        calls: r.get(7)?,
        api_ms: r.get(8)?,
        ttft_ms: r.get(9)?,
        decode_ms: r.get(10)?,
        decode_tokens: r.get(11)?,
        output: r.get(12)?,
        thinking: r.get(13)?,
        input: r.get(14)?,
        cache_read: r.get(15)?,
        cache_write: r.get(16)?,
    })
}

/// The calls that ended at `since` (unix ms) or later, oldest first.
pub fn calls_since(conn: &Connection, since: i64) -> Result<Vec<ModelCall>> {
    let sql = format!("SELECT {COLS} FROM model_calls WHERE at >= ?1 ORDER BY at");
    all(conn, &sql, [since], from_row)
}

/// Whether the store has the table: one an older daemon made and no newer one has opened does not.
pub fn has_calls(conn: &Connection) -> Result<bool> {
    crate::exists(conn, crate::schema::HAS_MODEL_CALLS, [])
}

impl Tx<'_> {
    /// Stores `calls` and returns how many are new. One that is there already is left alone, but a live
    /// one takes the place of the same call from a transcript. Not part of the feed: no `rev`.
    pub fn put_calls(&mut self, calls: &[ModelCall]) -> Result<usize> {
        let sql = format!(
            "INSERT INTO model_calls ({COLS})
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
             ON CONFLICT(id) DO UPDATE SET
                 session_id = excluded.session_id, at = excluded.at, live = excluded.live,
                 engine = excluded.engine, model = excluded.model, effort = excluded.effort,
                 calls = excluded.calls, api_ms = excluded.api_ms, ttft_ms = excluded.ttft_ms,
                 decode_ms = excluded.decode_ms, decode_tokens = excluded.decode_tokens,
                 output = excluded.output, thinking = excluded.thinking, input = excluded.input,
                 cache_read = excluded.cache_read, cache_write = excluded.cache_write
             WHERE excluded.live AND NOT model_calls.live"
        );
        let mut new = 0;
        for c in calls {
            new += self.prepare_cached(&sql)?.execute(params![
                c.id,
                id_blob(c.sid),
                c.at,
                c.live,
                c.engine,
                c.model,
                c.effort,
                c.calls,
                c.api_ms,
                c.ttft_ms,
                c.decode_ms,
                c.decode_tokens,
                c.output,
                c.thinking,
                c.input,
                c.cache_read,
                c.cache_write,
            ])?;
        }
        Ok(new)
    }
}
