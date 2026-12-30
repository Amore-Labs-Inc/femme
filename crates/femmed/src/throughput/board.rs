//! The leaderboard: one row an engine and model, by decode speed.
//!
//! Decode speed is what a model writes a second from its first token to its last: the median over its
//! calls of [`LONG`] tokens or more, a shorter one being mostly its first token. Beside it stand the
//! wait for the first token and the effective speed, all the tokens over the whole time from the
//! request.
//!
//! A call read from an agent's transcript has no first token, only the whole time. Its decode time is
//! that less the wait usual for the model, which its calls show between them ([`Fit`]); a row that rests
//! on any of those says `estimated`. Enough calls timed live take over from them.

use std::collections::BTreeMap;

use femme_store::calls::ModelCall;
use serde_json::{json, Value};

use super::{label, one_decimal, quantile, spread, whole, Turn};

/// Fewer timed calls than this rank nowhere.
const FEW: usize = 20;
/// The tokens a call needs to say how fast its model writes.
const LONG: u64 = 200;
/// The least time those take, ms: below it the clock says more than the model.
const LEAST: u64 = 100;
/// How many calls a [`Fit`] looks at, at most.
const SAMPLE: usize = 400;

/// What the calls of a model take, as a line: a wait and a time per token.
#[derive(Debug, Clone, Copy)]
struct Fit {
    wait_ms: f64,
}

impl Fit {
    /// From `(tokens, ms)` of whole calls. The time per token is the median slope between any two
    /// calls (Theil-Sen), so a few that hung or were cut do not move it.
    fn of(calls: &[(u64, u64)]) -> Option<Fit> {
        let step = calls.len().div_ceil(SAMPLE).max(1);
        let some: Vec<(f64, f64)> = calls
            .iter()
            .step_by(step)
            .map(|(n, ms)| (*n as f64, *ms as f64))
            .collect();
        let mut slopes = Vec::new();
        for (i, a) in some.iter().enumerate() {
            for b in &some[i + 1..] {
                if (a.0 - b.0).abs() >= LONG as f64 {
                    slopes.push((a.1 - b.1) / (a.0 - b.0));
                }
            }
        }
        if slopes.len() < FEW {
            return None;
        }
        let per_token = quantile(&mut slopes, 0.5).filter(|s| *s > 0.0)?;
        let mut waits: Vec<f64> = some.iter().map(|(n, ms)| ms - n * per_token).collect();
        Some(Fit {
            wait_ms: quantile(&mut waits, 0.5)?.max(0.0),
        })
    }

    /// The decode speed of a call that wrote `tokens` in `ms`; `None` when the wait is most of it.
    fn speed(self, tokens: u64, ms: u64) -> Option<f64> {
        let wrote = ms as f64 - self.wait_ms;
        (wrote >= ms as f64 / 4.0).then(|| rate(tokens, wrote))
    }
}

fn rate(tokens: u64, ms: f64) -> f64 {
    tokens as f64 * 1000.0 / ms
}

/// A model's numbers from its calls.
struct Speed {
    /// Tokens a second of each call that says it.
    decode: Vec<f64>,
    estimated: bool,
    effective: Vec<f64>,
    ttft: Vec<f64>,
}

impl Speed {
    fn of(calls: &[&ModelCall]) -> Speed {
        let live: Vec<f64> = calls
            .iter()
            .filter_map(|c| Some((c.decode_tokens?, c.decode_ms?)))
            .filter(|(n, ms)| *n >= LONG && *ms >= LEAST)
            .map(|(n, ms)| rate(n, ms as f64))
            .collect();
        let waited: Vec<f64> = calls
            .iter()
            .filter_map(|c| Some(c.ttft_ms? as f64))
            .collect();
        let effective = calls
            .iter()
            .filter(|c| c.output >= LONG)
            .filter_map(|c| Some(rate(c.output, c.api_ms.filter(|ms| *ms >= LEAST)? as f64)))
            .collect();
        let mut s = Speed {
            decode: live,
            estimated: false,
            effective,
            ttft: waited,
        };
        if s.decode.len() < FEW {
            let read: Vec<(u64, u64)> = calls
                .iter()
                .filter(|c| !c.live)
                .filter_map(|c| Some((c.output, c.api_ms?)))
                .collect();
            if let Some(fit) = Fit::of(&read) {
                let long = read.iter().filter(|(n, _)| *n >= LONG);
                s.decode
                    .extend(long.filter_map(|(n, ms)| fit.speed(*n, *ms)));
                s.ttft = vec![fit.wait_ms];
                s.estimated = true;
            }
        }
        s
    }
}

/// The turns and the calls of one row.
type Group<'a> = (Vec<&'a Turn>, Vec<&'a ModelCall>);

