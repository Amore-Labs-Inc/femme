//! The three agents behind [`crate::acp`]. The protocol has no word for a model call, so each one's own
//! additions are read: Antigravity counts the turn's tokens after every call, Qwen Code reports every
//! call with its time, and opencode says nothing before the turn's end.

use femme_proto::state::Agent;
use serde_json::Value;

use super::{has, json, num, span, Call, Decode};

#[derive(Debug)]
pub(super) struct Meter {
    agent: Agent,
    scope: String,
    asked: Option<i64>,
    /// The first sign of thinking or text.
    first: Option<i64>,
    /// The first and the last chunk of text.
    text: Option<(i64, i64)>,
    /// The turn's tokens at the last call's end: Antigravity counts on.
    before: Tokens,
    /// A call whose tokens are known, held for one line: a tool call right behind it means that part
    /// of its tokens were the tool's arguments, which are not streamed.
    held: Option<Call>,
    /// opencode's turn so far.
    turn: Call,
}

#[derive(Debug, Default, Clone, Copy)]
struct Tokens {
    output: u64,
    thinking: u64,
    input: u64,
    cache_read: u64,
    cache_write: u64,
}

fn tokens(u: &Value) -> Tokens {
    Tokens {
        output: num(&u["outputTokens"]),
        thinking: num(&u["thoughtTokens"]),
        input: num(&u["inputTokens"]),
        cache_read: num(&u["cachedReadTokens"]),
        cache_write: num(&u["cachedWriteTokens"]),
    }
}

impl Meter {
    pub fn new(agent: Agent, scope: &str) -> Meter {
        Meter {
            agent,
            scope: scope.to_owned(),
            asked: None,
            first: None,
            text: None,
            before: Tokens::default(),
            held: None,
            turn: Call::default(),
        }
    }

    pub fn line(&mut self, now: i64, offset: u64, line: &[u8]) -> Option<Call> {
        // the commands and settings an agent lists are long and say nothing here
        if has(line, r#""available_commands_update""#) || has(line, r#""config_option_update""#) {
            return None;
        }
        let v = json(line)?;
        let id = v["id"].as_str().unwrap_or_default();
        if id.contains(":turn:") {
            *self = Meter::new(self.agent, &self.scope);
            self.asked = Some(now);
            return None;
        }
        let result = &v["result"];
        if result["stopReason"].is_string() {
            let held = self.held.take();
            let turn = match self.agent {
                Agent::Opencode => self.turn_end(now, offset, &result["usage"]),
                _ => None,
            };
            *self = Meter::new(self.agent, &self.scope);
            return held.or(turn);
        }
        let u = &v["params"]["update"];
        let kind = u["sessionUpdate"].as_str()?;
        let mut held = self.held.take();
        match kind {
            "agent_thought_chunk" | "agent_message_chunk" => {
                if u["content"]["text"].as_str().is_some_and(|t| !t.is_empty()) {
                    self.first = self.first.or(Some(now));
                    if kind == "agent_message_chunk" {
                        self.text = Some((self.text.map_or(now, |t| t.0), now));
                    }
                }
                if self.agent == Agent::Qwen {
                    return self.qwen(now, offset, &u["_meta"]);
                }
            }
            "tool_call" => {
                if let Some(h) = &mut held {
                    h.decode = None;
                }
                if self.agent == Agent::Opencode {
                    self.part_end(now);
                    // its text was not all it wrote
                    self.turn.decode = None;
                }
                self.answered(now, u);
            }
            "tool_call_update" => self.answered(now, u),
            "usage_update" if self.agent == Agent::Antigravity => {
                let used = &u["_meta"]["antigravity"]["turnUsage"];
                if used.is_object() {
                    self.held = self.agy(now, offset, tokens(used));
                }
            }
            _ => {}
        }
        held
    }

    /// A tool that is done sends the next request out (Qwen Code says so itself).
    fn answered(&mut self, now: i64, u: &Value) {
        let done = matches!(u["status"].as_str(), Some("completed" | "failed"));
        if done && self.agent != Agent::Qwen {
            self.asked = Some(now);
        }
    }

