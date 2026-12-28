//! What every driver says of a compaction: one start, one end, or its failure. The lines are shaped as
//! each CLI printed them (`NOTES.md`, "Compaction"); the words in them are made up.
use femme_agents::agy::AgyDriver;
use femme_agents::codex::CodexDriver;
use femme_agents::opencode::OpencodeDriver;
use femme_agents::pi::PiDriver;
use femme_agents::qwen::QwenDriver;
use femme_agents::{AgentEvent, Driver, Launch, Out};
use femme_proto::rpc::PromptHow;
use femme_proto::state::ItemKind;
use serde_json::{json, Value};

struct Rig<D> {
    d: D,
    out: Out,
    off: u64,
    said: Vec<String>,
}

impl<D: Driver> Rig<D> {
    fn new(d: D) -> Self {
        Rig::with(d, None)
    }

    fn with(d: D, resume: Option<&str>) -> Self {
        let mut r = Rig {
            d,
            out: Out::default(),
            off: 0,
            said: Vec::new(),
        };
        let l = Launch {
            cwd: "/w".into(),
            resume: resume.map(str::to_owned),
            ..Launch::default()
        };
        r.d.on_start(&l, &mut r.out);
        r
    }

    fn feed(&mut self, v: Value) {
        let line = serde_json::to_vec(&v).unwrap();
        let ev = self.d.on_line(self.off, &line, &mut self.out);
        self.off += line.len() as u64 + 1;
        self.hear(ev);
    }

    /// Of what the driver said, what a compaction shows in the chat.
    fn hear(&mut self, ev: Vec<AgentEvent>) {
        let n = |n: Option<u64>| n.map_or("?".to_owned(), |n| n.to_string());
        for e in ev {
            self.said.push(match e {
                AgentEvent::Compacting { .. } => "start".into(),
                AgentEvent::Compacted {
                    pre_tokens,
                    post_tokens,
                    ..
                } => format!("done {} {}", n(pre_tokens), n(post_tokens)),
                AgentEvent::CompactFailed { why, .. } => {
                    format!("failed {}", why.unwrap_or_default())
                }
                AgentEvent::TurnStarted => "turn".into(),
                AgentEvent::TurnEnded { .. } => "end".into(),
                AgentEvent::ItemCompleted {
                    kind: ItemKind::UserMessage,
                    body,
                    ..
                } => format!("user {}", body["text"].as_str().unwrap()),
                AgentEvent::ItemCompleted {
                    kind: ItemKind::Event,
                    body,
                    ..
                } => format!("note {}", body["text"].as_str().unwrap()),
                _ => continue,
            });
        }
    }

    fn said(&mut self) -> Vec<String> {
        std::mem::take(&mut self.said)
    }

    fn wrote(&mut self) -> Vec<Value> {
        let v = self.out.lines();
        let v = v.iter().map(|l| serde_json::from_str(l).unwrap()).collect();
        self.out.take();
        v
    }

    fn prompt(&mut self, text: &str) {
        self.d
            .prompt(text, PromptHow::Queue, &mut self.out)
            .unwrap();
    }
}

// ---- the ACP agents ----------------------------------------------------------------------------

fn resp(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn upd(u: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1", "update": u}})
}

impl<D: Driver> Rig<D> {
    /// Past the handshake, on session `s1`.
    fn acp(d: D) -> Self {
        let mut r = Rig::new(d);
        for _ in 0..4 {
            for w in r.wrote() {
                match w["method"].as_str() {
                    Some("initialize") => r.feed(resp(&w["id"], json!({"protocolVersion": 1}))),
                    Some("session/new") => r.feed(resp(&w["id"], json!({"sessionId": "s1"}))),
                    _ => {}
                }
            }
        }
        r.said();
        r
    }

    /// Sends a prompt and opens its turn; its id, for [`Rig::over`].
    fn turn(&mut self, text: &str) -> Value {
        self.wrote();
        self.prompt(text);
        let mut pid = Value::Null;
        for w in self.wrote() {
            if w["method"] == "session/prompt" {
                pid = w["id"].clone();
            } else {
                // the driver's marker behind it: the answer says that the prompt was taken
                self.feed(json!({"jsonrpc": "2.0", "id": w["id"],
                    "error": {"code": -32601, "message": "Method not found"}}));
            }
        }
        assert!(!pid.is_null(), "{text} was sent");
        pid
    }

    fn over(&mut self, pid: &Value) {
        self.feed(resp(pid, json!({"stopReason": "end_turn"})));
    }

    fn text(&mut self, text: &str) {
        self.feed(upd(json!({"sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": text}})));
    }

    fn used(&mut self, used: u64) {
        self.feed(upd(
            json!({"sessionUpdate": "usage_update", "used": used, "size": 1_048_576}),
        ));
    }

    fn tool(&mut self, id: &str) {
        self.feed(upd(
            json!({"sessionUpdate": "tool_call", "toolCallId": id, "title": "ls", "kind": "execute",
            "status": "completed", "content": []}),
        ));
    }
}

