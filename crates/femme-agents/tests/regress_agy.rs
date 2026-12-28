//! `AgyDriver` on synthetic streams: the paths the captures in `fixtures/agy/` do not reach
//! (permission requests, several questions in one call, `session/load` history, a turn's prompt
//! refused, restart with answers, exit with held prompts), built in the shapes agy 1.5.20 printed.
use femme_agents::agy::AgyDriver;
use femme_agents::{
    AgentEvent, AgentStatus, Attach, Driver, DropReason, Error, Launch, Out, StopReason,
};
use femme_proto::rpc::{Answer, PromptHow};
use femme_proto::state::{ItemKind, ItemStatus};
use proptest::prelude::*;
use serde_json::{json, Value};

struct Rig {
    d: AgyDriver,
    out: Out,
    off: u64,
}

impl Rig {
    /// Feed one line; returns its offset and events.
    fn feed(&mut self, v: &Value) -> (u64, Vec<AgentEvent>) {
        let line = serde_json::to_vec(v).unwrap();
        let at = self.off;
        let ev = self.d.on_line(at, &line, &mut self.out);
        self.off += line.len() as u64 + 1;
        (at, ev)
    }

    /// What the driver wrote since the last call.
    fn wrote(&mut self) -> Vec<Value> {
        let v = self
            .out
            .lines()
            .iter()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        self.out.take();
        v
    }
}

fn launch() -> Launch {
    Launch {
        cwd: "/w".into(),
        ..Launch::default()
    }
}

fn resp(id: &str, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "result": result, "id": id})
}

fn err(id: &str, code: i64, msg: &str) -> Value {
    json!({"jsonrpc": "2.0", "error": {"code": code, "message": msg}, "id": id})
}

fn upd(u: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1", "update": u}})
}

fn chunk(kind: &str, text: &str) -> Value {
    upd(json!({"sessionUpdate": kind, "content": {"type": "text", "text": text}}))
}

/// The marker answer of prompt `pid`.
fn marker(pid: &str, text: &str) -> Value {
    err(
        &format!("{pid}:turn:{text}"),
        -32601,
        "Method not found: _femme/mark",
    )
}

fn end(pid: &str, stop: &str) -> Value {
    resp(
        pid,
        json!({"stopReason": stop, "usage": {"inputTokens": 10, "outputTokens": 2, "cachedReadTokens": 5, "cachedWriteTokens": 0}}),
    )
}

/// A driver whose session `s1` is ready (no model in the launch).
fn ready() -> Rig {
    let mut r = Rig {
        d: AgyDriver::new(),
        out: Out::default(),
        off: 0,
    };
    r.d.on_start(&launch(), &mut r.out);
    r.feed(&resp(
        "f1",
        json!({"protocolVersion": 1, "agentInfo": {"name": "agy", "version": "1.5.20"}}),
    ));
    r.feed(&resp(
        "f2",
        json!({"sessionId": "s1", "models": {"currentModelId": "m1"}}),
    ));
    r.wrote();
    r
}

fn methods(w: &[Value]) -> Vec<&str> {
    w.iter()
        .map(|v| v["method"].as_str().unwrap_or("<response>"))
        .collect()
}

