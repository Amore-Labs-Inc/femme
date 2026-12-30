//! The speed meters against what really happened (`fixtures/speed`, the audit of 2026-12-30).
//!
//! Each fixture is a chat with the real agent, every line stamped as it arrived: `<ms><tab><line>`.
//! The lines are rebuilt from the keys that matter, with ids renamed and every text turned to `x`s, and
//! long runs of deltas thinned; no time was changed. The speeds expected here were worked out from the
//! full recordings by a separate program, so a meter that reads a wrong edge does not agree with itself.

use femme_agents::calls::{Call, Meter};
use femme_agents::qwen::QwenDriver;
use femme_agents::{AgentEvent, Driver, Out};
use femme_proto::state::Agent;

/// One turn: how many model calls, every token they wrote, tokens a second from the request to the
/// last token, and from the first token to the last over its calls of 200 tokens or more.
type Turn = (u32, u64, f64, Option<f64>);

const MAIN: &str = "thread-1";

fn calls(agent: Agent, fixture: &str) -> Vec<Call> {
    let mut m = Meter::new(agent, "chat").expect("a meter");
    let mut at = 0;
    let mut out = Vec::new();
    for l in fixture.lines() {
        let (ms, line) = l.split_once('\t').expect("ms, tab, line");
        let now = ms.parse().expect("ms");
        out.extend(m.line(now, at, line.as_bytes(), Some(MAIN)));
        at += line.len() as u64 + 1;
    }
    out
}

fn close(got: f64, want: f64) -> bool {
    (got - want).abs() <= want * 0.05
}

fn check(name: &str, agent: Agent, fixture: &str, turns: &[Turn]) {
    let all = calls(agent, fixture);
    let mut rest = all.as_slice();
    for (i, &(n, output, effective, decode)) in turns.iter().enumerate() {
        // opencode's record holds a whole turn
        let take = if agent == Agent::Opencode {
            1
        } else {
            n as usize
        };
        assert!(
            rest.len() >= take,
            "{name} turn {i}: {} calls left",
            rest.len()
        );
        let (turn, after) = rest.split_at(take);
        rest = after;
        assert_eq!(
            turn.iter().map(|c| c.calls).sum::<u32>(),
            n,
            "{name} turn {i}"
        );
        let wrote: u64 = turn.iter().map(|c| c.output).sum();
        assert_eq!(wrote, output, "{name} turn {i}: tokens");
        let api: u64 = turn.iter().map(|c| c.api_ms.expect("api time")).sum();
        let got = wrote as f64 * 1000.0 / api as f64;
        assert!(
            close(got, effective),
            "{name} turn {i}: effective {got:.1}, true {effective}"
        );
        let timed = || {
            turn.iter()
                .filter_map(|c| c.decode)
                .filter(|d| d.tokens >= 200)
        };
        let ms: u64 = timed().map(|d| d.ms).sum();
        let got =
            (ms > 0).then(|| timed().map(|d| d.tokens).sum::<u64>() as f64 * 1000.0 / ms as f64);
        match (got, decode) {
            (None, None) => {}
            (Some(g), Some(w)) if close(g, w) => {}
            _ => panic!("{name} turn {i}: decode {got:.1?}, true {decode:?}"),
        }
    }
    assert!(rest.is_empty(), "{name}: calls nobody made: {rest:?}");
    let mut ids: Vec<_> = all.iter().map(|c| &c.id).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), all.len(), "{name}: two calls share a name");
}

macro_rules! speed {
    ($test:ident, $agent:ident, $name:literal, $turns:expr) => {
        #[test]
        fn $test() {
            let fixture = include_str!(concat!("../fixtures/speed/", $name, ".jsonl"));
            check($name, Agent::$agent, fixture, &$turns);
        }
    };
}

