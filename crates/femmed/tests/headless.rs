//! Headless sessions end to end: the fake `claude -p` under a real `femme-holder`, its driver in
//! the daemon, the transcript in the store, questions, restarts mid-turn (M3's exit criterion),
//! the agent's death, and takeover round trips.

mod common;

use std::time::{Duration, Instant};

use common::{headless, pane_of, port_of, wait_for, wait_screen, Box_};
use femme_proto::rpc::{Answer, Attachment, PromptHow};
use femme_proto::state::{
    Agent, Attention, Context, Item, ItemKind, ItemStatus, Mode, SessionStatus,
};
use femme_proto::Sid;
use femme_store::sessions::get_session;
use femmed::core::{Core, CoreError, CreateSession, PaneRef, SessionInfo};
use femmed::daemon::Daemon;
use femmed::holder_client::{Dirs, Holder};
use serde_json::Value;

/// The session's transcript, oldest first.
fn items(d: &Daemon, sid: Sid) -> Vec<Item> {
    let mut v = d
        .store
        .read(|c| femme_store::items::page_items(c, sid, None, 10_000))
        .unwrap();
    v.reverse();
    v
}

/// The context window the session row holds.
fn context(d: &Daemon, sid: Sid) -> Option<Context> {
    d.store
        .read(|c| femme_store::sessions::get_session(c, sid))
        .unwrap()
        .unwrap()
        .context
}

/// What a transcript says, without the ids and times that differ between runs. The agent's processes
/// are numbered as they appear, so a name that changed on the way is a difference.
fn shape(items: &[Item]) -> Vec<(ItemKind, ItemStatus, Value)> {
    let mut runs: Vec<Value> = Vec::new();
    items
        .iter()
        .map(|i| {
            let mut body: Value = i
                .body
                .as_deref()
                .map(|b| serde_json::from_str(b).unwrap())
                .unwrap_or(Value::Null);
            // a saved message's ids and times are its own each run
            if let Some(o) = body.as_object_mut() {
                for k in ["echo", "read_at", "read", "op"] {
                    if o.remove(k).is_some() {
                        o.insert(k.into(), Value::Bool(true));
                    }
                }
                if let Some(run) = o.get_mut("run") {
                    let known = runs.iter().position(|r| r == run);
                    let n = known.unwrap_or_else(|| {
                        runs.push(run.clone());
                        runs.len() - 1
                    });
                    *run = Value::from(n + 1);
                }
            }
            (i.kind, i.status, body)
        })
        .collect()
}

fn text_of(i: &Item) -> String {
    let body: Value = i
        .body
        .as_deref()
        .map(|b| serde_json::from_str(b).unwrap())
        .unwrap_or(Value::Null);
    body["text"].as_str().unwrap_or("").to_owned()
}

async fn wait_items(d: &Daemon, sid: Sid, what: &str, ok: impl Fn(&[Item]) -> bool) -> Vec<Item> {
    let t0 = Instant::now();
    loop {
        let v = items(d, sid);
        if ok(&v) {
            return v;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "timeout waiting for {what}; transcript: {:#?}",
            shape(&v)
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn has_text(v: &[Item], kind: ItemKind, text: &str) -> bool {
    v.iter().any(|i| i.kind == kind && text_of(i) == text)
}

/// Live `claude` processes of this box (the fake, headless or TUI), by their command line.
///
/// One that such a process is the parent of does not count: a stand-in runs its hooks as children, and
/// a child shows its parent's command line until it has started the hook (3 ms, on a busy box 100).
fn claude_processes(b: &Box_) -> usize {
    let needle = format!("{}/bin/claude", b.dir.path().display());
    // pid and parent
    let found: Vec<(u32, u32)> = std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| {
            let pid = e.file_name().to_string_lossy().parse().ok()?;
            let cmd = std::fs::read(e.path().join("cmdline")).ok()?;
            let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
            let mut after_name = stat.rsplit(") ").next()?.split(' ');
            let zombie = after_name.next()? == "Z";
            let parent = after_name.next()?.parse().ok()?;
            let ours = String::from_utf8_lossy(&cmd).contains(&needle);
            (ours && !zombie).then_some((pid, parent))
        })
        .collect();
    let is_one = |p: u32| found.iter().any(|(pid, _)| *pid == p);
    found.iter().filter(|(_, parent)| !is_one(*parent)).count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_headless_claude_session_streams_its_transcript_and_reports_status() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let s = d.create_session(headless(&b.home())).await.unwrap();
    assert_eq!(s.mode, Mode::Headless);
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle after the handshake", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    assert_eq!(claude_processes(&b), 1, "one headless agent");

    d.prompt(&pane, "hi").await.unwrap();
    wait_for(&d, sid, "working", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Working)
    })
    .await;
    let s = wait_for(&d, sid, "done", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle && s.attention == Attention::Done)
    })
    .await
    .unwrap();
    assert_eq!(s.agent_status(), Some("done"));
    let v = wait_items(&d, sid, "the echo", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: hi")
    })
    .await;
    assert!(
        has_text(&v, ItemKind::UserMessage, "hi"),
        "{:#?}",
        shape(&v)
    );
    let a = v
        .iter()
        .find(|i| i.kind == ItemKind::AssistantMessage)
        .unwrap();
    assert_eq!(
        (a.status, a.preview.as_str()),
        (ItemStatus::Completed, "echo: hi")
    );
    assert!(
        v.iter().all(|i| i.status != ItemStatus::InProgress),
        "{:#?}",
        shape(&v)
    );

    // the screen is the transcript; `done` shows once, as in a terminal
    let screen = d.screen(&pane, false).await.unwrap();
    assert!(screen.text.contains("echo: hi"), "{}", screen.text);
    assert!(screen.text.contains("hi"), "{}", screen.text);
    assert_eq!(screen.status.as_deref(), Some("done"));
    assert_eq!(
        d.screen(&pane, false).await.unwrap().status.as_deref(),
        Some("idle")
    );

    // a second turn appends, nothing is lost or repeated
    d.prompt(&pane, "again").await.unwrap();
    let v = wait_items(&d, sid, "the second echo", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: again")
    })
    .await;
    assert_eq!(
        v.iter()
            .filter(|i| i.kind == ItemKind::AssistantMessage)
            .count(),
        2,
        "{:#?}",
        shape(&v)
    );
    assert!(v.windows(2).all(|w| w[0].seq < w[1].seq), "seq ascends");

    d.close_session(sid).await.unwrap();
    wait_for(&d, sid, "closed", |s| s.is_none()).await;
    let t0 = Instant::now();
    while claude_processes(&b) > 0 {
        assert!(
            t0.elapsed() < Duration::from_secs(10),
            "the agent is still running"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_blocks_the_session_until_an_answer_and_the_first_answer_wins() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;

    d.prompt(&pane, "ask").await.unwrap();
    let s = wait_for(&d, sid, "blocked", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Blocked && s.attention == Attention::Blocked)
    })
    .await
    .unwrap();
    assert_eq!(s.agent_status(), Some("blocked"));
    let v = wait_items(&d, sid, "a pending question", |v| {
        v.iter()
            .any(|i| i.kind == ItemKind::Question && i.status == ItemStatus::Pending)
    })
    .await;
    let q = v.iter().find(|i| i.kind == ItemKind::Question).unwrap();
    let body: Value = serde_json::from_str(q.body.as_deref().unwrap()).unwrap();
    let request_id = body["request_id"].as_str().unwrap().to_owned();
    assert_eq!(body["prompt"], "Which?", "{body}");
    assert_eq!(body["options"].as_array().unwrap().len(), 2, "{body}");
    // the screen shows it with numbered options, and a prompt bounces as in a terminal
    let screen = d.screen(&pane, false).await.unwrap();
    assert!(screen.text.contains("Which?"), "{}", screen.text);
    assert!(
        screen.text.contains('1') && screen.text.contains('2'),
        "{}",
        screen.text
    );
    assert_eq!(screen.status.as_deref(), Some("blocked"));
    assert_eq!(d.prompt(&pane, "more").await, Err(CoreError::Busy));

    // raw input answers it the way the phone board does: the digit picks the option
    d.input(&pane, b"1").await.unwrap();
    wait_for(&d, sid, "answered and done", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle && s.attention == Attention::Done)
    })
    .await;
    let v = wait_items(&d, sid, "the choice", |v| {
        has_text(v, ItemKind::AssistantMessage, "you chose: a")
    })
    .await;
    let q = v.iter().find(|i| i.kind == ItemKind::Question).unwrap();
    assert_eq!(q.status, ItemStatus::Answered, "{:#?}", shape(&v));
    let body: Value = serde_json::from_str(q.body.as_deref().unwrap()).unwrap();
    assert_eq!(body["answered"], serde_json::json!({"Option": 0}), "{body}");

    // it counts as the user's word, and is kept for the archive
    let org = std::fs::read(b.dir.path().join("state/org.json")).unwrap();
    let org: Value = serde_json::from_slice(&org).unwrap();
    assert!(org["answered"][sid.to_string()].is_i64(), "{org}");

    // first answer wins: the same question answered again is a conflict, and so is a stray one
    assert!(matches!(
        d.answer(sid, &request_id, Answer::Option(1)).await,
        Err(CoreError::Conflict(_))
    ));
    assert!(d.input(&pane, b"2").await.is_err(), "no question to answer");

    // the driver's interrupt is `interrupt`, not Esc: a running turn ends `Interrupted`
    d.prompt(&pane, "slow").await.unwrap();
    wait_for(&d, sid, "working", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Working)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    d.interrupt(sid).await.unwrap();
    wait_for(&d, sid, "idle after the interrupt", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    let v = items(&d, sid);
    let slow = v
        .iter()
        .rfind(|i| i.kind == ItemKind::AssistantMessage)
        .unwrap();
    assert!(
        !text_of(slow).contains("tick 50"),
        "the stream stopped early: {:#?}",
        shape(&v)
    );
    d.close_session(sid).await.unwrap();
}

