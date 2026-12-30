//! Throughput: how fast each model writes, measured the same way for every engine
//! (`GET /api/throughput/<days>`, the apps' leaderboard; docs/throughput.md).
//!
//! The speeds come from the model calls the daemon times on the live stream
//! ([`femme_agents::calls`], stored by [`femme_store::calls`]): [`board`] ranks by what a model writes a
//! second between its first and its last token. What a turn holds beside its calls (tools, waits,
//! questions) is in none of them. The transcript's rows only say how many turns there were, how long
//! they took and what they used ([`turns`]). Exposure Inference's own per-request numbers come beside
//! it ([`exposure`]).

pub mod backfill;
mod board;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use femme_store::calls::ModelCall;
use femme_store::items::decode_body;
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};

pub use board::{board, lines};

/// One finished turn: where its time went and what it used.
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    pub engine: String,
    pub model: String,
    pub start: i64,
    pub end: i64,
    pub tool_ms: i64,
    /// The time its model calls took, when they were measured.
    pub api_ms: Option<i64>,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Turn {
    pub fn wall_ms(&self) -> i64 {
        self.end - self.start
    }

    /// The model's part of it.
    pub fn model_ms(&self) -> i64 {
        let most = self.wall_ms();
        self.api_ms.unwrap_or(most - self.tool_ms).clamp(0, most)
    }
}

/// One transcript row, as [`turns`] needs it (main thread only).
#[derive(Debug, Clone)]
pub struct Row {
    pub kind: String,
    pub item_id: String,
    pub seq: u64,
    pub ts: i64,
    /// The `TurnEnd`'s body.
    pub body: Option<Value>,
}

/// Whose turns a session's rows are: its engine and model now, and the engines a `/model` moved it
/// away from, each with the seq of the last item it wrote.
#[derive(Debug, Clone, Default)]
pub struct Ran {
    pub engine: String,
    pub model: String,
    pub before: Vec<(String, u64)>,
}

impl Ran {
    /// The engine that wrote item `seq`.
    fn engine_at(&self, seq: u64) -> &str {
        let wrote = self.before.iter().filter(|(_, upto)| *upto >= seq);
        wrote
            .min_by_key(|(_, upto)| *upto)
            .map_or(&self.engine, |(e, _)| e)
    }
}

/// The engines in a session's saved state (`agent_state.json`) that it was moved away from.
fn engines_before(state: Option<&str>) -> Vec<(String, u64)> {
    let state: Value = state
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let engines = state["engines"].as_array().cloned().unwrap_or_default();
    engines
        .iter()
        .filter_map(|e| Some((e["agent"].as_str()?.to_lowercase(), e["upto"].as_u64()?)))
        .collect()
}

/// Total length of the union of `spans`.
fn merged(mut spans: Vec<(i64, i64)>) -> i64 {
    spans.sort();
    let (mut total, mut end) = (0, i64::MIN);
    for (a, b) in spans {
        let a = a.max(end);
        if b > a {
            total += b - a;
            end = b;
        }
    }
    total
}