/// The rows, fastest first; those with too few timed calls after them, most used first.
pub fn board(turns: &[Turn], calls: &[ModelCall]) -> Vec<Value> {
    // by engine and label
    let mut groups: BTreeMap<(String, String), Group<'_>> = BTreeMap::new();
    for t in turns {
        let key = (t.engine.clone(), label(&t.model));
        groups.entry(key).or_default().0.push(t);
    }
    for c in calls {
        let key = (c.engine.clone(), label(&c.model));
        groups.entry(key).or_default().1.push(c);
    }
    let mut rows: Vec<((bool, f64), Value)> = groups
        .into_iter()
        .map(|((engine, label), (ts, cs))| {
            let speed = Speed::of(&cs);
            let timed = speed.decode.len();
            let few = timed < FEW;
            let asked: u64 = cs.iter().map(|c| u64::from(c.calls)).sum();
            let model = cs.last().map(|c| &c.model);
            let model = model.or(ts.last().map(|t| &t.model));
            let tok_s = match few {
                true => Value::Null,
                false => spread(speed.decode, one_decimal),
            };
            let mut ttft = spread(speed.ttft, whole);
            if speed.estimated {
                ttft["p90"] = Value::Null;
            }
            let time = |f: fn(&Turn) -> i64| ts.iter().map(|t| f(t)).sum::<i64>();
            let tokens = |f: fn(&Turn) -> u64| ts.iter().map(|t| f(t)).sum::<u64>();
            let (wall, model_ms) = (time(Turn::wall_ms), time(Turn::model_ms));
            let key = match tok_s["median"].as_f64() {
                Some(m) => (true, m),
                None => (false, asked as f64 + ts.len() as f64),
            };
            (
                key,
                json!({
                    "engine": engine,
                    "model": model,
                    "label": label,
                    "turns": ts.len(),
                    "calls": asked,
                    "timed": timed,
                    "few": few,
                    "estimated": speed.estimated,
                    "tok_s": tok_s,
                    "effective": spread(speed.effective, one_decimal),
                    "ttft_ms": ttft,
                    "wall_ms": wall,
                    "model_ms": model_ms,
                    // a tool's item opens while its arguments are still being written
                    "tool_ms": time(|t| t.tool_ms).min(wall - model_ms),
                    "tokens": {
                        "input": tokens(|t| t.input),
                        "output": tokens(|t| t.output),
                        "cache_read": tokens(|t| t.cache_read),
                        "cache_write": tokens(|t| t.cache_write),
                    },
                    "cost_usd": Value::Null,
                }),
            )
        })
        .collect();
    rows.sort_by(|(a, _), (b, _)| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)));
    rows.into_iter().map(|(_, v)| v).collect()
}