/// Claude 2.1.319: a Bash command the turn waits for can be moved to the background (`Ctrl+B`):
/// the call's result says so, the turn ends at once, and the task's end comes as its own event
/// and turn later. With nothing in the foreground the request is `Busy`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_foreground_task_moves_to_the_background_and_the_turn_goes_on() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    assert_eq!(d.background(sid, None).await, Err(CoreError::Busy));

    let body = |i: &Item| -> Value {
        i.body
            .as_deref()
            .map(|b| serde_json::from_str(b).unwrap())
            .unwrap_or(Value::Null)
    };
    d.prompt(&pane, "bgtask").await.unwrap();
    let v = wait_items(&d, sid, "a foreground task", |v| {
        v.iter()
            .any(|i| i.kind == ItemKind::ToolCall && body(i)["task"] == "foreground")
    })
    .await;
    let call = v
        .iter()
        .find(|i| i.kind == ItemKind::ToolCall)
        .unwrap()
        .item_id
        .clone();
    assert_eq!(
        d.background(sid, Some("toolu_nope")).await,
        Err(CoreError::Busy),
        "not that call"
    );
    let t0 = Instant::now();
    d.background(sid, Some(&call)).await.unwrap();
    wait_for(&d, sid, "idle while the task runs", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    assert!(
        t0.elapsed() < Duration::from_secs(4),
        "the turn did not wait for the task: {:?}",
        t0.elapsed()
    );
    let v = items(&d, sid);
    let result = v.iter().find(|i| i.kind == ItemKind::ToolResult).unwrap();
    assert!(
        body(result)["output"]
            .as_str()
            .unwrap()
            .contains("manually backgrounded"),
        "{:#?}",
        shape(&v)
    );
    let c = v.iter().find(|i| i.item_id == call).unwrap();
    assert_eq!(c.status, ItemStatus::Completed);
    assert_eq!(body(c)["task"], "background", "{:#?}", shape(&v));
    assert_eq!(d.background(sid, None).await, Err(CoreError::Busy));

    // the task's end: an event naming the call, then the turn that reads its output
    let v = wait_items(&d, sid, "the task's end", |v| {
        has_text(v, ItemKind::AssistantMessage, "the task printed 42")
    })
    .await;
    let end = v
        .iter()
        .find(|i| i.kind == ItemKind::Event && body(i)["task"]["call"] == call)
        .unwrap();
    assert_eq!(body(end)["task"]["status"], "completed", "{:#?}", shape(&v));
    d.close_session(sid).await.unwrap();
}

/// M3 exit criterion: a daemon restart in the middle of a streamed turn gives the same transcript
/// as an uninterrupted run, and restarts no agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daemon_restart_mid_turn_resumes_from_the_committed_offset_with_an_identical_transcript()
{
    let b = Box_::new();
    let (mut d, mut stop) = b.start(None).await;
    let port = port_of(&d);

    // the reference: one `slow` turn, nothing in between
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    d.prompt(&pane, "slow").await.unwrap();
    wait_for(&d, sid, "done", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle && s.attention == Attention::Done)
    })
    .await;
    let reference = shape(&items(&d, sid));
    assert!(
        reference
            .iter()
            .any(|(k, _, body)| *k == ItemKind::AssistantMessage
                && body["text"].as_str().unwrap().contains("tick 50")),
        "{reference:#?}"
    );
    // the message's read mark and the end of its turn name the process
    let named = reference.iter().filter(|(.., body)| body["run"] == 1);
    assert_eq!(named.count(), 2, "{reference:#?}");
    d.close_session(sid).await.unwrap();

    // the same turn with the daemon restarted three times while it streams
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    let pid = b.claude_pid();
    d.prompt(&pane, "slow").await.unwrap();
    wait_for(&d, sid, "working", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Working)
    })
    .await;
    for n in 1..=3 {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        drop(stop);
        drop(d);
        (d, stop) = b.start(Some(port)).await;
        d.reconcile().await;
        let listed = d.terminals().await.unwrap();
        assert!(
            listed
                .iter()
                .any(|s| s.sid == sid && s.status == SessionStatus::Working),
            "restart {n}: {listed:?}"
        );
    }
    wait_for(&d, sid, "done", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle && s.attention == Attention::Done)
    })
    .await;
    assert_eq!(b.claude_pid(), pid, "the same agent process");
    let got = shape(&items(&d, sid));
    assert_eq!(got, reference);
    assert!(
        d.screen(&pane, false)
            .await
            .unwrap()
            .text
            .contains("tick 50"),
        "the screen is the transcript"
    );
    d.close_session(sid).await.unwrap();
}

/// The composer's XP bar: the session row follows what the agent says of its context window, and a
/// daemon restarted while a turn that compacted still streams does not count the compaction again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_context_window_follows_the_agent_and_a_restart_does_not_count_a_compaction_twice() {
    let b = Box_::new();
    let (mut d, mut stop) = b.start(None).await;
    let port = port_of(&d);
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    assert_eq!(context(&d, sid), None, "the agent has said nothing yet");

    // an ordinary turn: what its call read, and the window its end names
    d.prompt(&pane, "hi").await.unwrap();
    wait_for(&d, sid, "done", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle && s.attention == Attention::Done)
    })
    .await;
    assert_eq!(
        context(&d, sid),
        Some(Context {
            used: 2,
            window: 200_000,
            compactions: 0,
            compact_at: None
        })
    );

    // a big call, the compaction, a small call; the daemon restarted twice while it streams
    d.prompt(&pane, "compact").await.unwrap();
    let t0 = Instant::now();
    while !matches!(context(&d, sid), Some(c) if c.compactions > 0) {
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "the compaction was not counted: {:?}",
            context(&d, sid)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    for n in 1..=2 {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        drop(stop);
        drop(d);
        (d, stop) = b.start(Some(port)).await;
        d.reconcile().await;
        let listed = d.terminals().await.unwrap();
        assert!(
            listed
                .iter()
                .any(|s| s.sid == sid && s.status == SessionStatus::Working),
            "restart {n}: {listed:?}"
        );
    }
    wait_for(&d, sid, "done", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle && s.attention == Attention::Done)
    })
    .await;
    assert_eq!(
        context(&d, sid),
        Some(Context {
            used: 2,
            window: 200_000,
            compactions: 1,
            compact_at: None
        }),
        "one compaction, however often its line was read"
    );
    d.close_session(sid).await.unwrap();
}

