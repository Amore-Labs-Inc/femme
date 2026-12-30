//! The throughput panel's pure half: the daemon's answer to `GET /api/throughput/<days>` (a
//! `Req::BoardApi` call), and the words the panel shows for it (`140 tok/s`, `first 1.3 s`,
//! `effective 109`, `1h 05m`, `12.4k`). No clock is read here: the callers pass now in.
//!
//! A daemon from before the count per model call sends no `calls`, `few`, `estimated` or
//! `effective`: its rows are ranked and drawn as they always were ([`ModelRow::per_call`]).
// ponytail: the fields mirror the box's JSON, documented in docs/router.md
#![allow(missing_docs)]

use femme_proto::rpc::Resp;
use serde::{Deserialize, Deserializer};

/// The periods the header switches between.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Period {
    /// The last day.
    Day,
    /// The last seven days: the one shown first.
    #[default]
    Week,
    /// The last thirty days.
    Month,
    /// Every turn FEMME has.
    All,
}

impl Period {
    /// Every period, in the order of the switch.
    pub const ALL: [Period; 4] = [Period::Day, Period::Week, Period::Month, Period::All];

    /// The `days` the daemon is asked for; 0 is all time.
    pub fn days(self) -> u32 {
        match self {
            Period::Day => 1,
            Period::Week => 7,
            Period::Month => 30,
            Period::All => 0,
        }
    }

    /// The switch's word for it.
    pub fn label(self) -> &'static str {
        match self {
            Period::Day => "1d",
            Period::Week => "7d",
            Period::Month => "30d",
            Period::All => "all",
        }
    }

    /// The route asked for this period.
    pub fn path(self) -> String {
        format!("/api/throughput/{}", self.days())
    }
}

/// A number that may come as `null`: read as 0.
fn num<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(Option::<f64>::deserialize(d)?.unwrap_or(0.0))
}

/// A median and its 90th percentile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Stat {
    pub median: Option<f64>,
    pub p90: Option<f64>,
}

/// Token totals of one model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Tokens {
    #[serde(deserialize_with = "num")]
    pub input: f64,
    #[serde(deserialize_with = "num")]
    pub output: f64,
    #[serde(deserialize_with = "num")]
    pub cache_read: f64,
    #[serde(deserialize_with = "num")]
    pub cache_write: f64,
}

/// One model's row of the leaderboard.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ModelRow {
    /// `claude`, `codex`, `pi`, `antigravity`, `opencode` or `qwen`.
    pub engine: String,
    /// As the engine names it; `?` when unknown.
    pub model: String,
    /// The short name for the row.
    pub label: String,
    /// Turns counted.
    #[serde(deserialize_with = "num")]
    pub turns: f64,
    /// Model calls in the period; `None` from a daemon that counted per turn.
    pub calls: Option<f64>,
    /// The model calls `tok_s` rests on.
    pub timed: Option<f64>,
    /// Too few timed calls for a speed: not ranked, no bar.
    pub few: bool,
    /// `tok_s` and `ttft_ms` were worked out from the CLI's transcripts, which do not say when the
    /// first token came.
    pub estimated: bool,
    /// Output tokens a second while the model writes, first token to last: a median over model
    /// calls (over turns from an older daemon). `None` when nothing could be measured.
    pub tok_s: Option<Stat>,
    /// Output tokens a second from the request on, the wait for the first token included.
    pub effective: Option<Stat>,
    /// Request to first token, ms.
    pub ttft_ms: Option<Stat>,
    #[serde(deserialize_with = "num")]
    pub wall_ms: f64,
    #[serde(deserialize_with = "num")]
    pub model_ms: f64,
    #[serde(deserialize_with = "num")]
    pub tool_ms: f64,
    pub tokens: Tokens,
    /// Only for pay-per-use models.
    pub cost_usd: Option<f64>,
}

impl ModelRow {
    /// The row's key, for remembering which rows are open.
    pub fn key(&self) -> String {
        format!("{}/{}", self.engine, self.model)
    }

