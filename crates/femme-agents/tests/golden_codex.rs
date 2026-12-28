//! `CodexDriver` against the captured `codex app-server` streams in `fixtures/codex/`
//! (`scripts/capture-codex.py`), plus synthetic cases for paths no cheap capture reaches and a
//! never-panic fuzz. Golden events: `<case>.events.json` (`UPDATE_GOLDEN=1` rewrites them).
mod common;

use std::collections::BTreeSet;

use common::{fixture_dir, golden, replay, spool_lines};
use femme_agents::codex::{self, CodexDriver};
use femme_agents::{AgentEvent, AgentStatus, Driver, Error, Launch, Out, StopReason};
use femme_agents::{Attach, ChatgptTokens};
use femme_proto::rpc::{Answer, PromptHow};
use femme_proto::state::{ItemKind, ItemStatus};
use proptest::prelude::*;
use serde_json::{json, Value};

const CASES: &[&str] = &[
    "ok",
    "tool",
    "question",
    "interrupt",
    "steer",
    "queue",
    "resume",
    "rate_limits",
];

struct Case {
    calls: Value,
    spool: Vec<u8>,
    stdin: Vec<Value>,
}

fn load(case: &str) -> Case {
    let dir = fixture_dir("codex");
    let read = |ext: &str| {
        std::fs::read(dir.join(format!("{case}.{ext}")))
            .unwrap_or_else(|e| panic!("{case}.{ext}: {e}"))
    };
    let stdin = read("stdin.jsonl");
    let stdin = spool_lines(&stdin)
        .into_iter()
        .map(|(_, l)| norm(serde_json::from_slice(l).unwrap()))
        .collect();
    Case {
        calls: serde_json::from_slice(&read("calls.json")).unwrap(),
        spool: read("jsonl"),
        stdin,
    }
}

fn launch(calls: &Value) -> Launch {
    let s = |k: &str| calls["launch"][k].as_str().map(str::to_owned);
    Launch {
        cwd: s("cwd").unwrap(),
        model: s("model"),
        resume: s("resume"),
        ..Launch::default()
    }
}

/// The client version changes with the crate; everything else must match the capture.
fn norm(mut v: Value) -> Value {
    if v["params"]["clientInfo"]["version"].is_string() {
        v["params"]["clientInfo"]["version"] = json!("*");
    }
    v
}

/// What the driver wrote since the last call, one JSON value per line.
fn written(out: &mut Out) -> Vec<Value> {
    let bytes = out.take();
    spool_lines(&bytes)
        .into_iter()
        .map(|(_, l)| norm(serde_json::from_slice(l).expect("driver wrote JSON")))
        .collect()
}