/// The row that says "compacting" goes with the turn it stood in, also when the daemon that wrote it
/// is gone by then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compaction_that_never_ends_leaves_no_row_behind_after_a_restart() {
    let b = Box_::new();
    let (mut d, mut stop) = b.start(None).await;
    let port = port_of(&d);
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    let rows = |d: &Daemon| {
        items(d, sid)
            .iter()
            .filter(|i| i.kind == ItemKind::Event && i.preview.starts_with("Compacting the"))
            .count()
    };
    d.prompt(&pane, "compacting").await.unwrap();
    let t0 = Instant::now();
    while rows(&d) == 0 {
        assert!(t0.elapsed() < Duration::from_secs(20), "no row");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    drop(stop);
    drop(d);
    (d, stop) = b.start(Some(port)).await;
    d.reconcile().await;
    assert_eq!(rows(&d), 1, "it still runs");
    wait_for(&d, sid, "done", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle && s.attention == Attention::Done)
    })
    .await;
    assert_eq!(rows(&d), 0, "and is over");
    d.close_session(sid).await.unwrap();
    drop(stop);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_prompt_survives_a_restart_and_runs_after_attach() {
    let b = Box_::new();
    let (mut d, mut stop) = b.start(None).await;
    let port = port_of(&d);
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    d.prompt(&pane, "slow").await.unwrap();
    wait_for(&d, sid, "working", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Working)
    })
    .await;
    // queued behind the running turn: the driver holds it, the daemon persists it
    d.prompt(&pane, "second").await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;

    drop(stop);
    drop(d);
    (d, stop) = b.start(Some(port)).await;
    d.reconcile().await;
    let _stop = stop;
    let v = wait_items(&d, sid, "the held prompt's turn", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: second")
    })
    .await;
    assert_eq!(
        v.iter()
            .filter(|i| i.kind == ItemKind::UserMessage)
            .map(text_of)
            .collect::<Vec<_>>(),
        ["slow", "second"],
        "{:#?}",
        shape(&v)
    );
    assert!(
        v.iter()
            .any(|i| i.kind == ItemKind::AssistantMessage && text_of(i).contains("tick 50")),
        "the first turn finished first: {:#?}",
        shape(&v)
    );
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    d.close_session(sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_dies_is_restarted_once_with_resume_and_fails_on_the_second_death() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    let pid1 = b.claude_pid();

    // first death: restarted with `--resume` after 2 s, the session goes on
    d.prompt(&pane, "crash").await.unwrap();
    let t0 = Instant::now();
    loop {
        let pid = b.claude_pid();
        if pid != pid1 && claude_processes(&b) == 1 {
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(10), "no restart");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        t0.elapsed() >= Duration::from_millis(1500),
        "restarted too soon: {:?}",
        t0.elapsed()
    );
    wait_for(&d, sid, "idle again", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    d.prompt(&pane, "hi").await.unwrap();
    wait_items(&d, sid, "a turn after the restart", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: hi")
    })
    .await;

    // second death within 30 s: the session fails, the stderr tail is on the transcript
    d.prompt(&pane, "crash").await.unwrap();
    let s = wait_for(&d, sid, "failed", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Failed)
    })
    .await
    .unwrap();
    assert_eq!(s.attention, Attention::None);
    let v = wait_items(&d, sid, "the stderr tail", |v| {
        v.iter()
            .any(|i| i.kind == ItemKind::Event && text_of(i).contains("fake claude: crash"))
    })
    .await;
    assert!(
        v.iter().all(|i| i.status != ItemStatus::InProgress),
        "{:#?}",
        shape(&v)
    );
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(claude_processes(&b), 0, "no third attempt");
    d.close_session(sid).await.unwrap();
}

/// Lets the chat's process die twice in a row: the chat gives up.
async fn crash_twice(d: &Daemon, b: &Box_, sid: Sid, pane: &PaneRef) {
    crash_and_resume(d, b, sid, pane).await;
    d.prompt(pane, "crash").await.unwrap();
    wait_for(d, sid, "failed", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Failed)
    })
    .await;
}

/// The one process of the chat goes on with the conversation and answers.
async fn answers(d: &Daemon, b: &Box_, sid: Sid, pane: &PaneRef, text: &str) {
    let t0 = Instant::now();
    while let Err(e) = d.prompt(pane, text).await {
        assert!(t0.elapsed() < Duration::from_secs(10), "{e}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let echo = format!("echo: {text}");
    let v = wait_items(d, sid, "a turn after the start", |v| {
        has_text(v, ItemKind::AssistantMessage, &echo)
    })
    .await;
    let said = v.iter().filter(|i| i.kind == ItemKind::AssistantMessage);
    assert_eq!(said.filter(|i| text_of(i) == echo).count(), 1);
    assert_eq!(claude_processes(b), 1);
    let args = b.claude_args();
    assert!(args.iter().any(|a| a.starts_with("--resume=")), "{args:?}");
}

/// A chat that gave up starts once more when it is asked to, and when that process dies too it is
/// not started by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_that_gave_up_starts_once_when_asked_and_not_by_itself() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    let pid = b.claude_pid();
    d.start_again(sid).await.unwrap();
    assert_eq!(b.claude_pid(), pid, "one that runs is left alone");
    d.prompt(&pane, "hello").await.unwrap();
    wait_items(&d, sid, "a turn", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: hello")
    })
    .await;

    crash_twice(&d, &b, sid, &pane).await;
    d.start_again(sid).await.unwrap();
    answers(&d, &b, sid, &pane, "one").await;

    d.prompt(&pane, "crash").await.unwrap();
    wait_for(&d, sid, "failed again", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Failed)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(claude_processes(&b), 0, "not started by itself");
    d.start_again(sid).await.unwrap();
    answers(&d, &b, sid, &pane, "two").await;
    d.close_session(sid).await.unwrap();
}

/// Each message to a chat that died twice tries once more, and says so when the chat does not
/// start; also when the daemon was restarted since, and when two come at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_to_a_chat_that_died_twice_tries_once() {
    let b = Box_::new();
    let (mut d, mut stop) = b.start(None).await;
    let port = port_of(&d);
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    d.prompt(&pane, "hello").await.unwrap();
    wait_items(&d, sid, "a turn", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: hello")
    })
    .await;
    let (claude, away) = (
        b.dir.path().join("bin/claude"),
        b.dir.path().join("claude.away"),
    );
    crash_twice(&d, &b, sid, &pane).await;
    for case in ["here", "restarted", "resent"] {
        if case != "here" {
            // the start on a message was the second in a row
            d.prompt(&pane, "crash").await.unwrap();
            wait_for(&d, sid, "failed", |s| {
                s.is_some_and(|s| s.status == SessionStatus::Failed)
            })
            .await;
            drop(stop);
            gone(d).await;
            (d, stop) = b.start(Some(port)).await;
            d.reconcile().await;
        }
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert_eq!(claude_processes(&b), 0, "started by itself");
        if case == "resent" {
            // the chat's own `resend` of a message it did not get
            let row = Item {
                sid,
                item_id: "missed".into(),
                seq: 0,
                rev: 0,
                kind: ItemKind::UserMessage,
                status: ItemStatus::Failed,
                preview: "missed".into(),
                body: Some(serde_json::json!({ "text": "missed" }).to_string()),
                blob_hash: None,
                parent: None,
                ts: 1,
            };
            d.store.write(|tx| tx.put_item(&row)).unwrap();
            d.resend(sid, "missed").await.unwrap();
            wait_items(&d, sid, "its answer", |v| {
                has_text(v, ItemKind::AssistantMessage, "echo: missed")
            })
            .await;
            break;
        }
        std::fs::rename(&claude, &away).unwrap();
        let lost = format!("lost {case}");
        let why = d.prompt(&pane, &lost).await.unwrap_err().to_string();
        assert!(why.contains("did not get this message"), "{why}");
        std::fs::rename(&away, &claude).unwrap();
        let (one, two) = (format!("one {case}"), format!("two {case}"));
        let (r, q) = tokio::join!(d.prompt(&pane, &one), d.prompt(&pane, &two));
        r.unwrap();
        q.unwrap();
        for text in [one, two] {
            wait_items(&d, sid, "its answer", |v| {
                has_text(v, ItemKind::AssistantMessage, &format!("echo: {text}"))
            })
            .await;
        }
        assert_eq!(claude_processes(&b), 1);
        let said = texts_of(&items(&d, sid), ItemKind::UserMessage);
        assert!(said.iter().all(|t| !t.contains("lost")), "{said:?}");
    }
    d.close_session(sid).await.unwrap();
}

