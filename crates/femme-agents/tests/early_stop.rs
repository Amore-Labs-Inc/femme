//! A stop the user asks for before the agent has begun the turn it is meant for: the same rules for
//! every engine. It belongs to that one message, no other message is stopped with it, lost or sent
//! twice.

use femme_agents::{
    agy::AgyDriver, claude::ClaudeDriver, codex::CodexDriver, pi::PiDriver, AgentEvent,
    AgentStatus, Attach, Driver, Launch, Out,
};
use femme_proto::rpc::PromptHow::{self, InterruptThenSend, Queue, Steer};
use femme_proto::state::ItemKind;
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Engine {
    Claude,
    Codex,
    Agy,
    Pi,
}
use Engine::*;

const ALL: [Engine; 4] = [Claude, Codex, Agy, Pi];

/// An agent played by hand: it begins and ends turns when the test says so.
struct Rig {
    engine: Engine,
    d: Box<dyn Driver>,
    out: Out,
    at: u64,
    turns: u32,
}

impl Rig {
    /// The process runs and has not answered yet.
    fn starting(engine: Engine) -> Rig {
        let d: Box<dyn Driver> = match engine {
            Claude => Box::new(ClaudeDriver::new()),
            Codex => Box::new(CodexDriver::new()),
            Agy => Box::new(AgyDriver::new()),
            Pi => Box::new(PiDriver::new()),
        };
        Rig::of(engine, d)
    }

    fn of(engine: Engine, mut d: Box<dyn Driver>) -> Rig {
        let mut out = Out::default();
        d.on_start(&Launch::default(), &mut out);
        let (at, turns) = (0, 0);
        Rig {
            engine,
            d,
            out,
            at,
            turns,
        }
    }

    fn new(engine: Engine) -> Rig {
        let mut r = Rig::starting(engine);
        r.ready();
        r
    }

    fn line(&mut self, v: Value) -> Vec<AgentEvent> {
        let text = v.to_string();
        let ev = self.d.on_line(self.at, text.as_bytes(), &mut self.out);
        self.at += text.len() as u64 + 1;
        ev
    }