speed!(
    claude_haiku_text_then_tools,
    Claude,
    "claude-haiku",
    [
        (1, 1157, 154.6, Some(176.6)),
        // a script of 3 s, then a file of 888 tokens: writing the file is the model's time
        (3, 1225, 163.2, Some(193.1)),
    ]
);
speed!(
    claude_sonnet,
    Claude,
    "claude-sonnet",
    [(1, 865, 136.5, Some(153.3)), (1, 361, 107.4, Some(159.5)),]
);
speed!(
    claude_opus,
    Claude,
    "claude-opus",
    [(1, 923, 89.1, Some(115.0)), (1, 297, 89.0, Some(123.1)),]
);
speed!(
    claude_fable,
    Claude,
    "claude-fable",
    [(1, 919, 74.2, Some(88.1)), (1, 429, 103.9, Some(123.0)),]
);
speed!(
    claude_answers_held_back_after_a_tool,
    Claude,
    "claude-held",
    [
        // 758 tokens, most of them at once after 6 s and the rest in 0.8 s: not 970 a second
        (2, 834, 104.0, None),
        // held only after its first token: from there to the last is the time it took
        (2, 879, 114.4, Some(149.0)),
    ]
);
speed!(
    pi_deepseek,
    Pi,
    "pi",
    [
        (1, 651, 139.0, Some(211.9)),
        (3, 607, 103.9, Some(212.1)),
        (1, 742, 270.5, Some(511.8)),
        (1, 564, 143.3, Some(201.8)),
        // the message had waited for the turn before it
        (1, 550, 158.2, Some(210.3)),
    ]
);
speed!(
    codex_astra,
    Codex,
    "codex",
    [
        (1, 529, 41.6, Some(50.8)),
        // a tool's arguments are not streamed: no first token, no decode speed
        (3, 526, 29.0, None),
        (1, 80, 25.9, None),
        (1, 520, 41.2, Some(50.7)),
        (1, 529, 41.7, Some(50.7)),
    ]
);
speed!(
    antigravity_neon_high,
    Antigravity,
    "agy-neon-high",
    [
        (1, 817, 84.5, Some(117.3)),
        (3, 1458, 83.6, None),
        // all but 148 of its tokens were thinking, which is not streamed
        (1, 4979, 189.1, None),
        (1, 843, 77.8, Some(128.9)),
        (1, 918, 106.9, Some(159.2)),
    ]
);
speed!(
    antigravity_neon_xhigh,
    Antigravity,
    "agy-neon-xhigh",
    [(1, 1253, 100.0, Some(112.4))]
);
speed!(
    antigravity_carbon,
    Antigravity,
    "agy-carbon-high",
    [(1, 4225, 105.5, Some(161.4))]
);
speed!(
    qwen_code,
    Qwen,
    "qwen",
    [
        // the first token took 81 s
        (1, 645, 6.7, Some(41.1)),
        (1, 48, 9.1, None),
        (1, 580, 43.9, Some(47.9)),
    ]
);
speed!(
    opencode_subq,
    Opencode,
    "opencode",
    [
        (1, 532, 152.0, Some(203.1)),
        (3, 509, 155.1, None),
        // 838 of 909 tokens were thinking, counted beside `outputTokens`
        (1, 909, 119.2, None),
        (1, 469, 141.5, Some(166.5)),
        (1, 476, 100.8, Some(112.0)),
    ]
);