/// A message typed in the own chat of a lead that gave up says why it was not taken, also when the
/// daemon was restarted since. Only its button starts it, and then the chat takes messages again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_lead_says_so_in_its_own_chat_after_a_restart() {
    let b = Box_::new();
    let (d, stop) = b.start(None).await;
    let port = port_of(&d);
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    crash_twice(&d, &b, sid, &pane).await;
    drop(stop);
    gone(d).await;
    // the next daemon finds the chat in a seat of the pair
    let seat = |key: &str, sid: Option<Sid>| serde_json::json!({ "key": key, "name": key, "look": "", "color": "", "pick": "", "sid": sid });
    let org = serde_json::json!({ "people": [{ "id": "femme", "title": "", "area": "",
        "seats": [seat("opus", Some(sid)), seat("astra", None)] }] });
    let file = b.config(String::new()).state_dir.join("org.json");
    std::fs::write(file, org.to_string()).unwrap();
    let (d, _stop) = b.start(Some(port)).await;
    d.reconcile().await;
    for text in ["one", "two"] {
        let why = d.prompt(&pane, text).await.unwrap_err().to_string();
        assert!(why.starts_with("this lead stopped"), "{why}");
    }
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(claude_processes(&b), 0, "a message started it");
    let said = texts_of(&items(&d, sid), ItemKind::UserMessage);
    assert!(!said.iter().any(|t| t == "one" || t == "two"), "{said:?}");
    d.start_again(sid).await.unwrap();
    answers(&d, &b, sid, &pane, "three").await;
    d.close_session(sid).await.unwrap();
}

/// A chat that gave up starts when asked, also after a daemon restart, with its holder still there
/// and without it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_that_gave_up_under_another_daemon_starts_when_asked() {
    let b = Box_::new();
    let (mut d, mut stop) = b.start(None).await;
    let port = port_of(&d);
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    d.prompt(&pane, "hello").await.unwrap();
    wait_items(&d, sid, "a turn", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: hello")
    })
    .await;
    crash_twice(&d, &b, sid, &pane).await;
    for (holder_stays, text) in [(true, "one"), (false, "two")] {
        drop(stop);
        gone(d).await;
        if !holder_stays {
            let dirs = Dirs {
                runtime: b.socket(sid).ancestors().nth(2).unwrap().to_owned(),
                state: b.config(String::new()).state_dir,
            };
            let h = Holder::connect(&dirs, sid).await;
            h.unwrap().shutdown().await.unwrap();
        }
        (d, stop) = b.start(Some(port)).await;
        d.reconcile().await;
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert_eq!(claude_processes(&b), 0, "a restart starts nothing");
        let exits = || {
            let all = items(&d, sid);
            all.iter()
                .filter(|i| text_of(i).contains(" exited ("))
                .count()
        };
        let before = exits();
        // it cannot start yet
        let (claude, away) = (
            b.dir.path().join("bin/claude"),
            b.dir.path().join("claude.away"),
        );
        std::fs::rename(&claude, &away).unwrap();
        d.start_again(sid).await.unwrap_err();
        std::fs::rename(&away, &claude).unwrap();
        wait_for(&d, sid, "failed", |s| {
            s.is_some_and(|s| s.status == SessionStatus::Failed)
        })
        .await;
        assert_eq!(claude_processes(&b), 0);
        d.start_again(sid).await.unwrap();
        answers(&d, &b, sid, &pane, text).await;
        assert_eq!(
            exits(),
            before,
            "the old exit is no news, and restarts nothing"
        );
        if holder_stays {
            d.prompt(&pane, "crash").await.unwrap();
            wait_for(&d, sid, "failed", |s| {
                s.is_some_and(|s| s.status == SessionStatus::Failed)
            })
            .await;
        }
    }
    d.close_session(sid).await.unwrap();
}

/// Crashes the chat's process and waits for the one FEMME starts on the same conversation.
async fn crash_and_resume(d: &Daemon, b: &Box_, sid: Sid, pane: &PaneRef) {
    let pid1 = b.claude_pid();
    d.prompt(pane, "crash").await.unwrap();
    let t0 = Instant::now();
    while b.claude_pid() == pid1 || claude_processes(b) != 1 {
        assert!(t0.elapsed() < Duration::from_secs(10), "no restart");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let args = b.claude_args();
    assert!(args.iter().any(|a| a.starts_with("--resume=")), "{args:?}");
    wait_for(d, sid, "idle again", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
}

/// Claude Code 2.1.341 refuses to continue a conversation begun under another account. FEMME
/// resumes chats after every account rotation, so its launches opt out: the fake, told that every
/// resumed conversation has another owner, answers as ever after a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_resumed_under_another_account_goes_on() {
    let b = Box_::new();
    std::fs::write(b.home().join("claude.other-owner"), "1").unwrap();
    let (d, _stop) = b.start(None).await;
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    crash_and_resume(&d, &b, sid, &pane).await;
    let environ = std::fs::read(format!("/proc/{}/environ", b.claude_pid())).unwrap();
    assert!(
        environ
            .split(|c| *c == 0)
            .any(|kv| kv == b"CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG=1"),
        "the process has the opt-out"
    );
    d.prompt(&pane, "still there?").await.unwrap();
    let v = wait_items(&d, sid, "a turn after the restart", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: still there?")
    })
    .await;
    assert!(
        !v.iter().any(|i| text_of(i).contains("Nothing was sent")),
        "{:#?}",
        shape(&v)
    );
    d.close_session(sid).await.unwrap();
}

/// A refusal that arrives all the same (a Claude Code that ignores the opt-out, `strict` in the
/// fake) is on the transcript in the CLI's words, and the chat does not sit idle as if it were fine.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_to_resume_under_another_account_is_shown() {
    let b = Box_::new();
    std::fs::write(b.home().join("claude.other-owner"), "strict").unwrap();
    let (d, _stop) = b.start(None).await;
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    crash_and_resume(&d, &b, sid, &pane).await;
    d.prompt(&pane, "still there?").await.unwrap();
    let v = wait_items(&d, sid, "the refusal", |v| {
        v.iter().any(|i| {
            i.kind == ItemKind::Event
                && text_of(i).contains(
                    "Nothing was sent: this session can't continue on your current sign-in",
                )
        })
    })
    .await;
    assert!(
        !has_text(&v, ItemKind::AssistantMessage, "echo: still there?"),
        "{:#?}",
        shape(&v)
    );
    // the CLI exits after refusing: a second death right after a restart, so the chat is failed,
    // and the message is marked as not run
    wait_for(&d, sid, "failed", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Failed)
    })
    .await;
    let v = items(&d, sid);
    assert!(
        v.iter().any(|i| i.kind == ItemKind::UserMessage
            && i.status == ItemStatus::Failed
            && text_of(i).contains("still there?")),
        "{:#?}",
        shape(&v)
    );
    d.close_session(sid).await.unwrap();
}

/// A chat's effort is the row's at every process start (`/effort` survives a restart), and a row
/// model that is a display name, not an id, is never passed as `--model`: the init's model
/// replaces it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restarted_chat_keeps_its_effort_and_never_gets_a_display_name_as_its_model() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let req = CreateSession {
        effort: None,
        parent: None,
        owner: "device:t".into(),
        model: Some("Fable 5.1".into()),
        ..headless(&b.home())
    };
    let s = d.create_session(req).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    let idle = |what| {
        wait_for(&d, sid, what, |s| {
            s.is_some_and(|s| s.status == SessionStatus::Idle)
        })
    };
    idle("idle").await;
    let args = b.claude_args();
    assert!(!args.iter().any(|a| a.starts_with("--model")), "{args:?}");
    assert!(args.contains(&"--effort=medium".to_string()), "{args:?}");
    let row = || {
        d.store
            .read(|c| femme_store::sessions::get_session(c, sid))
            .unwrap()
            .unwrap()
    };
    assert_eq!(row().model.as_deref(), Some("claude-haiku-5-5"));

    d.prompt(&pane, "/effort xhigh").await.unwrap();
    wait_items(&d, sid, "the turn", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: /effort xhigh")
    })
    .await;
    idle("idle after /effort").await;
    let pid1 = b.claude_pid();
    d.prompt(&pane, "crash").await.unwrap();
    let t0 = Instant::now();
    while b.claude_pid() == pid1 {
        assert!(t0.elapsed() < Duration::from_secs(10), "no restart");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let args = b.claude_args();
    assert!(args.contains(&"--effort=xhigh".to_string()), "{args:?}");
    assert!(
        args.contains(&"--model=claude-haiku-5-5".to_string()),
        "{args:?}"
    );
    assert_eq!(row().effort.as_deref(), Some("xhigh"));
    d.close_session(sid).await.unwrap();
}

/// "Installs" Claude Code `version` in the box, as an upgrade does: `claude` becomes a link to
/// another file, which says that version.
fn install_claude(b: &Box_, version: &str) {
    let bin = b.dir.path().join("bin/claude");
    let new = b.dir.path().join(format!("claude-{version}"));
    std::fs::copy(&bin, &new).unwrap();
    std::fs::write(b.home().join("claude.version"), version).unwrap();
    std::fs::remove_file(&bin).unwrap();
    std::os::unix::fs::symlink(&new, &bin).unwrap();
}