    fn written(&self) -> Vec<Value> {
        let lines = self.out.lines();
        lines
            .iter()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// The id of the last request `method` (`type` for pi).
    fn id_of(&self, method: &str) -> Value {
        let is = |v: &&Value| v["method"] == method || v["type"] == method;
        let all = self.written();
        let found = all.iter().rev().find(is);
        found.unwrap_or_else(|| panic!("no {method}: {all:#?}"))["id"].clone()
    }

    fn ready(&mut self) {
        match self.engine {
            Claude => {
                self.line(
                    json!({"type":"control_response","response":{"subtype":"success",
                    "request_id":"femme-init","response":{}}}),
                );
            }
            Codex => {
                let id = self.id_of("initialize");
                self.line(json!({"id": id, "result": {}}));
                let id = self.id_of("thread/start");
                self.line(json!({"id": id, "result": {"thread": {"id": "th"}}}));
            }
            Agy => {
                let id = self.id_of("initialize");
                self.line(json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":1}}));
                let id = self.id_of("session/new");
                self.line(json!({"jsonrpc":"2.0","id":id,"result":{"sessionId":"s"}}));
            }
            Pi => {}
        }
    }

    /// The texts of the messages the agent was given.
    fn sent(&self) -> Vec<String> {
        let text = |v: &Value| {
            let t = match self.engine {
                Claude => &v["message"]["content"][0]["text"],
                Codex => &v["params"]["input"][0]["text"],
                Agy => &v["params"]["prompt"][0]["text"],
                Pi => &v["message"],
            };
            t.as_str().map(str::to_owned)
        };
        self.written().iter().filter_map(text).collect()
    }

    /// How often the agent was told to stop.
    fn stops(&self) -> usize {
        let stop = |v: &&Value| match self.engine {
            Claude => v["request"]["subtype"] == "interrupt",
            Codex => v["method"] == "turn/interrupt",
            Agy => v["method"] == "session/cancel",
            Pi => v["type"] == "abort",
        };
        self.written().iter().filter(stop).count()
    }

    /// The uuid of the last message given to Claude.
    fn uuid(&self) -> Value {
        let all = self.written();
        all.iter().rev().find(|v| v["type"] == "user").unwrap()["uuid"].clone()
    }

    /// The agent begins the turn of the message it was given last.
    fn begins(&mut self) {
        self.turns += 1;
        let turn = json!({"id": format!("t{}", self.turns)});
        match self.engine {
            Claude => {
                let u = self.uuid();
                for state in ["queued", "started"] {
                    self.line(json!({"type":"command_lifecycle","command_uuid":u,"state":state}));
                }
            }
            Codex => {
                let id = self.id_of("turn/start");
                self.line(json!({"id": id, "result": {"turn": turn}}));
                self.line(json!({"method":"turn/started","params":{"threadId":"th","turn":turn}}));
            }
            Agy => {
                self.line(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s",
                    "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"."}}}}));
            }
            Pi => {
                let id = self.id_of("prompt");
                self.line(
                    json!({"type":"response","id":id,"command":"prompt","success":true,
                    "data":{"disposition":"started"}}),
                );
                self.line(json!({"type":"agent_start"}));
            }
        }
    }

    fn ends(&mut self) {
        match self.engine {
            Claude => {
                let u = self.uuid();
                self.line(
                    json!({"type":"result","subtype":"success","stop_reason":"end_turn",
                    "user_message_uuids":[u]}),
                );
            }
            Codex => {
                let turn = json!({"id": format!("t{}", self.turns), "status": "completed"});
                self.line(
                    json!({"method":"turn/completed","params":{"threadId":"th","turn":turn}}),
                );
            }
            Agy => {
                self.agy_ends("end_turn");
                // the pause after a stop that may be left over is up
                if self.d.wake_at().is_some() {
                    self.d.wake(&mut self.out);
                }
            }
            Pi => {
                self.line(json!({"type":"agent_settled"}));
            }
        }
    }

    /// agy answers the prompt written last.
    fn agy_ends(&mut self, reason: &str) {
        let id = self.id_of("session/prompt");
        self.line(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":reason}}));
    }

    /// The agent does not take the message it was given last.
    fn refuses(&mut self) {
        match self.engine {
            Claude => {
                let u = self.uuid();
                self.line(json!({"type":"command_lifecycle","command_uuid":u,"state":"cancelled"}));
            }
            Codex => {
                let id = self.id_of("turn/start");
                self.line(json!({"id": id, "error": {"code": 1, "message": "no"}}));
            }
            Agy => {
                let id = self.id_of("session/prompt");
                self.line(json!({"jsonrpc":"2.0","id":id,"error":{"code":1,"message":"no"}}));
            }
            Pi => {
                let id = self.id_of("prompt");
                self.line(
                    json!({"type":"response","id":id,"command":"prompt","success":false,
                    "error":"no"}),
                );
            }
        }
    }

    fn says(&mut self, text: &str, how: PromptHow) {
        self.d.prompt(text, how, &mut self.out).unwrap();
    }

    fn stop(&mut self) {
        self.d.interrupt(&mut self.out).unwrap();
    }

    /// The turn of the message given last begins: is it stopped once it has?
    fn is_stopped(&mut self) -> bool {
        let before = self.stops();
        self.begins();
        self.stops() > before
    }
}

#[test]
fn a_stop_before_the_turn_begins_stops_it_when_it_does() {
    for engine in ALL {
        let mut r = Rig::new(engine);
        r.says("A", Queue);
        r.stop();
        assert!(r.d.stopping(), "{engine:?}");
        assert!(r.is_stopped(), "{engine:?}");
        r.ends();
        assert!(!r.d.stopping(), "{engine:?}");
        assert_eq!(r.sent(), ["A"], "{engine:?}");
    }
}

#[test]
fn a_message_written_after_the_stop_runs_and_once() {
    for engine in ALL {
        for how in [Queue, Steer] {
            let mut r = Rig::new(engine);
            r.says("A", Queue);
            r.stop();
            r.says("B", how);
            assert_eq!(r.sent(), ["A"], "{engine:?} {how:?}: B waits for A's end");
            assert!(r.is_stopped(), "{engine:?} {how:?}");
            // the same while the stopped turn is still going
            r.says("C", how);
            assert_eq!(r.sent(), ["A"], "{engine:?} {how:?}");
            r.ends();
            assert_eq!(r.sent(), ["A", "B"], "{engine:?} {how:?}");
            assert!(!r.is_stopped(), "{engine:?} {how:?}: B is stopped");
            r.ends();
            assert_eq!(r.sent(), ["A", "B", "C"], "{engine:?} {how:?}");
            assert!(!r.is_stopped(), "{engine:?} {how:?}: C is stopped");
        }
    }
}

#[test]
fn stop_and_send_in_the_same_moment_ends_with_the_new_message_running() {
    for engine in ALL {
        let mut r = Rig::new(engine);
        r.says("A", Queue);
        r.says("B", InterruptThenSend);
        assert_eq!(r.sent(), ["A"], "{engine:?}");
        assert!(r.is_stopped(), "{engine:?}");
        r.ends();
        assert_eq!(r.sent(), ["A", "B"], "{engine:?}");
        assert!(!r.is_stopped(), "{engine:?}: B is stopped");
        r.ends();
        assert_eq!(r.sent(), ["A", "B"], "{engine:?}");
        assert!(r.d.held_prompts().is_empty(), "{engine:?}");
    }
}

#[test]
fn a_stop_with_nothing_on_its_way_is_forgotten() {
    for engine in ALL {
        let mut r = Rig::new(engine);
        r.stop();
        assert!(!r.d.stopping(), "{engine:?}");
        r.says("A", Queue);
        assert!(!r.is_stopped(), "{engine:?}");
        r.ends();
        r.stop();
        r.says("B", Queue);
        assert!(!r.is_stopped(), "{engine:?}");
    }
}

#[test]
fn a_stop_goes_with_a_message_that_never_runs_and_with_the_process() {
    for engine in ALL {
        let mut r = Rig::new(engine);
        r.says("A", Queue);
        r.stop();
        r.refuses();
        assert!(!r.d.stopping(), "{engine:?}");
        r.says("B", Queue);
        assert!(!r.is_stopped(), "{engine:?}");

        let mut r = Rig::new(engine);
        r.says("A", Queue);
        r.stop();
        r.d.on_exit(None);
        assert!(!r.d.stopping(), "{engine:?}");
    }
}

/// pi takes a message while it starts, like any other.
#[test]
fn a_stop_while_the_agent_starts_is_for_the_message_that_waits() {
    for engine in [Claude, Codex, Agy] {
        for how in [Queue, Steer] {
            let mut r = Rig::starting(engine);
            r.says("A", Queue);
            r.stop();
            r.says("B", how);
            assert!(r.sent().is_empty(), "{engine:?}");
            r.ready();
            assert_eq!(r.sent(), ["A"], "{engine:?}");
            assert!(r.is_stopped(), "{engine:?}");
            r.ends();
            assert_eq!(r.sent(), ["A", "B"], "{engine:?}");
            assert!(!r.is_stopped(), "{engine:?}: B is stopped");
        }

        // stop and send
        let mut r = Rig::starting(engine);
        r.says("A", Queue);
        r.says("B", InterruptThenSend);
        r.ready();
        assert_eq!(r.sent(), ["A"], "{engine:?}");
        assert!(r.is_stopped(), "{engine:?}");
        r.ends();
        assert_eq!(r.sent(), ["A", "B"], "{engine:?}");
        assert!(!r.is_stopped(), "{engine:?}: B is stopped");

        // two of those: neither stops the other
        let mut r = Rig::starting(engine);
        r.says("A", InterruptThenSend);
        r.says("B", InterruptThenSend);
        r.ready();
        assert_eq!(r.sent(), ["A"], "{engine:?}");
        assert!(!r.is_stopped(), "{engine:?}: A is stopped");
        r.ends();
        assert!(!r.is_stopped(), "{engine:?}: B is stopped");
        assert_eq!(r.sent(), ["A", "B"], "{engine:?}");
    }
}

/// Claude: a turn nobody asked for (a background task that ended) comes first. The stop is not for
/// that one, and is still there for the message.
#[test]
fn a_turn_nobody_prompted_does_not_use_up_the_stop() {
    let mut r = Rig::new(Claude);
    r.says("A", Queue);
    r.stop();
    r.line(json!({"type":"command_lifecycle","command_uuid":"task","state":"started"}));
    assert_eq!(r.stops(), 0);
    r.line(
        json!({"type":"result","subtype":"success","stop_reason":"end_turn",
        "user_message_uuids":["task"]}),
    );
    assert!(r.is_stopped());
}

/// Claude: a message taken back while Claude starts takes its stop along.
#[test]
fn a_message_taken_back_leaves_no_stop_for_the_next() {
    let mut r = Rig::starting(Claude);
    r.d.prompt_with_id("a", "A", Queue, &mut r.out).unwrap();
    r.says("B", Queue);
    r.stop();
    assert_eq!(r.d.take_back("a", &mut r.out).unwrap().len(), 1);
    r.ready();
    assert_eq!(r.sent(), ["B"]);
    assert!(!r.is_stopped(), "B is stopped");
}

/// pi: a run it had not reported turns the message down, which is given again after it. The stop
/// was for the message.
#[test]
fn a_message_pi_takes_only_the_second_time_is_still_stopped() {
    let mut r = Rig::new(Pi);
    r.says("A", Queue);
    r.stop();
    r.line(json!({"type":"agent_start"}));
    r.refuses();
    r.line(json!({"type":"agent_settled"}));
    assert_eq!(r.sent(), ["A", "A"]);
    assert!(r.is_stopped());
}

/// An ACP agent does not say when it begins: the stop can be said again until something shows, and
/// never to the next message. The others say it, so nothing is repeated.
#[test]
fn a_stop_that_may_not_have_been_heard_can_be_said_again() {
    for engine in ALL {
        let mut r = Rig::new(engine);
        r.says("A", Queue);
        r.stop();
        r.says("B", Queue);
        assert_eq!(r.d.wake_at().is_some(), engine == Agy, "{engine:?}");
        let before = r.stops();
        r.d.wake(&mut r.out);
        assert_eq!(r.stops() - before, usize::from(engine == Agy), "{engine:?}");
        assert!(r.is_stopped(), "{engine:?}");
        r.ends();
        let before = r.stops();
        assert!(r.d.wake_at().is_none(), "{engine:?}");
        r.d.wake(&mut r.out);
        assert_eq!(r.stops(), before, "{engine:?}: B is stopped");
    }
}

/// agy now and then says a prompt back, also a stopped one when the next is already written: each
/// message is in the chat once, and the next one's stop is still open.
#[test]
fn a_prompt_agy_says_back_is_no_message_and_no_beginning() {
    let mut r = Rig::new(Agy);
    let update = |kind: &str, text: &str| {
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s",
        "update":{"sessionUpdate":kind,"content":{"type":"text","text":text}}}})
    };
    let no_marker = |id: Value| {
        json!({"jsonrpc":"2.0","id":id,
        "error":{"code":-32601,"message":"Method not found"}})
    };
    r.says("A", Queue);
    let marker = r.id_of("_femme/mark");
    let mut ev = r.line(no_marker(marker));
    r.stop();
    r.says("B", Queue);
    r.ends();
    r.stop();
    ev.extend(r.line(update("user_message_chunk", "A")));
    assert!(r.d.wake_at().is_some(), "B has shown nothing yet");
    let marker = r.id_of("_femme/mark");
    ev.extend(r.line(no_marker(marker)));
    ev.extend(r.line(update("user_message_chunk", "B")));
    ev.extend(r.line(update("agent_message_chunk", ".")));
    let rows: Vec<&Value> = ev
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ItemCompleted {
                kind: ItemKind::UserMessage,
                body,
                ..
            } => Some(&body["text"]),
            _ => None,
        })
        .collect();
    assert_eq!(rows, ["A", "B"]);
}