/// The finished turns in one session's rows (in transcript order) that wrote something. A turn's end
/// names its engine and model; one stored before it did is `ran`'s.
///
/// A turn starts when the agent has read its message, not when the message was sent: one can wait for
/// the turn before it, or for the agent to start. An agent that times its turns itself is believed.
pub fn turns(rows: &[Row], ran: &Ran) -> Vec<Turn> {
    let mut out = Vec::new();
    let mut last_end = i64::MIN;
    let mut start: Option<i64> = None;
    let mut spoke = false;
    let mut calls: BTreeMap<&str, i64> = BTreeMap::new();
    let mut spans = Vec::new();
    for r in rows {
        match r.kind.as_str() {
            // saved while the turn before still ran
            "user_message" | "turn_start" if r.ts >= last_end => {
                start = start.or(Some(r.ts));
            }
            // "... read your message"
            "event" if !spoke => start = Some(r.ts),
            "thinking" | "assistant_message" | "tool_call" => {
                start = start.or(Some(r.ts));
                spoke = true;
                if r.kind == "tool_call" {
                    calls.insert(&r.item_id, r.ts);
                }
            }
            "tool_result" => {
                // a result is its call's id with `:result`
                let call = r.item_id.strip_suffix(":result").unwrap_or(&r.item_id);
                if let Some(at) = calls.remove(call) {
                    spans.push((at, r.ts));
                }
            }
            "turn_end" => {
                let b = r.body.clone().unwrap_or(Value::Null);
                let n = |k: &str| b["usage"][k].as_u64().unwrap_or(0);
                let from = match b["duration_ms"].as_i64() {
                    Some(took) => (r.ts - took).max(last_end),
                    None => start.unwrap_or(r.ts),
                }
                .min(r.ts);
                // a call still open at the end ran to it
                spans.extend(calls.values().map(|at| (*at, r.ts)));
                let inside = std::mem::take(&mut spans);
                let inside = inside.into_iter().map(|(a, b)| (a.max(from), b));
                if n("output") > 0 {
                    out.push(Turn {
                        engine: b["engine"]
                            .as_str()
                            .map_or_else(|| ran.engine_at(r.seq).to_owned(), str::to_lowercase),
                        model: b["model"].as_str().unwrap_or(&ran.model).to_string(),
                        start: from,
                        end: r.ts,
                        tool_ms: merged(inside.collect()),
                        api_ms: None,
                        input: n("input"),
                        output: n("output"),
                        cache_read: n("cache_read"),
                        cache_write: n("cache_write"),
                    });
                }
                (last_end, start, spoke) = (r.ts, None, false);
                calls.clear();
            }
            _ => {}
        }
    }
    out
}

/// Gives each turn the time its calls took, and the engine and model that made them: the row of a chat
/// that has moved, or the short name it was started with, says less. Both oldest first.
fn with_calls(turns: &mut [Turn], calls: &[&ModelCall]) {
    let mut rest = calls;
    for t in turns {
        // the end is stored a moment after the last token
        let skip = rest.partition_point(|c| c.at < t.start);
        let n = rest[skip..].partition_point(|c| c.at <= t.end);
        let own = &rest[skip..skip + n];
        rest = &rest[skip + n..];
        if let Some(c) = own.last() {
            t.engine.clone_from(&c.engine);
            t.model.clone_from(&c.model);
            let known: Option<i64> = own.iter().map(|c| c.api_ms.map(|ms| ms as i64)).sum();
            t.api_ms = known;
        }
    }
}

/// The `q`-quantile (0..=1) of `v` (sorted here), between the two nearest: the median of two is their
/// middle.
fn quantile(v: &mut [f64], q: f64) -> Option<f64> {
    v.sort_by(f64::total_cmp);
    let at = (v.len().checked_sub(1)?) as f64 * q;
    let (low, high) = (v[at.floor() as usize], v[at.ceil() as usize]);
    Some(low + (high - low) * at.fract())
}

fn spread(mut v: Vec<f64>, round: fn(f64) -> Value) -> Value {
    match (quantile(&mut v, 0.5), quantile(&mut v, 0.9)) {
        (Some(m), Some(p)) => json!({"median": round(m), "p90": round(p)}),
        _ => Value::Null,
    }
}

fn one_decimal(x: f64) -> Value {
    json!((x * 10.0).round() / 10.0)
}

fn whole(x: f64) -> Value {
    json!(x.round() as i64)
}

/// A model's short name for a row: `claude-opus-5-5` is `opus 5.5`, `gpt-6.3-astra` is
/// `astra 6.3`, `provider/model` is the model, Qwen Code's `qwen4-35b-a3b(openai)` drops its
/// auth suffix.
pub fn label(model: &str) -> String {
    let m = model.rsplit('/').next().unwrap_or(model);
    let m = m.split('(').next().unwrap_or(m);
    if let Some(rest) = m.strip_prefix("claude-") {
        let mut parts: Vec<&str> = rest.split('-').collect();
        if parts.len() >= 3 {
            let family = parts.remove(0);
            return format!("{family} {}", parts.join("."));
        }
    }
    if let Some(rest) = m.strip_prefix("gpt-") {
        if let Some((version, family)) = rest.rsplit_once('-') {
            return format!("{family} {version}");
        }
    }
    m.to_string()
}