/// The terminal's `/restart`, by itself: an idle chat whose process runs an older Claude Code than
/// the installed one is started again on the same conversation, model and effort, and says so in
/// one row. A chat on the installed version is left alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_chat_moves_to_a_newly_installed_claude_code_once() {
    let b = Box_::new();
    let (d, _stop) = b
        .start_with(None, |cfg| cfg.upgrade_idle = Duration::from_secs(1))
        .await;
    let req = CreateSession {
        effort: None,
        parent: None,
        owner: "device:t".into(),
        ..headless(&b.home())
    };
    let s = d.create_session(req).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    d.prompt(&pane, "hi").await.unwrap();
    wait_items(&d, sid, "the first turn", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: hi")
    })
    .await;
    let rows = |v: &[Item]| {
        let all = texts_of(v, ItemKind::Event);
        let moved = all.into_iter().filter(|t| t.starts_with("Claude Code "));
        moved.collect::<Vec<_>>()
    };

    // on the installed version: quiet for several thresholds, and nothing happens
    let pid1 = b.claude_pid();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(b.claude_pid(), pid1, "restarted on the same version");
    assert!(rows(&items(&d, sid)).is_empty());

    install_claude(&b, "2.1.331");
    let t0 = Instant::now();
    while b.claude_pid() == pid1 {
        assert!(t0.elapsed() < Duration::from_secs(10), "no restart");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let args = b.claude_args();
    let conv = d
        .store
        .read(|c| femme_store::sessions::get_session(c, sid))
        .unwrap()
        .unwrap()
        .agent_sid
        .unwrap();
    assert!(args.contains(&format!("--resume={conv}")), "{args:?}");
    assert!(args.contains(&"--effort=medium".to_string()), "{args:?}");
    assert!(
        args.contains(&"--model=claude-haiku-5-5".to_string()),
        "{args:?}"
    );
    wait_for(&d, sid, "idle on the new one", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    let pid2 = b.claude_pid();

    // the conversation goes on, and the chat is not restarted again
    d.prompt(&pane, "again").await.unwrap();
    wait_items(&d, sid, "a turn after the restart", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: again")
    })
    .await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(b.claude_pid(), pid2, "restarted twice");
    assert_eq!(claude_processes(&b), 1);
    assert_eq!(rows(&items(&d, sid)), ["Claude Code 2.1.302 → 2.1.331"]);
    d.close_session(sid).await.unwrap();
}

/// Stop right after a message, before Claude has begun its turn or has even started: that turn is
/// stopped when it begins, and what is written after the stop runs, once. The same for "stop and
/// send" as one step.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_right_after_the_message_is_for_that_message_alone() {
    let b = Box_::new();
    std::fs::write(b.home().join("claude.late"), "0.5").unwrap();
    let (d, _stop) = b.start(None).await;
    for (starting, one_step) in [(false, false), (false, true), (true, false), (true, true)] {
        let what = format!("while it starts: {starting}, in one step: {one_step}");
        let s = d.create_session(headless(&b.home())).await.unwrap();
        let (sid, pane) = (s.sid, pane_of(&s));
        if !starting {
            wait_for(&d, sid, "idle", |s| {
                s.is_some_and(|s| s.status == SessionStatus::Idle)
            })
            .await;
        }
        let t0 = Instant::now();
        d.prompt(&pane, "slow").await.unwrap();
        let how = if one_step {
            PromptHow::InterruptThenSend
        } else {
            d.interrupt(sid).await.expect(&what);
            PromptHow::Steer
        };
        d.prompt_attached(&pane, "hello", &[], how, None)
            .await
            .unwrap();
        let v = wait_items(&d, sid, &what, |v| {
            has_text(v, ItemKind::AssistantMessage, "echo: hello")
        })
        .await;
        // the slow turn is 10 s
        assert!(t0.elapsed() < Duration::from_secs(7), "{what}");
        assert_eq!(
            texts_of(&v, ItemKind::UserMessage),
            ["slow", "hello"],
            "{what}"
        );
        let answers = texts_of(&v, ItemKind::AssistantMessage);
        assert!(!answers.iter().any(|t| t.contains("tick 9")), "{what}");
        let whole = answers.iter().filter(|t| t.contains("echo: hello"));
        assert_eq!(whole.count(), 1, "{what}: {answers:?}");
        d.close_session(sid).await.unwrap();
    }
}

/// agy loses a stop that comes right behind the message, and shows nothing while it thinks: the stop
/// is said again until it is heard, and not to the message after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_agy_did_not_hear_is_said_again() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let req = CreateSession {
        agent: Agent::Antigravity,
        ..headless(&b.home())
    };
    let s = d.create_session(req).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    d.prompt(&pane, "hi").await.unwrap();
    wait_items(&d, sid, "the first turn", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: hi")
    })
    .await;
    let t0 = Instant::now();
    d.prompt(&pane, "deaf").await.unwrap();
    d.interrupt(sid).await.unwrap();
    d.prompt(&pane, "hello").await.unwrap();
    let v = wait_items(&d, sid, "the next message's turn", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: hello")
    })
    .await;
    assert!(t0.elapsed() < Duration::from_secs(8), "{:?}", t0.elapsed());
    assert_eq!(texts_of(&v, ItemKind::UserMessage), ["hi", "deaf", "hello"]);
    let answers = texts_of(&v, ItemKind::AssistantMessage);
    assert_eq!(answers, ["echo: hi", "echo: hello"]);

    // the repeat is over with the stopped turn: a long message after it runs on
    d.prompt(&pane, "deaf").await.unwrap();
    d.interrupt(sid).await.unwrap();
    d.prompt(&pane, "slow").await.unwrap();
    let runs = |v: &[Item]| {
        v.iter()
            .any(|i| i.kind == ItemKind::ToolCall && i.status == ItemStatus::InProgress)
    };
    wait_items(&d, sid, "the long message", runs).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let v = wait_items(&d, sid, "its rows", |_| true).await;
    assert!(runs(&v), "it was stopped: {v:#?}");
    d.interrupt(sid).await.unwrap();
    d.close_session(sid).await.unwrap();
}

/// A quiet chat holds no process: it ends after `idle_sleep`, stays idle through a daemon restart,
/// and the next message starts it again on the same conversation. Nothing is said in the chat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quiet_chat_sleeps_until_the_next_message() {
    let quiet = |cfg: &mut femmed::config::Config| cfg.idle_sleep = Duration::from_secs(2);
    let gone = |b: &Box_| {
        let t0 = Instant::now();
        while claude_processes(b) > 0 {
            assert!(t0.elapsed() < Duration::from_secs(12), "still awake");
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let b = Box_::new();
    let (d, stop) = b.start_with(None, quiet).await;
    let port = port_of(&d);
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    d.prompt(&pane, "hi").await.unwrap();
    wait_items(&d, sid, "the first turn", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: hi")
    })
    .await;
    gone(&b);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(claude_processes(&b), 0, "started again by itself");
    let row = |d: &femmed::daemon::Daemon| {
        d.store
            .read(|c| femme_store::sessions::get_session(c, sid))
            .unwrap()
            .unwrap()
    };
    assert_eq!(row(&d).status, SessionStatus::Idle);
    assert!(texts_of(&items(&d, sid), ItemKind::Event)
        .iter()
        .all(|t| !t.contains("exited")));

    // a new daemon leaves it asleep
    drop(stop);
    drop(d);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (d, _stop) = b.start_with(Some(port), quiet).await;
    d.reconcile().await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(claude_processes(&b), 0, "a daemon restart woke it");
    assert_eq!(row(&d).status, SessionStatus::Idle);

    // it cannot start: the message says so, and the next one tries anew
    let conv = row(&d).agent_sid.unwrap();
    let (claude, away) = (
        b.dir.path().join("bin/claude"),
        b.dir.path().join("claude.away"),
    );
    std::fs::rename(&claude, &away).unwrap();
    for text in ["lost", "lost too"] {
        let why = d.prompt(&pane, text).await.unwrap_err().to_string();
        assert!(why.contains("did not get this message"), "{why}");
        // its sender has the text: no second one to send in the chat
        let said = texts_of(&items(&d, sid), ItemKind::UserMessage);
        assert!(said.iter().all(|t| !t.contains("lost")), "{said:?}");
        assert_eq!(row(&d).status, SessionStatus::Failed);
    }
    std::fs::rename(&away, &claude).unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(claude_processes(&b), 0, "started by itself");
    d.prompt(&pane, "again").await.unwrap();
    wait_items(&d, sid, "a turn after the sleep", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: again")
    })
    .await;
    assert!(b.claude_args().contains(&format!("--resume={conv}")));
    assert_eq!(claude_processes(&b), 1);
    let said = texts_of(&items(&d, sid), ItemKind::AssistantMessage);
    assert!(said.iter().all(|t| !t.contains("lost")), "{said:?}");
    // it is no dead end
    d.prompt(&pane, "more").await.unwrap();
    wait_items(&d, sid, "a second turn", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: more")
    })
    .await;
    // and it sleeps again
    gone(&b);
    d.close_session(sid).await.unwrap();
}

