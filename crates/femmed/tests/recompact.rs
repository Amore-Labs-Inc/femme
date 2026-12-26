//! A chat always comes back from Haiku, whatever comes in between: a message, `--now`, a daemon
//! restart, at every step of a compaction. Over the fake Claude, which writes down what ran on
//! which model (`claude.ran`).

mod common;

use std::time::Duration;

use common::{headless, pane_of, port_of, wait_for, Box_};
use femme_proto::rpc::PromptHow;
use femme_proto::state::SessionStatus;
use femme_proto::Sid;
use femmed::core::{Core, PaneRef};
use femmed::daemon::Daemon;

const OWN: &str = "claude-opus-5-6";
const RESUME: &str = "Continue from where you left off.";
/// The commands of the steps, in order; a step is caught while its command runs.
const STEPS: [&str; 3] = ["/effort xhigh", "/compact", "/effort high"];

/// Every prompt that ran: `<model> <its first line>`, `haiku` for any name of it.
fn ran(b: &Box_) -> Vec<String> {
    let text = std::fs::read_to_string(b.home().join("claude.ran")).unwrap_or_default();
    text.lines()
        .map(|l| {
            let (model, prompt) = l.split_once('\t').unwrap();
            let model = if model.contains("haiku") {
                "haiku"
            } else {
                model
            };
            format!("{} {prompt}", if model == OWN { "own" } else { model })
        })
        .collect()
}

async fn until_ran(b: &Box_, line: &str) {
    for _ in 0..300 {
        if ran(b).iter().any(|l| l == line) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never ran {line:?}: {:#?}", ran(b));
}

async fn idle(d: &Daemon, sid: Sid) {
    wait_for(d, sid, "idle", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Idle)
    })
    .await;
}

/// A chat on Opus whose commands take `secs`, with no effort of its own: Claude's settings say high.
async fn chat(b: &Box_, d: &Daemon, secs: &str) -> (Sid, PaneRef) {
    std::fs::write(b.home().join("claude.slash-secs"), secs).unwrap();
    let mut req = headless(&b.home());
    req.model = Some(OWN.into());
    std::fs::create_dir_all(b.home().join(".claude")).unwrap();
    let settings = b.home().join(".claude/settings.json");
    std::fs::write(settings, r#"{"effortLevel":"high"}"#).unwrap();
    let s = d.create_session(req).await.unwrap();
    idle(d, s.sid).await;
    (s.sid, pane_of(&s))
}

/// The row and the next message are on the chat's own model.
async fn is_back(b: &Box_, d: &Daemon, sid: Sid, pane: &PaneRef) {
    d.prompt(pane, "after").await.unwrap();
    until_ran(b, "own after").await;
    idle(d, sid).await;
    let row = d
        .store
        .read(|c| femme_store::sessions::get_session(c, sid))
        .unwrap()
        .unwrap();
    assert_eq!(row.model.as_deref(), Some(OWN));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_compaction_goes_to_haiku_and_back_and_the_turn_goes_on() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let (sid, pane) = chat(&b, &d, "0.1").await;
    d.prompt(&pane, "refuse").await.unwrap();
    until_ran(&b, &format!("own {RESUME}")).await;
    is_back(&b, &d, sid, &pane).await;
    assert_eq!(
        ran(&b)[..5],
        [
            "own refuse".to_owned(),
            "haiku /effort xhigh".into(),
            "haiku /compact".into(),
            "own /effort high".into(),
            format!("own {RESUME}"),
        ]
    );
}

/// The stop a compaction makes ends the turn only: a background agent of the chat works through
/// all the steps (2026-12-13: four agents ended this way, their work lost).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compaction_on_haiku_leaves_a_background_agent_running() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let (sid, pane) = chat(&b, &d, "0.1").await;
    let agents = |d: &Daemon| {
        let row = d
            .store
            .read(|c| femme_store::sessions::get_session(c, sid))
            .unwrap()
            .unwrap();
        row.bg_tasks
            .iter()
            .filter(|t| t.task_type == "local_agent")
            .count()
    };
    d.prompt(&pane, "bgagent").await.unwrap();
    until_ran(&b, "own bgagent").await;
    idle(&d, sid).await;
    assert_eq!(agents(&d), 1);
    d.prompt(&pane, "refuse").await.unwrap();
    until_ran(&b, &format!("own {RESUME}")).await;
    is_back(&b, &d, sid, &pane).await;
    assert_eq!(
        ran(&b)[..6],
        [
            "own bgagent".to_owned(),
            "own refuse".into(),
            "haiku /effort xhigh".into(),
            "haiku /compact".into(),
            "own /effort high".into(),
            format!("own {RESUME}"),
        ]
    );
    assert_eq!(agents(&d), 1, "{:#?}", ran(&b));
}