#[test]
fn agy_compacting_by_itself_shows_in_its_counts() {
    let mut r = Rig::acp(AgyDriver::new());
    let pid = r.turn("go on");
    r.text("One.");
    r.used(519_000);
    r.tool("t1");
    // the call that writes the summary: counted, and not a word in the chat
    r.used(519_516);
    r.text("Two.");
    r.used(36_031);
    r.text("Three.");
    r.used(37_000);
    r.over(&pid);
    assert_eq!(r.said(), ["turn", "user go on", "done 519516 36031", "end"]);
}

#[test]
fn agys_counts_that_fall_for_another_reason_are_no_compaction() {
    // a fall after a call that wrote something
    let mut r = Rig::acp(AgyDriver::new());
    let pid = r.turn("go on");
    r.text("One.");
    r.used(500_000);
    r.text("Two.");
    r.used(30_000);
    // a call with nothing but a tool, and a small fall after it
    r.tool("t1");
    r.used(30_500);
    r.text("Three.");
    r.used(16_000);
    r.tool("t2");
    r.used(16_100);
    r.text("Four.");
    r.used(7_000);
    // less than half gone
    r.tool("t3");
    r.used(400_000);
    r.text("Five.");
    r.used(250_000);
    // the count is missing
    r.tool("t4");
    r.used(400_000);
    r.used(0);
    r.over(&pid);
    assert_eq!(r.said(), ["turn", "user go on", "end"]);
}

/// A turn that holds 400k and ends in a call without a word, as before agy's own compaction.
fn full(r: &mut Rig<AgyDriver>) {
    let pid = r.turn("go on");
    r.text("One.");
    r.used(399_000);
    r.tool("t1");
    r.used(400_000);
    r.over(&pid);
    r.said();
}

#[test]
fn a_clear_typed_to_agy_is_no_compaction() {
    for command in ["/clear", "/new", "/reset"] {
        // the small count in the turn of the command itself, or with the next message
        for within in [true, false] {
            let mut r = Rig::acp(AgyDriver::new());
            full(&mut r);
            let pid = r.turn(command);
            r.used(if within { 12_000 } else { 400_100 });
            r.over(&pid);
            let pid = r.turn("hello");
            r.text("Hi.");
            r.used(12_500);
            r.over(&pid);
            let said = r.said();
            assert!(
                !said.iter().any(|s| s.starts_with("done")),
                "{command} {within}: {said:?}"
            );
        }
    }
}

#[test]
fn a_subagents_counts_are_no_compaction_of_agys() {
    let mut r = Rig::acp(AgyDriver::new());
    full(&mut r);
    let pid = r.turn("look into both");
    r.feed(upd(
        json!({"sessionUpdate": "tool_call", "toolCallId": "s1", "name": "invoke_subagent",
        "title": "Start a subagent", "kind": "other", "status": "in_progress", "content": []}),
    ));
    r.used(400_200);
    // were its counts to come into this chat, or under its own conversation
    r.used(11_000);
    r.used(401_000);
    r.used(12_000);
    r.over(&pid);
    r.feed(
        json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s2",
        "update": {"sessionUpdate": "usage_update", "used": 13_000, "size": 1_048_576}}}),
    );
    assert_eq!(r.said(), ["turn", "user look into both", "end"]);
    // the turns after it are read again
    full(&mut r);
    let pid = r.turn("go on");
    r.text("Two.");
    r.used(36_000);
    r.over(&pid);
    assert_eq!(r.said(), ["turn", "user go on", "done 400000 36000", "end"]);
}