/// Every finished turn and every model call since `since` (unix ms) in the store at `db`, read-only.
pub fn read(db: &Path, since: i64) -> Result<(Vec<Turn>, Vec<ModelCall>), String> {
    let c = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    // a store no daemon with the table has opened yet has turns only
    let calls = match femme_store::calls::has_calls(&c).map_err(|e| e.to_string())? {
        true => femme_store::calls::calls_since(&c, since).map_err(|e| e.to_string())?,
        false => Vec::new(),
    };
    let mut by_chat: HashMap<[u8; 16], Vec<&ModelCall>> = HashMap::new();
    for m in &calls {
        by_chat.entry(m.sid.0.to_be_bytes()).or_default().push(m);
    }
    let mut sessions = c
        .prepare(
            "SELECT DISTINCT s.id, s.agent, COALESCE(s.model, '?'), a.json FROM sessions s \
             JOIN items i ON i.session_id = s.id LEFT JOIN agent_state a ON a.session_id = s.id \
             WHERE i.kind = 'turn_end' AND i.ts >= ?1",
        )
        .map_err(|e| e.to_string())?;
    let list: Vec<([u8; 16], Ran)> = sessions
        .query_map([since], |r| {
            let state: Option<String> = r.get(3)?;
            let ran = Ran {
                engine: r.get(1)?,
                model: r.get(2)?,
                before: engines_before(state.as_deref()),
            };
            Ok((r.get(0)?, ran))
        })
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();
    let mut items = c
        .prepare(
            "SELECT kind, item_id, seq, ts, CASE WHEN kind = 'turn_end' THEN body END FROM items \
             WHERE session_id = ?1 AND ts >= ?2 AND parent IS NULL AND (kind IN \
             ('user_message','turn_start','thinking','assistant_message','tool_call','tool_result','turn_end') \
             OR (kind = 'event' AND preview LIKE '%read your message')) ORDER BY seq",
        )
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for (sid, ran) in list {
        let rows: Vec<Row> = items
            .query_map(rusqlite::params![sid, since], |r| {
                let body: Option<Vec<u8>> = r.get(4)?;
                Ok(Row {
                    kind: r.get(0)?,
                    item_id: r.get(1)?,
                    seq: r.get(2)?,
                    ts: r.get(3)?,
                    body: body
                        .and_then(|b| decode_body(b).ok())
                        .and_then(|b| serde_json::from_str(&b).ok()),
                })
            })
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect();
        let mut own = turns(&rows, &ran);
        if let Some(calls) = by_chat.get(&sid) {
            with_calls(&mut own, calls);
        }
        out.extend(own);
    }
    Ok((out, calls))
}