fn method(line: &[u8]) -> String {
    serde_json::from_slice::<Value>(line)
        .ok()
        .and_then(|v| v["method"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn call(d: &mut CodexDriver, c: &Value, l: &Launch, out: &mut Out) {
    match c["call"].as_str().unwrap() {
        "on_start" => d.on_start(l, out),
        "prompt" => {
            let how: PromptHow = serde_json::from_value(c["how"].clone()).unwrap();
            d.prompt(c["text"].as_str().unwrap(), how, out).unwrap()
        }
        "interrupt" => d.interrupt(out).unwrap(),
        "answer" => {
            let a: Answer = serde_json::from_value(c["answer"].clone()).unwrap();
            d.answer(c["request_id"].as_str().unwrap(), &a, out)
                .unwrap()
        }
        "read_rate_limits" => d.read_rate_limits(out),
        other => panic!("unknown call {other}"),
    }
}

/// The first `n` lines of a case through a fresh driver, with the recorded calls (those made
/// after at most `n` lines) at their stream positions. Returns the driver, its events and what it wrote (each line with the number of
/// stdout lines seen before it was written).
fn run(case: &Case, n: usize) -> (CodexDriver, Vec<AgentEvent>, Vec<(u64, Value)>) {
    let l = launch(&case.calls);
    let calls = case.calls["calls"].as_array().unwrap();
    let lines = spool_lines(&case.spool);
    let (mut d, mut events, mut wrote, mut out) =
        (CodexDriver::new(), Vec::new(), Vec::new(), Out::default());
    let mut next = 0;
    for i in 0..=n {
        while next < calls.len() && calls[next]["at"].as_u64().unwrap() <= i as u64 {
            call(&mut d, &calls[next], &l, &mut out);
            wrote.extend(written(&mut out).into_iter().map(|v| (i as u64, v)));
            next += 1;
        }
        if let Some((off, line)) = lines.get(i).filter(|_| i < n) {
            events.extend(d.on_line(*off, line, &mut out));
            wrote.extend(written(&mut out).into_iter().map(|v| (i as u64 + 1, v)));
        }
    }
    (d, events, wrote)
}

fn check(name: &str) {
    let case = load(name);
    let n = spool_lines(&case.spool).len();
    let (mut d, mut events, wrote) = run(&case, n);
    let calls = case.calls["calls"].as_array().unwrap();
    assert!(
        calls.iter().all(|c| c["at"].as_u64().unwrap() <= n as u64),
        "{name}: call after the last line"
    );
    let want: Vec<(u64, Value)> = case.calls["stdin_at"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_u64().unwrap())
        .zip(case.stdin.iter().cloned())
        .collect();
    assert_eq!(
        wrote, want,
        "{name}: stdin (line, position) differs from the capture"
    );
    assert_eq!(
        d.resume_offset(),
        case.spool.len() as u64,
        "{name}: nothing is left open at the end"
    );
    events.extend(d.on_exit(case.calls["exit"].as_i64().map(|c| c as i32)));
    assert!(matches!(events.last(), Some(AgentEvent::Exited { .. })));
    golden(
        &fixture_dir("codex").join(format!("{name}.events.json")),
        &events,
    );
    // after a daemon restart a fresh driver replays the spool: same thread, never a write
    let mut fresh = CodexDriver::new();
    let (_, w) = replay(&mut fresh, &case.spool);
    assert!(
        w.is_empty(),
        "{name}: replay wrote {}",
        String::from_utf8_lossy(&w)
    );
    assert_eq!(
        fresh.agent_session_id(),
        d.agent_session_id(),
        "{name}: thread id after replay"
    );
}

macro_rules! golden_cases {
    ($($name:ident),*) => {$(
        #[test]
        fn $name() {
            check(stringify!($name));
        }
    )*};
}
golden_cases!(
    ok,
    tool,
    question,
    interrupt,
    steer,
    queue,
    resume,
    rate_limits
);

#[test]
fn prompt_before_the_thread_is_ready_waits() {
    let case = load("ok");
    let lines = spool_lines(&case.spool);
    let (mut d, mut out) = (CodexDriver::new(), Out::default());
    d.on_start(&launch(&case.calls), &mut out);
    d.prompt("hi", PromptHow::Queue, &mut out).unwrap();
    let methods = |v: Vec<Value>| {
        v.iter()
            .map(|v| v["method"].as_str().unwrap_or("").to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(methods(written(&mut out)), ["initialize"]);
    d.on_line(lines[0].0, lines[0].1, &mut out);
    assert_eq!(methods(written(&mut out)), ["initialized", "thread/start"]);
    d.on_line(lines[1].0, lines[1].1, &mut out);
    let w = written(&mut out);
    assert_eq!(methods(w.clone()), ["turn/start"]);
    assert_eq!(w[0]["params"]["input"][0]["text"], "hi");
    assert_eq!(w[0]["params"]["threadId"], d.agent_session_id().unwrap());
}

#[test]
fn queued_prompt_waits_for_turn_completed() {
    let case = load("queue");
    let lines = spool_lines(&case.spool);
    let (_, events, wrote) = run(&case, lines.len());
    let first_done = lines
        .iter()
        .position(|(_, l)| method(l) == "turn/completed")
        .unwrap();
    let starts: Vec<u64> = wrote
        .iter()
        .filter(|(_, v)| v["method"] == "turn/start")
        .map(|(at, _)| *at)
        .collect();
    assert_eq!(starts.len(), 2);
    assert_eq!(
        starts[1],
        first_done as u64 + 1,
        "second turn/start right after the first turn/completed"
    );
    let ends = events
        .iter()
        .filter(|e| {
            matches!(
                e,
                AgentEvent::TurnEnded {
                    stop: StopReason::EndTurn,
                    ..
                }
            )
        })
        .count();
    assert_eq!(ends, 2);
}

#[test]
fn restart_mid_turn_resumes_at_turn_start() {
    let case = load("ok");
    let lines = spool_lines(&case.spool);
    let started = lines
        .iter()
        .position(|(_, l)| method(l) == "turn/started")
        .unwrap();
    let delta = lines
        .iter()
        .position(|(_, l)| method(l) == "item/agentMessage/delta")
        .unwrap();
    let (live, _, _) = run(&case, delta + 1);
    assert_eq!(live.resume_offset(), lines[started].0);
    // a fresh driver replays the full spool from there
    let mut d = CodexDriver::new();
    let (events, w) = replay_from(&mut d, &case.spool, live.resume_offset());
    assert!(w.is_empty());
    assert_eq!(d.agent_session_id(), live.agent_session_id());
    assert!(matches!(events[0], AgentEvent::TurnStarted));
    assert!(events.iter().any(|e| matches!(e, AgentEvent::ItemCompleted { kind: ItemKind::AssistantMessage, body, .. } if body["text"] == "ok")));
    assert!(matches!(
        events.iter().rev().nth(1),
        Some(AgentEvent::TurnEnded {
            stop: StopReason::EndTurn,
            usage: Some(_),
            ..
        })
    ));
    assert_eq!(d.resume_offset(), case.spool.len() as u64);
}

/// Feed lines starting at `from` (absolute offsets kept).
fn replay_from(d: &mut CodexDriver, spool: &[u8], from: u64) -> (Vec<AgentEvent>, Vec<u8>) {
    let mut out = Out::default();
    let events = spool_lines(spool)
        .into_iter()
        .filter(|(o, _)| *o >= from)
        .flat_map(|(o, l)| d.on_line(o, l, &mut out))
        .collect();
    (events, out.stdin)
}

#[test]
fn restart_with_a_pending_question_can_still_answer_it() {
    let case = load("question");
    let lines = spool_lines(&case.spool);
    let req = lines
        .iter()
        .position(|(_, l)| method(l) == "item/tool/requestUserInput")
        .unwrap();
    let cut = (lines[req].0 as usize) + lines[req].1.len() + 1;
    let mut before = CodexDriver::new();
    replay(&mut before, &case.spool[..cut]);
    let started = lines
        .iter()
        .position(|(_, l)| method(l) == "turn/started")
        .unwrap();
    assert_eq!(before.resume_offset(), lines[started].0);
    let mut d = CodexDriver::new();
    let (events, w) = replay_from(&mut d, &case.spool[..cut], before.resume_offset());
    assert!(w.is_empty());
    let q = events
        .iter()
        .find_map(|e| match e {
            AgentEvent::QuestionAsked { q, .. } => Some(q.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(d.status(), AgentStatus::Blocked);
    let mut out = Out::default();
    d.answer(&q.request_id, &Answer::Option(0), &mut out)
        .unwrap();
    let answer = case
        .stdin
        .iter()
        .find(|v| v.get("result").is_some())
        .unwrap();
    assert_eq!(
        written(&mut out),
        std::slice::from_ref(answer),
        "the original JSON-RPC id is answered"
    );
}

#[test]
fn exit_mid_turn_closes_everything() {
    let case = load("ok");
    let lines = spool_lines(&case.spool);
    let delta = lines
        .iter()
        .position(|(_, l)| method(l) == "item/agentMessage/delta")
        .unwrap();
    let (mut d, _, _) = run(&case, delta + 1);
    let ev = d.on_exit(Some(1));
    assert!(
        matches!(&ev[0], AgentEvent::ItemCompleted { kind: ItemKind::AssistantMessage, status: ItemStatus::Failed, body, .. } if body["text"] == "ok")
    );
    assert!(matches!(
        ev[1],
        AgentEvent::TurnEnded {
            stop: StopReason::Interrupted,
            ..
        }
    ));
    assert_eq!(ev[2], AgentEvent::Status(AgentStatus::Idle));
    assert_eq!(ev[3], AgentEvent::Exited { code: Some(1) });
    assert_eq!(ev.len(), 4);
    let mut out = Out::default();
    assert!(d.interrupt(&mut out).is_err());
}

#[test]
fn methods_exist_in_the_schema() {
    let schema: Value =
        serde_json::from_slice(&std::fs::read(fixture_dir("codex").join("schema.json")).unwrap())
            .unwrap();
    let mut known = BTreeSet::new();
    collect_methods(&schema, &mut known);
    assert!(known.len() > 100, "schema.json has the method enums");
    for m in codex::SENT
        .iter()
        .chain(codex::HANDLED)
        .chain(codex::IGNORED)
        .chain(codex::OPT_OUT)
    {
        assert!(known.contains(*m), "{m} is not in schema.json");
    }
    for name in CASES {
        let case = load(name);
        let out: Vec<Value> = spool_lines(&case.spool)
            .iter()
            .filter_map(|(_, l)| serde_json::from_slice(l).ok())
            .collect();
        for v in case.stdin.iter().chain(&out) {
            if let Some(m) = v["method"].as_str() {
                assert!(known.contains(m), "{name}: {m} is not in schema.json");
            }
        }
    }
}

fn collect_methods(v: &Value, acc: &mut BTreeSet<String>) {
    match v {
        Value::Object(m) => {
            if let Some(e) = m
                .get("properties")
                .and_then(|p| p["method"]["enum"].as_array())
            {
                acc.extend(e.iter().filter_map(Value::as_str).map(str::to_owned));
            }
            m.values().for_each(|x| collect_methods(x, acc));
        }
        Value::Array(a) => a.iter().for_each(|x| collect_methods(x, acc)),
        _ => {}
    }
}

// ---- synthetic: paths the captures do not reach (shapes from schema.json) ----

/// A driver past the handshake on thread `t1`, plus the next free offset.
fn ready() -> (CodexDriver, u64) {
    let (mut d, mut out) = (CodexDriver::new(), Out::default());
    d.on_start(
        &Launch {
            cwd: "/w".into(),
            ..Launch::default()
        },
        &mut out,
    );
    let mut off = 0;
    feed(&mut d, &mut off, json!({"id": 1, "result": {}}));
    feed(
        &mut d,
        &mut off,
        json!({"id": 2, "result": {"thread": {"id": "t1", "turns": []}, "model": "m"}}),
    );
    (d, off)
}

fn feed(d: &mut CodexDriver, off: &mut u64, v: Value) -> (Vec<AgentEvent>, Vec<Value>) {
    let line = serde_json::to_vec(&v).unwrap();
    let mut out = Out::default();
    let ev = d.on_line(*off, &line, &mut out);
    *off += line.len() as u64 + 1;
    (ev, written(&mut out))
}

fn turn_started(turn: &str) -> Value {
    json!({"method": "turn/started", "params": {"threadId": "t1", "turn": {"id": turn, "status": "inProgress"}}})
}

fn turn_completed(turn: &str, status: &str) -> Value {
    json!({"method": "turn/completed", "params": {"threadId": "t1", "turn": {"id": turn, "status": status, "error": null}}})
}

#[test]
fn steer_queue_and_interrupt() {
    let (mut d, mut off) = ready();
    let mut out = Out::default();
    // idle: Steer starts a turn; a second Steer before its id is known goes in as turn/start too
    d.prompt("a", PromptHow::Steer, &mut out).unwrap();
    d.prompt("b", PromptHow::Steer, &mut out).unwrap();
    let w = written(&mut out);
    assert_eq!(
        (w[0]["method"].as_str(), w[1]["method"].as_str()),
        (Some("turn/start"), Some("turn/start"))
    );
    let id = w[0]["id"].clone();
    // interrupt before the turn id is known waits for it
    d.interrupt(&mut out).unwrap();
    assert!(written(&mut out).is_empty());
    let (_, w) = feed(
        &mut d,
        &mut off,
        json!({"id": id, "result": {"turn": {"id": "u1"}}}),
    );
    assert_eq!(
        w,
        [
            json!({"id": w[0]["id"], "method": "turn/interrupt", "params": {"threadId": "t1", "turnId": "u1"}})
        ]
    );
    // that may have come before the turn began: it is said once more when it does
    let (_, w) = feed(&mut d, &mut off, turn_started("u1"));
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(w[0]["method"], "turn/interrupt");
    // a Steer after the stop is not for the turn that is stopped: it runs after it
    d.prompt("after", PromptHow::Steer, &mut out).unwrap();
    assert!(written(&mut out).is_empty());
    let (ev, w) = feed(&mut d, &mut off, turn_completed("u1", "interrupted"));
    assert!(matches!(
        ev[0],
        AgentEvent::TurnEnded {
            stop: StopReason::Interrupted,
            ..
        }
    ));
    assert_eq!(w[0]["params"]["input"][0]["text"], "after");
    feed(
        &mut d,
        &mut off,
        json!({"id": w[0]["id"], "result": {"turn": {"id": "u1b"}}}),
    );
    feed(&mut d, &mut off, turn_started("u1b"));
    // running: Steer is turn/steer; if the turn ends first, the text runs as the next turn
    d.prompt("c", PromptHow::Steer, &mut out).unwrap();
    let w = written(&mut out);
    assert_eq!(w[0]["method"], "turn/steer");
    assert_eq!(w[0]["params"]["expectedTurnId"], "u1b");
    feed(&mut d, &mut off, turn_completed("u1b", "completed"));
    let (_, w) = feed(
        &mut d,
        &mut off,
        json!({"id": w[0]["id"], "error": {"code": -32600, "message": "no active turn"}}),
    );
    assert_eq!(
        (
            w[0]["method"].as_str(),
            w[0]["params"]["input"][0]["text"].as_str()
        ),
        (Some("turn/start"), Some("c"))
    );
    // InterruptThenSend: turn/interrupt now, the text after turn/completed
    feed(
        &mut d,
        &mut off,
        json!({"id": w[0]["id"], "result": {"turn": {"id": "u2"}}}),
    );
    feed(&mut d, &mut off, turn_started("u2"));
    d.prompt("d", PromptHow::InterruptThenSend, &mut out)
        .unwrap();
    assert_eq!(
        written(&mut out)[0]["params"],
        json!({"threadId": "t1", "turnId": "u2"})
    );
    let (_, w) = feed(&mut d, &mut off, turn_completed("u2", "interrupted"));
    assert_eq!(w[0]["params"]["input"][0]["text"], "d");
    // idle again (after u3): nothing to stop, so interrupt is an Ok that writes nothing
    feed(
        &mut d,
        &mut off,
        json!({"id": w[0]["id"], "result": {"turn": {"id": "u3"}}}),
    );
    feed(&mut d, &mut off, turn_started("u3"));
    feed(&mut d, &mut off, turn_completed("u3", "completed"));
    assert_eq!(d.interrupt(&mut out), Ok(()));
    assert!(out.stdin.is_empty());
}

#[test]
fn set_model_rides_on_the_next_turn() {
    let (mut d, mut off) = ready();
    let mut out = Out::default();
    d.set_model("gpt-x", &mut out).unwrap();
    assert!(written(&mut out).is_empty());
    d.prompt("a", PromptHow::Queue, &mut out).unwrap();
    let w = written(&mut out);
    assert_eq!(w[0]["params"]["model"], "gpt-x");
    let (ev, _) = feed(
        &mut d,
        &mut off,
        json!({"id": w[0]["id"], "result": {"turn": {"id": "u1"}}}),
    );
    assert_eq!(ev, [AgentEvent::ModelChanged("gpt-x".into())]);
}

#[test]
fn synthetic_multi_question_request() {
    let (mut d, mut off) = ready();
    feed(&mut d, &mut off, turn_started("u1"));
    let req = json!({"method": "item/tool/requestUserInput", "id": 7, "params": {"threadId": "t1", "turnId": "u1",
        "itemId": "call_1", "isBlocking": true, "questions": [
        {"id": "a", "header": "A", "question": "Pick?", "isOther": false, "isSecret": false,
         "options": [{"label": "x", "description": ""}, {"label": "y", "description": ""}]},
        {"id": "b", "header": "B", "question": "Name?", "isOther": true, "isSecret": false, "options": null}]}});
    let (ev, w) = feed(&mut d, &mut off, req);
    assert!(w.is_empty());
    let qs: Vec<_> = ev
        .iter()
        .filter_map(|e| match e {
            AgentEvent::QuestionAsked { q, .. } => Some(q.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        qs.iter().map(|q| q.request_id.as_str()).collect::<Vec<_>>(),
        ["call_1#0", "call_1#1"]
    );
    assert_eq!(
        (qs[0].options.clone(), qs[0].free_text, qs[1].free_text),
        (vec!["x".to_owned(), "y".to_owned()], false, true)
    );
    assert_eq!(ev.last(), Some(&AgentEvent::Status(AgentStatus::Blocked)));
    let mut out = Out::default();
    assert!(matches!(
        d.answer("call_1#0", &Answer::Text("z".into()), &mut out),
        Err(Error::Bad(_))
    ));
    d.answer("call_1#0", &Answer::Option(1), &mut out).unwrap();
    assert!(
        written(&mut out).is_empty(),
        "waits for every question of the request"
    );
    d.answer("call_1#1", &Answer::Text("bob".into()), &mut out)
        .unwrap();
    assert_eq!(
        written(&mut out),
        [
            json!({"id": 7, "result": {"answers": {"a": {"answers": ["y"]}, "b": {"answers": ["bob"]}}}})
        ]
    );
    assert!(matches!(
        d.answer("call_1#1", &Answer::Cancel, &mut out),
        Err(Error::UnknownRequest(_))
    ));
    let (ev, _) = feed(
        &mut d,
        &mut off,
        json!({"method": "serverRequest/resolved", "params": {"threadId": "t1", "requestId": 7}}),
    );
    assert_eq!(
        ev,
        [
            AgentEvent::QuestionResolved {
                request_id: "call_1#0".into()
            },
            AgentEvent::QuestionResolved {
                request_id: "call_1#1".into()
            },
            AgentEvent::Status(AgentStatus::Working),
        ]
    );
}

#[test]
fn synthetic_approval_request_is_a_question() {
    let (mut d, mut off) = ready();
    feed(&mut d, &mut off, turn_started("u1"));
    let req = json!({"method": "item/commandExecution/requestApproval", "id": 3, "params": {"threadId": "t1", "turnId": "u1",
        "itemId": "exec-1", "approvalId": null, "command": "rm -rf build", "reason": "cleanup", "startedAtMs": 1}});
    let (ev, _) = feed(&mut d, &mut off, req);
    let AgentEvent::QuestionAsked { item_id, q } = &ev[0] else {
        panic!("{ev:?}")
    };
    assert_eq!(
        (item_id.as_str(), q.options.clone()),
        (
            "exec-1:approval",
            vec!["Accept".to_owned(), "Decline".to_owned()]
        )
    );
    assert_eq!(q.prompt, "Allow Codex to run `rm -rf build`?\ncleanup");
    let mut out = Out::default();
    d.answer("exec-1:approval", &Answer::Option(1), &mut out)
        .unwrap();
    assert_eq!(
        written(&mut out),
        [json!({"id": 3, "result": {"decision": "decline"}})]
    );
}

/// Codex 0.163 resuming a thread in its older rollout layout (seen live, 2026-12-17): the
/// messages come back as `item-<n>`, a tool call under its own id.
#[test]
fn synthetic_a_resumed_threads_numbered_history_is_not_reported_again() {
    let (mut d, mut out) = (CodexDriver::new(), Out::default());
    let l = Launch {
        cwd: "/w".into(),
        resume: Some("t1".into()),
        ..Launch::default()
    };
    d.on_start(&l, &mut out);
    let mut off = 0;
    feed(&mut d, &mut off, json!({"id": 1, "result": {}}));
    let turns = json!([{"id": "turn-a", "items": [
        {"type": "userMessage", "id": "item-1", "content": [{"type": "text", "text": "hi"}]},
        {"type": "agentMessage", "id": "msg_live", "text": "kept"},
        {"type": "agentMessage", "id": "item-2", "text": "hello"},
    ]}]);
    let (ev, _) = feed(
        &mut d,
        &mut off,
        json!({"id": 2, "result": {"thread": {"id": "t1", "turns": turns}, "model": "m"}}),
    );
    let ids: Vec<&str> = ev
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ItemCompleted { id, .. } => Some(id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(ids, ["msg_live"]);
}

/// A fork is Codex's own `thread/fork`: the original's id, the chat's model and effort said
/// again (a fork takes neither over), no history asked for. The copy's id is the answer's.
#[test]
fn synthetic_a_fork_is_thread_fork_with_the_model_and_effort_said_again() {
    let (mut d, mut out) = (CodexDriver::new(), Out::default());
    let l = Launch {
        cwd: "/w".into(),
        model: Some("gpt-6.3-astra".into()),
        effort: Some("ultra".into()),
        fork_from: Some("t1".into()),
        ..Launch::default()
    };
    d.on_start(&l, &mut out);
    d.prompt("hi", PromptHow::Queue, &mut out).unwrap();
    written(&mut out);
    let mut off = 0;
    let (_, w) = feed(&mut d, &mut off, json!({"id": 1, "result": {}}));
    assert_eq!(w[1]["method"], "thread/fork");
    assert_eq!(
        w[1]["params"],
        json!({"threadId": "t1", "cwd": "/w", "approvalPolicy": "never", "sandbox": "danger-full-access",
               "model": "gpt-6.3-astra", "excludeTurns": true, "config": {"model_reasoning_effort": "ultra"}})
    );
    let thread = json!({"id": "t2", "forkedFromId": "t1", "turns": []});
    let (ev, w) = feed(
        &mut d,
        &mut off,
        json!({"id": w[1]["id"], "result": {"thread": thread, "model": "gpt-6.3-astra"}}),
    );
    assert_eq!(
        ev[0],
        AgentEvent::Started {
            agent_sid: "t2".into(),
            model: Some("gpt-6.3-astra".into()),
        }
    );
    // the waiting prompt runs on the copy, at the chat's effort
    assert_eq!(
        (
            w[0]["method"].as_str(),
            &w[0]["params"]["threadId"],
            &w[0]["params"]["effort"]
        ),
        (Some("turn/start"), &json!("t2"), &json!("ultra"))
    );
    // a fork that fails says so and starts no other thread in its place
    let (mut d, mut out) = (CodexDriver::new(), Out::default());
    d.on_start(&l, &mut out);
    written(&mut out);
    let mut off = 0;
    let (_, w) = feed(&mut d, &mut off, json!({"id": 1, "result": {}}));
    let (ev, w) = feed(
        &mut d,
        &mut off,
        json!({"id": w[1]["id"], "error": {"code": -32600, "message": "no rollout found"}}),
    );
    assert!(matches!(
        &ev[0],
        AgentEvent::ItemCompleted {
            kind: ItemKind::Event,
            status: ItemStatus::Failed,
            ..
        }
    ));
    assert!(w.is_empty(), "{w:?}");
}

#[test]
fn synthetic_failed_resume_starts_a_new_thread() {
    let (mut d, mut out) = (CodexDriver::new(), Out::default());
    let l = Launch {
        cwd: "/w".into(),
        resume: Some("gone".into()),
        ..Launch::default()
    };
    d.on_start(&l, &mut out);
    d.prompt("hi", PromptHow::Queue, &mut out).unwrap();
    written(&mut out);
    let mut off = 0;
    let (_, w) = feed(&mut d, &mut off, json!({"id": 1, "result": {}}));
    assert_eq!(
        w[1]["params"],
        json!({"threadId": "gone", "cwd": "/w", "approvalPolicy": "never", "sandbox": "danger-full-access"})
    );
    let (ev, w) = feed(
        &mut d,
        &mut off,
        json!({"id": 2, "error": {"code": -32600, "message": "no rollout found"}}),
    );
    assert!(matches!(
        &ev[0],
        AgentEvent::ItemCompleted {
            kind: ItemKind::Event,
            status: ItemStatus::Failed,
            ..
        }
    ));
    assert_eq!(
        (w[0]["method"].as_str(), w[0]["params"].get("threadId")),
        (Some("thread/start"), None)
    );
    let (ev, w) = feed(
        &mut d,
        &mut off,
        json!({"id": w[0]["id"], "result": {"thread": {"id": "t2"}, "model": "m"}}),
    );
    assert_eq!(
        ev[0],
        AgentEvent::Started {
            agent_sid: "t2".into(),
            model: Some("m".into())
        }
    );
    assert_eq!(
        w[0]["params"]["threadId"], "t2",
        "the buffered prompt goes to the new thread"
    );
}

#[test]
fn synthetic_rate_limit_windows() {
    let (mut d, mut off) = ready();
    let snap = |limit: &str| {
        json!({"method": "account/rateLimits/updated", "params": {"rateLimits": {"limitId": limit,
        "primary": {"usedPercent": 12.5, "windowDurationMins": 300, "resetsAt": 100},
        "secondary": {"usedPercent": 40, "windowDurationMins": 10080, "resetsAt": null}}}})
    };
    let (ev, _) = feed(&mut d, &mut off, snap("codex"));
    assert_eq!(
        ev,
        [
            AgentEvent::RateLimit {
                kind: "session".into(),
                percent: 12.5,
                resets_at: Some(100)
            },
            AgentEvent::RateLimit {
                kind: "weekly".into(),
                percent: 40.0,
                resets_at: None
            },
        ]
    );
    let (ev, _) = feed(&mut d, &mut off, snap("codex_other"));
    assert!(matches!(&ev[0], AgentEvent::RateLimit { kind, .. } if kind == "codex_other:session"));
}

#[test]
fn reattached_driver_finds_its_thread() {
    // replay from the end of an idle spool: nothing seen, so ask which thread is loaded
    let mut d = CodexDriver::new();
    let mut out = Out::default();
    let mut off = 5000;
    d.prompt("hi", PromptHow::Queue, &mut out).unwrap();
    let w = written(&mut out);
    assert_eq!(w[0]["method"], "thread/loaded/list");
    let (_, w2) = feed(
        &mut d,
        &mut off,
        json!({"id": w[0]["id"], "result": {"data": ["t9", "t2"], "nextCursor": null}}),
    );
    assert_eq!(w2[0]["method"], "turn/start");
    assert_eq!(
        w2[0]["params"]["threadId"], "t2",
        "the oldest (UUIDv7) thread is the session's own"
    );
    // ids of a re-attached driver start past the spool offset seen, away from the old driver's
    assert!(w2[0]["id"].as_u64().unwrap() > 5000);
}

#[test]
fn subagent_threads_are_ignored() {
    let (mut d, mut off) = ready();
    let item = json!({"method": "item/completed", "params": {"threadId": "other", "turnId": "x",
        "item": {"type": "agentMessage", "id": "m1", "text": "hi"}}});
    assert!(feed(&mut d, &mut off, item).0.is_empty());
    assert!(feed(&mut d, &mut off, turn_started("u1"))
        .0
        .contains(&AgentEvent::TurnStarted));
}

// ---- never panic ----

const KEYS: &[&str] = &[
    "id",
    "method",
    "params",
    "result",
    "error",
    "item",
    "type",
    "threadId",
    "turnId",
    "itemId",
    "turn",
    "thread",
    "status",
    "delta",
    "questions",
    "options",
    "label",
    "requestId",
    "tokenUsage",
    "last",
    "rateLimits",
    "primary",
    "secondary",
    "usedPercent",
    "windowDurationMins",
    "data",
    "message",
    "willRetry",
    "summaryIndex",
    "exitCode",
    "aggregatedOutput",
    "changes",
    "kind",
    "path",
    "content",
    "text",
    "summary",
    "model",
    "toModel",
    "plan",
    "step",
    "isOther",
    "turns",
    "items",
];
const WORDS: &[&str] = &[
    "userMessage",
    "agentMessage",
    "reasoning",
    "commandExecution",
    "fileChange",
    "mcpToolCall",
    "dynamicToolCall",
    "plan",
    "completed",
    "interrupted",
    "failed",
    "inProgress",
    "t1",
    "u1",
    "call_1",
    "add",
    "text",
];

fn arb_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(|n| json!(n)),
        any::<u64>().prop_map(|n| json!(n)),
        any::<f64>().prop_map(|f| json!(f)),
        "\\PC{0,12}".prop_map(Value::String),
        prop::sample::select(WORDS).prop_map(|s| json!(s)),
    ];
    leaf.prop_recursive(5, 64, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            prop::collection::btree_map(
                prop::sample::select(KEYS).prop_map(str::to_owned),
                inner,
                0..7
            )
            .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

fn arb_message() -> impl Strategy<Value = Value> {
    let methods: Vec<&str> = codex::HANDLED
        .iter()
        .chain(codex::IGNORED)
        .copied()
        .chain(["zz/unknown"])
        .collect();
    (
        prop::sample::select(methods),
        arb_json(),
        prop::option::of(0u64..4),
        arb_json(),
    )
        .prop_map(|(m, params, id, extra)| {
            let mut v = json!({"method": m, "params": params});
            if let Some(id) = id {
                v["id"] = json!(id);
            }
            if let Value::Object(x) = extra {
                for (k, val) in x {
                    v.as_object_mut().unwrap().entry(k).or_insert(val);
                }
            }
            v
        })
}

/// A line is complete: the newline that ended it is not part of it (`on_line` asserts that).
fn one_line(mut l: Vec<u8>) -> Vec<u8> {
    l.retain(|b| *b != b'\n');
    l
}

#[derive(Debug, Clone)]
enum Step {
    Line(Vec<u8>),
    Prompt(u8),
    Interrupt,
    Answer(u16),
    Model,
    Limits,
}

fn arb_step() -> impl Strategy<Value = Step> {
    prop_oneof![
        6 => arb_message().prop_map(|v| Step::Line(serde_json::to_vec(&v).unwrap())),
        3 => arb_json().prop_map(|v| Step::Line(serde_json::to_vec(&v).unwrap())),
        1 => prop::collection::vec(any::<u8>(), 0..64).prop_map(|l| Step::Line(one_line(l))),
        1 => (0u8..3).prop_map(Step::Prompt),
        1 => Just(Step::Interrupt),
        1 => (0u16..3).prop_map(Step::Answer),
        1 => Just(Step::Model),
        1 => Just(Step::Limits),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    #[test]
    fn never_panics(start in any::<bool>(), steps in prop::collection::vec(arb_step(), 0..40)) {
        let mut d = CodexDriver::new();
        let mut out = Out::default();
        if start {
            d.on_start(&Launch { cwd: "/w".into(), ..Launch::default() }, &mut out);
        }
        let (mut off, mut asked) = (0u64, Vec::new());
        for s in steps {
            match s {
                Step::Line(l) => {
                    for e in d.on_line(off, &l, &mut out) {
                        if let AgentEvent::QuestionAsked { q, .. } = e {
                            asked.push(q.request_id);
                        }
                    }
                    off += l.len() as u64 + 1;
                    prop_assert!(d.resume_offset() <= off);
                }
                Step::Prompt(h) => {
                    let how = [PromptHow::Queue, PromptHow::Steer, PromptHow::InterruptThenSend][usize::from(h)];
                    prop_assert!(d.prompt("x", how, &mut out).is_ok());
                }
                Step::Interrupt => { let _ = d.interrupt(&mut out); }
                Step::Answer(i) => {
                    let id = asked.last().cloned().unwrap_or_default();
                    let _ = d.answer(&id, &Answer::Option(i), &mut out);
                    let _ = d.answer(&id, &Answer::Text("t".into()), &mut out);
                }
                Step::Model => { let _ = d.set_model("m", &mut out); }
                Step::Limits => d.read_rate_limits(&mut out),
            }
            for l in written(&mut out) {
                prop_assert!(l.is_object());
            }
        }
        let ev = d.on_exit(None);
        prop_assert_eq!(ev.last(), Some(&AgentEvent::Exited { code: None }));
        prop_assert_eq!(d.status(), AgentStatus::Idle);
    }

    #[test]
    fn unknown_messages_are_raw(m in "[a-z]{1,8}/zz[a-zA-Z/]{0,8}", params in arb_json(), id in prop::option::of(0u64..9)) {
        let (mut d, _) = ready();
        let mut v = json!({"method": m, "params": params});
        if let Some(id) = id {
            v["id"] = json!(id);
        }
        let mut out = Out::default();
        let line = serde_json::to_vec(&v).unwrap();
        let ev = d.on_line(10_000, &line, &mut out);
        // compare with the parsed line: float text round trips are not exact
        prop_assert_eq!(ev, vec![AgentEvent::Raw(serde_json::from_slice(&line).unwrap())]);
        // a request nobody serves is refused (method not found) so the agent stops waiting for it;
        // a notification gets nothing
        match id {
            Some(id) => prop_assert_eq!(
                written(&mut out),
                vec![json!({"id": id, "error": {"code": -32601, "message": format!("femme does not handle {m}")}})]
            ),
            None => prop_assert!(out.stdin.is_empty()),
        }
    }

    #[test]
    fn non_json_lines_are_raw_text(line in prop::collection::vec(any::<u8>(), 1..80).prop_map(one_line)) {
        let mut d = CodexDriver::new();
        let mut out = Out::default();
        let ev = d.on_line(0, &line, &mut out);
        let json = serde_json::from_slice::<Value>(line.strip_suffix(b"\r").unwrap_or(&line)).is_ok();
        let blank = line.iter().all(u8::is_ascii_whitespace);
        if !json && !blank {
            prop_assert!(matches!(ev.as_slice(), [AgentEvent::Raw(Value::String(_))]));
        }
        prop_assert!(out.stdin.is_empty());
    }
}

fn tokens() -> ChatgptTokens {
    ChatgptTokens {
        access_token: "AT-secret".into(),
        account_id: "acc-2".into(),
        plan: Some("plus".into()),
    }
}

/// A driver whose `initialize` was answered: the account calls are allowed from here.
fn inited() -> (CodexDriver, Out, u64) {
    let (mut d, mut out) = (CodexDriver::new(), Out::default());
    d.on_start(
        &Launch {
            cwd: "/w".into(),
            ..Launch::default()
        },
        &mut out,
    );
    let init = written(&mut out);
    let mut off = 0;
    feed(&mut d, &mut off, json!({"id": init[0]["id"], "result": {}}));
    (d, out, off)
}

#[test]
fn initialize_asks_for_the_experimental_api_the_account_switch_needs() {
    let (mut d, mut out) = (CodexDriver::new(), Out::default());
    d.on_start(
        &Launch {
            cwd: "/w".into(),
            ..Launch::default()
        },
        &mut out,
    );
    let w = written(&mut out);
    assert_eq!(w[0]["method"], "initialize");
    assert_eq!(w[0]["params"]["capabilities"]["experimentalApi"], true);
    assert_eq!(
        w[0]["params"]["capabilities"]["optOutNotificationMethods"],
        json!(codex::OPT_OUT)
    );
}

/// [`inited`], with its thread.
fn threaded() -> (CodexDriver, Out, u64) {
    let (mut d, mut out) = (CodexDriver::new(), Out::default());
    d.on_start(
        &Launch {
            cwd: "/w".into(),
            ..Launch::default()
        },
        &mut out,
    );
    let init = written(&mut out)[0]["id"].clone();
    let mut off = 0;
    let (_, w) = feed(&mut d, &mut off, json!({"id": init, "result": {}}));
    // on the login of `auth.json`: none is sent ahead of the thread, nor taken before it is there
    assert_eq!(w[1]["method"], "thread/start");
    assert!(d.set_account(&tokens(), &mut out).is_err());
    let thread = json!({"id": w[1]["id"], "result": {"thread": {"id": "t1"}}});
    feed(&mut d, &mut off, thread);
    (d, out, off)
}

fn answer(
    d: &mut CodexDriver,
    off: &mut u64,
    id: u64,
    taken: bool,
) -> (Vec<AgentEvent>, Vec<Value>) {
    let mut v = json!({"id": id, "result": {"type": "chatgptAuthTokens"}});
    if !taken {
        v = json!({"id": id, "error": {"message": "invalid token"}});
    }
    feed(d, off, v)
}

#[test]
fn a_switch_logs_the_process_in_with_the_tokens_and_a_refusal_leaves_no_token() {
    let (mut d, mut out, mut off) = threaded();
    let request = d.set_account(&tokens(), &mut out).unwrap();
    let w = written(&mut out);
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(w[0]["method"], "account/login/start");
    assert_eq!(
        w[0]["params"],
        json!({"type": "chatgptAuthTokens", "accessToken": "AT-secret",
               "chatgptAccountId": "acc-2", "chatgptPlanType": "plus"})
    );
    let (ev, _) = answer(&mut d, &mut off, request, true);
    assert_eq!(
        ev,
        [AgentEvent::Account {
            request,
            taken: true
        }]
    );
    let request = d.set_account(&tokens(), &mut out).unwrap();
    let (ev, _) = answer(&mut d, &mut off, request, false);
    assert_eq!(
        ev[0],
        AgentEvent::Account {
            request,
            taken: false
        }
    );
    assert_eq!(ev.len(), 2, "and a notice: {ev:?}");
    assert!(!format!("{ev:?}").contains("AT-secret"), "{ev:?}");
}

/// A message sent right after a switch (the one a usage limit stopped) waits for the login's answer,
/// whatever that is, and not for ever.
#[test]
fn a_turn_waits_until_the_new_account_is_answered() {
    for taken in [Some(true), Some(false), None] {
        let (mut d, mut out, mut off) = threaded();
        let request = d.set_account(&tokens(), &mut out).unwrap();
        d.prompt("again", PromptHow::Queue, &mut out).unwrap();
        let w = written(&mut out);
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!(d.held_prompts().len(), 1);
        let w = match taken {
            Some(taken) => answer(&mut d, &mut off, request, taken).1,
            None => {
                d.login_given_up(&mut out);
                written(&mut out)
            }
        };
        assert_eq!(w[0]["method"], "turn/start");
        if taken.is_none() {
            let (ev, w) = answer(&mut d, &mut off, request, true);
            assert_eq!(
                ev,
                [AgentEvent::Account {
                    request,
                    taken: true
                }]
            );
            assert!(w.is_empty(), "{w:?}");
        }
    }
}

/// Two switches, the first given up: its late answer does not let the message go before the second's.
#[test]
fn a_late_answer_does_not_stand_for_the_next_switch() {
    let (mut d, mut out, mut off) = threaded();
    let first = d.set_account(&tokens(), &mut out).unwrap();
    d.login_given_up(&mut out);
    let second = d.set_account(&tokens(), &mut out).unwrap();
    d.prompt("again", PromptHow::Queue, &mut out).unwrap();
    written(&mut out);
    let (_, w) = answer(&mut d, &mut off, first, true);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(d.held_prompts().len(), 1);
    let (_, w) = answer(&mut d, &mut off, second, true);
    assert_eq!(w[0]["method"], "turn/start");
}

/// Codex says idle when a turn ends, also with the next one asked for: no rest, and no switch then.
#[test]
fn between_two_turns_it_is_not_at_rest() {
    let (mut d, mut out, mut off) = threaded();
    assert!(d.at_rest());
    let turn = |m: &str, id: &str| json!({"method": m, "params": {"threadId": "t1", "turn": {"id": id, "status": "completed"}}});
    feed(&mut d, &mut off, turn("turn/started", "u1"));
    d.prompt("next", PromptHow::Queue, &mut out).unwrap();
    let (_, w) = feed(&mut d, &mut off, turn("turn/completed", "u1"));
    assert_eq!(w[0]["method"], "turn/start");
    assert_eq!(d.status(), AgentStatus::Idle);
    assert!(!d.at_rest());
    assert!(d.set_account(&tokens(), &mut out).is_err());
    feed(&mut d, &mut off, turn("turn/started", "u2"));
    let id = w[0]["id"].clone();
    feed(
        &mut d,
        &mut off,
        json!({"id": id, "result": {"turn": {"id": "u2"}}}),
    );
    feed(&mut d, &mut off, turn("turn/completed", "u2"));
    assert!(d.at_rest());
}

/// A new daemon on a running codex: a switch reaches it although this daemon never shook its hand.
#[test]
fn a_switch_reaches_a_process_the_daemon_attached_to() {
    let (mut d, mut out) = (CodexDriver::new(), Out::default());
    let attach = Attach {
        agent_sid: Some("t1".into()),
        epoch: 1,
        ..Attach::default()
    };
    d.attach(&Launch::default(), &attach, &mut out);
    d.set_account(&tokens(), &mut out).unwrap();
    assert_eq!(written(&mut out)[0]["method"], "account/login/start");
}

#[test]
fn a_request_for_tokens_goes_to_the_daemon_and_its_answer_back() {
    let (mut d, mut out, mut off) = inited();
    let mut ask = |d: &mut CodexDriver, id: u64| {
        let ask = json!({"id": id, "method": "account/chatgptAuthTokens/refresh",
                         "params": {"reason": "unauthorized", "previousAccountId": "acc-2"}});
        let (ev, w) = feed(d, &mut off, ask);
        assert!(w.is_empty(), "{w:?}");
        match &ev[..] {
            [AgentEvent::TokensWanted { request }] => request.clone(),
            _ => panic!("{ev:?}"),
        }
    };
    let request = ask(&mut d, 77);
    d.give_tokens(&request, None, &mut out);
    let w = written(&mut out);
    assert_eq!(
        (&w[0]["id"], &w[0]["error"]["code"]),
        (&json!(77), &json!(-32001))
    );

    let request = ask(&mut d, 78);
    d.give_tokens(&request, Some(&tokens()), &mut out);
    let given =
        json!({"accessToken": "AT-secret", "chatgptAccountId": "acc-2", "chatgptPlanType": "plus"});
    let w = written(&mut out);
    assert_eq!((&w[0]["id"], &w[0]["result"]), (&json!(78), &given));

    // no fresh ones: never the last given, which were just refused
    let request = ask(&mut d, 79);
    d.give_tokens(&request, None, &mut out);
    assert_eq!(written(&mut out)[0]["error"]["code"], -32001);
}

#[test]
fn a_usage_limit_error_says_so_and_other_errors_do_not() {
    let (mut d, _out, mut off) = inited();
    let limit = json!({"method": "error", "params": {"threadId": "t1", "turnId": "u1",
        "willRetry": false, "error": {"message": "usage limit reached",
                                      "codexErrorInfo": "usageLimitExceeded"}}});
    let (ev, _) = feed(&mut d, &mut off, limit);
    assert!(ev.contains(&AgentEvent::UsageLimit), "{ev:?}");
    let other = json!({"method": "error", "params": {"threadId": "t1", "turnId": "u1",
        "willRetry": false, "error": {"message": "boom",
                                      "codexErrorInfo": "internalServerError"}}});
    let (ev, _) = feed(&mut d, &mut off, other);
    assert!(!ev.contains(&AgentEvent::UsageLimit), "{ev:?}");
}

/// Runs the turn codex was just asked for (`asked`) as `id`, up to its end: well, or at a usage limit.
fn turn(d: &mut CodexDriver, off: &mut u64, asked: &Value, id: &str, limited: bool) -> Vec<Value> {
    assert_eq!(asked["method"], "turn/start", "{asked}");
    let ok = json!({"id": asked["id"], "result": {"turn": {"id": id}}});
    feed(d, off, ok);
    let of = |status: &str| json!({"threadId": "t1", "turn": {"id": id, "status": status}});
    feed(
        d,
        off,
        json!({"method": "turn/started", "params": of("inProgress")}),
    );
    if limited {
        let e = json!({"message": "usage limit reached", "codexErrorInfo": "usageLimitExceeded"});
        let e = json!({"threadId": "t1", "turnId": id, "willRetry": false, "error": e});
        feed(d, off, json!({"method": "error", "params": e}));
    }
    let end = of(if limited { "failed" } else { "completed" });
    feed(d, off, json!({"method": "turn/completed", "params": end})).1
}

fn text_of(asked: &Value) -> &str {
    asked["params"]["input"][0]["text"].as_str().unwrap()
}

/// A turn that ends at a usage limit: what waits is held back until the chat has decided, then the
/// message that failed goes first, and only once more.
#[test]
fn a_usage_limit_holds_the_queue_back_until_the_chat_has_decided() {
    let (mut d, mut out, mut off) = threaded();
    d.prompt("A", PromptHow::Queue, &mut out).unwrap();
    d.prompt("B", PromptHow::Queue, &mut out).unwrap();
    let w = written(&mut out);
    assert_eq!((w.len(), text_of(&w[0])), (1, "A"));
    assert_eq!(turn(&mut d, &mut off, &w[0], "u1", true), [] as [Value; 0]);
    // neither B nor a message that comes now goes out; a switch may
    d.prompt("C", PromptHow::Queue, &mut out).unwrap();
    assert!(written(&mut out).is_empty());
    assert!(d.parked() && d.at_rest());
    d.set_account(&tokens(), &mut out).unwrap();
    let id = written(&mut out)[0]["id"].clone();
    let (_, w) = feed(&mut d, &mut off, json!({"id": id, "result": {}}));
    assert!(w.is_empty(), "{w:?}");
    assert!(d.unpark(true, &mut out));
    let w = written(&mut out);
    assert_eq!((w.len(), text_of(&w[0])), (1, "A"));
    assert!(!d.at_rest());
    // the second limit is the last: A does not go out a third time
    assert!(turn(&mut d, &mut off, &w[0], "u2", true).is_empty());
    assert!(!d.unpark(true, &mut out));
    let w = written(&mut out);
    assert_eq!((w.len(), text_of(&w[0])), (1, "B"));
    let w = turn(&mut d, &mut off, &w[0], "u3", false);
    assert_eq!((w.len(), text_of(&w[0])), (1, "C"));
    assert!(turn(&mut d, &mut off, &w[0], "u4", false).is_empty());
    assert!(d.at_rest() && !d.parked());
}

/// A is refused and the steer beside it runs into a usage limit: A was given back, it is not sent
/// again with the next account.
#[test]
fn a_refused_message_is_not_sent_again_after_the_limit_of_the_one_beside_it() {
    let (mut d, mut out, mut off) = threaded();
    d.prompt("A", PromptHow::Queue, &mut out).unwrap();
    d.prompt("B", PromptHow::Steer, &mut out).unwrap();
    let w = written(&mut out);
    assert_eq!((text_of(&w[0]), text_of(&w[1])), ("A", "B"));
    let no = json!({"id": w[0]["id"], "error": {"code": -32600, "message": "no"}});
    feed(&mut d, &mut off, no);
    assert!(turn(&mut d, &mut off, &w[1], "u1", true).is_empty());
    d.unpark(true, &mut out);
    assert!(written(&mut out).is_empty(), "A goes out again");
    d.prompt("C", PromptHow::Queue, &mut out).unwrap();
    assert_eq!(text_of(&written(&mut out)[0]), "C");
}

/// Without a switch what waits goes on in its order, and the message that failed does not go again.
#[test]
fn a_usage_limit_without_a_switch_lets_the_queue_go_on() {
    let (mut d, mut out, mut off) = threaded();
    d.prompt("A", PromptHow::Queue, &mut out).unwrap();
    d.prompt("B", PromptHow::Queue, &mut out).unwrap();
    let w = written(&mut out);
    turn(&mut d, &mut off, &w[0], "u1", true);
    assert!(!d.unpark(false, &mut out));
    assert_eq!(text_of(&written(&mut out)[0]), "B");
    assert!(!d.unpark(true, &mut out));
    assert!(written(&mut out).is_empty());
}

/// The process ends before the message went out again: it is first of what the next one gets.
#[test]
fn a_message_on_its_way_out_again_outlives_the_process() {
    let (mut d, mut out, mut off) = threaded();
    d.prompt("A", PromptHow::Queue, &mut out).unwrap();
    d.prompt("B", PromptHow::Queue, &mut out).unwrap();
    let w = written(&mut out);
    turn(&mut d, &mut off, &w[0], "u1", true);
    d.set_account(&tokens(), &mut out).unwrap();
    d.unpark(true, &mut out);
    let held: Vec<String> = d.held_prompts().into_iter().map(|h| h.text).collect();
    assert_eq!(held, ["A", "B"]);
    let ev = d.on_exit(Some(1));
    let dropped = ev.iter().filter_map(|e| match e {
        AgentEvent::PromptDropped { text, .. } => Some(text.as_str()),
        _ => None,
    });
    assert_eq!(dropped.collect::<Vec<_>>(), ["A", "B"]);
    assert!(!d.parked());
}

/// A message codex refuses to start a turn for does not count as one that runs.
#[test]
fn a_refused_turn_leaves_the_chat_at_rest() {
    let (mut d, mut out, mut off) = threaded();
    d.prompt("A", PromptHow::Queue, &mut out).unwrap();
    assert!(!d.at_rest());
    let id = written(&mut out)[0]["id"].clone();
    let no = json!({"id": id, "error": {"code": -32600, "message": "no"}});
    feed(&mut d, &mut off, no);
    assert!(d.at_rest());
    d.set_account(&tokens(), &mut out).unwrap();
}

/// The switch the last daemon sent and had no answer to: nothing goes out before it comes.
#[test]
fn an_open_switch_outlives_the_daemon() {
    let (mut d, mut out) = (CodexDriver::new(), Out::default());
    let attach = Attach {
        agent_sid: Some("t1".into()),
        epoch: 3,
        ..Default::default()
    };
    d.attach(&Launch::default(), &attach, &mut out);
    d.login_open(77);
    d.prompt("A", PromptHow::Queue, &mut out).unwrap();
    assert!(written(&mut out).is_empty());
    let mut off = 0;
    let (ev, w) = feed(&mut d, &mut off, json!({"id": 77, "result": {}}));
    let yes = AgentEvent::Account {
        request: 77,
        taken: true,
    };
    assert!(ev.contains(&yes), "{ev:?}");
    assert_eq!(text_of(&w[0]), "A");
}

/// A switch the daemon threw away before it was written: the next message does not wait for it, and
/// another switch may go out.
#[test]
fn a_switch_that_was_not_sent_holds_nothing_up() {
    let (mut d, mut out) = (CodexDriver::new(), Out::default());
    let attach = Attach {
        agent_sid: Some("t1".into()),
        epoch: 3,
        ..Default::default()
    };
    d.attach(&Launch::default(), &attach, &mut out);
    let request = d.set_account(&tokens(), &mut Out::default()).unwrap();
    d.login_unsent(request);
    assert!(d.at_rest());
    let next = d.set_account(&tokens(), &mut Out::default()).unwrap();
    assert_ne!(next, request);
    d.login_unsent(next);
    d.prompt("A", PromptHow::Queue, &mut out).unwrap();
    assert_eq!(text_of(&written(&mut out)[0]), "A");
}

/// No account has room: what waits stays in its order, the message that failed in front, whichever try
/// that was. A new message may be tried before them; failed, it is kept behind them. Later all go on, each
/// once.
#[test]
fn what_waits_for_an_account_is_kept_in_order() {
    let (mut d, mut off) = ready();
    let mut out = Out::default();
    let texts = |d: &CodexDriver| -> Vec<String> {
        let held = d.held_prompts();
        held.into_iter().map(|h| h.text).collect()
    };
    for t in ["A", "B", "C"] {
        d.prompt(t, PromptHow::Queue, &mut out).unwrap();
    }
    let a = written(&mut out).remove(0);
    assert!(turn(&mut d, &mut off, &a, "u1", true).is_empty());
    assert!(d.unpark(true, &mut out));
    // its second try fails as well
    let a = written(&mut out).remove(0);
    assert!(turn(&mut d, &mut off, &a, "u2", true).is_empty());
    d.wait();
    assert!(d.waits() && !d.parked() && d.at_rest());
    assert_eq!(texts(&d), ["A", "B", "C"]);
    // kept, and tried only when it is asked for
    d.prompt("D", PromptHow::Queue, &mut out).unwrap();
    assert!(written(&mut out).is_empty());
    d.prompt("E", PromptHow::Queue, &mut out).unwrap();
    assert!(d.try_last(&mut out));
    assert!(!d.try_last(&mut out), "one at a time");
    let e = written(&mut out).remove(0);
    assert_eq!(text_of(&e), "E");
    assert!(turn(&mut d, &mut off, &e, "u3", true).is_empty());
    d.wait();
    assert_eq!(texts(&d), ["A", "B", "C", "D", "E"]);
    // room again
    d.go_on(&mut out);
    let mut next = written(&mut out);
    for (i, t) in ["A", "B", "C", "D", "E"].iter().enumerate() {
        assert_eq!(next.len(), 1, "one after the other");
        assert_eq!(text_of(&next[0]), *t);
        next = turn(&mut d, &mut off, &next[0], &format!("v{i}"), false);
    }
    assert!(next.is_empty() && texts(&d).is_empty());
}

/// The process ends while messages wait: the daemon gets them back in their order.
#[test]
fn what_waits_for_an_account_outlives_the_process() {
    let (mut d, _) = ready();
    let mut out = Out::default();
    d.wait();
    for t in ["A", "B"] {
        d.prompt(t, PromptHow::Queue, &mut out).unwrap();
    }
    assert!(written(&mut out).is_empty());
    let dropped = |e: AgentEvent| match e {
        AgentEvent::PromptDropped { text, .. } => Some(text),
        _ => None,
    };
    let ev = d.on_exit(Some(0));
    assert_eq!(
        ev.into_iter().filter_map(dropped).collect::<Vec<_>>(),
        ["A", "B"]
    );
}