fn completed(ev: &[AgentEvent], kind: ItemKind) -> Vec<(String, ItemStatus, Value)> {
    ev.iter()
        .filter_map(|e| match e {
            AgentEvent::ItemCompleted {
                id,
                kind: k,
                status,
                body,
                ..
            } if *k == kind => Some((id.clone(), *status, body.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn command_lines() {
    let d = AgyDriver::new();
    let mut l = Launch {
        cwd: "/w".into(),
        model: Some("gemini-3.8-flash-low".into()),
        resume: Some("d6572f0f-23e8-44e6-9b75-ae49a796e663".into()),
        hooks_path: Some("/run/hooks".into()),
        ..Launch::default()
    };
    assert_eq!(
        d.spawn(&l).cmd,
        ["agy", "acp", "--dangerously-skip-permissions"]
    );
    assert_eq!(d.spawn(&l).cwd, "/w");
    assert_eq!(
        d.tui(&l).unwrap().cmd,
        [
            "agy",
            "--conversation",
            "d6572f0f-23e8-44e6-9b75-ae49a796e663",
            "--model",
            "gemini-3.8-flash-low"
        ]
    );
    l.resume = None;
    l.model = None;
    assert_eq!(d.tui(&l).unwrap().cmd, ["agy"]);
    assert_eq!(d.agent(), femme_proto::state::Agent::Antigravity);
}

#[test]
fn handshake_is_pipelined_and_prompts_wait_for_the_model_switch() {
    let mut r = Rig {
        d: AgyDriver::new(),
        out: Out::default(),
        off: 0,
    };
    let l = Launch {
        model: Some("gemini-3.8-flash-low".into()),
        ..launch()
    };
    r.d.on_start(&l, &mut r.out);
    assert_eq!(methods(&r.wrote()), ["initialize", "session/new"]);
    r.d.prompt("hi", PromptHow::Queue, &mut r.out).unwrap();
    assert!(r.wrote().is_empty(), "held until the session is ready");
    assert_eq!(r.d.held_prompts().len(), 1);
    let (_, ev) = r.feed(&resp("f1", json!({"agentInfo": {"version": "1.5.20"}})));
    assert!(ev.is_empty());
    assert_eq!(r.d.version(), Some("1.5.20"));
    let (_, ev) = r.feed(&resp("f2", json!({"sessionId": "s1", "models": {"currentModelId": "gemini-4-hydrogen-high"}, "modes": {"currentModeId": "default"}})));
    assert_eq!(
        ev,
        [
            AgentEvent::Started {
                agent_sid: "s1".into(),
                model: Some("gemini-4-hydrogen-high".into())
            },
            AgentEvent::PermissionMode("default".into())
        ]
    );
    let w = r.wrote();
    assert_eq!(methods(&w), ["session/set_model"]);
    assert_eq!(
        w[0]["params"],
        json!({"sessionId": "s1", "modelId": "gemini-3.8-flash-low"})
    );
    // a prompt given while the switch is unanswered waits for it too
    r.d.prompt("second", PromptHow::Queue, &mut r.out).unwrap();
    assert!(r.wrote().is_empty());
    let (_, ev) = r.feed(&resp("f3", json!({})));
    assert_eq!(
        ev,
        [AgentEvent::ModelChanged("gemini-3.8-flash-low".into())]
    );
    let w = r.wrote();
    assert_eq!(methods(&w), ["session/prompt", "_femme/mark"]);
    assert_eq!(
        w[0]["params"]["prompt"],
        json!([{"type": "text", "text": "hi"}])
    );
    assert_eq!(w[1]["id"], "f4:turn:hi");
    assert_eq!(r.d.held_prompts().len(), 1, "one turn per prompt");
}

#[test]
fn a_turn_opens_at_its_marker_and_the_prompt_echoes() {
    let mut r = ready();
    r.d.prompt("fix it", PromptHow::Queue, &mut r.out).unwrap();
    r.wrote();
    let (at, ev) = r.feed(&marker("f3", "fix it"));
    assert_eq!(ev[0], AgentEvent::TurnStarted);
    assert_eq!(ev[1], AgentEvent::Status(AgentStatus::Working));
    assert_eq!(
        completed(&ev, ItemKind::UserMessage),
        [(
            format!("o{at}"),
            ItemStatus::Completed,
            json!({"text": "fix it"})
        )]
    );
    assert_eq!(r.d.resume_offset(), at);
    r.feed(&chunk("agent_thought_chunk", "hmm"));
    let (t, _) = r.feed(&chunk("agent_message_chunk", "do"));
    r.feed(&chunk("agent_message_chunk", "ne"));
    let (_, ev) = r.feed(&end("f3", "end_turn"));
    assert_eq!(
        completed(&ev, ItemKind::AssistantMessage),
        [(
            format!("o{t}"),
            ItemStatus::Completed,
            json!({"text": "done"})
        )]
    );
    assert!(
        matches!(&ev[ev.len() - 2], AgentEvent::TurnEnded { stop: StopReason::EndTurn, usage: Some(u), duration_ms: None } if u.input == 10 && u.cache_read == 5)
    );
    assert_eq!(ev[ev.len() - 1], AgentEvent::Status(AgentStatus::Idle));
    assert_eq!(r.d.resume_offset(), r.off);
}

#[test]
fn an_empty_chunk_makes_no_message() {
    // Qwen Code sends an empty `agent_message_chunk` at each request's start and end.
    let mut r = ready();
    r.d.prompt("go", PromptHow::Queue, &mut r.out).unwrap();
    r.feed(&chunk("agent_message_chunk", "x"));
    let (_, ev) = r.feed(&chunk("agent_message_chunk", ""));
    assert!(ev.is_empty(), "{ev:?}");
    let (_, ev) = r.feed(&end("f3", "end_turn"));
    let msgs = completed(&ev, ItemKind::AssistantMessage);
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].2, json!({"text": "x"}));
}

#[test]
fn content_before_the_marker_opens_the_turn_and_the_echo_follows() {
    let mut r = ready();
    r.d.prompt("go", PromptHow::Queue, &mut r.out).unwrap();
    let (at, ev) = r.feed(&chunk("agent_message_chunk", "x"));
    assert_eq!(ev[0], AgentEvent::TurnStarted);
    assert_eq!(r.d.resume_offset(), at);
    let (m, ev) = r.feed(&marker("f3", "go"));
    assert!(!ev.contains(&AgentEvent::TurnStarted));
    assert_eq!(completed(&ev, ItemKind::UserMessage)[0].0, format!("o{m}"));
    assert_eq!(
        completed(&ev, ItemKind::AssistantMessage).len(),
        1,
        "the echo closes the text"
    );
}

#[test]
fn stop_reasons() {
    for (stop, want) in [
        ("end_turn", StopReason::EndTurn),
        ("max_tokens", StopReason::MaxTokens),
        ("max_turn_requests", StopReason::MaxTokens),
        ("cancelled", StopReason::Interrupted),
        ("refusal", StopReason::Other("refusal".into())),
    ] {
        let mut r = ready();
        r.d.prompt("p", PromptHow::Queue, &mut r.out).unwrap();
        r.feed(&marker("f3", "p"));
        let (_, ev) = r.feed(&end("f3", stop));
        assert!(
            ev.iter()
                .any(|e| matches!(e, AgentEvent::TurnEnded { stop, .. } if *stop == want)),
            "{stop}"
        );
    }
    let mut r = ready();
    r.d.prompt("p", PromptHow::Queue, &mut r.out).unwrap();
    r.feed(&marker("f3", "p"));
    let (_, ev) = r.feed(&err("f3", -32603, "quota exhausted"));
    assert!(ev.iter().any(|e| matches!(e, AgentEvent::TurnEnded { stop: StopReason::Error(m), .. } if m == "quota exhausted")));
}

#[test]
fn a_prompt_refused_before_its_turn_is_dropped_with_a_note() {
    let mut r = ready();
    r.d.prompt("p", PromptHow::Queue, &mut r.out).unwrap();
    let (at, ev) = r.feed(&err("f3", -32602, "Session not found: s1"));
    assert!(!ev.contains(&AgentEvent::TurnStarted));
    assert_eq!(completed(&ev, ItemKind::Event)[0].0, format!("o{at}"));
    assert!(ev.contains(&AgentEvent::PromptDropped {
        text: "p".into(),
        how: PromptHow::Queue,
        reason: DropReason::Refused("Session not found: s1".into()),
        id: None
    }));
    // the late marker answer opens nothing
    let (_, ev) = r.feed(&marker("f3", "p"));
    assert!(ev.is_empty(), "{ev:?}");
    assert_eq!(r.d.status(), AgentStatus::Idle);
}

#[test]
fn prompt_modes_while_a_turn_runs() {
    let mut r = ready();
    r.d.prompt("one", PromptHow::Queue, &mut r.out).unwrap();
    r.feed(&marker("f3", "one"));
    r.wrote();
    // a steer cannot join the running turn: it waits for its end, like a queued prompt
    r.d.prompt("s", PromptHow::Steer, &mut r.out).unwrap();
    assert!(r.wrote().is_empty());
    r.d.prompt("q1", PromptHow::Queue, &mut r.out).unwrap();
    r.d.prompt("i1", PromptHow::InterruptThenSend, &mut r.out)
        .unwrap();
    assert_eq!(
        r.wrote(),
        [json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": "s1"}})]
    );
    r.d.prompt("i2", PromptHow::InterruptThenSend, &mut r.out)
        .unwrap();
    let held: Vec<String> = r.d.held_prompts().into_iter().map(|h| h.text).collect();
    assert_eq!(held, ["i1", "i2", "s", "q1"]);
    r.d.interrupt(&mut r.out).unwrap();
    assert_eq!(methods(&r.wrote()), ["session/cancel", "session/cancel"]);
    assert_eq!(
        r.d.held_prompts().len(),
        4,
        "an interrupt keeps the held prompts"
    );
    let (_, ev) = r.feed(&end("f3", "cancelled"));
    assert!(ev.iter().any(|e| matches!(
        e,
        AgentEvent::TurnEnded {
            stop: StopReason::Interrupted,
            ..
        }
    )));
    // agy may take a cancel that is left over for the prompt that comes right behind it
    assert!(r.wrote().is_empty(), "two of the three may be left over");
    r.d.wake(&mut r.out);
    let w = r.wrote();
    assert_eq!(w[0]["params"]["prompt"][0]["text"], "i1");
    // idle: steer is a plain prompt, interrupt writes nothing
    let mut r = ready();
    r.d.interrupt(&mut r.out).unwrap();
    assert!(r.wrote().is_empty());
    r.d.prompt("s", PromptHow::Steer, &mut r.out).unwrap();
    assert_eq!(methods(&r.wrote()), ["session/prompt", "_femme/mark"]);
}

#[test]
fn tool_calls_stream_and_fail_when_the_turn_ends_under_them() {
    let mut r = ready();
    r.d.prompt("t", PromptHow::Queue, &mut r.out).unwrap();
    r.feed(&marker("f3", "t"));
    let args = json!({"CommandLine": "echo hi"});
    let (_, ev) = r.feed(&upd(json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "name": "run_command", "args": args, "rawInput": args, "status": "in_progress", "kind": "execute", "title": "echo hi"})));
    assert!(
        matches!(&ev[0], AgentEvent::ItemStarted { id, kind: ItemKind::ToolCall, preview, .. } if id == "c1" && preview == "echo hi")
    );
    assert!(
        matches!(&ev[1], AgentEvent::ItemUpdated { body, .. } if body["name"] == "run_command" && body["input"] == args)
    );
    let (_, ev) = r.feed(&upd(json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "name": "run_command", "rawInput": args, "status": "completed", "rawOutput": {"output": "hi\n", "exit_code": 0}})));
    assert_eq!(
        completed(&ev, ItemKind::ToolCall)[0].1,
        ItemStatus::Completed
    );
    assert_eq!(
        completed(&ev, ItemKind::ToolResult),
        [(
            "c1:result".to_owned(),
            ItemStatus::Completed,
            json!({"call_id": "c1", "output": "hi\n", "is_error": false})
        )]
    );
    // an edit's diff, then a call still running when the turn is cancelled
    let (_, ev) = r.feed(&upd(json!({"sessionUpdate": "tool_call", "toolCallId": "c2", "name": "write_file", "rawInput": {"Path": "/w/a"}, "status": "completed", "content": [{"type": "diff", "path": "/w/a", "newText": "hi"}]})));
    assert_eq!(
        completed(&ev, ItemKind::ToolResult)[0].2["output"],
        "Edited /w/a\nhi"
    );
    r.feed(&upd(json!({"sessionUpdate": "tool_call", "toolCallId": "c3", "name": "run_command", "rawInput": {"CommandLine": "sleep 30"}, "status": "in_progress"})));
    let (_, ev) = r.feed(&end("f3", "cancelled"));
    assert_eq!(
        completed(&ev, ItemKind::ToolCall),
        [(
            "c3".to_owned(),
            ItemStatus::Failed,
            json!({"name": "run_command", "input": {"CommandLine": "sleep 30"}, "call_id": "c3"})
        )]
    );
}

