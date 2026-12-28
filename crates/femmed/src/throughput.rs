//! Throughput: how fast each model answers, measured the same way for every engine from FEMME's
//! own transcripts (`GET /api/throughput?days=N`, the apps' leaderboard; contract in
//! `docs/throughput.md`).
//!
//! A turn runs from the user's message (or the agent's own turn start) to its `TurnEnd`. On the
//! main thread (not inside a subagent), each tool call and its result share an item id: the merged
//! spans between them are tool time, the rest of the turn is model time (thinking, writing, the
//! call in flight). Throughput is the turn's output tokens over its model time, and the time to
//! first token runs from the start to the first thinking, text or tool call. Exposure Inference's
//! own per-request numbers come beside it ([`exposure`]).

use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};

/// One finished turn, measured.
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    pub engine: String,
    pub model: String,
    pub wall_ms: i64,
    pub tool_ms: i64,
    pub ttft_ms: Option<i64>,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Turn {
    pub fn model_ms(&self) -> i64 {
        (self.wall_ms - self.tool_ms).max(0)
    }

    /// Output tokens a second of model time; `None` for a turn too short or silent to say.
    pub fn tok_s(&self) -> Option<f64> {
        let ms = self.model_ms();
        (self.output > 0 && ms >= 200).then_some(self.output as f64 * 1000.0 / ms as f64)
    }
}

