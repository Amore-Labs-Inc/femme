//! `OpencodeDriver` against the `opencode acp` streams in `fixtures/opencode/`
//! (`scripts/capture-opencode.py`, opencode 2.5.1 on `opencode/subq-savant-1.4-free`). Golden
//! events: `<case>.events.json` (`UPDATE_GOLDEN=1` rewrites them; review the diff by eye). The
//! protocol paths both ACP agents share are covered in depth by the agy tests.
mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{fixture_dir, golden, spool_lines};
use femme_agents::opencode::OpencodeDriver;
use femme_agents::{AgentEvent, AgentStatus, Attach, Driver, Launch, Out, StopReason};
use femme_proto::rpc::PromptHow;
use femme_proto::state::{ItemKind, ItemStatus};
use serde_json::Value;

const CASES: &[&str] = &[
    "ok",
    "tool",
    "interrupt",
    "queue",
    "set_model",
    "resume_setup",
    "resume",
    "error",
];

struct Case {
    calls: Value,
    spool: Vec<u8>,
    /// What the capture wrote to opencode's stdin, with the stream position of each write.
    stdin: Vec<(u64, Value)>,
}

fn load(case: &str) -> Case {
    let dir = fixture_dir("opencode");
    let read = |ext: &str| {
        std::fs::read(dir.join(format!("{case}.{ext}")))
            .unwrap_or_else(|e| panic!("{case}.{ext}: {e}"))
    };
    let calls: Value = serde_json::from_slice(&read("calls.json")).unwrap();
    let raw = read("stdin.jsonl");
    let lines = spool_lines(&raw);
    let at = calls["stdin_at"].as_array().unwrap();
    assert_eq!(
        lines.len(),
        at.len(),
        "{case}: stdin_at does not match stdin.jsonl"
    );
    let stdin = lines
        .iter()
        .zip(at)
        .map(|((_, l), a)| (a.as_u64().unwrap(), serde_json::from_slice(l).unwrap()))
        .collect();
    Case {
        spool: read("jsonl"),
        calls,
        stdin,
    }
}

fn launch(calls: &Value) -> Launch {
    let s = |k: &str| calls["launch"][k].as_str().map(str::to_owned);
    Launch {
        cwd: s("cwd").unwrap(),
        model: s("model"),
        resume: s("resume"),
        effort: s("effort"),
        ..Launch::default()
    }
}

fn how(s: &str) -> PromptHow {
    match s {
        "Queue" => PromptHow::Queue,
        "Steer" => PromptHow::Steer,
        "InterruptThenSend" => PromptHow::InterruptThenSend,
        other => panic!("unknown PromptHow {other}"),
    }
}

fn take(out: &mut Out, at: u64, into: &mut Vec<(u64, Value)>) {
    for l in out.lines() {
        into.push((at, serde_json::from_str(&l).expect("driver wrote JSON")));
    }
    out.take();
}

/// The captured conversation again: the stdout lines through a fresh driver, the driver calls at
/// the positions the capture made them (`at` = lines seen), then `on_exit`.
fn run(case: &str) -> (Vec<AgentEvent>, Vec<(u64, Value)>) {
    let c = load(case);
    let l = launch(&c.calls);
    let calls = c.calls["calls"].as_array().unwrap();
    let lines = spool_lines(&c.spool);
    let mut d = OpencodeDriver::new();
    let (mut out, mut wrote, mut events) = (Out::default(), Vec::new(), Vec::new());
    let mut next = calls.iter().peekable();
    for i in 0..=lines.len() {
        while let Some(call) = next.next_if(|c| c["at"].as_u64() == Some(i as u64)) {
            let s = |k: &str| call[k].as_str().unwrap_or_default().to_owned();
            match call["call"].as_str().unwrap() {
                "on_start" => d.on_start(&l, &mut out),
                "prompt" => d.prompt(&s("text"), how(&s("how")), &mut out).unwrap(),
                "interrupt" => d.interrupt(&mut out).unwrap(),
                "set_model" => d.set_model(&s("model"), &mut out).unwrap(),
                "answer" => d
                    .answer(
                        &s("request_id"),
                        &serde_json::from_value(call["answer"].clone()).unwrap(),
                        &mut out,
                    )
                    .unwrap(),
                other => panic!("{case}: unknown call {other}"),
            }
            take(&mut out, i as u64, &mut wrote);
        }
        if let Some((off, line)) = lines.get(i) {
            events.extend(d.on_line(*off, line, &mut out));
            take(&mut out, i as u64 + 1, &mut wrote);
        }
    }
    assert!(next.next().is_none(), "{case}: calls after the last line");
    let code = c.calls["exit"].as_i64().map(|c| c as i32);
    events.extend(d.on_exit(code));
    (events, wrote)
}