/// Exposure Inference's own requests (`GET /api/v1/usage` rows) by server: requests, errors,
/// median and p90 server tok/s and ms, tokens; fastest first.
pub fn exposure(rows: &[Value]) -> Value {
    let mut by: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
    for r in rows {
        let b = r["backend"].as_str().unwrap_or("?").to_string();
        by.entry(b).or_default().push(r);
    }
    let mut servers: Vec<(f64, Value)> = by
        .into_iter()
        .map(|(backend, rs)| {
            let num = |r: &Value, k: &str| {
                r[k].as_f64()
                    .or_else(|| r[k].as_str().and_then(|s| s.parse().ok()))
            };
            let ok: Vec<&&Value> = rs.iter().filter(|r| r["ok"] != false).collect();
            let tps = spread(
                ok.iter().filter_map(|r| num(r, "tps")).collect(),
                one_decimal,
            );
            let ms = spread(ok.iter().filter_map(|r| num(r, "ms")).collect(), whole);
            let total = |k: &str| rs.iter().filter_map(|r| num(r, k)).sum::<f64>() as u64;
            let key = tps["median"].as_f64().unwrap_or(-1.0);
            (
                key,
                json!({
                    "backend": backend,
                    "model": rs[0]["model"].as_str().or(rs[0]["model_id"].as_str()).unwrap_or("?"),
                    "requests": rs.len(),
                    "errors": rs.len() - ok.len(),
                    "tps": tps,
                    "ms": ms,
                    "tokens_in": total("tokens_in"),
                    "tokens_out": total("tokens_out"),
                    "tokens_cached": total("tokens_cached"),
                }),
            )
        })
        .collect();
    servers.sort_by(|a, b| b.0.total_cmp(&a.0));
    json!({
        "requests": rows.len(),
        "servers": servers.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kind: &str, id: &str, ts: i64) -> Row {
        Row {
            kind: kind.into(),
            item_id: id.into(),
            seq: ts as u64,
            ts,
            body: None,
        }
    }

    fn end(ts: i64, output: u64, model: Option<&str>) -> Row {
        let mut b = json!({"stop": "EndTurn", "usage": {"input": 100, "output": output,
            "cache_read": 5000, "cache_write": 10}});
        if let Some(m) = model {
            b["model"] = json!(m);
        }
        Row {
            kind: "turn_end".into(),
            item_id: "e".into(),
            seq: ts as u64,
            ts,
            body: Some(b),
        }
    }

    fn on(engine: &str, model: &str) -> Ran {
        Ran {
            engine: engine.into(),
            model: model.into(),
            before: Vec::new(),
        }
    }

    #[test]
    fn a_turn_starts_when_the_agent_read_its_message() {
        let took = |mut r: Row, ms: u64| {
            r.body.as_mut().unwrap()["duration_ms"] = json!(ms);
            r
        };
        let rows = vec![
            // sent at 0, read at 1000 once the agent was up; two tools at once from 3000 to 8000
            row("user_message", "u1", 0),
            row("event", "r1", 1000),
            row("tool_call", "a", 3000),
            row("tool_call", "b", 5000),
            row("tool_result", "b:result", 7000),
            // the next message is sent while the turn runs, and read after it
            row("user_message", "u2", 7500),
            row("tool_result", "a:result", 8000),
            end(10_000, 500, None),
            row("event", "r2", 10_100),
            row("assistant_message", "m", 11_000),
            end(12_000, 40, None),
            // another chat's message has no row of its own
            row("assistant_message", "m2", 13_000),
            end(14_000, 40, None),
            // a turn the agent timed itself
            row("user_message", "u3", 15_000),
            took(end(20_000, 40, None), 4500),
            // one that wrote nothing
            row("user_message", "u4", 21_000),
            end(22_000, 0, None),
        ];
        let ts = turns(&rows, &on("claude", "claude-opus-5-5"));
        let spans: Vec<_> = ts.iter().map(|t| (t.start, t.end)).collect();
        let want = [
            (1000, 10_000),
            (10_100, 12_000),
            (13_000, 14_000),
            (15_500, 20_000),
        ];
        assert_eq!(spans, want);
        assert_eq!((ts[0].tool_ms, ts[0].model_ms()), (5000, 4000));
        assert_eq!((ts[0].input, ts[0].cache_read), (100, 5000));
        assert_eq!(ts[0].model, "claude-opus-5-5");
    }

    /// The turn behind "991 tok/s" (2026-12-19): its start was not seen, a message from another chat
    /// came near its end, and a tool from before that message was taken off what was left.
    #[test]
    fn a_message_that_comes_late_in_a_turn_does_not_start_it() {
        let rows = vec![
            end(0, 10, None),
            row("tool_call", "a", 100_000),
            row("tool_result", "a:result", 114_000),
            row("user_message", "peer", 120_000),
            row("assistant_message", "m", 121_000),
            end(151_000, 16_623, None),
        ];
        let t = &turns(&rows, &on("antigravity", "gemini-4-carbon-high"))[1];
        assert_eq!(
            (t.start, t.tool_ms, t.model_ms()),
            (100_000, 14_000, 37_000)
        );
    }

    /// `/model` moves a chat to another engine; what it did before stays the old engine's.
    #[test]
    fn a_moved_chat_keeps_each_turn_with_the_engine_that_ran_it() {
        let state = r#"{"run":"x","engines":[{"agent":"Claude","upto":1500},{"agent":"Antigravity","upto":3500}]}"#;
        let ran = Ran {
            before: engines_before(Some(state)),
            ..on("codex", "gpt-6.3-astra")
        };
        let mut rows = Vec::new();
        for t in [0, 2000, 4000, 6000] {
            rows.push(row("user_message", "u", t));
            rows.push(end(t + 1000, 50, None));
        }
        // a turn's end that names its engine is believed
        rows[7].body.as_mut().unwrap()["engine"] = json!("Pi");
        let engines: Vec<_> = turns(&rows, &ran).into_iter().map(|t| t.engine).collect();
        assert_eq!(engines, ["claude", "antigravity", "codex", "pi"]);
        assert_eq!(engines_before(None), []);
        assert_eq!(engines_before(Some("{}")), []);
    }

    #[test]
    fn a_turn_is_of_the_engine_and_model_its_calls_ran_on() {
        let rows = vec![
            row("user_message", "u", 0),
            end(9000, 500, Some("haiku")),
            row("user_message", "u", 10_000),
            end(20_000, 500, Some("haiku")),
        ];
        let mut ts = turns(&rows, &on("claude", "haiku"));
        let call = |at: i64, api_ms: u64| ModelCall {
            at,
            api_ms: Some(api_ms),
            ..board::tests::call("claude", "claude-haiku-5-5", 500)
        };
        let (a, b) = (call(4000, 3000), call(8900, 2000));
        with_calls(&mut ts, &[&a, &b]);
        assert_eq!(
            (ts[0].model.as_str(), ts[0].model_ms()),
            ("claude-haiku-5-5", 5000)
        );
        assert_eq!((ts[1].model.as_str(), ts[1].model_ms()), ("haiku", 10_000));
    }

    #[test]
    fn the_median_of_two_is_their_middle() {
        assert_eq!(quantile(&mut [991.0, 82.0], 0.5), Some(536.5));
        assert_eq!(quantile(&mut [3.0, 1.0, 2.0], 0.5), Some(2.0));
        assert_eq!(quantile(&mut [7.0], 0.9), Some(7.0));
        assert_eq!(quantile(&mut [], 0.5), None);
    }

    #[test]
    fn labels_are_short() {
        assert_eq!(label("claude-opus-5-5"), "opus 5.5");
        assert_eq!(label("claude-fable-5-2"), "fable 5.2");
        assert_eq!(label("gpt-6.3-astra"), "astra 6.3");
        assert_eq!(
            label("opengateway/deepseek/deepseek-v4.1-flash-ultrafast"),
            "deepseek-v4.1-flash-ultrafast"
        );
        assert_eq!(label("gemini-4-neon-high"), "gemini-4-neon-high");
    }

    #[test]
    fn exposure_servers_by_their_own_speed() {
        let rows = vec![
            json!({"backend": "a", "model": "q", "ok": true, "tps": "40.0", "ms": 1000, "tokens_in": 10, "tokens_out": 5, "tokens_cached": 2}),
            json!({"backend": "a", "model": "q", "ok": false, "tps": null, "ms": 50, "tokens_in": 1, "tokens_out": 0, "tokens_cached": 0}),
            json!({"backend": "b", "model": "q", "ok": true, "tps": 60.5, "ms": 900, "tokens_in": 3, "tokens_out": 3, "tokens_cached": 0}),
        ];
        let e = exposure(&rows);
        assert_eq!(e["requests"], 3);
        assert_eq!(e["servers"][0]["backend"], "b");
        assert_eq!(e["servers"][1]["errors"], 1);
        assert_eq!(e["servers"][1]["tps"]["median"], json!(40.0));
        assert_eq!(e["servers"][1]["tokens_in"], 11);
    }
}