    /// Antigravity: a call is over and the turn's tokens are `t`. Its thinking comes as a summary once
    /// it is done, so only the text can be timed.
    fn agy(&mut self, now: i64, offset: u64, t: Tokens) -> Option<Call> {
        let was = std::mem::replace(&mut self.before, t);
        let (asked, first, text) = (self.asked.take(), self.first.take(), self.text.take());
        let output = t.output.saturating_sub(was.output);
        let thinking = t.thinking.saturating_sub(was.thinking);
        (output > 0).then(|| Call {
            id: format!("{}:o{offset}", self.scope),
            at: now,
            model: None,
            calls: 1,
            api_ms: asked.map(|a| span(a, now)),
            ttft_ms: asked.zip(first).map(|(a, f)| span(a, f)),
            decode: text.map(|(a, b)| Decode {
                tokens: output.saturating_sub(thinking),
                ms: span(a, b),
            }),
            output,
            thinking: Some(thinking),
            input: t.input.saturating_sub(was.input),
            cache_read: t.cache_read.saturating_sub(was.cache_read),
            cache_write: t.cache_write.saturating_sub(was.cache_write),
        })
    }

    /// Qwen Code: `_meta` of a chunk says when a request went out, and at its end what it took.
    fn qwen(&mut self, now: i64, offset: u64, meta: &Value) -> Option<Call> {
        let life = &meta["executionLifecycle"];
        if life["phase"] == "started" {
            self.asked = life["startedAt"].as_i64().or(Some(now));
            (self.first, self.text) = (None, None);
        }
        let usage = &meta["usage"];
        if !usage.is_object() {
            return None;
        }
        let t = tokens(usage);
        // its `durationMs` runs from the first token, seen or not, to the last
        let wrote = meta["durationMs"].as_u64();
        let asked = self.asked.take();
        let api_ms = asked.map(|a| span(a, now));
        (t.output > 0).then(|| Call {
            id: format!("{}:o{offset}", self.scope),
            at: now,
            model: None,
            calls: 1,
            api_ms,
            ttft_ms: api_ms.zip(wrote).map(|(a, w)| a.saturating_sub(w)),
            decode: wrote.map(|ms| Decode {
                tokens: t.output,
                ms,
            }),
            output: t.output,
            thinking: Some(t.thinking),
            input: t.input.saturating_sub(t.cache_read),
            cache_read: t.cache_read,
            cache_write: t.cache_write,
        })
    }

    /// opencode: a request of the turn is over.
    fn part_end(&mut self, now: i64) {
        // a second tool of the same request
        let Some(asked) = self.asked.take() else {
            return;
        };
        let t = &mut self.turn;
        t.calls += 1;
        t.api_ms = Some(t.api_ms.unwrap_or(0) + span(asked, now));
        if t.calls == 1 {
            t.ttft_ms = self.first.map(|f| span(asked, f));
            t.decode = self.text.map(|(a, b)| Decode {
                tokens: 0,
                ms: span(a, b),
            });
        } else {
            t.decode = None;
        }
        (self.first, self.text) = (None, None);
    }

    /// opencode: the turn's tokens, its thinking counted beside the rest and not in it.
    fn turn_end(&mut self, now: i64, offset: u64, usage: &Value) -> Option<Call> {
        let last = self.text.map_or(now, |t| t.1);
        self.part_end(last);
        let t = tokens(usage);
        let mut call = std::mem::take(&mut self.turn);
        if t.output == 0 || call.calls == 0 {
            return None;
        }
        if let Some(d) = &mut call.decode {
            d.tokens = t.output;
        }
        Some(Call {
            id: format!("{}:o{offset}", self.scope),
            at: last,
            output: t.output + t.thinking,
            thinking: Some(t.thinking),
            input: t.input,
            cache_read: t.cache_read,
            cache_write: t.cache_write,
            ..call
        })
    }
}