#[test]
fn plan_updates_in_place() {
    let mut r = ready();
    r.d.prompt("p", PromptHow::Queue, &mut r.out).unwrap();
    r.feed(&marker("f3", "p"));
    let (at, ev) = r.feed(&upd(json!({"sessionUpdate": "plan", "entries": [{"content": "read", "status": "in_progress"}, {"content": "write", "status": "pending"}]})));
    let id = format!("o{at}");
    assert!(
        matches!(&ev[0], AgentEvent::ItemStarted { id: i, kind: ItemKind::Plan, .. } if *i == id)
    );
    let (_, ev) = r.feed(&upd(json!({"sessionUpdate": "plan", "entries": [{"content": "read", "status": "completed"}, {"content": "write", "status": "pending"}]})));
    assert_eq!(
        ev,
        [AgentEvent::ItemUpdated {
            id: id.clone(),
            body: json!({"text": "- [x] read\n- [ ] write"})
        }]
    );
    let (_, ev) = r.feed(&end("f3", "end_turn"));
    assert_eq!(completed(&ev, ItemKind::Plan)[0].0, id);
}

#[test]
fn notices_commands_mode_and_context() {
    let mut r = ready();
    let (_, ev) = r.feed(&upd(json!({"sessionUpdate": "available_commands_update", "availableCommands": [{"name": "goal"}, {"name": "compact"}]})));
    assert_eq!(
        ev,
        [AgentEvent::Commands(vec!["goal".into(), "compact".into()])]
    );
    let (_, ev) = r.feed(&upd(
        json!({"sessionUpdate": "usage_update", "used": 9313, "size": 1048576}),
    ));
    assert_eq!(
        ev,
        [AgentEvent::Context {
            used: 9313,
            window: Some(1048576),
            compact_at: None
        }]
    );
    r.d.set_permission_mode("accept-edits", &mut r.out).unwrap();
    assert_eq!(
        r.wrote()[0]["params"],
        json!({"sessionId": "s1", "modeId": "accept-edits"})
    );
    let (_, ev) = r.feed(&resp("f3", json!({})));
    assert!(ev.is_empty());
    let (_, ev) = r.feed(&upd(
        json!({"sessionUpdate": "current_mode_update", "currentModeId": "accept-edits"}),
    ));
    assert_eq!(ev, [AgentEvent::PermissionMode("accept-edits".into())]);
    for quiet in [
        json!({"sessionUpdate": "session_info_update", "title": "t"}),
        json!({"sessionUpdate": "config_option_update", "configOptions": []}),
    ] {
        assert!(r.feed(&upd(quiet)).1.is_empty());
    }
    assert!(matches!(
        &r.feed(&upd(json!({"sessionUpdate": "brand_new"}))).1[..],
        [AgentEvent::Raw(_)]
    ));
}

