//! A Claude chat stopped at a usage limit goes on by itself (`headless/limit_wait.rs`): the fake
//! `claude -p` stops every turn at the limit while `$HOME/claude.limit` exists, and the test plays
//! cswap by handing the daemon its `list --json`.

mod common;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::{headless, pane_of, port_of, wait_for, Box_};
use femme_proto::state::{Item, ItemKind, ItemStatus, SessionStatus};
use femme_proto::Sid;
use femmed::core::{Core, PaneRef};
use femmed::daemon::Daemon;
use serde_json::{json, Value};

const CONTINUE: &str = "Continue from where you left off.";

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn body(i: &Item) -> Value {
    i.body
        .as_deref()
        .and_then(|b| serde_json::from_str(b).ok())
        .unwrap_or(Value::Null)
}

/// The session's transcript, oldest first.
fn items(d: &Daemon, sid: Sid) -> Vec<Item> {
    let mut v = d
        .store
        .read(|c| femme_store::items::page_items(c, sid, None, 10_000))
        .unwrap();
    v.reverse();
    v
}

/// The wait rows of a transcript: each one's status and state.
fn waits(v: &[Item]) -> Vec<(ItemStatus, String)> {
    v.iter()
        .filter(|i| i.kind == ItemKind::Event)
        .filter_map(|i| {
            let state = body(i)["limit_wait"]["state"].as_str()?.to_owned();
            Some((i.status, state))
        })
        .collect()
}

/// How many times the chat was told to go on.
fn continues(v: &[Item]) -> usize {
    v.iter()
        .filter(|i| i.kind == ItemKind::UserMessage && body(i)["text"] == CONTINUE)
        .count()
}

fn says(v: &[Item], text: &str) -> bool {
    v.iter()
        .any(|i| i.kind == ItemKind::AssistantMessage && body(i)["text"] == text)
}