    /// The name shown: the label, else the model.
    pub fn name(&self) -> &str {
        if self.label.trim().is_empty() {
            &self.model
        } else {
            &self.label
        }
    }

    /// The speed the row is ranked by and its bar shows; `None` with too few samples.
    pub fn median(&self) -> Option<f64> {
        self.tok_s.and_then(|s| s.median).filter(|_| !self.few)
    }

    /// Whether the daemon counted per model call, not per turn as older ones did.
    pub fn per_call(&self) -> bool {
        self.calls.is_some()
    }

    /// `≈` before a number that was worked out, not measured.
    fn about(&self) -> &'static str {
        if self.estimated {
            "≈"
        } else {
            ""
        }
    }
}

/// One Exposure Inference server.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Server {
    pub backend: String,
    pub model: String,
    #[serde(deserialize_with = "num")]
    pub requests: f64,
    #[serde(deserialize_with = "num")]
    pub errors: f64,
    pub tps: Option<Stat>,
    pub ms: Option<Stat>,
    #[serde(deserialize_with = "num")]
    pub tokens_in: f64,
    #[serde(deserialize_with = "num")]
    pub tokens_out: f64,
    #[serde(deserialize_with = "num")]
    pub tokens_cached: f64,
}

/// Exposure Inference's own numbers.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Exposure {
    #[serde(deserialize_with = "num")]
    pub requests: f64,
    /// Fastest first.
    pub servers: Vec<Server>,
}

/// The daemon's whole answer.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Throughput {
    /// The period it covers; 0 is all time.
    pub days: u32,
    /// Unix ms of the daemon's count.
    pub updated_at: Option<i64>,
    pub models: Vec<ModelRow>,
    /// `None` when Exposure's numbers are unknown.
    pub exposure: Option<Exposure>,
    /// Sources that failed.
    pub errors: Vec<String>,
}

/// What a call came back with.
#[derive(Debug, PartialEq)]
pub enum Fetched {
    Data(Throughput),
    /// The daemon does not know the route: its FEMME is older than the app.
    Old,
    /// Why there is nothing.
    Failed(String),
}

/// The daemon's answer to a throughput call, read.
pub fn fetched(answer: Result<Resp, String>) -> Fetched {
    match answer {
        Ok(Resp::BoardApi { status: 404, .. }) => Fetched::Old,
        Ok(Resp::BoardApi { status, body }) if (200..300).contains(&status) => match parse(&body) {
            Ok(t) => Fetched::Data(t),
            Err(e) => Fetched::Failed(e),
        },
        Ok(Resp::BoardApi { status, body }) => {
            Fetched::Failed(crate::accounts::model::error_text(status, &body))
        }
        Ok(_) => Fetched::Failed("the daemon answered something else".into()),
        Err(e) => Fetched::Failed(e),
    }
}

/// The JSON body of `GET /api/throughput`.
pub fn parse(body: &str) -> Result<Throughput, String> {
    serde_json::from_str(body).map_err(|e| format!("unreadable answer: {e}"))
}

/// The models, fastest first, each with its rank from 1. Models with no speed come last, in the
/// daemon's order; one with too few samples has no rank.
pub fn ranked(models: &[ModelRow]) -> Vec<(Option<usize>, &ModelRow)> {
    let mut rows: Vec<&ModelRow> = models.iter().collect();
    rows.sort_by(|a, b| match (a.median(), b.median()) {
        (Some(x), Some(y)) => y.total_cmp(&x),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
    let mut rank = 0;
    rows.into_iter()
        .map(|r| {
            rank += usize::from(!r.few);
            ((!r.few).then_some(rank), r)
        })
        .collect()
}

/// The highest median among `values`, for scaling bars.
pub fn fastest(values: impl IntoIterator<Item = Option<f64>>) -> f64 {
    values
        .into_iter()
        .flatten()
        .filter(|v| v.is_finite())
        .fold(0.0, f64::max)
}

/// The width of a bar: `value` against `max`, between 0 and 1.
pub fn bar(value: Option<f64>, max: f64) -> f32 {
    match value {
        Some(v) if max > 0.0 && v.is_finite() => (v / max).clamp(0.0, 1.0) as f32,
        _ => 0.0,
    }
}

/// A speed, without its unit: `31`, under ten with a decimal `4.2`.
fn rate(v: f64) -> String {
    if v < 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.0}")
    }
}