#[test]
fn set_model_before_the_session_is_sent_once_it_is_and_errors_are_notes() {
    let mut r = Rig {
        d: AgyDriver::new(),
        out: Out::default(),
        off: 0,
    };
    r.d.on_start(&launch(), &mut r.out);
    r.wrote();
    r.d.set_model("gemini-3.8-flash-low", &mut r.out).unwrap();
    assert!(r.wrote().is_empty());
    r.feed(&resp(
        "f2",
        json!({"sessionId": "s1", "models": {"currentModelId": "m1"}}),
    ));
    assert_eq!(methods(&r.wrote()), ["session/set_model"]);
    r.d.set_model("bogus", &mut r.out).unwrap();
    r.wrote();
    let (at, ev) = r.feed(&err("f4", -32602, "Unknown model ID: bogus"));
    assert_eq!(
        completed(&ev, ItemKind::Event),
        [(
            format!("o{at}"),
            ItemStatus::Completed,
            json!({"text": "agy did not switch to bogus: Unknown model ID: bogus"})
        )]
    );
    assert_eq!(
        r.d.set_model(" ", &mut r.out),
        Err(Error::Bad("empty model id".into()))
    );
}

/// A fork is the agent's own `session/fork` of another session: the copy's id is the answer's,
/// the chat's model is set on it (agy's copy starts on the default), and one that fails starts
/// no empty session in its place.
#[test]
fn a_fork_is_session_fork_and_the_copy_gets_the_chats_model() {
    let mut r = Rig {
        d: AgyDriver::new(),
        out: Out::default(),
        off: 0,
    };
    let l = Launch {
        fork_from: Some("s1".into()),
        model: Some("m2".into()),
        ..launch()
    };
    r.d.on_start(&l, &mut r.out);
    let w = r.wrote();
    assert_eq!(w[1]["method"], "session/fork");
    assert_eq!(
        w[1]["params"],
        json!({"cwd": "/w", "mcpServers": [], "sessionId": "s1"})
    );
    let (_, ev) = r.feed(&resp(
        "f2",
        json!({"sessionId": "s2", "models": {"currentModelId": "m1"}}),
    ));
    assert!(ev.contains(&AgentEvent::Started {
        agent_sid: "s2".into(),
        model: Some("m1".into())
    }));
    assert_eq!(r.d.agent_session_id(), Some("s2"));
    let w = r.wrote();
    assert_eq!(methods(&w), ["session/set_model"]);
    assert_eq!(w[0]["params"], json!({"sessionId": "s2", "modelId": "m2"}));

    let mut r = Rig {
        d: AgyDriver::new(),
        out: Out::default(),
        off: 0,
    };
    r.d.on_start(&l, &mut r.out);
    r.wrote();
    let (_, ev) = r.feed(&err("f2", -32602, "session not found: s1"));
    assert_eq!(completed(&ev, ItemKind::Event).len(), 1, "{ev:?}");
    assert!(r.wrote().is_empty());
    assert_eq!(r.d.agent_session_id(), None);
}