/// One transcript row, as [`turns`] needs it (main thread only).
#[derive(Debug, Clone)]
pub struct Row {
    pub kind: String,
    pub item_id: String,
    pub ts: i64,
    /// The `TurnEnd`'s body.
    pub body: Option<Value>,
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

/// The finished turns in one session's rows (in transcript order), on `engine`, with `model` for
/// a turn whose end does not name one.
pub fn turns(rows: &[Row], engine: &str, model: &str) -> Vec<Turn> {
    let mut out = Vec::new();
    let mut start: Option<i64> = None;
    let mut first: Option<i64> = None;
    let mut calls: BTreeMap<&str, i64> = BTreeMap::new();
    let mut spans = Vec::new();
    for r in rows {
        match r.kind.as_str() {
            "user_message" | "turn_start" => {
                if start.is_none() {
                    start = Some(r.ts);
                }
            }
            "thinking" | "assistant_message" | "tool_call" => {
                if start.is_some() && first.is_none() {
                    first = Some(r.ts);
                }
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
                if let Some(s) = start {
                    let b = r.body.clone().unwrap_or(Value::Null);
                    let u = &b["usage"];
                    let n = |k: &str| u[k].as_u64().unwrap_or(0);
                    let wall = (r.ts - s).max(0);
                    // a call still open at the end ran to it
                    spans.extend(calls.values().map(|at| (*at, r.ts)));
                    out.push(Turn {
                        engine: engine.to_string(),
                        model: b["model"].as_str().unwrap_or(model).to_string(),
                        wall_ms: wall,
                        tool_ms: merged(std::mem::take(&mut spans)).min(wall),
                        ttft_ms: first.map(|f| (f - s).max(0)),
                        input: n("input"),
                        output: n("output"),
                        cache_read: n("cache_read"),
                        cache_write: n("cache_write"),
                    });
                }
                start = None;
                first = None;
                calls.clear();
                spans.clear();
            }
            _ => {}
        }
    }
    out
}

/// The `q`-quantile (0..=1) of `v` (sorted here), nearest rank.
fn quantile(v: &mut [f64], q: f64) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let i = ((v.len() as f64 - 1.0) * q).round() as usize;
    Some(v[i.min(v.len() - 1)])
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

/// The leaderboard rows from `turns`: one per engine and model, fastest median first.
pub fn board(turns: &[Turn]) -> Vec<Value> {
    let mut groups: BTreeMap<(String, String), Vec<&Turn>> = BTreeMap::new();
    for t in turns {
        groups
            .entry((t.engine.clone(), t.model.clone()))
            .or_default()
            .push(t);
    }
    let mut rows: Vec<(f64, Value)> = groups
        .into_iter()
        .map(|((engine, model), ts)| {
            let speeds: Vec<f64> = ts.iter().filter_map(|t| t.tok_s()).collect();
            let ttft: Vec<f64> = ts
                .iter()
                .filter_map(|t| t.ttft_ms.map(|x| x as f64))
                .collect();
            let sum = |f: fn(&Turn) -> i64| ts.iter().map(|t| f(t)).sum::<i64>();
            let tok = |f: fn(&Turn) -> u64| ts.iter().map(|t| f(t)).sum::<u64>();
            let tok_s = spread(speeds, one_decimal);
            let key = tok_s["median"].as_f64().unwrap_or(-1.0);
            (
                key,
                json!({
                    "engine": engine,
                    "model": model,
                    "label": label(&model),
                    "turns": ts.len(),
                    "tok_s": tok_s,
                    "ttft_ms": spread(ttft, whole),
                    "wall_ms": sum(|t| t.wall_ms),
                    "model_ms": sum(Turn::model_ms),
                    "tool_ms": sum(|t| t.tool_ms),
                    "tokens": {
                        "input": tok(|t| t.input),
                        "output": tok(|t| t.output),
                        "cache_read": tok(|t| t.cache_read),
                        "cache_write": tok(|t| t.cache_write),
                    },
                    "cost_usd": Value::Null,
                }),
            )
        })
        .collect();
    rows.sort_by(|a, b| b.0.total_cmp(&a.0));
    rows.into_iter().map(|(_, v)| v).collect()
}

/// Every finished turn since `since` (unix ms) in the store at `db`, read-only.
pub fn read(db: &Path, since: i64) -> Result<Vec<Turn>, String> {
    let c = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    let mut sessions = c
        .prepare(
            "SELECT DISTINCT s.id, s.agent, COALESCE(s.model, '?') FROM sessions s \
             JOIN items i ON i.session_id = s.id WHERE i.kind = 'turn_end' AND i.ts >= ?1",
        )
        .map_err(|e| e.to_string())?;
    let list: Vec<(Vec<u8>, String, String)> = sessions
        .query_map([since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();
    let mut items = c
        .prepare(
            "SELECT kind, item_id, ts, CASE WHEN kind = 'turn_end' THEN body END FROM items \
             WHERE session_id = ?1 AND ts >= ?2 AND parent IS NULL AND kind IN \
             ('user_message','turn_start','thinking','assistant_message','tool_call','tool_result','turn_end') \
             ORDER BY seq",
        )
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for (sid, agent, model) in list {
        let rows: Vec<Row> = items
            .query_map(rusqlite::params![sid, since], |r| {
                let body: Option<Vec<u8>> = r.get(3)?;
                Ok(Row {
                    kind: r.get(0)?,
                    item_id: r.get(1)?,
                    ts: r.get(2)?,
                    body: body.and_then(|b| serde_json::from_slice(&b).ok()),
                })
            })
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect();
        out.extend(turns(&rows, &agent, &model));
    }
    Ok(out)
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

/// What `femmed speed` adds for every engine: one line per leaderboard row.
pub fn lines(board: &[Value]) -> Vec<String> {
    board
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let tok = match r["tok_s"]["median"].as_f64() {
                Some(m) => format!(
                    "{m:>6.1} tok/s (p90 {:.0})",
                    r["tok_s"]["p90"].as_f64().unwrap_or(0.0)
                ),
                None => "     ? tok/s".to_string(),
            };
            let ttft = r["ttft_ms"]["median"]
                .as_f64()
                .map_or("?".to_string(), |m| format!("{:.1} s", m / 1000.0));
            format!(
                "{:>2}. {:<28} {:<12} {tok}  first token {ttft:>7}  {:>5} turns  {:>9} out",
                i + 1,
                r["label"].as_str().unwrap_or("?"),
                r["engine"].as_str().unwrap_or("?"),
                r["turns"],
                r["tokens"]["output"]
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kind: &str, id: &str, ts: i64) -> Row {
        Row {
            kind: kind.into(),
            item_id: id.into(),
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
            ts,
            body: Some(b),
        }
    }

    #[test]
    fn tool_time_is_left_out_of_model_time() {
        // 0: asked; 1000: thinks; 2000-7000 a tool; 4000-6000 another, overlapping; 10000 ends
        let rows = vec![
            row("user_message", "u", 0),
            row("thinking", "t", 1000),
            row("tool_call", "a", 2000),
            row("tool_call", "b", 4000),
            row("tool_result", "b:result", 6000),
            row("tool_result", "a:result", 7000),
            row("assistant_message", "m", 8000),
            end(10_000, 500, None),
        ];
        let t = &turns(&rows, "claude", "claude-opus-5-5")[0];
        assert_eq!((t.wall_ms, t.tool_ms, t.model_ms()), (10_000, 5000, 5000));
        assert_eq!(t.ttft_ms, Some(1000));
        assert_eq!(t.tok_s(), Some(100.0));
        assert_eq!(t.model, "claude-opus-5-5");
        assert_eq!((t.input, t.cache_read), (100, 5000));
    }

    #[test]
    fn each_turn_is_its_own_and_names_its_model() {
        let rows = vec![
            row("user_message", "u1", 0),
            row("assistant_message", "m1", 500),
            end(1000, 50, Some("deepseek/v4")),
            // a call left open at the end runs to it
            row("turn_start", "s", 2000),
            row("tool_call", "x", 2100),
            end(3000, 10, None),
            // no start seen: not a turn
            end(4000, 10, None),
        ];
        let ts = turns(&rows, "pi", "qwen");
        assert_eq!(ts.len(), 2);
        assert_eq!(ts[0].model, "deepseek/v4");
        assert_eq!(ts[1].model, "qwen");
        assert_eq!((ts[1].tool_ms, ts[1].model_ms()), (900, 100));
        assert_eq!(ts[1].tok_s(), None, "100 ms of model time says nothing");
    }

    #[test]
    fn the_board_ranks_by_median_speed() {
        let t = |engine: &str, model: &str, output: u64| Turn {
            engine: engine.into(),
            model: model.into(),
            wall_ms: 10_000,
            tool_ms: 0,
            ttft_ms: Some(1000),
            input: 1,
            output,
            cache_read: 0,
            cache_write: 0,
        };
        let b = board(&[
            t("claude", "claude-opus-5-5", 300),
            t("claude", "claude-opus-5-5", 500),
            t("codex", "gpt-6.3-astra", 900),
            t("qwen", "qwen4-35b-a3b(openai)", 0),
        ]);
        let order: Vec<&str> = b.iter().map(|r| r["label"].as_str().unwrap()).collect();
        assert_eq!(order, ["astra 6.3", "opus 5.5", "qwen4-35b-a3b"]);
        assert_eq!(b[1]["turns"], 2);
        assert_eq!(b[1]["tok_s"]["median"], json!(50.0));
        assert_eq!(b[1]["tokens"]["output"], 800);
        assert!(b[2]["tok_s"].is_null());
        assert_eq!(lines(&b).len(), 3);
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