#[test]
fn another_conversations_count_is_not_this_ones() {
    let mut r = Rig::acp(AgyDriver::new());
    full(&mut r);
    let count = |sid: &str, used: u64| {
        json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid,
            "update": {"sessionUpdate": "usage_update", "used": used, "size": 1_048_576}}})
        .to_string()
    };
    let ev =
        r.d.on_line(r.off, count("s2", 13_000).as_bytes(), &mut r.out);
    assert!(ev.is_empty(), "{ev:?}");
    let ev =
        r.d.on_line(r.off, count("s1", 400_300).as_bytes(), &mut r.out);
    assert_eq!(ev.len(), 1, "{ev:?}");
}

#[test]
fn a_history_being_loaded_says_no_compaction() {
    let mut r = Rig::with(AgyDriver::new(), Some("s1"));
    let ask = |r: &mut Rig<AgyDriver>, method: &str| {
        let w = r.wrote();
        let it = w.iter().find(|w| w["method"] == method);
        it.unwrap_or_else(|| panic!("{method}: {w:?}"))["id"].clone()
    };
    // agy cannot go on with it, so it is loaded: every line of it comes again
    let resume = ask(&mut r, "session/resume");
    r.feed(json!({"jsonrpc": "2.0", "id": resume,
        "error": {"code": -32603, "message": "Failed to read session s1"}}));
    let load = ask(&mut r, "session/load");
    r.used(400_000);
    r.text("Two.");
    r.used(20_000);
    r.feed(resp(&load, json!({})));
    let said = r.said();
    assert!(!said.iter().any(|s| s.starts_with("done")), "{said:?}");
}

#[test]
fn a_compact_typed_to_agy_starts_with_the_turn_and_ends_once() {
    let mut r = Rig::acp(AgyDriver::new());
    let pid = r.turn("go on");
    r.text("One.");
    r.used(54_000);
    r.over(&pid);
    r.said();
    let pid = r.turn("/compact");
    assert_eq!(r.said(), ["turn", "user /compact", "start"]);
    r.used(54_516);
    r.over(&pid);
    assert_eq!(r.said(), ["done 54516 ?", "end"]);
    // the first count after it is that compaction's, not another one
    let pid = r.turn("go on");
    r.text("Two.");
    r.used(18_277);
    r.over(&pid);
    assert_eq!(r.said(), ["turn", "user go on", "end"]);
}

#[test]
fn agy_answering_a_compact_with_words_has_compacted_only_after_a_count_without_any() {
    // an empty conversation: agy's model answers that there is nothing to compact
    let mut r = Rig::acp(AgyDriver::new());
    let pid = r.turn("/compact");
    r.used(0);
    r.text("There is nothing here yet.");
    r.used(12_641);
    r.over(&pid);
    assert_eq!(
        r.said(),
        ["turn", "user /compact", "start", "failed ", "end"]
    );
    // with instructions: the compaction, and then words about it
    let pid = r.turn("/compact and keep the names");
    r.used(13_611);
    r.text("Done, the names are kept.");
    r.used(12_742);
    r.over(&pid);
    assert_eq!(
        r.said(),
        [
            "turn",
            "user /compact and keep the names",
            "start",
            "done 13611 ?",
            "end"
        ]
    );
}

#[test]
fn a_compaction_with_no_end_ends_with_its_turn() {
    let mut r = Rig::acp(AgyDriver::new());
    let pid = r.turn("/compact");
    r.over(&pid);
    assert_eq!(
        r.said(),
        ["turn", "user /compact", "start", "failed ", "end"]
    );
    r.turn("/compact");
    let ev = r.d.on_exit(Some(1));
    r.hear(ev);
    let said = r.said();
    assert_eq!(
        said[..4],
        ["turn", "user /compact", "start", "failed "],
        "{said:?}"
    );
}