#[test]
fn golden_events_and_stdin() {
    for case in CASES {
        let (events, wrote) = run(case);
        assert_eq!(
            wrote,
            load(case).stdin,
            "{case}: driver stdin differs from the capture"
        );
        check_invariants(case, &events);
        golden(
            &fixture_dir("opencode").join(format!("{case}.events.json")),
            &events,
        );
    }
}

/// Contract rules every event stream must keep.
fn check_invariants(case: &str, events: &[AgentEvent]) {
    assert!(
        matches!(events.last(), Some(AgentEvent::Exited { .. })),
        "{case}: last event is not Exited"
    );
    let (mut status, mut in_turn) = (AgentStatus::Idle, false);
    let mut started = BTreeSet::new();
    let mut completed = BTreeMap::new();
    let (mut asked, mut resolved) = (BTreeSet::new(), BTreeSet::new());
    for (i, e) in events.iter().enumerate() {
        match e {
            AgentEvent::Status(s) => {
                assert_ne!(*s, status, "{case}: event {i}: Status without a change");
                status = *s;
            }
            AgentEvent::TurnStarted => {
                assert!(!in_turn, "{case}: event {i}: TurnStarted twice");
                in_turn = true;
                assert_eq!(
                    events.get(i + 1),
                    Some(&AgentEvent::Status(AgentStatus::Working)),
                    "{case}: event {i}"
                );
            }
            AgentEvent::TurnEnded { .. } => {
                assert!(in_turn, "{case}: event {i}: TurnEnded outside a turn");
                in_turn = false;
                // idle next, unless a question asked in the turn keeps it blocked
                assert!(
                    status == AgentStatus::Blocked
                        || events.get(i + 1) == Some(&AgentEvent::Status(AgentStatus::Idle)),
                    "{case}: event {i}"
                );
            }
            AgentEvent::ItemStarted { id, .. } => {
                assert!(started.insert(id.clone()), "{case}: {id} started twice");
            }
            AgentEvent::ItemCompleted {
                id, kind, status, ..
            } => {
                assert!(
                    completed.insert(id.clone(), (*kind, *status)).is_none(),
                    "{case}: {id} completed twice"
                );
            }
            AgentEvent::ItemDelta { id, .. } | AgentEvent::ItemUpdated { id, .. } => {
                assert!(
                    started.contains(id) && !completed.contains_key(id),
                    "{case}: {id} changed while not open"
                );
            }
            AgentEvent::QuestionAsked { item_id, q } => {
                assert_eq!(item_id, &q.request_id);
                asked.insert(q.request_id.clone());
                assert!(
                    status == AgentStatus::Blocked
                        || events.get(i + 1) == Some(&AgentEvent::Status(AgentStatus::Blocked)),
                    "{case}: event {i}: a question that does not block"
                );
            }
            AgentEvent::QuestionResolved { request_id } => {
                assert!(
                    asked.contains(request_id) && resolved.insert(request_id.clone()),
                    "{case}: odd QuestionResolved {request_id}"
                );
            }
            _ => {}
        }
    }
    assert_eq!(status, AgentStatus::Idle, "{case}: not idle at the end");
    assert_eq!(asked, resolved, "{case}: unresolved questions");
    for id in &started {
        assert!(completed.contains_key(id), "{case}: {id} never completed");
    }
    for (id, (kind, st)) in &completed {
        if *kind == ItemKind::ToolCall && *st != ItemStatus::Failed {
            assert!(
                completed.contains_key(&format!("{id}:result")),
                "{case}: {id} has no result item"
            );
        }
    }
}

/// Events without `Started` (a bare driver never takes a session response as its own).
fn not_started(evs: Vec<AgentEvent>) -> Vec<AgentEvent> {
    evs.into_iter()
        .filter(|e| {
            !matches!(
                e,
                AgentEvent::Started { .. } | AgentEvent::PermissionMode(_)
            )
        })
        .collect()
}

/// A fresh driver replaying from `resume_offset()` (daemon restart at any line) produces the same
/// events afterwards as the driver that saw everything; replay never writes to stdin.
#[test]
fn restart_at_every_line_replays_the_same() {
    for case in CASES {
        let spool = load(case).spool;
        let lines = spool_lines(&spool);
        for k in 0..=lines.len() {
            let (mut a, mut out) = (OpencodeDriver::new(), Out::default());
            for (off, l) in &lines[..k] {
                a.on_line(*off, l, &mut out);
            }
            let r = a.resume_offset();
            let next = lines.get(k).map_or(spool.len() as u64, |(o, _)| *o);
            assert!(
                r <= next,
                "{case}@{k}: resume_offset {r} past the next line {next}"
            );
            let mut b = OpencodeDriver::new();
            for (off, l) in lines[..k].iter().filter(|(o, _)| *o >= r) {
                b.on_line(*off, l, &mut out);
            }
            let (mut ea, mut eb) = (Vec::new(), Vec::new());
            for (off, l) in &lines[k..] {
                ea.extend(a.on_line(*off, l, &mut out));
                eb.extend(b.on_line(*off, l, &mut out));
            }
            ea.extend(a.on_exit(None));
            eb.extend(b.on_exit(None));
            assert_eq!(
                not_started(ea),
                not_started(eb),
                "{case}: restart before line {k} (resume at {r})"
            );
            assert!(
                out.stdin.is_empty(),
                "{case}: replay wrote {:?}",
                out.lines()
            );
        }
    }
}