/// A span of time: `850 ms`, `4.1 s`, `42 s`, `3m 05s`, `1h 05m`, `2d 03h`.
pub fn duration(ms: f64) -> String {
    let ms = if ms.is_finite() { ms.max(0.0) } else { 0.0 };
    if ms < 1000.0 {
        return format!("{ms:.0} ms");
    }
    let secs = ms / 1000.0;
    if secs < 10.0 {
        return format!("{secs:.1} s");
    }
    let s = secs.round() as u64;
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else if s < 86_400 {
        format!("{}h {:02}m", s / 3600, s % 3600 / 60)
    } else {
        format!("{}d {:02}h", s / 86_400, s % 86_400 / 3600)
    }
}

/// A token count: `950`, `12.4k`, `50k`, `340k`, `1.2M`, `3.4B`.
pub fn count(n: f64) -> String {
    let n = if n.is_finite() { n.max(0.0) } else { 0.0 };
    let scaled = |v: f64, unit: &str| {
        if v < 100.0 {
            let one = format!("{v:.1}");
            format!("{}{unit}", one.strip_suffix(".0").unwrap_or(&one))
        } else {
            format!("{v:.0}{unit}")
        }
    };
    if n < 1000.0 {
        format!("{n:.0}")
    } else if n < 999_950.0 {
        scaled(n / 1e3, "k")
    } else if n < 999_950_000.0 {
        scaled(n / 1e6, "M")
    } else {
        scaled(n / 1e9, "B")
    }
}

/// A whole number of things: `1 turn`, `3,445 turns`.
fn things(n: f64, one: &str) -> String {
    let n = n.max(0.0).round() as u64;
    let s = if n == 1 { "" } else { "s" };
    format!("{} {one}{s}", whole(n))
}

/// `15390` as `15,390`.
fn whole(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A dollar amount: `$12.34`, `<$0.01`.
pub fn cost(usd: f64) -> String {
    if usd > 0.0 && usd < 0.005 {
        "<$0.01".into()
    } else {
        format!("${usd:.2}")
    }
}

/// The line under the title that says what the bars are; nothing over an older daemon's rows,
/// whose speed was per turn.
pub fn legend(t: &Throughput) -> Option<&'static str> {
    t.models
        .iter()
        .any(ModelRow::per_call)
        .then_some("speed while writing, median per model call")
}

/// The caption of a row, in the parts that stay whole when it has to wrap: `140 tok/s`,
/// `first 1.3 s`, `effective 109`. Joined by ` · ` they fit the panel's default width on one line.
pub fn caption(m: &ModelRow) -> Vec<String> {
    let about = m.about();
    let mut parts = vec![match m.median() {
        _ if m.few => "few samples".into(),
        Some(v) => format!("{about}{} tok/s", rate(v)),
        None => "— tok/s".into(),
    }];
    if let Some(ms) = m.ttft_ms.and_then(|s| s.median) {
        parts.push(format!("first {about}{}", duration(ms)));
    }
    if let Some(v) = m.effective.and_then(|s| s.median) {
        parts.push(format!("effective {}", rate(v)));
    }
    parts
}