#[test]
fn opencode_says_a_compactions_start_and_end() {
    let said = |status: &str, more: Value| {
        let mut c = json!({"status": status, "messageId": "msg_1", "reason": "auto"});
        if !more.is_null() {
            c["error"] = more;
        }
        upd(json!({"sessionUpdate": "session_info_update", "_meta": {"opencode/compaction": c}}))
    };
    let mut r = Rig::acp(OpencodeDriver::new());
    let pid = r.turn("go on");
    r.text("One.");
    r.used(180_000);
    r.feed(said("started", Value::Null));
    r.feed(said("started", Value::Null));
    r.feed(said("completed", Value::Null));
    r.feed(said("started", Value::Null));
    r.feed(said("failed", json!("no model")));
    r.over(&pid);
    assert_eq!(
        r.said(),
        [
            "turn",
            "user go on",
            "start",
            "done 180000 ?",
            "start",
            "failed no model",
            "end"
        ]
    );
    // as it says it to a client that declares it can read it
    let by_name = |s: &str| upd(json!({"sessionUpdate": "compaction_update", "status": s}));
    let pid = r.turn("go on");
    r.feed(by_name("in_progress"));
    r.feed(by_name("cancelled"));
    r.over(&pid);
    assert_eq!(
        r.said(),
        ["turn", "user go on", "start", "failed stopped", "end"]
    );
}

#[test]
fn qwen_marks_a_typed_compress_and_puts_a_notice_for_one_by_itself() {
    let marked = |phase: Value, text: &str| {
        upd(
            json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text},
            "_meta": {"contextCompression": phase}}),
        )
    };
    let mut r = Rig::acp(QwenDriver::new());
    let pid = r.turn("/compress");
    r.feed(marked(json!({"phase": "progress"}), "Working on it"));
    r.feed(marked(
        json!({"phase": "done", "originalTokenCount": 90_000, "newTokenCount": 8_000}),
        "It is done",
    ));
    r.over(&pid);
    assert_eq!(
        r.said(),
        ["turn", "user /compress", "start", "done 90000 8000", "end"]
    );
    let pid = r.turn("/compress");
    r.feed(marked(json!({"phase": "progress"}), "Working on it"));
    r.feed(marked(json!({"phase": "noop"}), "Nothing to do"));
    r.over(&pid);
    assert_eq!(
        r.said(),
        ["turn", "user /compress", "start", "failed ", "end"]
    );
    let pid = r.turn("go on");
    r.text(
        "IMPORTANT: This conversation approached the input token limit. A compressed context \
         will be sent (compressed from: ~200000 to unknown tokens).",
    );
    r.text("I wrote (compressed from: 5 to 4 tokens) into the file.");
    r.over(&pid);
    assert_eq!(r.said(), ["turn", "user go on", "done 200000 ?", "end"]);
}

#[test]
fn qwens_notice_is_only_qwens_and_only_its_own_words() {
    let notice = "IMPORTANT: This conversation is long (compressed from: 9 to 4 tokens).";
    let mut r = Rig::acp(OpencodeDriver::new());
    let pid = r.turn("go on");
    r.text(notice);
    r.over(&pid);
    assert_eq!(r.said(), ["turn", "user go on", "end"]);
    let mut r = Rig::acp(QwenDriver::new());
    let pid = r.turn("go on");
    r.feed(upd(json!({"sessionUpdate": "agent_thought_chunk",
        "content": {"type": "text", "text": notice}})));
    r.over(&pid);
    assert_eq!(r.said(), ["turn", "user go on", "end"]);
}

// ---- Codex ------------------------------------------------------------------------------------

/// A notification of thread `t1`.
fn note(method: &str, mut p: Value) -> Value {
    p["threadId"] = json!("t1");
    json!({"method": method, "params": p})
}

fn codex_used(input: u64, total: u64) -> Value {
    note(
        "thread/tokenUsage/updated",
        json!({"turnId": "u1", "tokenUsage": {"modelContextWindow": 258_400,
            "last": {"inputTokens": input, "cachedInputTokens": 0, "outputTokens": 0,
                "totalTokens": total}}}),
    )
}

fn codex_item(what: &str) -> Value {
    note(
        &format!("item/{what}"),
        json!({"turnId": "u1", "item": {"type": "contextCompaction", "id": "c1"}}),
    )
}

