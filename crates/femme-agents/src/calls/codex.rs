//! Codex's app server. A call's tokens come in `thread/tokenUsage/updated`, which is sent once the
//! tool the call asked for has run: the call ended when the tool started. A tool's arguments are not
//! streamed, so a call that ends in one has no decode time, only the whole.

use serde_json::Value;

use super::{has, json, num, span, Call, Decode};

#[derive(Debug, Default)]
pub(super) struct Meter {
    asked: Option<i64>,
    /// The turn's own message has not been read yet.
    fresh: bool,
    /// The first and the last sign of thinking or text.
    seen: Option<(i64, i64)>,
    /// When the first tool of this call started.
    tool: Option<i64>,
    /// The call searched the web while it ran: that time is in it.
    searched: bool,
}

impl Meter {
    pub fn line(&mut self, now: i64, line: &[u8], main: Option<&str>) -> Option<Call> {
        if !has(line, r#""method":""#) {
            return None;
        }
        let v = json(line)?;
        let p = &v["params"];
        // a subagent's thread writes on the same stream
        if let (Some(main), Some(thread)) = (main, p["threadId"].as_str()) {
            if main != thread {
                return None;
            }
        }
        let item = p["item"]["type"].as_str().unwrap_or_default();
        match v["method"].as_str()? {
            "turn/started" => {
                *self = Meter {
                    asked: Some(now),
                    fresh: true,
                    ..Meter::default()
                }
            }
            "turn/completed" => *self = Meter::default(),
            "item/started" => match item {
                "reasoning" | "agentMessage" => self.saw(now),
                "webSearch" => self.searched = true,
                "userMessage" | "plan" | "contextCompaction" | "subAgentActivity" => {}
                _ => self.tool = self.tool.or(Some(now)),
            },
            "item/completed" => match item {
                "reasoning" | "agentMessage" => self.saw(now),
                // the message the turn answers is read once Codex itself is up; a later one is a steer
                "userMessage" if std::mem::take(&mut self.fresh) => self.asked = Some(now),
                _ => {}
            },
            "item/agentMessage/delta"
            | "item/reasoning/summaryTextDelta"
            | "item/reasoning/textDelta" => self.saw(now),
            "thread/tokenUsage/updated" => return self.ended(now, p),
            _ => {}
        }
        None
    }

    fn saw(&mut self, now: i64) {
        // what a message does after the tool started is no longer this call's writing
        if self.tool.is_none() {
            self.seen = Some((self.seen.map_or(now, |s| s.0), now));
        }
    }

    fn ended(&mut self, now: i64, p: &Value) -> Option<Call> {
        let was = std::mem::take(self);
        // the next request goes out now, if there is one
        self.asked = Some(now);
        // the numbers of an earlier run, said again when a thread is resumed
        let asked = was.asked?;
        let u = &p["tokenUsage"]["last"];
        let output = num(&u["outputTokens"]);
        if output == 0 || was.searched {
            return None;
        }
        let last = was.tool.or(was.seen.map(|s| s.1)).unwrap_or(now);
        let first = was.seen.map(|s| s.0);
        let cached = num(&u["cachedInputTokens"]);
        Some(Call {
            id: call_id(
                p["turnId"].as_str()?,
                num(&p["tokenUsage"]["total"]["totalTokens"]),
            ),
            at: last,
            model: None,
            calls: 1,
            api_ms: Some(span(asked, last)),
            ttft_ms: first.map(|f| span(asked, f)),
            decode: first.filter(|_| was.tool.is_none()).map(|f| Decode {
                tokens: output,
                ms: span(f, last),
            }),
            output,
            thinking: u["reasoningOutputTokens"].as_u64(),
            input: num(&u["inputTokens"]).saturating_sub(cached),
            cache_read: cached,
            cache_write: num(&u["cacheWriteInputTokens"]),
        })
    }
}

/// A call's name: its turn and the thread's total after it, which its rollout file has too.
pub fn call_id(turn: &str, total: u64) -> String {
    format!("codex:{turn}:{total}")
}