/// The first thing an ACP agent sends after a stop it did not hear is a permission request: the stop
/// is said again at once, and the question is answered with it.
#[test]
fn a_permission_request_after_the_stop_is_a_sign_of_work() {
    let mut r = Rig::new(Agy);
    r.says("A", Queue);
    r.stop();
    r.line(
        json!({"jsonrpc":"2.0","id":7,"method":"session/request_permission","params":{
        "sessionId":"s","toolCall":{"toolCallId":"c","title":"echo hi"},
        "options":[{"optionId":"allow","name":"Allow","kind":"allow_once"}]}}),
    );
    let cancelled = |r: &Rig| {
        let all = r.written();
        all.iter()
            .any(|v| v["id"] == 7 && v["result"]["outcome"]["outcome"] == "cancelled")
    };
    assert_eq!(r.stops(), 2);
    assert!(cancelled(&r));
    assert!(r.d.wake_at().is_none(), "it was heard");
}

/// agy takes a cancel that comes just before a prompt for that prompt now and then. When more went
/// out than the stopped turn used up, the next message waits a moment, and then runs once.
#[test]
fn a_stop_that_is_left_over_cannot_hit_the_next_message() {
    // (stops, how the turn ended, the next message waits)
    for (stops, reason, waits) in [
        (1, "cancelled", false),
        (2, "cancelled", true),
        (1, "end_turn", true),
        (0, "end_turn", false),
    ] {
        let what = format!("{stops} stops, {reason}");
        let mut r = Rig::new(Agy);
        r.says("A", Queue);
        r.begins();
        for _ in 0..stops {
            r.stop();
        }
        r.says("B", Queue);
        r.agy_ends(reason);
        assert_eq!(r.d.wake_at().is_some(), waits, "{what}");
        if !waits {
            assert_eq!(r.sent(), ["A", "B"], "{what}");
            continue;
        }
        r.says("C", Queue);
        assert_eq!(r.sent(), ["A"], "{what}: neither may go out yet");
        assert_eq!(r.d.held_prompts().len(), 2, "{what}");
        r.d.wake(&mut r.out);
        assert_eq!(r.sent(), ["A", "B"], "{what}");
        assert_eq!(r.stops(), stops, "{what}: B is stopped");
        assert!(r.d.wake_at().is_none(), "{what}");
        r.d.wake(&mut r.out);
        r.begins();
        r.ends();
        assert_eq!(r.sent(), ["A", "B", "C"], "{what}");
        assert_eq!(r.stops(), stops, "{what}");
    }
}