fn codex() -> Rig<CodexDriver> {
    let mut r = Rig::new(CodexDriver::new());
    r.feed(json!({"id": 1, "result": {"userAgent": "codex/0.178.0 (test)"}}));
    r.feed(json!({"id": 2, "result": {"thread": {"id": "t1", "turns": []}, "model": "m"}}));
    r.said();
    r.wrote();
    r
}

fn codex_turn(what: &str) -> Value {
    let status = if what == "started" {
        "inProgress"
    } else {
        "completed"
    };
    note(
        &format!("turn/{what}"),
        json!({"turn": {"id": "u1", "status": status, "error": null}}),
    )
}

#[test]
fn codex_compacting_by_itself_says_what_is_left() {
    let mut r = codex();
    r.prompt("go on");
    r.feed(codex_turn("started"));
    r.feed(codex_used(422_060, 422_500));
    r.said();
    r.feed(codex_item("started"));
    assert_eq!(r.said(), ["start"], "and not the end's words yet");
    r.feed(codex_used(0, 30_774));
    r.feed(codex_item("completed"));
    r.feed(codex_turn("completed"));
    assert_eq!(r.said(), ["done 422060 30774", "end"]);
}

#[test]
fn a_compact_typed_to_codex_is_its_own_request() {
    let mut r = codex();
    r.prompt("/compact");
    r.prompt("and then this");
    let w = r.wrote();
    assert_eq!(w.len(), 1, "the next message waits: {w:?}");
    assert_eq!(w[0]["method"], "thread/compact/start");
    assert_eq!(w[0]["params"], json!({"threadId": "t1"}));
    r.feed(json!({"id": w[0]["id"], "result": {}}));
    assert!(r.wrote().is_empty(), "its turn is about to begin");
    r.feed(codex_turn("started"));
    r.feed(codex_item("started"));
    r.feed(codex_used(0, 17_168));
    r.feed(codex_item("completed"));
    assert!(r.wrote().is_empty());
    r.feed(codex_turn("completed"));
    assert_eq!(
        r.said(),
        ["turn", "user /compact", "start", "done ? 17168", "end"]
    );
    let w = r.wrote();
    assert_eq!(w[0]["method"], "turn/start", "{w:?}");
}

#[test]
fn a_compact_codex_refuses_comes_back_and_holds_nothing_up() {
    let mut r = codex();
    r.prompt("/compact");
    r.prompt("and then this");
    let id = r.wrote()[0]["id"].clone();
    let line = json!({"id": id, "error": {"code": -32600, "message": "no"}}).to_string();
    let ev = r.d.on_line(r.off, line.as_bytes(), &mut r.out);
    r.off += line.len() as u64 + 1;
    assert!(
        ev.iter()
            .any(|e| matches!(e, AgentEvent::PromptDropped { text, .. } if text == "/compact")),
        "{ev:?}"
    );
    let w = r.wrote();
    assert_eq!(w[0]["method"], "turn/start", "{w:?}");
}

#[test]
fn a_compact_steered_into_a_turn_of_codexs_waits_for_its_end() {
    let mut r = codex();
    r.prompt("go on");
    r.wrote();
    r.feed(codex_turn("started"));
    r.d.prompt("/compact", PromptHow::Steer, &mut r.out)
        .unwrap();
    assert!(r.wrote().iter().all(|w| w["method"] != "turn/steer"));
    r.feed(codex_turn("completed"));
    let w = r.wrote();
    assert_eq!(w.last().unwrap()["method"], "thread/compact/start");
}

#[test]
fn a_steer_between_a_compact_and_its_turn_waits_for_the_end() {
    let mut r = codex();
    r.prompt("/compact and keep the plan");
    let id = r.wrote()[0]["id"].clone();
    for answered in [false, true] {
        if answered {
            r.feed(json!({"id": id, "result": {}}));
        }
        r.d.prompt("fix the login", PromptHow::Steer, &mut r.out)
            .unwrap();
        assert!(r.wrote().is_empty(), "held (answered: {answered})");
    }
    r.feed(codex_turn("started"));
    r.feed(codex_item("started"));
    r.feed(codex_item("completed"));
    assert_eq!(
        r.said(),
        [
            "turn",
            "user /compact and keep the plan",
            "note Codex takes no instructions with /compact: only that was sent",
            "start",
            "done ? ?"
        ]
    );
    r.feed(codex_turn("completed"));
    let w = r.wrote();
    assert_eq!(w[0]["method"], "turn/start", "{w:?}");
    assert_eq!(w[0]["params"]["input"][0]["text"], "fix the login");
}

