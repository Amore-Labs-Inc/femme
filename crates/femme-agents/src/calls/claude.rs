//! Claude Code: `stream-json` with partial messages. Every request says `requesting` before it goes
//! out, and the API's own stream events follow. A tool's arguments are streamed too, so they count as
//! what they are: the model writing.

use super::{has, json, num, span, Call, Decode};

#[derive(Debug, Default)]
pub(super) struct Meter {
    asked: Option<i64>,
    open: Option<Open>,
}

#[derive(Debug)]
struct Open {
    asked: Option<i64>,
    /// The first and the last content event.
    seen: Option<(i64, i64)>,
    /// A tool ran inside the call (web search at Anthropic): its time is in there too.
    server_tool: bool,
    call: Call,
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
            let seen = &mut self.open.as_mut()?.seen;
            *seen = Some((seen.map_or(now, |s| s.0), now));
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
                o.seen = Some((o.seen.map_or(now, |s| s.0), now));
                o.server_tool |= e["content_block"]["type"] == "server_tool_use";
                None
            }
            "message_delta" => {
                let u = &e["usage"];
                let o = self.open.take()?;
                let (first, last) = o.seen?;
                let output = num(&u["output_tokens"]);
                if output == 0 || o.server_tool {
                    return None;
                }
                Some(Call {
                    at: last,
                    api_ms: o.asked.map(|a| span(a, last)),
                    ttft_ms: o.asked.map(|a| span(a, first)),
                    decode: Some(Decode {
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