/// A stop in that moment is for the message that waits, and only for that one.
#[test]
fn a_stop_while_the_next_message_waits_a_moment_is_for_that_message() {
    let mut r = Rig::new(Agy);
    r.says("A", Queue);
    r.begins();
    r.stop();
    r.stop();
    r.says("B", Queue);
    r.agy_ends("cancelled");
    r.stop();
    assert_eq!(r.stops(), 2, "nothing runs that it could stop");
    r.says("C", Queue);
    r.d.wake(&mut r.out);
    assert_eq!(
        (r.sent().len(), r.stops()),
        (2, 3),
        "B goes out and is stopped"
    );
    r.begins();
    r.agy_ends("cancelled");
    r.d.wake(&mut r.out);
    let stops = r.stops();
    r.begins();
    assert_eq!(r.sent(), ["A", "B", "C"]);
    assert_eq!(r.stops(), stops, "C is stopped");
}

/// The same words twice on purpose are two messages, whatever agy says back.
#[test]
fn the_same_message_sent_twice_is_two_messages() {
    let mut r = Rig::new(Agy);
    let update = |kind: &str| {
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s",
        "update":{"sessionUpdate":kind,"content":{"type":"text","text":"go on"}}}})
    };
    let mut ev = Vec::new();
    r.says("go on", Queue);
    r.says("go on", Queue);
    for _ in 0..2 {
        let marker = r.id_of("_femme/mark");
        ev.extend(r.line(json!({"jsonrpc":"2.0","id":marker,
            "error":{"code":-32601,"message":"Method not found"}})));
        ev.extend(r.line(update("user_message_chunk")));
        ev.extend(r.line(update("agent_message_chunk")));
        r.ends();
    }
    assert_eq!(r.sent(), ["go on", "go on"]);
    let rows = ev.iter().filter(|e| {
        matches!(
            e,
            AgentEvent::ItemCompleted {
                kind: ItemKind::UserMessage,
                ..
            }
        )
    });
    assert_eq!(rows.count(), 2, "{ev:#?}");
}