/// The daemon's real restart: a started driver, then a fresh one `attach`ed with what the daemon
/// persisted, replaying from the committed offset. Same events from there on; nothing written.
#[test]
fn attach_at_every_line_replays_the_same() {
    for case in CASES {
        let c = load(case);
        let l = launch(&c.calls);
        let lines = spool_lines(&c.spool);
        for k in 0..=lines.len() {
            let (mut a, mut out) = (OpencodeDriver::new(), Out::default());
            a.on_start(&l, &mut out);
            for (off, line) in &lines[..k] {
                a.on_line(*off, line, &mut out);
            }
            out.take();
            let att = Attach {
                resume_offset: a.resume_offset(),
                agent_sid: a.agent_session_id().map(str::to_owned),
                model: None,
                answers: a.pending_answers(),
                epoch: 1,
            };
            let mut b = OpencodeDriver::new();
            b.attach(&l, &att, &mut out);
            for (off, line) in lines[..k].iter().filter(|(o, _)| *o >= att.resume_offset) {
                b.on_line(*off, line, &mut out);
            }
            assert!(
                out.stdin.is_empty(),
                "{case}@{k}: attach replay wrote {:?}",
                out.lines()
            );
            assert_eq!(
                b.status(),
                a.status(),
                "{case}@{k}: status after the replay"
            );
            let (mut ea, mut eb) = (Vec::new(), Vec::new());
            for (off, line) in &lines[k..] {
                ea.extend(a.on_line(*off, line, &mut out));
                out.take();
                eb.extend(b.on_line(*off, line, &mut Out::default()));
            }
            ea.extend(a.on_exit(None));
            eb.extend(b.on_exit(None));
            // the first driver's own requests (set_model) are answered to it alone
            let strip = |evs: Vec<AgentEvent>| -> Vec<AgentEvent> {
                not_started(evs)
                    .into_iter()
                    .filter(|e| !matches!(e, AgentEvent::ModelChanged(_)))
                    .filter(|e| !is_note(e))
                    .collect()
            };
            assert_eq!(strip(ea), strip(eb), "{case}: attach before line {k}");
        }
    }
}

fn is_note(e: &AgentEvent) -> bool {
    matches!(
        e,
        AgentEvent::ItemCompleted {
            kind: ItemKind::Event,
            ..
        }
    )
}

fn turn_ends(ev: &[AgentEvent]) -> Vec<StopReason> {
    ev.iter()
        .filter_map(|e| match e {
            AgentEvent::TurnEnded { stop, .. } => Some(stop.clone()),
            _ => None,
        })
        .collect()
}

fn texts(ev: &[AgentEvent], kind: ItemKind) -> Vec<String> {
    ev.iter()
        .filter_map(|e| match e {
            AgentEvent::ItemCompleted { kind: k, body, .. } if *k == kind => {
                body["text"].as_str().map(str::to_owned)
            }
            _ => None,
        })
        .collect()
}

#[test]
fn ok_echoes_the_prompt_and_ends_the_turn() {
    let (ev, wrote) = run("ok");
    assert!(matches!(
        &ev[0],
        AgentEvent::Started { model: Some(m), agent_sid } if m == FREE && agent_sid.starts_with("ses_")
    ));
    // the launch's model is already the session's: no switch
    assert!(!wrote
        .iter()
        .any(|(_, v)| v["method"] == "session/set_config_option"));
    assert!(ev.contains(&AgentEvent::PermissionMode("build".into())));
    assert_eq!(
        texts(&ev, ItemKind::UserMessage),
        ["Reply with the single word ok."]
    );
    assert_eq!(texts(&ev, ItemKind::AssistantMessage), ["ok"]);
    assert_eq!(turn_ends(&ev), [StopReason::EndTurn]);
    assert!(ev.iter().any(
        |e| matches!(e, AgentEvent::TurnEnded { usage: Some(u), .. } if u.input > 0 && u.cache_read > 0)
    ));
    assert!(ev.iter().any(|e| matches!(
        e,
        AgentEvent::Context {
            window: Some(4194304),
            ..
        }
    )));
}

const FREE: &str = "opencode/subq-savant-1.4-free";