/// A chat that slept before anything was said has nothing to resume: it wakes as a new one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_that_slept_unspoken_wakes_as_a_new_one() {
    let b = Box_::new();
    let (d, _stop) = b
        .start_with(None, |cfg| cfg.idle_sleep = Duration::from_secs(1))
        .await;
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    let t0 = Instant::now();
    while claude_processes(&b) > 0 || t0.elapsed() < Duration::from_secs(1) {
        assert!(t0.elapsed() < Duration::from_secs(12), "still awake");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    d.prompt(&pane, "hi").await.unwrap();
    wait_items(&d, sid, "the first turn", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: hi")
    })
    .await;
    let args = b.claude_args();
    assert!(!args.iter().any(|a| a.starts_with("--resume")), "{args:?}");
    d.close_session(sid).await.unwrap();
}

/// Lets go of a daemon and waits until nothing else holds it. On the box its process is over before
/// the next one starts; here a leftover one would act on the same chats beside its successor.
async fn gone(d: std::sync::Arc<Daemon>) {
    let left = std::sync::Arc::downgrade(&d);
    drop(d);
    let t0 = Instant::now();
    while left.strong_count() > 0 {
        let held = left.strong_count();
        assert!(
            t0.elapsed() < Duration::from_secs(15),
            "the old daemon is still held by {held}: a task keeps it for good"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The daemon comes back to a headless session whose agent died while it was away: the restart
/// policy applies from `reconcile`, with `--resume`, and the session goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dead_agent_found_at_reconcile_is_restarted_with_resume() {
    let b = Box_::new();
    let (d, stop) = b.start(None).await;
    let port = port_of(&d);
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    let pid1 = b.claude_pid();

    drop(stop);
    gone(d).await;
    assert!(std::process::Command::new("kill")
        .args(["-9", &pid1])
        .status()
        .unwrap()
        .success());
    let t0 = Instant::now();
    while claude_processes(&b) > 0 {
        assert!(
            t0.elapsed() < Duration::from_secs(5),
            "the killed agent lingers"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let (d, _stop) = b.start(Some(port)).await;
    d.reconcile().await;
    let t0 = Instant::now();
    loop {
        let pid = b.claude_pid();
        if pid != pid1 && claude_processes(&b) == 1 {
            break;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(10),
            "no restart after reconcile"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    wait_for(&d, sid, "idle again", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    d.prompt(&pane, "hi").await.unwrap();
    wait_items(&d, sid, "a turn after the restart", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: hi")
    })
    .await;
    d.close_session(sid).await.unwrap();
}

/// P3's unrun criterion: twenty headless → TUI → headless round trips, never two agent processes,
/// each switch under three seconds, and the conversation goes on afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn twenty_headless_tui_takeover_cycles_never_run_two_processes_and_each_takes_under_three_seconds(
) {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    d.prompt(&pane, "hi").await.unwrap();
    wait_for(&d, sid, "done", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle && s.attention == Attention::Done)
    })
    .await;

    let mut took = Vec::new();
    for cycle in 1..=20 {
        for to in [Mode::Tui, Mode::Headless] {
            let t0 = Instant::now();
            d.takeover(sid, to).await.unwrap();
            loop {
                let n = claude_processes(&b);
                assert!(n <= 1, "cycle {cycle} → {to:?}: {n} agent processes");
                let s = d
                    .terminals()
                    .await
                    .unwrap()
                    .into_iter()
                    .find(|s| s.sid == sid)
                    .unwrap_or_else(|| panic!("cycle {cycle}: session gone"));
                if s.mode == to && s.status == SessionStatus::Idle {
                    break;
                }
                assert!(
                    t0.elapsed() < Duration::from_secs(10),
                    "cycle {cycle} → {to:?}: stuck at {s:?}"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            took.push(t0.elapsed());
            assert_eq!(claude_processes(&b), 1, "cycle {cycle} → {to:?}");
        }
        // the conversation is live in both modes
        if cycle % 5 == 0 {
            d.prompt(&pane, &format!("round {cycle}")).await.unwrap();
            wait_items(&d, sid, "the headless echo", |v| {
                has_text(
                    v,
                    ItemKind::AssistantMessage,
                    &format!("echo: round {cycle}"),
                )
            })
            .await;
            // the way to the terminal is refused while a turn runs: let this one end first
            wait_for(&d, sid, "the round's turn over", |s| {
                s.is_some_and(|s| s.status == SessionStatus::Idle && s.attention == Attention::Done)
            })
            .await;
        }
    }
    let max = took.iter().max().unwrap();
    let avg = took.iter().sum::<Duration>() / took.len() as u32;
    eprintln!("takeover: 40 switches, max {max:?}, avg {avg:?}");
    assert!(*max < Duration::from_secs(3), "slowest switch {max:?}");

    // and in the terminal: a prompt is a paste, the echo is on the screen
    d.takeover(sid, Mode::Tui).await.unwrap();
    wait_for(&d, sid, "tui idle", |s| {
        s.is_some_and(|s| s.mode == Mode::Tui && s.status == SessionStatus::Idle)
    })
    .await;
    d.prompt(&pane, "in the terminal").await.unwrap();
    wait_screen(&d, &pane, "echo: in the terminal").await;
    assert_eq!(claude_processes(&b), 1);
    d.close_session(sid).await.unwrap();
    wait_for(&d, sid, "closed", |s| s.is_none()).await;
}

/// The statuses of a transcript's question items, oldest first.
fn questions(v: &[Item]) -> Vec<ItemStatus> {
    v.iter()
        .filter(|i| i.kind == ItemKind::Question)
        .map(|i| i.status)
        .collect()
}

/// One `/input`, tried again while the actor is still replaying after a restart (`Busy`).
async fn input_when_ready(d: &Daemon, pane: &PaneRef, bytes: &[u8]) {
    let t0 = Instant::now();
    loop {
        match d.input(pane, bytes).await {
            Ok(()) => return,
            Err(CoreError::Busy) if t0.elapsed() < Duration::from_secs(10) => {
                tokio::time::sleep(Duration::from_millis(50)).await
            }
            Err(e) => panic!("input {bytes:?}: {e:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_with_two_parts_is_answered_part_by_part_through_input() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;

    d.prompt(&pane, "ask2").await.unwrap();
    wait_for(&d, sid, "blocked", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Blocked)
    })
    .await;
    let v = wait_items(&d, sid, "both parts", |v| questions(v).len() == 2).await;
    assert_eq!(questions(&v), [ItemStatus::Pending; 2]);
    let screen = d.screen(&pane, false).await.unwrap().text;
    assert!(
        screen.contains("? Which?") && screen.contains("? Second?"),
        "{screen}"
    );

    // the first `/input` answers the first part, and only that: the session still waits
    d.input(&pane, b"1").await.unwrap();
    let v = items(&d, sid);
    assert_eq!(
        questions(&v),
        [ItemStatus::Answered, ItemStatus::Pending],
        "{:#?}",
        shape(&v)
    );
    let s = d
        .terminals()
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.sid == sid)
        .unwrap();
    assert_eq!(
        (s.status, s.attention),
        (SessionStatus::Blocked, Attention::Blocked)
    );
    let screen = d.screen(&pane, false).await.unwrap().text;
    assert!(screen.contains("? Which? -> a"), "{screen}");
    assert!(
        screen.contains("? Second?\n  1. x\n  2. y"),
        "the second part is asked still: {screen}"
    );

    // the second reaches the second part, and the agent goes on with both answers
    d.input(&pane, b"2").await.unwrap();
    wait_for(&d, sid, "done", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle && s.attention == Attention::Done)
    })
    .await;
    let v = wait_items(&d, sid, "the choices", |v| {
        has_text(v, ItemKind::AssistantMessage, "you chose: a, y")
    })
    .await;
    assert_eq!(questions(&v), [ItemStatus::Answered; 2], "{:#?}", shape(&v));
    let screen = d.screen(&pane, false).await.unwrap().text;
    assert!(
        screen.contains("? Which? -> a") && screen.contains("? Second? -> y"),
        "{screen}"
    );
    d.close_session(sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_part_answered_before_a_daemon_restart_stays_answered_and_the_next_one_completes_the_question(
) {
    let b = Box_::new();
    let (mut d, mut stop) = b.start(None).await;
    let port = port_of(&d);
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    d.prompt(&pane, "ask2").await.unwrap();
    wait_items(&d, sid, "both parts", |v| questions(v).len() == 2).await;
    d.input(&pane, b"1").await.unwrap();

    drop(stop);
    drop(d);
    (d, stop) = b.start(Some(port)).await;
    d.reconcile().await;
    let _stop = stop;
    let v = items(&d, sid);
    assert_eq!(
        questions(&v),
        [ItemStatus::Answered, ItemStatus::Pending],
        "{:#?}",
        shape(&v)
    );
    input_when_ready(&d, &pane, b"2").await;
    wait_items(&d, sid, "the choices", |v| {
        has_text(v, ItemKind::AssistantMessage, "you chose: a, y")
    })
    .await;
    d.close_session(sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_takeover_is_refused_while_a_turn_runs_and_goes_through_after_an_interrupt() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    let pid = b.claude_pid();

    d.prompt(&pane, "slow").await.unwrap();
    wait_for(&d, sid, "working", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Working)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(d.takeover(sid, Mode::Tui).await, Err(CoreError::Busy));
    // the refusal left the turn alone: the same process streams on, still headless
    tokio::time::sleep(Duration::from_secs(1)).await;
    let s = d
        .terminals()
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.sid == sid)
        .unwrap();
    assert_eq!((s.mode, s.status), (Mode::Headless, SessionStatus::Working));
    assert_eq!((b.claude_pid(), claude_processes(&b)), (pid, 1));

    d.interrupt(sid).await.unwrap();
    wait_for(&d, sid, "idle after the interrupt", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    d.takeover(sid, Mode::Tui).await.unwrap();
    wait_for(&d, sid, "the terminal", |s| {
        s.is_some_and(|s| s.mode == Mode::Tui && s.status == SessionStatus::Idle)
    })
    .await;
    assert_eq!(claude_processes(&b), 1);
    d.close_session(sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_screen_shows_an_answer_while_it_is_still_streaming() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;

    d.prompt(&pane, "slow").await.unwrap();
    wait_screen(&d, &pane, "tick 3").await;
    let screen = d.screen(&pane, false).await.unwrap();
    assert_eq!(screen.status.as_deref(), Some("working"), "mid-turn");
    assert!(
        screen.text.contains("tick 1") && !screen.text.contains("tick 50"),
        "{}",
        screen.text
    );
    d.interrupt(sid).await.unwrap();
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    // the turn is over: the screen reads the item the store has
    assert!(d
        .screen(&pane, false)
        .await
        .unwrap()
        .text
        .contains("tick 3"));
    d.close_session(sid).await.unwrap();
}

/// What the held prompt of an agent that died was kept for: its next process. A terminal that
/// takes the session over first leaves no such process, and the prompt must not come back from
/// the next restart as a turn nobody asked for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_the_agent_dropped_when_it_died_does_not_run_after_a_takeover_and_a_restart() {
    let b = Box_::new();
    let (mut d, mut stop) = b.start(None).await;
    let port = port_of(&d);
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    let pid = b.claude_pid();
    d.prompt(&pane, "slow").await.unwrap();
    wait_for(&d, sid, "working", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Working)
    })
    .await;
    // held behind the turn; then the agent is killed, taking the turn and the held prompt with it
    d.prompt(&pane, "second").await.unwrap();
    assert!(std::process::Command::new("kill")
        .args(["-9", &pid])
        .status()
        .unwrap()
        .success());
    wait_items(&d, sid, "the dropped prompt's note", |v| {
        v.iter()
            .any(|i| i.kind == ItemKind::Event && text_of(i).contains("was not run"))
    })
    .await;

    // the restart is two seconds away: the terminal takes the session first, and gives it back
    d.takeover(sid, Mode::Tui).await.unwrap();
    d.takeover(sid, Mode::Headless).await.unwrap();
    wait_for(&d, sid, "headless again", |s| {
        s.is_some_and(|s| s.mode == Mode::Headless && s.status == SessionStatus::Idle)
    })
    .await;
    let held = |d: &Daemon| {
        let state = d
            .store
            .read(|c| femme_store::sessions::agent_state(c, sid))
            .unwrap();
        let saved: Value = serde_json::from_str(&state.unwrap().1).unwrap();
        saved["held"].as_array().unwrap().len()
    };
    assert_eq!(held(&d), 0, "nothing is saved for a restart");

    drop(stop);
    drop(d);
    (d, stop) = b.start(Some(port)).await;
    d.reconcile().await;
    let _stop = stop;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let v = items(&d, sid);
    // the saved message stays, and says the agent did not get it
    assert!(
        v.iter().any(|i| i.kind == ItemKind::UserMessage
            && text_of(i) == "second"
            && i.status == ItemStatus::Failed),
        "a turn nobody asked for: {:#?}",
        shape(&v)
    );

    assert_eq!(held(&d), 0);
    d.close_session(sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_with_attachments_saves_them_and_the_transcript_says_where() {
    use std::os::unix::fs::PermissionsExt;

    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(&d, sid, "idle after the handshake", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;

    let attach = |name: &str, data: &[u8]| Attachment {
        name: name.into(),
        blob: d.store.write(|tx| tx.put_blob_bytes(data)).unwrap(),
    };
    // two with the same name (one given as a path), and one that is not UTF-8
    let list = [
        attach("shot.png", b"\x89PNG one"),
        attach("../shot.png", b"\x89PNG two"),
        attach("my notes.bin", b"\xff\xfe\x00"),
    ];
    d.prompt_attached(&pane, "look", &list, PromptHow::Queue, None)
        .await
        .unwrap();

    let dir = b.dir.path().join("state/uploads").join(sid.to_string());
    let paths = ["shot.png", "shot-2.png", "my notes.bin"].map(|n| dir.join(n));
    for (path, data) in paths
        .iter()
        .zip([&b"\x89PNG one"[..], b"\x89PNG two", b"\xff\xfe\x00"])
    {
        assert_eq!(std::fs::read(path).unwrap(), data, "{}", path.display());
        let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{}", path.display());
    }
    let lines: Vec<String> = paths
        .iter()
        .map(|p| format!("Attached: {}", p.display()))
        .collect();
    let want = format!("look\n\n{}", lines.join("\n"));
    // The user's message in the transcript is the text the agent got, lines included.
    let v = wait_items(&d, sid, "the echo", |v| {
        has_text(v, ItemKind::AssistantMessage, &format!("echo: {want}"))
    })
    .await;
    assert!(
        has_text(&v, ItemKind::UserMessage, &want),
        "{:#?}",
        shape(&v)
    );

    // A blob that is not there fails the prompt: Bad, no turn, nothing left of it on disk.
    wait_for(&d, sid, "idle again", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    let gone = Attachment {
        name: "gone.png".into(),
        blob: [9; 32],
    };
    let err = d
        .prompt_attached(
            &pane,
            "never",
            &[list[0].clone(), gone],
            PromptHow::Queue,
            None,
        )
        .await;
    assert!(
        matches!(&err, Err(CoreError::Bad(m)) if m.contains("gone.png")),
        "{err:?}"
    );
    assert!(!dir.join("shot-3.png").exists());
    assert!(!has_text(&items(&d, sid), ItemKind::UserMessage, "never"));
    d.close_session(sid).await.unwrap();
}

/// The texts of `kind`, in transcript order.
fn texts_of(v: &[Item], kind: ItemKind) -> Vec<String> {
    v.iter().filter(|i| i.kind == kind).map(text_of).collect()
}

/// A `slow` turn is running, a few ticks in.
async fn slow_turn(d: &Daemon, b: &Box_) -> (Sid, PaneRef) {
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    d.prompt(&pane, "slow").await.unwrap();
    wait_for(d, sid, "working", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Working)
    })
    .await;
    // the store holds the streamed text only when the item is done: wait by the clock instead
    tokio::time::sleep(Duration::from_millis(700)).await;
    (sid, pane)
}

/// Esc right after sending (claude 2.1.321's `rewind_conversation`): the turn stops, the text
/// comes back, and nothing of the turn stays in the transcript. The next prompt runs as usual.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_taken_back_leaves_the_transcript_and_returns_its_text() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let (sid, pane) = slow_turn(&d, &b).await;
    assert!(!items(&d, sid).is_empty());
    let text = d.take_back(sid).await.unwrap();
    assert_eq!(text.as_deref().map(str::trim), Some("slow"));
    let v = items(&d, sid);
    assert!(
        v.is_empty(),
        "nothing of the turn is left: {:#?}",
        shape(&v)
    );
    wait_for(&d, sid, "idle after the take-back", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;

    d.prompt(&pane, "again").await.unwrap();
    let v = wait_items(&d, sid, "the next turn", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: again")
    })
    .await;
    assert_eq!(
        texts_of(&v, ItemKind::UserMessage).len(),
        1,
        "{:#?}",
        shape(&v)
    );

    // with nothing running there is nothing to take back: an interrupt that does nothing
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    assert_eq!(d.take_back(sid).await, Ok(None));
    assert!(has_text(
        &items(&d, sid),
        ItemKind::AssistantMessage,
        "echo: again"
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_steer_mid_turn_joins_the_running_turn() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let (sid, pane) = slow_turn(&d, &b).await;
    // the composer's Enter while working: written to the agent at once, folded into this turn
    d.prompt_attached(&pane, "steer", &[], PromptHow::Steer, None)
        .await
        .unwrap();
    let v = wait_items(&d, sid, "the steer's echo", |v| {
        has_text(v, ItemKind::UserMessage, "steer")
    })
    .await;
    assert!(
        !v.iter()
            .any(|i| i.kind == ItemKind::AssistantMessage && text_of(i).contains("tick 50")),
        "the echo came while the turn still ran: {:#?}",
        shape(&v)
    );
    let v = wait_items(&d, sid, "the turn's end", |v| {
        v.iter()
            .any(|i| i.kind == ItemKind::AssistantMessage && text_of(i).contains("echo: steer"))
    })
    .await;
    assert_eq!(texts_of(&v, ItemKind::UserMessage), ["slow", "steer"]);
    let answers = texts_of(&v, ItemKind::AssistantMessage);
    assert_eq!(answers.len(), 1, "one turn answered both: {:#?}", shape(&v));
    assert!(
        answers[0].contains("tick 50"),
        "never interrupted: {}",
        answers[0]
    );
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    d.close_session(sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupt_then_send_mid_turn_stops_the_turn_and_runs_the_prompt() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let (sid, pane) = slow_turn(&d, &b).await;
    d.prompt_attached(&pane, "instead", &[], PromptHow::InterruptThenSend, None)
        .await
        .unwrap();
    let v = wait_items(&d, sid, "the new turn's answer", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: instead")
    })
    .await;
    assert_eq!(texts_of(&v, ItemKind::UserMessage), ["slow", "instead"]);
    let answers = texts_of(&v, ItemKind::AssistantMessage);
    assert_eq!(answers.len(), 2, "{:#?}", shape(&v));
    assert!(
        !answers[0].contains("tick 50"),
        "the slow turn was cut short: {}",
        answers[0]
    );
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    d.close_session(sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_core_prompt_path_still_waits_for_the_turn_to_end() {
    // board, API, worker: `Core::prompt` is a Queue, held until the running turn is over
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let (sid, pane) = slow_turn(&d, &b).await;
    d.prompt(&pane, "second").await.unwrap();
    let v = wait_items(&d, sid, "the second turn", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: second")
    })
    .await;
    assert_eq!(texts_of(&v, ItemKind::UserMessage), ["slow", "second"]);
    let answers = texts_of(&v, ItemKind::AssistantMessage);
    assert_eq!(answers.len(), 2, "its own turn: {:#?}", shape(&v));
    assert!(answers[0].contains("tick 50"), "after the whole first turn");
    assert!(!answers[0].contains("echo: second"), "not folded in");
    wait_for(&d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    d.close_session(sid).await.unwrap();
}

/// A holder that is alive and answers nothing: the close asks it once, stops it with its agent, and only
/// then counts the chat as closed. The conversation goes on in a new chat, in one process.
async fn a_deaf_holder_is_stopped(direct: bool) {
    let b = Box_::new();
    let (d, _stop) = b.start_with(None, |c| c.holder_direct = direct).await;
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    let idle = |s: Option<&SessionInfo>| s.is_some_and(|s| s.status == SessionStatus::Idle);
    wait_for(&d, sid, "idle", idle).await;
    d.prompt(&pane, "hello").await.unwrap();
    wait_for(&d, sid, "at work", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Working)
    })
    .await;
    wait_for(&d, sid, "an answer", idle).await;
    let row = d.store.read(|c| get_session(c, sid)).unwrap().unwrap();
    let talk = row.agent_sid.unwrap();
    let holder = format!("[f]emme-holder --sid {sid}");
    let pgrep = || {
        let out = std::process::Command::new("pgrep")
            .args(["-f", &holder])
            .output();
        String::from_utf8(out.unwrap().stdout).unwrap()
    };
    let pid = pgrep().trim().to_owned();
    let stopped = std::process::Command::new("kill")
        .args(["-s", "STOP", &pid])
        .status();
    assert!(stopped.unwrap().success(), "{pid:?}");

    let began = std::time::Instant::now();
    d.close_session(sid).await.unwrap();
    let took = began.elapsed().as_secs();
    assert!((9..18).contains(&took), "asked once: {took} s");
    assert_eq!(pgrep(), "", "its holder is gone");
    assert_eq!(claude_processes(&b), 0);

    let again = CreateSession {
        resume: Some(talk),
        ..headless(&b.home())
    };
    let s = d.create_session(again).await.unwrap();
    wait_for(&d, s.sid, "idle again", idle).await;
    assert_eq!(claude_processes(&b), 1);
    d.close_session(s.sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_with_a_deaf_holder_closes_and_goes_on_in_one_process() {
    a_deaf_holder_is_stopped(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a systemd user manager; run with `cargo test -p femmed --test headless -- --ignored`"]
async fn a_deaf_holders_own_unit_is_stopped() {
    a_deaf_holder_is_stopped(false).await;
}

/// Signals the holder of `sid`.
fn signal_holder(sid: Sid, signal: &str) {
    let holder = format!("[f]emme-holder --sid {sid}");
    let sent = std::process::Command::new("pkill")
        .args([&format!("-{signal}"), "-f", &holder])
        .status();
    assert!(sent.unwrap().success(), "{signal} {sid}");
}

/// A daemon starts while one chat's holder is silent in the middle of a turn: the start goes on, the
/// other chat works at once, and the silent one is not stopped. When it answers, its turn is whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_holder_neither_holds_up_the_start_nor_loses_its_turn() {
    let b = Box_::new();
    let (d, stop) = b.start(None).await;
    let port = port_of(&d);
    let other = d.create_session(headless(&b.home())).await.unwrap();
    let idle = |s: Option<&SessionInfo>| s.is_some_and(|s| s.status == SessionStatus::Idle);
    wait_for(&d, other.sid, "idle", idle).await;
    let (sid, pane) = slow_turn(&d, &b).await;
    signal_holder(sid, "STOP");
    drop(stop);
    drop(d);

    let (d, _stop) = b.start(Some(port)).await;
    let began = Instant::now();
    d.reconcile().await;
    let took = began.elapsed().as_secs();
    assert!((4..15).contains(&took), "waited a little: {took} s");
    d.prompt(&pane_of(&other), "hello").await.unwrap();
    wait_items(&d, other.sid, "the other chat's answer", |v| {
        has_text(v, ItemKind::AssistantMessage, "echo: hello")
    })
    .await;
    let row = || d.store.read(|c| get_session(c, sid)).unwrap().unwrap();
    assert_eq!(row().status, SessionStatus::Working, "as it was");
    let refused = d.prompt(&pane, "too early").await.unwrap_err();
    assert!(
        format!("{refused:?}").contains("not back yet"),
        "{refused:?}"
    );

    signal_holder(sid, "CONT");
    let v = wait_items(&d, sid, "the end of the turn", |v| {
        v.iter().any(|i| i.kind == ItemKind::TurnEnd)
    })
    .await;
    assert_eq!(texts_of(&v, ItemKind::UserMessage), ["slow"]);
    let answers = texts_of(&v, ItemKind::AssistantMessage);
    assert_eq!(answers.len(), 1, "{:#?}", shape(&v));
    let whole: Vec<String> = (1..=50).map(|i| format!("tick {i}")).collect();
    assert_eq!(answers[0].trim().lines().collect::<Vec<_>>(), whole);
    wait_for(&d, sid, "idle", idle).await;
    assert_eq!(claude_processes(&b), 2, "neither was started again");
    d.close_session(sid).await.unwrap();
    d.close_session(other.sid).await.unwrap();
}