// ---- pi ---------------------------------------------------------------------------------------

fn pi_end(reason: &str, result: Value, aborted: bool, error: Value) -> Value {
    json!({"type": "compaction_end", "reason": reason, "result": result, "aborted": aborted,
        "willRetry": false, "errorMessage": error})
}

#[test]
fn pi_says_a_compactions_start_and_end_with_both_sizes() {
    let mut r = Rig::new(PiDriver::new());
    r.feed(json!({"type": "agent_start"}));
    r.said();
    r.feed(json!({"type": "compaction_start", "reason": "threshold"}));
    let result = json!({"tokensBefore": 150_000, "estimatedTokensAfter": 21_000});
    r.feed(pi_end("threshold", result, false, Value::Null));
    r.feed(json!({"type": "compaction_start", "reason": "threshold"}));
    r.feed(pi_end("threshold", Value::Null, true, Value::Null));
    assert_eq!(
        r.said(),
        ["start", "done 150000 21000", "start", "failed stopped"]
    );
}

#[test]
fn a_compact_typed_to_pi_is_a_turn() {
    let mut r = Rig::new(PiDriver::new());
    r.wrote();
    for ok in [true, false] {
        r.prompt("/compact");
        let id = r.wrote()[0]["id"].clone();
        r.feed(json!({"type": "compaction_start", "reason": "manual"}));
        assert_eq!(r.said(), ["turn", "user /compact", "start"]);
        let why = "Nothing to compact (session too small)";
        if ok {
            let result = json!({"tokensBefore": 40_000, "estimatedTokensAfter": 9_000});
            r.feed(pi_end("manual", result, false, Value::Null));
        } else {
            let why = json!(format!("Compaction failed: {why}"));
            r.feed(pi_end("manual", Value::Null, false, why));
        }
        r.feed(
            json!({"type": "response", "id": id, "command": "compact", "success": ok, "error": why}),
        );
        let last = if ok {
            "done 40000 9000".to_owned()
        } else {
            format!("failed {why}")
        };
        assert_eq!(r.said(), [last, "end".to_owned()], "said once");
    }
}

#[test]
fn a_message_waits_for_a_compaction_of_pis_the_driver_did_not_ask_for() {
    // as after a daemon restart in the middle of a typed one: a new driver, nothing known
    let mut r = Rig::new(PiDriver::new());
    r.wrote();
    r.feed(json!({"type": "compaction_start", "reason": "manual"}));
    r.prompt("and then this");
    assert!(r.wrote().is_empty(), "pi would refuse it");
    let result = json!({"tokensBefore": 40_000, "estimatedTokensAfter": 9_000});
    r.feed(pi_end("manual", result, false, Value::Null));
    let w = r.wrote();
    assert_eq!((w.len(), &w[0]["message"]), (1, &json!("and then this")));
    r.feed(json!({"type": "response", "id": "f9", "command": "compact", "success": true}));
    assert!(r.wrote().is_empty(), "sent once");
}

#[test]
fn the_late_answer_to_a_failed_compact_does_not_end_the_next_messages_turn() {
    // after a daemon restart: pi says the end, then waits for its extensions before it answers
    let mut r = Rig::new(PiDriver::new());
    r.feed(json!({"type": "compaction_start", "reason": "manual"}));
    r.prompt("and then this");
    r.feed(pi_end("manual", Value::Null, false, json!("no model")));
    r.feed(json!({"type": "agent_start"}));
    assert_eq!(r.said(), ["start", "failed no model", "turn"]);
    r.feed(
        json!({"type": "response", "id": "f9", "command": "compact", "success": false,
        "error": "no model"}),
    );
    assert_eq!(
        r.said(),
        Vec::<String>::new(),
        "its turn goes on, said once"
    );
    r.feed(json!({"type": "agent_settled", "aborted": false}));
    assert_eq!(r.said(), ["end"]);
}
