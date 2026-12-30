//! pi: `turn_start` right before each request, then the message as it grows. A tool's arguments are
//! streamed with the rest, so they are writing, not tool time.

use serde_json::Value;

use super::{has, json, num, span, Call, Decode};

#[derive(Debug, Default)]
pub(super) struct Meter {
    asked: Option<i64>,
    /// The first and the last update of the message being written.
    seen: Option<(i64, i64)>,
}

impl Meter {
    pub fn line(&mut self, now: i64, line: &[u8]) -> Option<Call> {
        if has(line, r#""type":"message_update""#) {
            self.seen = Some((self.seen.map_or(now, |s| s.0), now));
            return None;
        }
        if has(line, r#""type":"turn_start""#) {
            (self.asked, self.seen) = (Some(now), None);
            return None;
        }
        if !has(line, r#""type":"message_end""#) || !has(line, r#""role":"assistant""#) {
            return None;
        }
        let (asked, seen) = (self.asked.take(), self.seen.take());
        let v = json(line)?;
        let mut call = of_message(&v["message"])?;
        call.at = now;
        call.api_ms = asked.map(|a| span(a, now));
        if let Some((first, _)) = seen {
            call.ttft_ms = asked.map(|a| span(a, first));
            call.decode = Some(Decode {
                tokens: call.output,
                ms: span(first, now),
            });
        }
        Some(call)
    }
}

/// The call an assistant message is, without the times seen on the stream: pi's session file holds the
/// same message, with pi's own `durationMs` from the request to the end.
pub fn of_message(m: &Value) -> Option<Call> {
    let u = &m["usage"];
    let output = num(&u["output"]);
    if m["role"] != "assistant" || output == 0 {
        return None;
    }
    let started = m["timestamp"].as_i64()?;
    let took = m["durationMs"].as_u64();
    let id = match m["responseId"].as_str() {
        Some(id) if !id.is_empty() => format!("pi:{id}"),
        _ => format!("pi:{started}:{output}"),
    };
    let model = m["model"].as_str()?;
    Some(Call {
        id,
        at: started.saturating_add_unsigned(took.unwrap_or(0)),
        model: Some(match m["provider"].as_str() {
            Some(p) => format!("{p}/{model}"),
            None => model.to_owned(),
        }),
        calls: 1,
        api_ms: took,
        output,
        thinking: u["reasoning"].as_u64(),
        input: num(&u["input"]),
        cache_read: num(&u["cacheRead"]),
        cache_write: num(&u["cacheWrite"]),
        ..Call::default()
    })
}
