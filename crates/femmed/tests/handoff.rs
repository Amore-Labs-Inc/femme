//! `/model <another engine>` end to end, with the fake `claude` and the fake `agy` under a real
//! holder: the chat stays one session, the new engine is given what was said, and going back
//! resumes the first engine's own conversation with what it missed.

mod common;

use std::time::{Duration, Instant};

use common::{claude, headless, pane_of, Box_};
use femme_proto::state::{Agent, Attention, Item, ItemKind, ItemStatus, Session, SessionStatus};
use femme_proto::Sid;
use femmed::core::{Core, CoreError, CreateSession, PaneRef};
use femmed::daemon::Daemon;
use serde_json::Value;

fn items(d: &Daemon, sid: Sid) -> Vec<Item> {
    let mut v = d
        .store
        .read(|c| femme_store::items::page_items(c, sid, None, 10_000))
        .unwrap();
    v.reverse();
    v
}

fn row(d: &Daemon, sid: Sid) -> Session {
    d.store
        .read(|c| femme_store::sessions::get_session(c, sid))
        .unwrap()
        .unwrap()
}

fn text_of(i: &Item) -> String {
    let body: Value = i
        .body
        .as_deref()
        .map(|b| serde_json::from_str(b).unwrap())
        .unwrap_or(Value::Null);
    body["text"].as_str().unwrap_or("").to_owned()
}

fn texts(v: &[Item], kind: ItemKind) -> Vec<String> {
    v.iter().filter(|i| i.kind == kind).map(text_of).collect()
}