#[test]
fn resume_falls_back_to_load_whose_history_becomes_items() {
    let mut r = Rig {
        d: AgyDriver::new(),
        out: Out::default(),
        off: 0,
    };
    let l = Launch {
        resume: Some("s1".into()),
        ..launch()
    };
    r.d.on_start(&l, &mut r.out);
    let w = r.wrote();
    assert_eq!(w[1]["method"], "session/resume");
    assert_eq!(
        w[1]["params"],
        json!({"cwd": "/w", "mcpServers": [], "sessionId": "s1"})
    );
    assert_eq!(r.d.agent_session_id(), None, "not ready yet");
    let (_, ev) = r.feed(&err(
        "f2",
        -32603,
        "Failed to read session s1; retry, or load it with session/load",
    ));
    assert!(ev.is_empty());
    assert_eq!(methods(&r.wrote()), ["session/load"]);
    let (u, _) = r.feed(&chunk("user_message_chunk", "Run echo hi"));
    r.feed(&upd(json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "name": "run_command", "rawInput": {"CommandLine": "echo hi"}, "status": "completed", "rawOutput": {"output": "hi"}})));
    let (a, _) = r.feed(&chunk("agent_message_chunk", "done"));
    let (_, ev) = r.feed(&resp(
        "f3",
        json!({"sessionId": "s1", "models": {"currentModelId": "m1"}}),
    ));
    assert_eq!(
        completed(&ev, ItemKind::AssistantMessage)[0].0,
        format!("o{a}")
    );
    assert!(ev.contains(&AgentEvent::Started {
        agent_sid: "s1".into(),
        model: Some("m1".into())
    }));
    assert_eq!(r.d.agent_session_id(), Some("s1"));
    assert_eq!(r.d.status(), AgentStatus::Idle);
    assert_eq!(r.d.resume_offset(), r.off);
    let _ = u;
    // a replay of the whole history yields the same items under the same ids
    let mut r2 = Rig {
        d: AgyDriver::new(),
        out: Out::default(),
        off: 0,
    };
    r2.d.on_start(&l, &mut r2.out);
    r2.feed(&err("f2", -32603, "x"));
    let (_, ev) = r2.feed(&chunk("user_message_chunk", "Run echo hi"));
    assert!(
        ev.is_empty(),
        "a user message completes when the next item starts"
    );
    let (_, ev) = r2.feed(&upd(json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "name": "run_command", "status": "completed"})));
    assert_eq!(
        completed(&ev, ItemKind::UserMessage)[0].2,
        json!({"text": "Run echo hi"})
    );
    // load fails too: a note, and a new session
    let (at, ev) = r2.feed(&err("f3", -32002, "Session not found: s1"));
    let notes = completed(&ev, ItemKind::Event);
    assert_eq!(notes[0].0, format!("o{at}"));
    assert!(notes[0].2["text"]
        .as_str()
        .unwrap()
        .contains("could not resume session s1"));
    let w = r2.wrote();
    assert_eq!(
        methods(&w),
        [
            "initialize",
            "session/resume",
            "session/load",
            "session/new"
        ]
    );
}