/// The message is in Claude's own queue when the compaction is refused, as `--now` puts it there:
/// it ran on Haiku, and the chat stayed there (2026-12-25).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_already_in_the_agents_queue_runs_first_and_not_on_haiku() {
    for how in [PromptHow::Steer, PromptHow::InterruptThenSend] {
        let b = Box_::new();
        let (d, _stop) = b.start(None).await;
        let (sid, pane) = chat(&b, &d, "0.1").await;
        d.prompt(&pane, "refuse").await.unwrap();
        until_ran(&b, "own refuse").await;
        // Steer: taken while the turn still runs. The other one goes out with the refusal.
        let wait = if how == PromptHow::Steer { 200 } else { 980 };
        tokio::time::sleep(Duration::from_millis(wait)).await;
        d.prompt_attached(&pane, "meanwhile", &[], how, None)
            .await
            .unwrap();
        until_ran(&b, "own meanwhile").await;
        idle(&d, sid).await;
        is_back(&b, &d, sid, &pane).await;
        let ran = ran(&b);
        assert!(!ran.contains(&"haiku meanwhile".to_owned()), "{ran:#?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_at_any_step_waits_for_the_chats_own_model() {
    let one = |step: usize, how: PromptHow| async move {
        let b = Box_::new();
        let (d, _stop) = b.start(None).await;
        let (sid, pane) = chat(&b, &d, "0.6").await;
        d.prompt(&pane, "refuse").await.unwrap();
        let on = if step == 2 { "own" } else { "haiku" };
        until_ran(&b, &format!("{on} {}", STEPS[step])).await;
        d.prompt_attached(&pane, "meanwhile", &[], how, None)
            .await
            .unwrap();
        until_ran(&b, "own meanwhile").await;
        idle(&d, sid).await;
        is_back(&b, &d, sid, &pane).await;
        // `--now` says what to do instead: the stopped turn is not taken up again
        let resumed = ran(&b).contains(&format!("own {RESUME}"));
        assert_eq!(
            resumed,
            how == PromptHow::Queue,
            "step {step}: {:#?}",
            ran(&b)
        );
    };
    tokio::join!(
        one(0, PromptHow::Queue),
        one(1, PromptHow::Queue),
        one(2, PromptHow::Queue),
        one(0, PromptHow::InterruptThenSend),
        one(1, PromptHow::InterruptThenSend),
        one(2, PromptHow::InterruptThenSend),
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_at_any_step_still_leads_back() {
    let one = |step: usize| async move {
        let b = Box_::new();
        let (d, _stop) = b.start(None).await;
        let (sid, pane) = chat(&b, &d, "0.6").await;
        d.prompt(&pane, "refuse").await.unwrap();
        let on = if step == 2 { "own" } else { "haiku" };
        until_ran(&b, &format!("{on} {}", STEPS[step])).await;
        d.interrupt(sid).await.unwrap();
        until_ran(&b, "own /effort high").await;
        idle(&d, sid).await;
        is_back(&b, &d, sid, &pane).await;
        assert!(
            !ran(&b).contains(&format!("own {RESUME}")),
            "{:#?}",
            ran(&b)
        );
    };
    tokio::join!(one(0), one(1), one(2));
}

/// The daemon goes away while a step's command runs, and comes back before (`quick`) or after it
/// ended. A message sent before the restart waits for the chat's own model too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_daemon_restart_at_any_step_goes_on_with_the_way_back() {
    let one = |step: usize, quick: bool| async move {
        let b = Box_::new();
        let (d, stop) = b.start(None).await;
        let port = port_of(&d);
        let (sid, pane) = chat(&b, &d, "1.5").await;
        d.prompt(&pane, "refuse").await.unwrap();
        let on = if step == 2 { "own" } else { "haiku" };
        until_ran(&b, &format!("{on} {}", STEPS[step])).await;
        d.prompt(&pane, "meanwhile").await.unwrap();
        drop(stop);
        drop(d);
        if !quick {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        let (d, _stop) = b.start(Some(port)).await;
        d.reconcile().await;
        until_ran(&b, "own meanwhile").await;
        idle(&d, sid).await;
        is_back(&b, &d, sid, &pane).await;
        let ran = ran(&b);
        assert!(ran.contains(&format!("own {RESUME}")), "{ran:#?}");
        assert!(!ran.contains(&"haiku meanwhile".to_owned()), "{ran:#?}");
    };
    tokio::join!(
        one(0, true),
        one(1, true),
        one(2, true),
        one(0, false),
        one(1, false),
        one(2, false),
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_model_picked_during_the_steps_is_the_one_it_goes_back_to() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let (sid, pane) = chat(&b, &d, "0.6").await;
    d.prompt(&pane, "refuse").await.unwrap();
    until_ran(&b, "haiku /effort xhigh").await;
    d.prompt(&pane, "/model claude-fable-5-2").await.unwrap();
    until_ran(&b, &format!("claude-fable-5-2 {RESUME}")).await;
    idle(&d, sid).await;
    assert!(ran(&b).contains(&"haiku /compact".to_owned()));
    let row = d
        .store
        .read(|c| femme_store::sessions::get_session(c, sid))
        .unwrap()
        .unwrap();
    assert_eq!(row.model.as_deref(), Some("claude-fable-5-2"));
}

/// Wherever Haiku came from: not asked for, it is put right when the turn ends, also when the
/// daemon that finds it is a new one. Asked for, it stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_found_on_haiku_unasked_is_brought_back_and_an_asked_one_stays() {
    let b = Box_::new();
    let (d, stop) = b.start(None).await;
    let port = port_of(&d);
    let (sid, pane) = chat(&b, &d, "0.1").await;
    d.prompt(&pane, "stray").await.unwrap();
    until_ran(&b, "own /effort high").await;
    idle(&d, sid).await;
    is_back(&b, &d, sid, &pane).await;

    std::fs::remove_file(b.home().join("claude.ran")).unwrap();
    d.prompt(&pane, "stray").await.unwrap();
    until_ran(&b, "own stray").await;
    drop(stop);
    drop(d);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (d, _stop) = b.start(Some(port)).await;
    d.reconcile().await;
    until_ran(&b, "own /effort high").await;
    idle(&d, sid).await;
    is_back(&b, &d, sid, &pane).await;

    d.prompt(&pane, "/model haiku").await.unwrap();
    d.prompt(&pane, "asked").await.unwrap();
    until_ran(&b, "haiku asked").await;
    idle(&d, sid).await;
    d.prompt(&pane, "still").await.unwrap();
    until_ran(&b, "haiku still").await;
    idle(&d, sid).await;

    // A client that sends the bare name, right after another pick: it goes out by its id, so the
    // transcript never shows it as a compaction's.
    for (name, says) in [("opus", "in opus"), ("haiku", "in haiku")] {
        d.set_model(sid, OWN).await.unwrap();
        d.set_model(sid, name).await.unwrap();
        d.prompt(&pane, says).await.unwrap();
        let mut raw = String::new();
        for _ in 0..300 {
            raw = std::fs::read_to_string(b.home().join("claude.ran")).unwrap();
            if raw.contains(says) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let line = raw.lines().find(|l| l.ends_with(says));
        let id = format!("claude-{name}-");
        assert!(line.is_some_and(|l| l.starts_with(&id)), "{name}: {raw}");
        idle(&d, sid).await;
    }
}

/// The process dies while a step's command runs: the next one starts on the chat's own model, and
/// gets the message but none of the steps' commands.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_that_dies_at_any_step_comes_back_on_the_chats_own_model() {
    let one = |step: usize| async move {
        let b = Box_::new();
        let (d, _stop) = b.start(None).await;
        let (sid, pane) = chat(&b, &d, "1.5").await;
        d.prompt(&pane, "refuse").await.unwrap();
        let on = if step == 2 { "own" } else { "haiku" };
        until_ran(&b, &format!("{on} {}", STEPS[step])).await;
        d.prompt(&pane, "meanwhile").await.unwrap();
        let killed = std::process::Command::new("kill")
            .args(["-9", b.claude_pid().trim()])
            .status();
        assert!(killed.unwrap().success());
        until_ran(&b, "own meanwhile").await;
        idle(&d, sid).await;
        is_back(&b, &d, sid, &pane).await;
        let ran = ran(&b);
        let died = ran.iter().rposition(|l| l.contains(STEPS[step])).unwrap();
        assert!(
            !ran[died + 1..]
                .iter()
                .any(|l| l.contains("/effort") || l.starts_with("haiku")),
            "step {step}: {ran:#?}"
        );
    };
    tokio::join!(one(0), one(1), one(2));
}

/// A background task's end starts a turn by itself between two steps: it does not work on Haiku.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_nobody_asked_for_does_not_work_on_haiku() {
    let b = Box_::new();
    let (d, _stop) = b.start(None).await;
    let (sid, pane) = chat(&b, &d, "0.1").await;
    std::fs::write(b.home().join("claude.notify"), "").unwrap();
    d.prompt(&pane, "/compact").await.unwrap();
    until_ran(&b, "haiku unprompted").await;
    let t0 = std::time::Instant::now();
    until_ran(&b, &format!("own {RESUME}")).await;
    assert!(
        t0.elapsed() < Duration::from_secs(6),
        "it ran to its end (10 s): {:?}, {:#?}",
        t0.elapsed(),
        ran(&b)
    );
    is_back(&b, &d, sid, &pane).await;
}

/// A chat an older daemon left on Haiku, with its row (as in 2026-12-25): put right by the new one,
/// with a line that says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_left_on_haiku_by_an_older_daemon_is_put_right() {
    let b = Box_::new();
    let (d, stop) = b.start(None).await;
    let port = port_of(&d);
    let (sid, pane) = chat(&b, &d, "0.1").await;
    d.prompt(&pane, "stranded").await.unwrap();
    until_ran(&b, "own stranded").await;
    idle(&d, sid).await;
    drop(stop);
    drop(d);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let db = b.config(String::new()).state_dir.join("femme.db");
    let sql = "update sessions set model = 'claude-haiku-5-5', effort = 'xhigh'";
    let done = std::process::Command::new("python3")
        .args(["-I", "-c", "import sqlite3,sys\nc=sqlite3.connect(sys.argv[1])\nc.execute(sys.argv[2])\nc.commit()"])
        .args([db.as_os_str(), sql.as_ref()])
        .status();
    assert!(done.unwrap().success());
    let (d, _stop) = b.start(Some(port)).await;
    d.reconcile().await;
    until_ran(&b, "own /effort high").await;
    idle(&d, sid).await;
    is_back(&b, &d, sid, &pane).await;
    let said = d
        .store
        .read(|c| femme_store::items::page_items(c, sid, None, 200))
        .unwrap();
    assert!(format!("{said:?}").contains("left on Haiku"), "{said:#?}");
}