/// The lines an open row adds: the slow and fast ends of its numbers, what they rest on, where the
/// time went, the tokens, the cost when there is one, and why a number is marked or missing.
pub fn details(m: &ModelRow) -> Vec<String> {
    let about = m.about();
    let p90 = |s: Option<Stat>| s.and_then(|s| s.p90);
    let mut lines = Vec::new();
    if let Some(v) = p90(m.tok_s).filter(|_| !m.few) {
        let of = if m.per_call() { "calls" } else { "turns" };
        lines.push(format!(
            "fastest 10% of {of}: {about}{} tok/s and up",
            rate(v)
        ));
    }
    if let Some(v) = m.effective.and_then(|s| s.median) {
        lines.push(format!("effective: {} tok/s, waiting included", rate(v)));
    }
    if let Some(v) = p90(m.effective) {
        lines.push(format!("effective, fastest 10%: {} tok/s and up", rate(v)));
    }
    if let Some(ms) = p90(m.ttft_ms) {
        lines.push(format!(
            "slowest 10% of first tokens: {about}{} and up",
            duration(ms)
        ));
    }
    if let Some(calls) = m.calls {
        let timed = m.timed.map_or(String::new(), |t| {
            format!(", {} of them timed", whole(t.max(0.0).round() as u64))
        });
        lines.push(format!("{}{timed}", things(calls, "model call")));
    }
    lines.push(things(m.turns, "turn"));
    let t = &m.tokens;
    lines.push(format!(
        "model {} · tools {} · total {}",
        duration(m.model_ms),
        duration(m.tool_ms),
        duration(m.wall_ms)
    ));
    lines.push(format!(
        "tokens in {} · out {}",
        count(t.input),
        count(t.output)
    ));
    lines.push(format!(
        "cached tokens read {} · written {}",
        count(t.cache_read),
        count(t.cache_write)
    ));
    if let Some(usd) = m.cost_usd {
        lines.push(format!("cost {}", cost(usd)));
    }
    if m.few {
        lines.push("not ranked: fewer than 20 timed calls".into());
    }
    if m.estimated {
        lines.push("≈ estimated: the log has no first-token time".into());
    }
    lines
}

/// One Exposure server's line: `16 req · 43 tok/s · 16 s · in 235k · out 3.2k · cached 117k`,
/// then `· 2 errors` when there were any.
pub fn server_line(s: &Server) -> String {
    let mut parts = vec![format!("{:.0} req", s.requests.max(0.0))];
    if let Some(m) = s.tps.and_then(|t| t.median) {
        parts.push(format!("{} tok/s", rate(m)));
    }
    if let Some(m) = s.ms.and_then(|t| t.median) {
        parts.push(duration(m));
    }
    parts.push(format!(
        "in {} · out {} · cached {}",
        count(s.tokens_in),
        count(s.tokens_out),
        count(s.tokens_cached)
    ));
    if s.errors >= 1.0 {
        let n = s.errors.round() as u64;
        parts.push(if n == 1 {
            "1 error".into()
        } else {
            format!("{n} errors")
        });
    }
    parts.join(" · ")
}