#[test]
fn a_permission_that_carries_questions_asks_them_and_answers_with_them() {
    // Qwen Code's ask_user_question: Submit/Cancel, the questions in rawInput, answers back in the reply
    let mut r = ready();
    r.d.prompt("p", PromptHow::Queue, &mut r.out).unwrap();
    r.feed(&marker("f3", "p"));
    r.wrote();
    let (_, ev) = r.feed(&json!({"jsonrpc": "2.0", "id": 6, "method": "session/request_permission", "params": {"sessionId": "s1",
        "options": [{"optionId": "proceed_once", "name": "Submit", "kind": "allow_once"}, {"optionId": "cancel", "name": "Cancel", "kind": "reject_once"}],
        "toolCall": {"toolCallId": "B1", "title": "Ask user 2 questions", "kind": "think", "rawInput": {"questions": [
            {"question": "Time split?", "header": "Time", "options": [{"label": "50/50", "description": "d"}, {"label": "mostly data", "description": "d"}], "multiSelect": false},
            {"question": "Which months?", "header": "Months", "options": [{"label": "Aug"}, {"label": "Sep"}], "multiSelect": true}]}}}}));
    let asked: Vec<_> = ev
        .iter()
        .filter_map(|e| match e {
            AgentEvent::QuestionAsked { item_id, q } => Some((item_id.clone(), q.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(asked.len(), 2, "{ev:?}");
    assert_eq!(asked[0].0, "B1:perm#0");
    assert_eq!(asked[0].1.prompt, "Time split?");
    assert_eq!(asked[0].1.options, ["50/50", "mostly data"]);
    assert!(asked[1].1.multi && asked[1].1.free_text);
    r.d.answer("B1:perm#0", &Answer::Option(1), &mut r.out)
        .unwrap();
    assert!(r.wrote().is_empty(), "nothing goes out while one is open");
    r.d.answer("B1:perm#1", &Answer::Options(vec![0, 1]), &mut r.out)
        .unwrap();
    assert_eq!(
        r.wrote(),
        [json!({"jsonrpc": "2.0", "id": 6, "result": {
            "outcome": {"outcome": "selected", "optionId": "proceed_once"},
            "answers": {"0": "mostly data", "1": "Aug, Sep"}}})]
    );
}

#[test]
fn permission_requests_are_questions() {
    let mut r = ready();
    r.d.prompt("p", PromptHow::Queue, &mut r.out).unwrap();
    r.feed(&marker("f3", "p"));
    r.wrote();
    let req = |id: &str, call: &str| json!({"jsonrpc": "2.0", "method": "session/request_permission", "id": id, "params": {"sessionId": "s1", "toolCall": {"toolCallId": call, "name": "run_command", "title": "echo hi"}, "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}, {"optionId": "deny", "name": "Deny", "kind": "reject_once"}]}});
    let (_, ev) = r.feed(&req("1", "c1"));
    let AgentEvent::QuestionAsked { item_id, q } = &ev[0] else {
        panic!("{ev:?}")
    };
    assert_eq!(item_id, "c1:perm");
    assert_eq!(q.prompt, "Allow echo hi?");
    assert_eq!(q.options, ["Allow", "Deny"]);
    assert_eq!(ev[1], AgentEvent::Status(AgentStatus::Blocked));
    r.d.answer("c1:perm", &Answer::Option(0), &mut r.out)
        .unwrap();
    assert_eq!(
        r.wrote(),
        [
            json!({"jsonrpc": "2.0", "id": "1", "result": {"outcome": {"outcome": "selected", "optionId": "allow"}}})
        ]
    );
    assert_eq!(
        r.d.answer("c1:perm", &Answer::Option(0), &mut r.out),
        Err(Error::UnknownRequest("c1:perm".into()))
    );
    let (_, ev) = r.feed(&chunk("agent_message_chunk", "x"));
    assert_eq!(
        ev[0],
        AgentEvent::QuestionResolved {
            request_id: "c1:perm".into()
        }
    );
    assert!(ev.contains(&AgentEvent::Status(AgentStatus::Working)));
    // by label, and an interrupt answers an open one `cancelled`
    r.feed(&req("2", "c2"));
    assert!(matches!(
        r.d.answer("c2:perm", &Answer::Text("Nope".into()), &mut r.out),
        Err(Error::Bad(_))
    ));
    r.d.interrupt(&mut r.out).unwrap();
    assert_eq!(
        r.wrote(),
        [
            json!({"jsonrpc": "2.0", "id": "2", "result": {"outcome": {"outcome": "cancelled"}}}),
            json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": "s1"}})
        ]
    );
    let (_, ev) = r.feed(&end("f3", "cancelled"));
    let q = completed(&ev, ItemKind::Question);
    assert_eq!((q[0].0.as_str(), q[0].1), ("c2:perm", ItemStatus::Failed));
    assert_eq!(q[0].2["reason"], "interrupted");
    assert!(ev.contains(&AgentEvent::QuestionResolved {
        request_id: "c2:perm".into()
    }));
    assert_eq!(r.d.status(), AgentStatus::Idle);
}

#[test]
fn an_agent_request_we_do_not_serve_is_refused() {
    let mut r = ready();
    let (_, ev) = r.feed(&json!({"jsonrpc": "2.0", "method": "fs/read_text_file", "id": "7", "params": {"path": "/etc/hosts"}}));
    assert!(matches!(&ev[..], [AgentEvent::Raw(_)]));
    let w = r.wrote();
    assert_eq!(w[0]["id"], "7");
    assert_eq!(w[0]["error"]["code"], -32601);
}

fn ask_call(call: &str, questions: Value) -> Value {
    upd(
        json!({"sessionUpdate": "tool_call", "toolCallId": call, "name": "ask_question", "rawInput": {"questions": questions}, "status": "in_progress", "kind": "other"}),
    )
}

#[test]
fn several_questions_in_one_call_are_answered_in_one_prompt() {
    let mut r = ready();
    r.d.prompt("p", PromptHow::Queue, &mut r.out).unwrap();
    r.feed(&marker("f3", "p"));
    let (_, ev) = r.feed(&ask_call(
        "c9",
        json!([
            {"question": "Color?", "options": ["Red", "Blue"], "is_multi_select": false},
            {"question": "Sizes?", "options": ["S", "M", "L"], "is_multi_select": true}
        ]),
    ));
    let asked: Vec<(String, bool)> = ev
        .iter()
        .filter_map(|e| match e {
            AgentEvent::QuestionAsked { item_id, q } => Some((item_id.clone(), q.multi)),
            _ => None,
        })
        .collect();
    assert_eq!(
        asked,
        [("c9#0".to_owned(), false), ("c9#1".to_owned(), true)]
    );
    r.feed(&end("f3", "end_turn"));
    assert_eq!(r.d.status(), AgentStatus::Blocked);
    r.wrote();
    r.d.answer("c9#0", &Answer::Option(1), &mut r.out).unwrap();
    assert!(r.wrote().is_empty(), "waits for the other question");
    assert_eq!(
        r.d.answer("c9#0", &Answer::Option(0), &mut r.out),
        Err(Error::UnknownRequest("c9#0".into()))
    );
    r.d.answer("c9#1", &Answer::Options(vec![0, 2]), &mut r.out)
        .unwrap();
    let w = r.wrote();
    assert_eq!(
        w[0]["params"]["prompt"][0]["text"],
        "Color?: Blue\nSizes?: S, L"
    );
    // the turn is over and the question lines are behind the resume offset now: a replay
    // cannot meet them, so there is nothing to persist
    assert!(r.d.pending_answers().is_empty());
    let (_, ev) = r.feed(&marker("f4", "Color?: Blue\nSizes?: S, L"));
    let resolved: Vec<&AgentEvent> = ev
        .iter()
        .filter(|e| matches!(e, AgentEvent::QuestionResolved { .. }))
        .collect();
    assert_eq!(resolved.len(), 2);
    assert!(
        completed(&ev, ItemKind::Question).is_empty(),
        "the daemon records answers it gave"
    );
    // agy completes the call after the answer: nothing is asked again
    let (_, ev) = r.feed(&upd(json!({"sessionUpdate": "tool_call_update", "toolCallId": "c9", "name": "ask_question", "status": "in_progress"})));
    assert!(ev.is_empty(), "{ev:?}");
    r.feed(&upd(json!({"sessionUpdate": "tool_call_update", "toolCallId": "c9", "name": "ask_question", "status": "completed"})));
    assert_eq!(r.d.status(), AgentStatus::Working);
}

#[test]
fn a_plain_prompt_answers_the_open_question_and_cancel_sends_nothing() {
    let mut r = ready();
    r.d.prompt("p", PromptHow::Queue, &mut r.out).unwrap();
    r.feed(&marker("f3", "p"));
    r.feed(&ask_call(
        "c1",
        json!([{"question": "Red or blue?", "options": ["Red", "Blue"]}]),
    ));
    r.feed(&end("f3", "end_turn"));
    r.d.prompt("green, actually", PromptHow::Queue, &mut r.out)
        .unwrap();
    let (_, ev) = r.feed(&marker("f4", "green, actually"));
    let q = completed(&ev, ItemKind::Question);
    assert_eq!((q[0].0.as_str(), q[0].1), ("c1", ItemStatus::Answered));
    assert_eq!(q[0].2["answered"], json!({"Text": "green, actually"}));
    assert_eq!(
        ev[2],
        AgentEvent::TurnStarted,
        "the question closes before the turn opens: {ev:?}"
    );
    assert_eq!(ev[3], AgentEvent::Status(AgentStatus::Working));
    // Cancel: no prompt
    let mut r = ready();
    r.d.prompt("p", PromptHow::Queue, &mut r.out).unwrap();
    r.feed(&marker("f3", "p"));
    r.feed(&ask_call(
        "c1",
        json!([{"question": "Red or blue?", "options": ["Red", "Blue"]}]),
    ));
    r.feed(&end("f3", "end_turn"));
    r.wrote();
    r.d.answer("c1", &Answer::Cancel, &mut r.out).unwrap();
    assert!(r.wrote().is_empty());
    let (_, ev) = r.feed(&upd(
        json!({"sessionUpdate": "usage_update", "used": 1, "size": 2}),
    ));
    assert!(ev.contains(&AgentEvent::QuestionResolved {
        request_id: "c1".into()
    }));
    assert!(ev.contains(&AgentEvent::Status(AgentStatus::Idle)));
}

#[test]
fn attach_keeps_answered_questions_answered() {
    let mut r = ready();
    r.d.prompt("p", PromptHow::Queue, &mut r.out).unwrap();
    let (start, _) = r.feed(&marker("f3", "p"));
    let ask = ask_call(
        "c1",
        json!([{"question": "Red or blue?", "options": ["Red", "Blue"]}]),
    );
    r.feed(&ask);
    // answered while the turn still runs: the answer waits as a held prompt
    r.d.answer("c1", &Answer::Option(1), &mut r.out).unwrap();
    assert_eq!(r.d.held_prompts()[0].text, "Blue");
    let att = Attach {
        resume_offset: r.d.resume_offset(),
        agent_sid: r.d.agent_session_id().map(str::to_owned),
        model: None,
        answers: r.d.pending_answers(),
        epoch: 1,
    };
    assert_eq!(att.resume_offset, start, "the open turn holds the offset");
    assert_eq!(att.answers, [("c1".to_owned(), Answer::Option(1))]);
    let mut b = Rig {
        d: AgyDriver::new(),
        out: Out::default(),
        off: start,
    };
    b.d.attach(&launch(), &att, &mut b.out);
    assert_eq!(b.d.resume_offset(), att.resume_offset);
    b.feed(&marker("f3", "p"));
    let (_, ev) = b.feed(&ask);
    assert!(
        !ev.iter()
            .any(|e| matches!(e, AgentEvent::QuestionAsked { .. })),
        "{ev:?}"
    );
    assert_eq!(
        b.d.answer("c1", &Answer::Option(0), &mut b.out),
        Err(Error::UnknownRequest("c1".into()))
    );
    let (_, ev) = b.feed(&end("f3", "end_turn"));
    assert!(
        ev.contains(&AgentEvent::Status(AgentStatus::Idle)),
        "{ev:?}"
    );
    assert!(b.out.stdin.is_empty());
    // the daemon sends the held answer again; new requests carry the epoch
    b.d.prompt("Blue", PromptHow::Queue, &mut b.out).unwrap();
    assert_eq!(b.wrote()[0]["id"], "f1-1");
}

#[test]
fn attach_without_a_session_takes_it_from_the_replay() {
    let mut b = Rig {
        d: AgyDriver::new(),
        out: Out::default(),
        off: 0,
    };
    b.d.attach(
        &launch(),
        &Attach {
            epoch: 2,
            ..Attach::default()
        },
        &mut b.out,
    );
    b.d.prompt("early", PromptHow::Queue, &mut b.out).unwrap();
    assert!(b.wrote().is_empty());
    assert_eq!(b.d.resume_offset(), 0);
    b.feed(&resp("f1", json!({})));
    assert_eq!(b.d.resume_offset(), 0, "the handshake holds the offset");
    let (_, ev) = b.feed(&resp(
        "f2",
        json!({"sessionId": "s9", "models": {"currentModelId": "m"}}),
    ));
    assert!(ev.contains(&AgentEvent::Started {
        agent_sid: "s9".into(),
        model: Some("m".into())
    }));
    let w = b.wrote();
    assert_eq!(w[0]["id"], "f2-1");
    assert_eq!(w[0]["params"]["sessionId"], "s9");
    assert_eq!(b.d.resume_offset(), b.off);
}

#[test]
fn exit_closes_everything_and_drops_what_never_ran() {
    let mut r = ready();
    r.d.prompt("one", PromptHow::Queue, &mut r.out).unwrap();
    r.feed(&marker("f3", "one"));
    r.feed(&chunk("agent_message_chunk", "par"));
    r.feed(&upd(json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "name": "run_command", "status": "in_progress"})));
    r.feed(&ask_call(
        "c2",
        json!([{"question": "Q?", "options": ["a"]}]),
    ));
    r.d.prompt("two", PromptHow::Queue, &mut r.out).unwrap();
    let ev = r.d.on_exit(Some(1));
    let q = completed(&ev, ItemKind::Question);
    assert_eq!(
        (q[0].1, q[0].2["reason"].as_str()),
        (ItemStatus::Failed, Some("agy exited"))
    );
    assert_eq!(completed(&ev, ItemKind::ToolCall)[0].1, ItemStatus::Failed);
    assert!(ev.iter().any(|e| matches!(
        e,
        AgentEvent::TurnEnded {
            stop: StopReason::Interrupted,
            ..
        }
    )));
    assert!(ev.contains(&AgentEvent::PromptDropped {
        text: "two".into(),
        how: PromptHow::Queue,
        reason: DropReason::Exited,
        id: None
    }));
    assert!(
        !ev.iter()
            .any(|e| matches!(e, AgentEvent::PromptDropped { text, .. } if text == "one")),
        "the open turn's prompt ran"
    );
    assert!(completed(&ev, ItemKind::Event)[0].2["text"]
        .as_str()
        .unwrap()
        .starts_with("Not sent, agy exited: two"));
    let idle = ev
        .iter()
        .position(|e| *e == AgentEvent::Status(AgentStatus::Idle))
        .unwrap();
    let dropped = ev
        .iter()
        .position(|e| matches!(e, AgentEvent::PromptDropped { .. }))
        .unwrap();
    assert!(
        idle < dropped,
        "the turn closes before the prompts are dropped"
    );
    assert_eq!(ev[ev.len() - 1], AgentEvent::Exited { code: Some(1) });
    let mut out = Out::default();
    assert_eq!(
        r.d.prompt("x", PromptHow::Queue, &mut out),
        Err(Error::State("agy has exited"))
    );
    assert_eq!(r.d.interrupt(&mut out), Err(Error::State("agy has exited")));
    assert_eq!(
        r.d.set_model("m", &mut out),
        Err(Error::State("agy has exited"))
    );
    assert_eq!(
        r.d.answer("c2", &Answer::Cancel, &mut out),
        Err(Error::State("agy has exited"))
    );
    assert!(out.stdin.is_empty());
    // a prompt written and never begun is dropped too
    let mut r = ready();
    r.d.prompt("unread", PromptHow::Queue, &mut r.out).unwrap();
    let ev = r.d.on_exit(None);
    assert_eq!(
        ev[0],
        AgentEvent::PromptDropped {
            text: "unread".into(),
            how: PromptHow::Queue,
            reason: DropReason::Exited,
            id: None
        }
    );
}

#[test]
fn non_json_and_odd_lines_never_panic() {
    let mut r = ready();
    assert!(matches!(
        &r.d.on_line(r.off, b"agy: warming up", &mut r.out)[..],
        [AgentEvent::Raw(Value::String(_))]
    ));
    assert!(r.d.on_line(r.off, b"   ", &mut r.out).is_empty());
    assert!(matches!(
        &r.d.on_line(r.off, b"[1,2]", &mut r.out)[..],
        [AgentEvent::Raw(_)]
    ));
}

proptest! {
    #[test]
    fn random_lines_never_panic(lines in proptest::collection::vec(any::<Vec<u8>>(), 0..20), jsons in proptest::collection::vec(0usize..12, 0..30)) {
        let shapes = [
            marker("f3", "x"), end("f3", "end_turn"), err("f3", 1, "e"), chunk("agent_message_chunk", "a"),
            chunk("user_message_chunk", "u"), upd(json!({"sessionUpdate": "tool_call", "toolCallId": "c"})),
            upd(json!({"sessionUpdate": "tool_call_update", "toolCallId": "c", "status": "completed"})),
            ask_call("q", json!([{"question": "?", "options": [1, {"label": "b"}]}])),
            upd(json!({"sessionUpdate": "plan", "entries": "no"})),
            json!({"jsonrpc": "2.0", "method": "session/request_permission", "id": 5, "params": {}}),
            resp("f2", json!({"sessionId": 3})), json!({"id": null, "method": null}),
        ];
        let mut r = ready();
        r.d.prompt("x", PromptHow::Queue, &mut r.out).unwrap();
        for l in lines.iter().filter(|l| !l.contains(&b'\n')) {
            r.d.on_line(r.off, l, &mut r.out);
            r.off += l.len() as u64 + 1;
        }
        for j in jsons {
            r.feed(&shapes[j]);
        }
        let _ = r.d.answer("q", &Answer::Option(3), &mut r.out);
        let _ = r.d.answer("q", &Answer::Options(vec![0, 1]), &mut r.out);
        let ev = r.d.on_exit(None);
        let exited = matches!(ev.last(), Some(AgentEvent::Exited { .. }));
        prop_assert!(exited);
    }
}