/// A prompt the agent runs by itself (Qwen Code's scheduled ones and loop ticks, which name their
/// source) is a message of its own, also with the words of one of ours.
#[test]
fn a_prompt_the_agent_runs_by_itself_keeps_its_message() {
    for d in [
        Box::new(femme_agents::qwen::QwenDriver::new()) as Box<dyn Driver>,
        Box::new(AgyDriver::new()),
    ] {
        let mut r = Rig::of(Agy, d);
        r.ready();
        r.says("look at the build", Queue);
        r.begins();
        r.ends();
        let mut ev = Vec::new();
        for (text, meta) in [
            ("look at the build", Value::Null),
            ("look at the build", json!({"source": "cron"})),
            ("Loop tick", json!({"source": "loop"})),
            ("look at the tests", Value::Null),
        ] {
            for (kind, text, meta) in [
                ("user_message_chunk", text, meta),
                ("agent_message_chunk", ".", Value::Null),
            ] {
                ev.extend(
                    r.line(json!({"jsonrpc":"2.0","method":"session/update","params":{
                    "sessionId":"s","update":{"sessionUpdate":kind,"_meta":meta,
                    "content":{"type":"text","text":text}}}})),
                );
            }
        }
        let rows: Vec<&Value> = ev
            .iter()
            .filter_map(|e| match e {
                AgentEvent::ItemCompleted {
                    kind: ItemKind::UserMessage,
                    body,
                    ..
                } => Some(&body["text"]),
                _ => None,
            })
            .collect();
        assert_eq!(
            rows,
            ["look at the build", "Loop tick", "look at the tests"]
        );
    }
}

