//! Claude Code: `stream-json` with partial messages. Every request says `requesting` before it goes
//! out, and the API's own stream events follow. A tool's arguments are streamed too, so they count as
//! what they are: the model writing.
//!
//! After a tool's result the API at times holds an answer back for seconds and then sends what is
//! written so far at once, `message_start` too. Such a call has its whole time but no decode speed.

use super::{has, json, num, span, Call, Decode};

/// Content that comes within this many ms of the first came with it.
const AT_ONCE: i64 = 50;

#[derive(Debug, Default)]
pub(super) struct Meter {
    asked: Option<i64>,
    open: Option<Open>,
}

#[derive(Debug)]
struct Open {
    asked: Option<i64>,
    seen: Option<Seen>,
    /// A tool ran inside the call (web search at Anthropic): its time is in there too.
    server_tool: bool,
    call: Call,
}

/// When a call's content events came.
#[derive(Debug, Clone, Copy)]
struct Seen {
    first: i64,
    last: i64,
    events: u32,
    /// How many of them came with the first.
    at_once: u32,
}

impl Seen {
    fn add(seen: &mut Option<Seen>, now: i64) {
        let s = seen.get_or_insert(Seen {
            first: now,
            last: now,
            events: 0,
            at_once: 0,
        });
        s.last = now;
        s.events += 1;
        s.at_once += u32::from(now - s.first <= AT_ONCE);
    }

    /// Whether the first event brought a backlog with it: a stream as it is written has one to three
    /// of its events there, one that was held most of them.
    fn held(self) -> bool {
        self.at_once > 3 + self.events / 10
    }
}

impl Meter {
    pub fn line(&mut self, now: i64, line: &[u8]) -> Option<Call> {
        // a subagent's lines name the call that started it
        if has(line, r#""parent_tool_use_id":""#) {
            return None;
        }
        if has(line, r#""type":"stream_event""#) {
            return self.event(now, line);
        }
        if has(line, r#""subtype":"status""#) && has(line, r#""status":"requesting""#) {
            self.asked = Some(now);
        } else if has(line, r#""subtype":"api_retry""#) {
            // when the next try goes out is not said
            self.asked = None;
        } else if has(line, r#""type":"result""#) {
            (self.asked, self.open) = (None, None);
        }
        None
    }

    fn event(&mut self, now: i64, line: &[u8]) -> Option<Call> {
        if has(line, r#""type":"content_block_delta""#) {
            // the many small lines of an answer: nothing in them is needed but that they came
            Seen::add(&mut self.open.as_mut()?.seen, now);
            return None;
        }
        let v = json(line)?;
        let e = &v["event"];
        match e["type"].as_str()? {
            "message_start" => {
                let m = &e["message"];
                self.open = Some(Open {
                    asked: self.asked.take(),
                    seen: None,
                    server_tool: false,
                    call: Call {
                        id: m["id"].as_str()?.to_owned(),
                        model: m["model"].as_str().map(str::to_owned),
                        calls: 1,
                        input: num(&m["usage"]["input_tokens"]),
                        cache_read: num(&m["usage"]["cache_read_input_tokens"]),
                        cache_write: num(&m["usage"]["cache_creation_input_tokens"]),
                        ..Call::default()
                    },
                });
                None
            }
            "content_block_start" => {
                let o = self.open.as_mut()?;
                Seen::add(&mut o.seen, now);
                o.server_tool |= e["content_block"]["type"] == "server_tool_use";
                None
            }
            "message_delta" => {
                let u = &e["usage"];
                let o = self.open.take()?;
                let seen = o.seen?;
                let (first, last) = (seen.first, seen.last);
                let output = num(&u["output_tokens"]);
                if output == 0 || o.server_tool {
                    return None;
                }
                Some(Call {
                    at: last,
                    api_ms: o.asked.map(|a| span(a, last)),
                    ttft_ms: o.asked.map(|a| span(a, first)),
                    decode: (!seen.held()).then(|| Decode {
                        tokens: output,
                        ms: span(first, last),
                    }),
                    output,
                    thinking: u["output_tokens_details"]["thinking_tokens"].as_u64(),
                    ..o.call
                })
            }
            _ => None,
        }
    }
}