/// What must not become a call, or not a timed one.
#[test]
fn claude_calls_that_say_nothing_about_speed() {
    let mut m = Meter::new(Agent::Claude, "chat").unwrap();
    let mut feed = |now: i64, line: &str| m.line(now, 0, line.as_bytes(), None);
    let start = |id: &str, parent: &str| {
        format!(
            r#"{{"type":"stream_event","event":{{"type":"message_start","message":{{"model":"claude-x","id":"{id}","usage":{{"input_tokens":1}}}}}},"parent_tool_use_id":{parent}}}"#
        )
    };
    let block = |kind: &str| {
        format!(
            r#"{{"type":"stream_event","event":{{"type":"content_block_start","index":0,"content_block":{{"type":"{kind}"}}}},"parent_tool_use_id":null}}"#
        )
    };
    let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"x"}},"parent_tool_use_id":null}"#;
    let end = r#"{"type":"stream_event","event":{"type":"message_delta","delta":{},"usage":{"output_tokens":500}},"parent_tool_use_id":null}"#;
    let asked = r#"{"type":"system","subtype":"status","status":"requesting"}"#;
    // a subagent's call beside the main thread's
    feed(0, asked);
    feed(1000, &start("m1", "null"));
    feed(1000, &block("text"));
    feed(1500, &start("sub", r#""toolu_1""#));
    feed(3000, delta);
    let call = feed(3001, end).unwrap();
    assert_eq!(
        (call.id.as_str(), call.api_ms, call.ttft_ms),
        ("m1", Some(3000), Some(1000))
    );
    assert_eq!(call.decode.unwrap().ms, 2000);
    // the meter began in the middle, or the request was tried again: no word on when it went out
    feed(10_000, asked);
    feed(
        10_500,
        r#"{"type":"system","subtype":"api_retry","attempt":1}"#,
    );
    feed(12_000, &start("m2", "null"));
    feed(12_000, &block("text"));
    feed(14_000, delta);
    let call = feed(14_001, end).unwrap();
    assert_eq!(
        (call.api_ms, call.ttft_ms, call.decode.unwrap().ms),
        (None, None, 2000)
    );
    // Anthropic searched the web in the middle of it
    feed(20_000, asked);
    feed(21_000, &start("m3", "null"));
    feed(21_000, &block("server_tool_use"));
    feed(29_000, delta);
    assert_eq!(feed(29_001, end), None);
}

/// Codex repeats a thread's last numbers when it is resumed, and its subagents share the stream.
#[test]
fn codex_numbers_that_are_no_call_of_this_turn() {
    let mut m = Meter::new(Agent::Codex, "chat").unwrap();
    let mut feed = |now: i64, line: &str| m.line(now, 0, line.as_bytes(), Some("main"));
    let used = |thread: &str| {
        format!(
            r#"{{"method":"thread/tokenUsage/updated","params":{{"threadId":"{thread}","turnId":"t","tokenUsage":{{"total":{{"totalTokens":900}},"last":{{"inputTokens":10,"outputTokens":300}}}}}}}}"#
        )
    };
    assert_eq!(feed(0, &used("main")), None);
    feed(
        100,
        r#"{"method":"turn/started","params":{"threadId":"main","turn":{"id":"t"}}}"#,
    );
    assert_eq!(feed(200, &used("sub")), None);
    feed(
        300,
        r#"{"method":"item/started","params":{"threadId":"main","item":{"type":"agentMessage"}}}"#,
    );
    feed(
        6300,
        r#"{"method":"item/completed","params":{"threadId":"main","item":{"type":"agentMessage"}}}"#,
    );
    let call = feed(6350, &used("main")).unwrap();
    assert_eq!((call.id.as_str(), call.api_ms), ("codex:t:900", Some(6200)));
    assert_eq!(call.decode.unwrap().ms, 6000);
}

/// Qwen Code's answer to a prompt names no tokens; its requests do, and the turn's end has their sum.
#[test]
fn a_qwen_turn_has_the_tokens_of_its_requests() {
    let mut d = QwenDriver::new();
    let mut out = Out::default();
    let mut at = 0;
    let mut wrote = Vec::new();
    for l in include_str!("../fixtures/speed/qwen.jsonl").lines() {
        let line = l.split_once('\t').unwrap().1;
        for e in d.on_line(at, line.as_bytes(), &mut out) {
            if let AgentEvent::TurnEnded { usage, .. } = e {
                wrote.push(usage.map(|u| (u.input, u.output)));
            }
        }
        at += line.len() as u64 + 1;
    }
    assert_eq!(
        wrote,
        [Some((11267, 645)), Some((12417, 48)), Some((12563, 580))]
    );
}