async fn wait_items(d: &Daemon, sid: Sid, what: &str, ok: impl Fn(&[Item]) -> bool) -> Vec<Item> {
    let t0 = Instant::now();
    loop {
        let v = items(d, sid);
        if ok(&v) {
            return v;
        }
        let said: Vec<_> = v.iter().map(|i| (i.kind, i.status, text_of(i))).collect();
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "timeout waiting for {what}; transcript: {said:#?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_row(d: &Daemon, sid: Sid, what: &str, ok: impl Fn(&Session) -> bool) -> Session {
    let t0 = Instant::now();
    loop {
        let s = row(d, sid);
        if ok(&s) {
            return s;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "timeout waiting for {what}; row: {s:#?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// One turn: `text` sent, the agent's reply `said` there and the chat idle again.
async fn turn(d: &Daemon, sid: Sid, pane: &PaneRef, text: &str, said: &str) -> Vec<Item> {
    d.prompt(pane, text).await.unwrap();
    let v = wait_items(d, sid, said, |v| {
        texts(v, ItemKind::AssistantMessage)
            .iter()
            .any(|t| t.contains(said))
    })
    .await;
    wait_row(d, sid, "idle after the turn", |s| {
        s.status == SessionStatus::Idle
    })
    .await;
    v
}

/// The lines of the one Claude conversation file under `home` named `<uuid>.jsonl`.
fn claude_file(home: &std::path::Path, uuid: &str) -> Vec<Value> {
    let dirs = std::fs::read_dir(home.join(".claude/projects")).unwrap();
    let path = dirs
        .flatten()
        .map(|e| e.path().join(format!("{uuid}.jsonl")))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("no transcript {uuid}.jsonl"));
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn said_in(lines: &[Value]) -> String {
    lines
        .iter()
        .map(|l| match &l["message"]["content"] {
            Value::String(s) => s.clone(),
            c => c[0]["text"].as_str().unwrap_or("").to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_moves_to_another_engine_with_its_history_and_back_to_its_own_conversation() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_row(&d, sid, "idle", |s| s.status == SessionStatus::Idle).await;
    turn(
        &d,
        sid,
        &pane,
        "the secret word is KIWI",
        "echo: the secret word is KIWI",
    )
    .await;
    let claude_conv = row(&d, sid)
        .agent_sid
        .expect("the fake names its conversation");
    // the conversation as Claude Code would have it on disk (the fake writes none)
    let dir = b.home().join(".claude/projects/-box");
    std::fs::create_dir_all(&dir).unwrap();
    let cwd = b.home().display().to_string();
    std::fs::write(
        dir.join(format!("{claude_conv}.jsonl")),
        format!(
            "{}\n",
            serde_json::json!({"type": "user", "uuid": "leaf-0", "cwd": cwd})
        ),
    )
    .unwrap();

    // to Antigravity: the same session, on another agent, with a line that says so
    d.prompt(&pane, "/model antigravity").await.unwrap();
    let s = wait_row(&d, sid, "the chat on agy", |s| {
        s.agent == Agent::Antigravity && s.status == SessionStatus::Idle
    })
    .await;
    assert_eq!(s.label.as_deref(), Some("t"), "the chat keeps its name");
    assert_ne!(s.agent_sid.as_deref(), Some(claude_conv.as_str()));
    let v = items(&d, sid);
    assert!(texts(&v, ItemKind::Event).contains(&"Moved to antigravity".to_owned()));
    assert!(texts(&v, ItemKind::UserMessage).contains(&"the secret word is KIWI".to_owned()));

    // its first message brings the history along (the fake echoes what it was sent), and the
    // transcript shows the message as it was typed, read
    let v = turn(&d, sid, &pane, "what is the word?", "what is the word?").await;
    let reply = texts(&v, ItemKind::AssistantMessage).pop().unwrap();
    assert!(
        reply.starts_with("echo: [FEMME moved this chat here from Claude."),
        "{reply}"
    );
    assert!(reply.contains("User:\nthe secret word is KIWI"), "{reply}");
    assert!(
        reply.contains("Assistant:\necho: the secret word is KIWI"),
        "{reply}"
    );
    assert!(reply.ends_with("what is the word?"), "{reply}");
    let users: Vec<_> = v
        .iter()
        .filter(|i| i.kind == ItemKind::UserMessage)
        .map(|i| (text_of(i), i.status))
        .collect();
    assert_eq!(
        users,
        [
            ("the secret word is KIWI".to_owned(), ItemStatus::Completed),
            ("what is the word?".to_owned(), ItemStatus::Completed)
        ]
    );
    // only the first
    let v = turn(&d, sid, &pane, "again", "echo: again").await;
    assert_eq!(
        texts(&v, ItemKind::AssistantMessage).pop().unwrap(),
        "echo: again"
    );
    let agy_conv = row(&d, sid).agent_sid.unwrap();

    // back to Claude: its own conversation, with what was said on agy added to the file
    d.prompt(&pane, "/model haiku").await.unwrap();
    let s = wait_row(&d, sid, "the chat back on Claude", |s| {
        s.agent == Agent::Claude && s.status == SessionStatus::Idle
    })
    .await;
    assert_eq!(s.agent_sid.as_deref(), Some(claude_conv.as_str()));
    assert_eq!(s.model.as_deref(), Some("claude-haiku-5-5"));
    assert!(b.claude_args().contains(&format!("--resume={claude_conv}")));
    let lines = claude_file(&b.home(), &claude_conv);
    assert_eq!(lines[1]["parentUuid"], "leaf-0");
    assert_eq!(lines[1]["sessionId"], claude_conv.as_str());
    let said = said_in(&lines[1..]);
    assert!(
        said.starts_with("[FEMME: since your last message this chat went on on another engine (last: Antigravity)."),
        "{said}"
    );
    assert!(
        said.contains("what is the word?") && said.contains("echo: again"),
        "{said}"
    );
    assert!(
        !said.contains("the secret word is KIWI\necho"),
        "only what it missed: {said}"
    );
    assert_eq!(lines.last().unwrap()["type"], "assistant");
    turn(&d, sid, &pane, "still here", "echo: still here").await;

    // and to agy again: its own session, told what Claude said since
    d.prompt(&pane, "/model antigravity").await.unwrap();
    let s = wait_row(&d, sid, "the chat on agy again", |s| {
        s.agent == Agent::Antigravity && s.status == SessionStatus::Idle
    })
    .await;
    // (the fake forgets its sessions with its process and says so; the real agy keeps them)
    assert!(s.agent_sid.is_some());
    wait_items(&d, sid, "agy started on the chat's own session", |v| {
        texts(v, ItemKind::Event)
            .iter()
            .any(|t| t.contains("could not resume session") && t.contains(&agy_conv))
    })
    .await;
    let v = turn(&d, sid, &pane, "and now?", "and now?").await;
    let reply = texts(&v, ItemKind::AssistantMessage).pop().unwrap();
    assert!(
        reply.starts_with("echo: [FEMME: since your last message this chat went on on another engine (last: Claude)."),
        "{reply}"
    );
    assert!(
        reply.contains("User:\nstill here") && !reply.contains("KIWI"),
        "{reply}"
    );
    let moves = texts(&v, ItemKind::Event)
        .iter()
        .filter(|t| t.starts_with("Moved to "))
        .count();
    assert_eq!(moves, 3);
    d.close_session(sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_from_another_engine_gets_a_claude_conversation_of_its_history() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let s = d
        .create_session(CreateSession {
            agent: Agent::Antigravity,
            // a chat of the desktop's or the phone's: those keep an effort
            owner: "device:test".into(),
            ..headless(&b.home())
        })
        .await
        .unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_row(&d, sid, "idle", |s| s.status == SessionStatus::Idle).await;
    turn(
        &d,
        sid,
        &pane,
        "the secret word is KIWI",
        "echo: the secret word is KIWI",
    )
    .await;
    turn(&d, sid, &pane, "tool", "done").await;

    d.prompt(&pane, "/model opus high").await.unwrap();
    let s = wait_row(&d, sid, "the chat on Claude", |s| {
        s.agent == Agent::Claude && s.status == SessionStatus::Idle
    })
    .await;
    assert_eq!(s.model.as_deref(), Some("claude-opus-5-6"));
    assert_eq!(s.effort.as_deref(), Some("high"));
    let conv = s.agent_sid.expect("a conversation was written");
    let args = b.claude_args();
    assert!(args.contains(&format!("--resume={conv}")), "{args:?}");
    let lines = claude_file(&b.home(), &conv);
    let kinds: Vec<&str> = lines.iter().map(|l| l["type"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        [
            "user",
            "assistant",
            "user",
            "assistant",
            "user",
            "assistant"
        ]
    );
    let said = said_in(&lines);
    assert!(
        said.starts_with("[FEMME moved this chat here from Antigravity."),
        "{said}"
    );
    assert!(
        said.contains("the secret word is KIWI\necho: the secret word is KIWI"),
        "{said}"
    );
    assert!(
        said.contains("(tool call ") && said.contains("(tool "),
        "{said}"
    );
    assert!(lines
        .iter()
        .all(|l| l["cwd"] == lines[0]["cwd"] && l["sessionId"] == conv.as_str()));
    // nothing rides with the next message: the file holds it
    let v = turn(
        &d,
        sid,
        &pane,
        "what is the word?",
        "echo: what is the word?",
    )
    .await;
    assert_eq!(
        texts(&v, ItemKind::AssistantMessage).pop().unwrap(),
        "echo: what is the word?"
    );
    d.close_session(sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_waits_for_the_turn_and_a_message_sent_meanwhile_is_the_new_engines() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_row(&d, sid, "idle", |s| s.status == SessionStatus::Idle).await;
    d.prompt(&pane, "slow").await.unwrap();
    wait_row(&d, sid, "working", |s| s.status == SessionStatus::Working).await;
    let refused = d.prompt(&pane, "/model antigravity").await;
    assert!(
        matches!(&refused, Err(CoreError::Conflict(why)) if why.contains("between turns")),
        "{refused:?}"
    );
    assert_eq!(row(&d, sid).agent, Agent::Claude);
    d.interrupt(sid).await.unwrap();
    wait_row(&d, sid, "idle after the interrupt", |s| {
        s.status == SessionStatus::Idle && s.attention != Attention::Blocked
    })
    .await;

    d.prompt(&pane, "/model antigravity").await.unwrap();
    // before the new engine is up
    d.prompt(&pane, "hello there").await.unwrap();
    let v = wait_items(&d, sid, "the new engine's reply", |v| {
        texts(v, ItemKind::AssistantMessage)
            .iter()
            .any(|t| t.ends_with("hello there"))
    })
    .await;
    assert_eq!(row(&d, sid).agent, Agent::Antigravity);
    let users = texts(&v, ItemKind::UserMessage);
    assert_eq!(
        users.iter().filter(|t| *t == "hello there").count(),
        1,
        "{users:?}"
    );
    d.close_session(sid).await.unwrap();
}

/// A terminal chat and a shell have no transcript to bring along: `/model <another engine>` is
/// refused in words, and never typed into the terminal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_terminal_chat_and_a_shell_are_not_moved() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let tui = d.create_session(claude(&b.home())).await.unwrap();
    let shell = d
        .create_session(CreateSession {
            agent: Agent::Shell,
            ..claude(&b.home())
        })
        .await
        .unwrap();
    for (s, agent) in [(&tui, Agent::Claude), (&shell, Agent::Shell)] {
        let refused = d.prompt(&pane_of(s), "/model codex").await;
        assert!(
            matches!(&refused, Err(CoreError::Conflict(why)) if why.contains("terminal chat stays")),
            "{agent:?}: {refused:?}"
        );
        assert_eq!(row(&d, s.sid).agent, agent);
    }
    d.close_session(tui.sid).await.unwrap();
    d.close_session(shell.sid).await.unwrap();
}