async fn wait_items(d: &Daemon, sid: Sid, what: &str, ok: impl Fn(&[Item]) -> bool) -> Vec<Item> {
    let t0 = std::time::Instant::now();
    loop {
        let v = items(d, sid);
        if ok(&v) {
            return v;
        }
        let shape: Vec<_> = v.iter().map(|i| (i.kind, i.status, body(i))).collect();
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "timeout waiting for {what}; transcript: {shape:#?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// cswap's list with `active` the active account, its windows at `pct` and its reading taken
/// `age` seconds ago (negative: ahead of this machine's clock, so surely after a stop).
fn cswap(active: u64, pct: f64, age: i64) -> Value {
    let fetched = chrono::DateTime::from_timestamp(now() - age, 0)
        .unwrap()
        .to_rfc3339();
    let account = |n: u64| {
        json!({"number": n, "active": n == active, "usageStatus": "ok", "usageFetchedAt": fetched,
            "usage": {"fiveHour": {"pct": pct}, "sevenDay": {"pct": 20.0}, "scoped": []}})
    };
    json!({"activeAccountNumber": active, "accounts": [account(1), account(2)]})
}

fn limit_file(b: &Box_) -> std::path::PathBuf {
    b.home().join("claude.limit")
}

/// A new idle chat on a box whose account 1 is active and full.
async fn chat(d: &Daemon, b: &Box_) -> (Sid, PaneRef) {
    d.claude_accounts(&cswap(1, 100.0, 5));
    let s = d.create_session(headless(&b.home())).await.unwrap();
    let (sid, pane) = (s.sid, pane_of(&s));
    wait_for(d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    (sid, pane)
}

/// Sends `text` into the limit (the reset `reset_in` seconds away) and waits for the wait's row.
async fn stop(d: &Daemon, b: &Box_, sid: Sid, pane: &PaneRef, text: &str, reset_in: i64) {
    std::fs::write(limit_file(b), (now() + reset_in).to_string()).unwrap();
    d.prompt(pane, text).await.unwrap();
    let v = wait_items(d, sid, "the wait's row", |v| {
        waits(v).last() == Some(&(ItemStatus::InProgress, "waiting".into()))
    })
    .await;
    assert!(
        v.iter().any(|i| i.kind == ItemKind::AssistantMessage
            && body(i)["text"]
                .as_str()
                .is_some_and(|t| t.starts_with("You've hit your 5-hour limit"))),
        "Claude's own line is above the row"
    );
    wait_for(d, sid, "idle at the limit", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
}

/// Nothing is sent for a while.
async fn stays_quiet(d: &Daemon, sid: Sid, sent: usize) {
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(continues(&items(d, sid)), sent, "nothing more was sent");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_stopped_at_a_limit_goes_on_when_another_account_has_room() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let (sid, pane) = chat(&d, &b).await;
    stop(&d, &b, sid, &pane, "sort the photos", 7200).await;
    let v = items(&d, sid);
    assert_eq!(waits(&v).len(), 1, "one row");
    let row = v.iter().find(|i| !body(i)["limit_wait"].is_null()).unwrap();
    let w = &body(row)["limit_wait"];
    assert_eq!(
        (&w["window"], &w["account"]),
        (&json!("five_hour"), &json!(1))
    );
    assert!(
        body(row)["text"].as_str().unwrap().starts_with(
            "waiting for usage: goes on by itself when an account has room, at the latest "
        ),
        "{row:?}"
    );
    // the box moved to account 2, whose (older) reading shows room
    std::fs::remove_file(limit_file(&b)).unwrap();
    d.claude_accounts(&cswap(2, 4.0, 600));
    let v = wait_items(&d, sid, "the chat going on", |v| {
        says(v, &format!("echo: {CONTINUE}"))
    })
    .await;
    assert_eq!(continues(&v), 1);
    assert_eq!(waits(&v), [(ItemStatus::Completed, "went_on".to_owned())]);
    d.close_session(sid).await.unwrap();
}

/// The account the chat stopped on frees it only in a reading newer than the stop that shows
/// room; without one the chat goes on a margin after the limit's reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_account_waits_for_a_new_reading_or_the_reset() {
    let b = Box_::new();
    let (d, _stop) = b
        .start_with(None, |c| c.limit_margin = Duration::from_secs(1))
        .await;
    let (sid, pane) = chat(&d, &b).await;
    stop(&d, &b, sid, &pane, "sort the photos", 4).await;
    let stopped = std::time::Instant::now();
    std::fs::remove_file(limit_file(&b)).unwrap();
    // read before the stop: the 60 % is not news; read after it: still full
    d.claude_accounts(&cswap(1, 60.0, 30));
    d.claude_accounts(&cswap(1, 100.0, -30));
    stays_quiet(&d, sid, 0).await;
    let v = wait_items(&d, sid, "the chat going on after the reset", |v| {
        says(v, &format!("echo: {CONTINUE}"))
    })
    .await;
    assert!(
        stopped.elapsed() >= Duration::from_secs(3),
        "not before the reset"
    );
    assert_eq!(waits(&v), [(ItemStatus::Completed, "went_on".to_owned())]);

    // and a new reading with room, long before a reset two hours away
    stop(&d, &b, sid, &pane, "rename them", 7200).await;
    std::fs::remove_file(limit_file(&b)).unwrap();
    d.claude_accounts(&cswap(1, 3.0, -30));
    let v = wait_items(&d, sid, "the chat going on with the new reading", |v| {
        continues(v) == 2
    })
    .await;
    assert_eq!(waits(&v).last().unwrap().1, "went_on");
    d.close_session(sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn three_tries_in_a_row_that_hit_the_limit_again_give_up() {
    let b = Box_::new();
    let (d, _stop) = b
        .start_with(None, |c| c.limit_margin = Duration::ZERO)
        .await;
    let (sid, pane) = chat(&d, &b).await;
    // the limit stays: each try after the reset stops at it again
    stop(&d, &b, sid, &pane, "sort the photos", 1).await;
    let v = wait_items(&d, sid, "giving up", |v| {
        waits(v).last().is_some_and(|w| w.1 == "gave_up")
    })
    .await;
    assert_eq!(continues(&v), 3);
    let states: Vec<String> = waits(&v).into_iter().map(|w| w.1).collect();
    assert_eq!(states, ["went_on", "went_on", "went_on", "gave_up"]);
    let last = v
        .iter()
        .rfind(|i| !body(i)["limit_wait"].is_null())
        .unwrap();
    assert_eq!(body(last)["warning"], true);
    d.claude_accounts(&cswap(2, 4.0, -30));
    stays_quiet(&d, sid, 3).await;

    // the user's next message starts the count over
    d.prompt(&pane, "go on").await.unwrap();
    wait_items(&d, sid, "a wait again", |v| {
        waits(v).last().is_some_and(|w| w.1 == "waiting") || continues(v) > 3
    })
    .await;
    d.close_session(sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_or_an_interrupt_ends_the_wait_and_nothing_is_sent() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let (sid, pane) = chat(&d, &b).await;
    let idle_interrupt = d.interrupt(sid).await;

    // the row's button
    stop(&d, &b, sid, &pane, "sort the photos", 7200).await;
    d.interrupt(sid).await.unwrap();
    let v = items(&d, sid);
    assert_eq!(waits(&v), [(ItemStatus::Completed, "cancelled".to_owned())]);
    assert_eq!(
        v.iter().rev().find_map(|i| body(i)["limit_wait"]
            .as_object()
            .map(|_| body(i)["text"].clone())),
        Some(json!("will not continue by itself"))
    );
    std::fs::remove_file(limit_file(&b)).unwrap();
    d.claude_accounts(&cswap(2, 4.0, -30));
    stays_quiet(&d, sid, 0).await;
    // with no wait an interrupt is what it was
    assert_eq!(
        d.interrupt(sid).await.is_ok(),
        idle_interrupt.is_ok(),
        "an interrupt with no wait"
    );

    // the user's own message
    d.claude_accounts(&cswap(1, 100.0, 5));
    stop(&d, &b, sid, &pane, "rename them", 7200).await;
    std::fs::remove_file(limit_file(&b)).unwrap();
    d.prompt(&pane, "never mind").await.unwrap();
    let v = wait_items(&d, sid, "the user's turn", |v| says(v, "echo: never mind")).await;
    assert_eq!(waits(&v).last().unwrap().1, "cancelled");
    d.claude_accounts(&cswap(1, 4.0, -60));
    stays_quiet(&d, sid, 0).await;
    d.close_session(sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daemon_restarted_during_a_wait_still_sends_the_continue() {
    let b = Box_::new();
    let (d, stopper) = b.start(None).await;
    let port = port_of(&d);
    let (sid, pane) = chat(&d, &b).await;
    stop(&d, &b, sid, &pane, "sort the photos", 7200).await;
    drop(stopper);
    drop(d);
    let (d, _stop) = b.start(Some(port)).await;
    d.reconcile().await;
    wait_for(&d, sid, "idle after the restart", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
    std::fs::remove_file(limit_file(&b)).unwrap();
    d.claude_accounts(&cswap(2, 4.0, 600));
    let v = wait_items(&d, sid, "the chat going on", |v| {
        says(v, &format!("echo: {CONTINUE}"))
    })
    .await;
    assert_eq!(continues(&v), 1);
    assert_eq!(waits(&v), [(ItemStatus::Completed, "went_on".to_owned())]);
    d.close_session(sid).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_setting_off_means_no_row_and_no_message() {
    let b = Box_::new();
    std::fs::create_dir_all(b.home().join(".claude")).unwrap();
    std::fs::write(
        b.home().join(".claude/settings.json"),
        r#"{"autoContinueAtUsageLimit": false}"#,
    )
    .unwrap();
    let (d, _stop) = b
        .start_with(None, |c| c.limit_margin = Duration::ZERO)
        .await;
    let (sid, pane) = chat(&d, &b).await;
    std::fs::write(limit_file(&b), (now() + 1).to_string()).unwrap();
    d.prompt(&pane, "sort the photos").await.unwrap();
    wait_items(&d, sid, "Claude's line", |v| {
        v.iter().any(|i| i.kind == ItemKind::TurnEnd)
    })
    .await;
    std::fs::remove_file(limit_file(&b)).unwrap();
    d.claude_accounts(&cswap(2, 4.0, -30));
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let v = items(&d, sid);
    assert!(waits(&v).is_empty(), "no row");
    assert_eq!(continues(&v), 0);
    d.close_session(sid).await.unwrap();
}