/// The sources that failed, on one line: `couldn't read exposure: HTTP 404 · …`.
pub fn errors_line(t: &Throughput) -> Option<String> {
    let errs: Vec<&str> = t
        .errors
        .iter()
        .map(|e| e.trim())
        .filter(|e| !e.is_empty())
        .collect();
    (!errs.is_empty()).then(|| format!("couldn't read {}", errs.join(" · ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = r#"{
      "days": 7, "updated_at": 1797780000000,
      "models": [
        {"engine": "claude", "model": "claude-opus-5-5", "label": "opus 5.5", "turns": 120,
         "tok_s": {"median": 31.2, "p90": 55.0}, "ttft_ms": {"median": 2100, "p90": 6000},
         "wall_ms": 7200000, "model_ms": 5400000, "tool_ms": 1800000,
         "tokens": {"input": 120000, "output": 340000, "cache_read": 9000000, "cache_write": 50000},
         "cost_usd": null},
        {"engine": "pi", "model": "?", "label": "", "turns": 3, "tok_s": null, "ttft_ms": null,
         "wall_ms": 1000, "model_ms": 1000, "tool_ms": 0,
         "tokens": {"input": 10, "output": null, "cache_read": 0, "cache_write": 0},
         "cost_usd": 0.42},
        {"engine": "codex", "model": "gpt-6", "label": "gpt 6", "turns": 1,
         "tok_s": {"median": 62.4, "p90": null}, "ttft_ms": {"median": 900, "p90": 900},
         "wall_ms": 0, "model_ms": 0, "tool_ms": 0, "tokens": {}, "cost_usd": null}
      ],
      "exposure": {"requests": 16, "servers": [
        {"backend": "qwen4-burst-od-use2", "model": "qwen4-35b-a3b", "requests": 16, "errors": 0,
         "tps": {"median": 43.3, "p90": 51.0}, "ms": {"median": 15570, "p90": 40000},
         "tokens_in": 234511, "tokens_out": 3191, "tokens_cached": 116952}
      ]},
      "errors": ["exposure: HTTP 404", " "]
    }"#;

    /// What a daemon that counts per model call answers.
    const NEW: &str = r#"{
      "days": 30, "updated_at": 1797780000000,
      "models": [
        {"engine": "claude", "model": "claude-opus-5-6", "label": "opus 5.6",
         "turns": 3445, "calls": 15390, "timed": 12926, "few": false, "estimated": false,
         "tok_s": {"median": 139.6, "p90": 175.0}, "effective": {"median": 109.2, "p90": 131.0},
         "ttft_ms": {"median": 1283, "p90": null},
         "wall_ms": 7200000, "model_ms": 5400000, "tool_ms": 1800000,
         "tokens": {"input": 120000, "output": 340000, "cache_read": 9000000, "cache_write": 50000},
         "cost_usd": null},
        {"engine": "codex", "model": "astra-6.3", "label": "astra 6.3",
         "turns": 312, "calls": 2100, "timed": 640, "few": false, "estimated": true,
         "tok_s": {"median": 86.6, "p90": 120.0}, "effective": {"median": 24.1, "p90": null},
         "ttft_ms": {"median": 3900, "p90": 12000}, "tokens": {}, "cost_usd": null},
        {"engine": "codex", "model": "terra-6.1", "label": "terra 6.1",
         "turns": 2, "calls": 4, "timed": 2, "few": true, "estimated": false,
         "tok_s": null, "effective": {"median": 10.6, "p90": null},
         "ttft_ms": {"median": 7000, "p90": null}, "tokens": {}, "cost_usd": null},
        {"engine": "codex", "model": "luna-6", "label": "luna 6",
         "turns": 1, "calls": 1, "timed": 0, "few": true, "estimated": false,
         "tok_s": null, "effective": null, "ttft_ms": null, "tokens": {}, "cost_usd": null}
      ],
      "exposure": null, "errors": []
    }"#;

    /// The sample answer of `FEMME_SPEED_FIXTURE`.
    const FIXTURE: &str = include_str!("fixture.json");

    fn order(t: &Throughput) -> Vec<(Option<usize>, &str)> {
        ranked(&t.models)
            .into_iter()
            .map(|(i, m)| (i, m.name()))
            .collect()
    }

    #[test]
    fn parses_the_contract() {
        let t = parse(BODY).unwrap();
        assert_eq!(t.days, 7);
        assert_eq!(t.models.len(), 3);
        assert_eq!(t.models[0].tokens.cache_read, 9_000_000.0);
        assert_eq!(t.models[1].tok_s, None);
        assert_eq!(t.models[1].tokens.output, 0.0);
        assert_eq!(t.models[1].cost_usd, Some(0.42));
        assert_eq!(
            t.exposure.as_ref().unwrap().servers[0].tokens_cached,
            116_952.0
        );
        assert!(parse(r#"{"models": [], "exposure": null}"#)
            .unwrap()
            .exposure
            .is_none());
        assert!(parse("nope").unwrap_err().starts_with("unreadable answer"));
    }

    #[test]
    fn fetched_reads_status() {
        let ok = |status, body: &str| {
            fetched(Ok(Resp::BoardApi {
                status,
                body: body.into(),
            }))
        };
        assert_eq!(ok(404, ""), Fetched::Old);
        assert!(matches!(ok(200, BODY), Fetched::Data(_)));
        assert!(matches!(ok(500, "boom"), Fetched::Failed(_)));
        assert_eq!(fetched(Err("gone".into())), Fetched::Failed("gone".into()));
    }

    #[test]
    fn periods() {
        assert_eq!(Period::default(), Period::Week);
        assert_eq!(Period::All.path(), "/api/throughput/0");
        assert_eq!(Period::Day.path(), "/api/throughput/1");
        let labels: Vec<_> = Period::ALL.iter().map(|p| p.label()).collect();
        assert_eq!(labels, ["1d", "7d", "30d", "all"]);
    }

    #[test]
    fn ranks_fastest_first_unmeasured_last() {
        assert_eq!(
            order(&parse(BODY).unwrap()),
            [(Some(1), "gpt 6"), (Some(2), "opus 5.5"), (Some(3), "?")]
        );
        // too few samples: no rank and the end of the list, whatever speed came along
        let mut t = parse(NEW).unwrap();
        assert_eq!(
            order(&t),
            [
                (Some(1), "opus 5.6"),
                (Some(2), "astra 6.3"),
                (None, "terra 6.1"),
                (None, "luna 6")
            ]
        );
        t.models[2].tok_s = Some(Stat {
            median: Some(990.0),
            p90: None,
        });
        t.models.rotate_left(2);
        assert_eq!(
            order(&t),
            [
                (Some(1), "opus 5.6"),
                (Some(2), "astra 6.3"),
                (None, "terra 6.1"),
                (None, "luna 6")
            ]
        );
        assert_eq!(fastest(t.models.iter().map(ModelRow::median)), 139.6);
    }

    #[test]
    fn bars_scale_to_the_fastest() {
        let t = parse(BODY).unwrap();
        let max = fastest(t.models.iter().map(|m| m.median()));
        assert_eq!(max, 62.4);
        assert_eq!(bar(Some(62.4), max), 1.0);
        assert!((bar(Some(31.2), max) - 0.5).abs() < 1e-6);
        assert_eq!(bar(None, max), 0.0);
        assert_eq!(bar(Some(5.0), 0.0), 0.0);
        assert_eq!(bar(Some(500.0), 100.0), 1.0);
        assert_eq!(fastest([None, Some(f64::NAN)]), 0.0);
    }

    #[test]
    fn durations() {
        assert_eq!(duration(850.0), "850 ms");
        assert_eq!(duration(2100.0), "2.1 s");
        assert_eq!(duration(42_400.0), "42 s");
        assert_eq!(duration(185_000.0), "3m 05s");
        assert_eq!(duration(3_900_000.0), "1h 05m");
        assert_eq!(duration(7_200_000.0), "2h 00m");
        assert_eq!(duration(97_200_000.0), "1d 03h");
        assert_eq!(duration(-5.0), "0 ms");
        assert_eq!(duration(f64::NAN), "0 ms");
    }

    #[test]
    fn counts() {
        assert_eq!(count(950.0), "950");
        assert_eq!(count(12_400.0), "12.4k");
        assert_eq!(count(340_000.0), "340k");
        assert_eq!(count(999_999.0), "1M");
        assert_eq!(count(50_000.0), "50k");
        assert_eq!(count(1_200_000.0), "1.2M");
        assert_eq!(count(9_000_000.0), "9M");
        assert_eq!(count(3_400_000_000.0), "3.4B");
        assert_eq!(things(1.0, "turn"), "1 turn");
        assert_eq!(things(120.0, "turn"), "120 turns");
        assert_eq!(things(15_390.0, "model call"), "15,390 model calls");
        assert_eq!(whole(1_234_567), "1,234,567");
        assert_eq!(cost(0.42), "$0.42");
        assert_eq!(cost(0.001), "<$0.01");
    }

    #[test]
    fn an_older_daemons_rows_in_words() {
        let t = parse(BODY).unwrap();
        assert_eq!(legend(&t), None, "its speed was per turn");
        assert!(t.models.iter().all(|m| !m.few && !m.estimated));
        assert_eq!(caption(&t.models[0]).join(" · "), "31 tok/s · first 2.1 s");
        assert_eq!(caption(&t.models[1]), ["— tok/s"]);
        assert_eq!(
            details(&t.models[0]),
            [
                "fastest 10% of turns: 55 tok/s and up",
                "slowest 10% of first tokens: 6.0 s and up",
                "120 turns",
                "model 1h 30m · tools 30m 00s · total 2h 00m",
                "tokens in 120k · out 340k",
                "cached tokens read 9M · written 50k",
            ]
        );
        assert_eq!(details(&t.models[1]).last().unwrap(), "cost $0.42");
        assert_eq!(t.models[1].name(), "?");
        assert_eq!(t.models[0].key(), "claude/claude-opus-5-5");
    }

    #[test]
    fn rows_in_words() {
        let t = parse(NEW).unwrap();
        assert_eq!(
            legend(&t),
            Some("speed while writing, median per model call")
        );
        let measured = &t.models[0];
        assert_eq!(
            (measured.calls, measured.timed),
            (Some(15390.0), Some(12926.0))
        );
        assert_eq!(
            caption(measured).join(" · "),
            "140 tok/s · first 1.3 s · effective 109"
        );
        assert_eq!(
            details(measured),
            [
                "fastest 10% of calls: 175 tok/s and up",
                "effective: 109 tok/s, waiting included",
                "effective, fastest 10%: 131 tok/s and up",
                "15,390 model calls, 12,926 of them timed",
                "3,445 turns",
                "model 1h 30m · tools 30m 00s · total 2h 00m",
                "tokens in 120k · out 340k",
                "cached tokens read 9M · written 50k",
            ]
        );
    }

    #[test]
    fn estimated_numbers_are_marked() {
        let m = &parse(NEW).unwrap().models[1];
        assert_eq!(
            caption(m).join(" · "),
            "≈87 tok/s · first ≈3.9 s · effective 24"
        );
        let lines = details(m);
        assert_eq!(lines[0], "fastest 10% of calls: ≈120 tok/s and up");
        assert!(lines.contains(&"slowest 10% of first tokens: ≈12 s and up".into()));
        assert_eq!(
            lines.last().unwrap(),
            "≈ estimated: the log has no first-token time"
        );
    }

    #[test]
    fn few_samples_have_no_speed() {
        let t = parse(NEW).unwrap();
        assert_eq!(
            caption(&t.models[2]).join(" · "),
            "few samples · first 7.0 s · effective 11"
        );
        assert_eq!(caption(&t.models[3]), ["few samples"]);
        let lines = details(&t.models[3]);
        assert_eq!(lines[0], "1 model call, 0 of them timed");
        assert_eq!(
            lines.last().unwrap(),
            "not ranked: fewer than 20 timed calls"
        );
    }

    /// A line of the panel at its default width (380 px, less its rules, the row's padding and the
    /// indent under the name) holds 46 characters of the 12 px mono, 7.2 px each.
    #[test]
    fn a_row_fits_the_default_width() {
        let t = parse(FIXTURE).unwrap();
        assert!(t.models.len() > 20);
        for m in &t.models {
            for line in details(m).into_iter().chain([caption(m).join(" · ")]) {
                assert!(line.chars().count() <= 46, "{line}");
            }
        }
    }

    #[test]
    fn exposure_and_errors() {
        let t = parse(BODY).unwrap();
        let mut s = t.exposure.unwrap().servers[0].clone();
        assert_eq!(
            server_line(&s),
            "16 req · 43 tok/s · 16 s · in 235k · out 3.2k · cached 117k"
        );
        s.errors = 2.0;
        assert!(server_line(&s).ends_with("· 2 errors"));
        let t = parse(BODY).unwrap();
        assert_eq!(
            errors_line(&t).as_deref(),
            Some("couldn't read exposure: HTTP 404")
        );
        assert_eq!(errors_line(&Throughput::default()), None);
    }
}