/// A driver made after a daemon restart reads the turn again, with the prompt agy said back in it.
#[test]
fn a_prompt_said_back_is_one_message_after_a_restart_too() {
    let mut r = Rig::new(Agy);
    r.says("A", Queue);
    let marker = r.id_of("_femme/mark");
    let mut d: Box<dyn Driver> = Box::new(AgyDriver::new());
    let attach = Attach {
        agent_sid: Some("s".into()),
        epoch: 1,
        ..Default::default()
    };
    d.attach(&Launch::default(), &attach, &mut Out::default());
    let update = |kind: &str, text: &str| {
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s",
        "update":{"sessionUpdate":kind,"content":{"type":"text","text":text}}}})
    };
    let lines = [
        json!({"jsonrpc":"2.0","id":marker,"error":{"code":-32601,"message":"Method not found"}}),
        update("user_message_chunk", "A"),
        update("agent_message_chunk", "."),
    ];
    let mut ev = Vec::new();
    for (at, line) in (0u64..).zip(lines) {
        ev.extend(d.on_line(at * 1000, line.to_string().as_bytes(), &mut Out::default()));
    }
    let mine = |e: &&AgentEvent| {
        matches!(
            e,
            AgentEvent::ItemCompleted {
                kind: ItemKind::UserMessage,
                ..
            }
        )
    };
    assert_eq!(ev.iter().filter(mine).count(), 1, "{ev:#?}");
}

/// While a message waits for the moment after a stop, the chat works on: it is not done.
#[test]
fn a_chat_with_a_message_that_waits_a_moment_is_not_idle() {
    for (waits, now) in [(true, AgentStatus::Working), (false, AgentStatus::Idle)] {
        let mut r = Rig::new(Agy);
        r.says("A", Queue);
        r.begins();
        r.stop();
        r.stop();
        if waits {
            r.says("B", Queue);
        }
        r.agy_ends("cancelled");
        assert_eq!(r.d.status(), now);
        r.d.wake(&mut r.out);
        assert_eq!(r.d.status(), now);
        if waits {
            r.begins();
            r.ends();
            assert_eq!(r.d.status(), AgentStatus::Idle);
        }
    }
}

/// Two messages are on their way to Codex and one is refused: the stop is still for the other.
#[test]
fn a_refused_message_does_not_take_the_stop_of_the_one_beside_it() {
    let mut r = Rig::new(Codex);
    r.says("A", Queue);
    r.says("B", Steer);
    assert_eq!(r.sent(), ["A", "B"]);
    r.stop();
    let before = r.stops();
    r.refuses();
    r.line(json!({"method":"turn/started","params":{"threadId":"th","turn":{"id":"t1"}}}));
    assert_eq!(r.stops(), before + 1, "A runs on");
}

/// message refused after it leaves the chat free for the next.
#[test]
fn an_answer_that_never_came_does_not_hold_the_chat_up() {
    let mut r = Rig::new(Codex);
    r.says("A", Queue);
    r.line(json!({"method":"turn/started","params":{"threadId":"th","turn":{"id":"t1"}}}));
    r.turns = 1;
    r.says("B", Queue);
    r.ends();
    r.refuses();
    r.says("C", Queue);
    assert_eq!(r.sent(), ["A", "B", "C"]);
}