/// What `femmed speed` prints for them: one line a row, the ranked ones numbered.
pub fn lines(board: &[Value]) -> Vec<String> {
    let mut rank = 0;
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    board
        .iter()
        .map(|r| {
            let about = if r["estimated"] == true { "~" } else { "" };
            let (place, speed) = match r["tok_s"]["median"].as_f64() {
                Some(m) => {
                    rank += 1;
                    let p90 = r["tok_s"]["p90"].as_f64().unwrap_or(0.0);
                    let speed = format!("{about}{m:.0}");
                    (format!("{rank}."), format!("{speed:>5} tok/s (p90 {p90:.0})"))
                }
                None => (String::new(), format!("few samples ({})", r["timed"])),
            };
            let first = match r["ttft_ms"]["median"].as_f64() {
                Some(ms) => format!("{about}{:.1} s", ms / 1000.0),
                None => "?".to_owned(),
            };
            let effective = match r["effective"]["median"].as_f64() {
                Some(e) => format!("{e:.0}"),
                None => "?".to_owned(),
            };
            format!(
                "{place:>3} {:<30} {:<12} {speed:<22} first token {first:>7}  effective {effective:>4}  {:>6} calls  {:>5} turns  {:>9} out",
                r["label"].as_str().unwrap_or("?"),
                r["engine"].as_str().unwrap_or("?"),
                n(&r["calls"]),
                n(&r["turns"]),
                n(&r["tokens"]["output"])
            )
        })
        .collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A live call that wrote `tokens` in 10 s after a wait of 1 s.
    pub fn call(engine: &str, model: &str, tokens: u64) -> ModelCall {
        ModelCall {
            id: String::new(),
            sid: femme_proto::Id(1),
            at: 0,
            live: true,
            engine: engine.into(),
            model: model.into(),
            effort: None,
            calls: 1,
            api_ms: Some(11_000),
            ttft_ms: Some(1000),
            decode_ms: Some(10_000),
            decode_tokens: Some(tokens),
            output: tokens,
            thinking: None,
            input: 0,
            cache_read: 0,
            cache_write: 0,
        }
    }

    fn many(n: usize, c: &ModelCall) -> Vec<ModelCall> {
        vec![c.clone(); n]
    }

    /// A call as a transcript has it.
    fn read(tokens: u64, api_ms: u64) -> ModelCall {
        ModelCall {
            live: false,
            api_ms: Some(api_ms),
            ttft_ms: None,
            decode_ms: None,
            decode_tokens: None,
            ..call("claude", "claude-opus-5-6", tokens)
        }
    }

    #[test]
    fn rows_are_ranked_by_decode_speed_and_few_samples_come_last() {
        let mut calls = many(20, &call("claude", "claude-opus-5-6", 1100));
        calls.extend(many(20, &call("claude", "claude-sonnet-5-6", 1600)));
        // short calls are the first token's time more than the writing's
        calls.extend(many(300, &call("claude", "claude-sonnet-5-6", 150)));
        calls.extend(many(
            2,
            &call("antigravity", "gemini-4-carbon-high", 99_000),
        ));
        calls.extend(many(5, &call("codex", "gpt-6.1-terra", 500)));
        // the same model by two providers' names is one row
        calls.extend(many(10, &call("pi", "opengateway/deepseek/v4", 3000)));
        calls.extend(many(10, &call("pi", "deepseek/v4", 3000)));
        let b = board(&[], &calls);
        let order: Vec<_> = b.iter().map(|r| r["label"].as_str().unwrap()).collect();
        let want = [
            "v4",
            "sonnet 5.6",
            "opus 5.6",
            "terra 6.1",
            "gemini-4-carbon-high",
        ];
        assert_eq!(order, want);
        assert_eq!(b[1]["tok_s"], json!({"median": 160.0, "p90": 160.0}));
        assert_eq!(b[1]["effective"]["median"], json!(145.5));
        assert_eq!((&b[1]["calls"], &b[1]["timed"]), (&json!(320), &json!(20)));
        assert_eq!(
            (&b[1]["few"], &b[1]["estimated"]),
            (&json!(false), &json!(false))
        );
        assert_eq!((&b[4]["few"], &b[4]["tok_s"]), (&json!(true), &Value::Null));
        let l = lines(&b);
        assert!(l[1].starts_with(" 2. sonnet 5.6"), "{}", l[1]);
        assert!(l[4].starts_with("    gemini-4-carbon-high"), "{}", l[4]);
        assert!(l[4].contains("few samples (2)"), "{}", l[4]);
    }

    /// 0.8 s of waiting and 125 tokens a second, with calls that hung and calls of a few tokens.
    #[test]
    fn a_transcripts_calls_give_the_speed_without_the_wait() {
        let mut calls: Vec<_> = (1..=60)
            .map(|i| read(i * 50, 800 + i * 50 * 8 + (i % 7) * 20))
            .collect();
        calls.extend(many(4, &read(300, 90_000)));
        let r = &board(&[], &calls)[0];
        assert_eq!((&r["estimated"], &r["few"]), (&json!(true), &json!(false)));
        let near = |v: &Value, want: f64| (v.as_f64().unwrap() - want).abs() <= want * 0.05;
        assert!(near(&r["tok_s"]["median"], 125.0), "{r}");
        assert!(near(&r["ttft_ms"]["median"], 860.0), "{r}");
        assert!(r["ttft_ms"]["p90"].is_null());
        let l = lines(std::slice::from_ref(r));
        assert!(l[0].contains(" ~12"), "{}", l[0]);
        // 20 calls timed live, and the estimate is no longer needed
        calls.extend(many(20, &call("claude", "claude-opus-5-6", 1400)));
        let r = &board(&[], &calls)[0];
        assert_eq!((&r["estimated"], &r["timed"]), (&json!(false), &json!(20)));
        assert_eq!(r["tok_s"]["median"], json!(140.0));
        assert_eq!(r["ttft_ms"], json!({"median": 1000, "p90": 1000}));
    }

    #[test]
    fn calls_that_cannot_say_a_speed_give_none() {
        // all as long as each other: no telling the wait from the writing
        let r = &board(&[], &many(50, &read(500, 5000)))[0];
        assert_eq!((&r["few"], &r["tok_s"]), (&json!(true), &Value::Null));
        assert_eq!(r["effective"]["median"], json!(100.0));
        assert!(board(&[], &[]).is_empty());
    }

    #[test]
    fn a_rows_time_is_its_turns_and_tools_do_not_overlap_the_model() {
        let turn = |api_ms| Turn {
            engine: "claude".into(),
            model: "claude-opus-5-6".into(),
            start: 0,
            end: 10_000,
            tool_ms: 7000,
            api_ms,
            input: 1,
            output: 500,
            cache_read: 2,
            cache_write: 3,
        };
        let r = &board(&[turn(Some(6000)), turn(None)], &[])[0];
        let time = |k: &str| r[k].as_i64().unwrap();
        assert_eq!((time("wall_ms"), time("model_ms")), (20_000, 9000));
        assert_eq!(time("tool_ms"), 11_000);
        assert_eq!(
            (&r["turns"], &r["tokens"]["output"]),
            (&json!(2), &json!(1000))
        );
        assert_eq!((&r["calls"], &r["few"]), (&json!(0), &json!(true)));
    }
}