#[test]
fn tool_calls_and_results_after_the_effort() {
    let (ev, wrote) = run("tool");
    // the launch's effort goes out as a config option before the prompt
    let methods: Vec<String> = wrote
        .iter()
        .map(|(_, v)| match v["method"].as_str() {
            Some("session/set_config_option") => {
                format!("set {}={}", v["params"]["configId"], v["params"]["value"])
            }
            Some(m) => m.to_owned(),
            None => String::new(),
        })
        .collect();
    assert_eq!(
        methods[..4],
        [
            "initialize",
            "session/new",
            "set \"effort\"=\"high\"",
            "session/prompt"
        ]
    );
    let calls: Vec<(String, ItemStatus)> = ev
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ItemCompleted {
                kind: ItemKind::ToolCall,
                body,
                status,
                ..
            } => Some((body["name"].as_str().unwrap().to_owned(), *status)),
            _ => None,
        })
        .collect();
    for name in ["shell", "read", "write"] {
        assert!(
            calls
                .iter()
                .any(|(n, s)| n == name && *s == ItemStatus::Completed),
            "{name}: {calls:?}"
        );
    }
    let outputs: Vec<String> = ev
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ItemCompleted {
                kind: ItemKind::ToolResult,
                body,
                ..
            } => body["output"].as_str().map(str::to_owned),
            _ => None,
        })
        .collect();
    assert!(
        outputs.iter().any(|o| o.contains("hello from note")),
        "{outputs:?}"
    );
    assert!(outputs.iter().any(|o| o == "hi\n"), "{outputs:?}");
    assert_eq!(turn_ends(&ev), [StopReason::EndTurn]);
}

#[test]
fn interrupt_cancels_the_running_tool_and_the_turn() {
    let (ev, wrote) = run("interrupt");
    assert!(wrote.iter().any(|(_, v)| v["method"] == "session/cancel"));
    assert!(ev.iter().any(|e| matches!(
        e,
        AgentEvent::ItemCompleted {
            kind: ItemKind::ToolCall,
            status: ItemStatus::Failed,
            ..
        }
    )));
    // the model's reasoning streams as a Thinking item
    assert!(!texts(&ev, ItemKind::Thinking).is_empty());
    assert_eq!(turn_ends(&ev), [StopReason::Interrupted]);
}

#[test]
fn queue_runs_one_turn_per_prompt() {
    let (ev, _) = run("queue");
    assert_eq!(turn_ends(&ev), [StopReason::EndTurn, StopReason::EndTurn]);
    assert_eq!(
        texts(&ev, ItemKind::UserMessage),
        [
            "Reply with the single word one.",
            "Reply with the single word two."
        ]
    );
}

#[test]
fn set_model_is_a_config_option_and_is_confirmed() {
    let (ev, wrote) = run("set_model");
    let (_, set) = wrote
        .iter()
        .find(|(_, v)| v["method"] == "session/set_config_option")
        .unwrap();
    assert_eq!(set["params"]["configId"], "model");
    assert_eq!(set["params"]["value"], "opencode/deepseek-v4.1-flash-free");
    assert!(ev.contains(&AgentEvent::ModelChanged(
        "opencode/deepseek-v4.1-flash-free".into()
    )));
    assert_eq!(turn_ends(&ev), [StopReason::EndTurn]);
}

#[test]
fn resume_goes_on_with_the_same_session() {
    let (setup, _) = run("resume_setup");
    let sid = match &setup[0] {
        AgentEvent::Started { agent_sid, .. } => agent_sid.clone(),
        e => panic!("{e:?}"),
    };
    let (ev, wrote) = run("resume");
    assert_eq!(wrote[1].1["method"], "session/resume");
    // the resume answer carries no session id: the launch's goes on, with the model it kept
    assert_eq!(
        ev[0],
        AgentEvent::Started {
            agent_sid: sid,
            model: Some(FREE.into())
        }
    );
    assert_eq!(texts(&ev, ItemKind::AssistantMessage), ["banana"]);
}

#[test]
fn error_resume_falls_back_to_load_then_new() {
    let (ev, wrote) = run("error");
    let methods: Vec<&str> = wrote
        .iter()
        .filter_map(|(_, v)| v["method"].as_str())
        .collect();
    assert_eq!(
        methods,
        [
            "initialize",
            "session/resume",
            "session/load",
            "session/new",
            "session/set_config_option"
        ]
    );
    let notes = texts(&ev, ItemKind::Event);
    assert!(
        notes[0].contains("opencode could not resume session")
            && notes[0].contains("session not found"),
        "{notes:?}"
    );
    assert!(
        notes[1].contains("opencode did not switch to no-such/model")
            && notes[1].contains("model not found"),
        "{notes:?}"
    );
    assert!(ev.iter().any(|e| matches!(e, AgentEvent::Started { .. })));
}
