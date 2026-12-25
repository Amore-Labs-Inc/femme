//! The daemon dies in the middle of things, as at every deploy, and another one starts on what it
//! left.

use super::switch_tests::{until, Pair};
use super::*;

/// What the last talk stands at.
fn last(p: &Pair) -> Value {
    p.talks().last().unwrap().clone()
}

fn texts(l: &super::switch_tests::Lead) -> Vec<String> {
    l.got().into_iter().map(|g| g.text).collect()
}

/// Long enough for a second send to show, were there one.
async fn a_while() {
    tokio::time::sleep(Duration::from_millis(1500)).await;
}

#[tokio::test]
async fn messages_that_never_reached_the_chat_are_sent_after_a_restart_once_and_in_order() {
    let old = Pair::new();
    old.turn_to("opus").await;
    old.opus.is_busy();
    old.say("first").await;
    old.opus.was_asked().await;
    old.say("second").await;
    old.say("third").await;

    let p = old.killed(|_| ());
    started(&p.d);
    until(|| p.opus.got().len() >= 3).await;
    a_while().await;
    assert_eq!(texts(&p.opus), ["first", "second", "third"]);
    p.opus.answers("all three");
    until(|| last(&p)["state"] == "done").await;
    assert!(p.talks().iter().all(|t| t["state"] == "done"));

    // and nothing is left for the restart after that
    let p = p.killed(|_| ());
    started(&p.d);
    a_while().await;
    assert!(p.opus.got().is_empty() && p.astra.got().is_empty());
}

#[tokio::test]
async fn a_message_sent_while_the_old_ones_wait_goes_after_them() {
    let old = Pair::new();
    old.turn_to("opus").await;
    old.opus.is_busy();
    old.say("first").await;
    old.opus.was_asked().await;

    let p = old.killed(|_| ());
    p.opus.is_busy();
    started(&p.d);
    p.opus.was_asked().await;
    p.say("second").await;
    *p.opus.busy.lock().unwrap() = None;
    until(|| p.opus.got().len() >= 2).await;
    assert_eq!(texts(&p.opus), ["first", "second"]);
}

#[tokio::test]
async fn a_message_that_had_arrived_is_not_sent_again() {
    let old = Pair::new();
    old.turn_to("opus").await;
    old.opus.is_busy();
    old.say("first").await;
    old.opus.was_asked().await;
    let owed = std::fs::read(old.dir.path().join("state/org.json")).unwrap();
    let owed: Value = serde_json::from_slice(&owed).unwrap();
    *old.opus.busy.lock().unwrap() = None;
    old.opus.nth(1).await;

    // it died after the chat had it and before that was written down
    let p = old.killed(|v| *v = owed);
    started(&p.d);
    until(|| last(&p)["state"] != "waiting").await;
    a_while().await;
    assert!(p.opus.got().is_empty());
}

#[tokio::test]
async fn a_command_that_may_have_arrived_is_not_sent_again_by_itself() {
    let old = Pair::new();
    old.turn_to("opus").await;
    old.opus.is_busy();
    let talk = old.say("/compact").await["talk"].clone();
    old.opus.was_asked().await;

    // a command leaves nothing in the chat to tell by
    let p = old.killed(|_| ());
    started(&p.d);
    until(|| last(&p)["state"] == "failed").await;
    assert!(last(&p)["why"].as_str().unwrap().contains("may have"));
    assert!(p.opus.got().is_empty());
    p.does("again", json!({ "talk": talk })).await;
    assert_eq!(p.opus.nth(1).await.text, "/compact");
}

#[tokio::test]
async fn what_an_older_daemon_left_hanging_has_its_button() {
    let old = Pair::new();
    old.turn_to("opus").await;
    old.opus.is_busy();
    let talk = old.say("first").await["talk"].clone();
    old.opus.was_asked().await;

    // one that kept no list of what it still had to send
    let p = old.killed(|v| {
        v.as_object_mut().unwrap().remove("owed");
    });
    started(&p.d);
    until(|| last(&p)["state"] == "failed").await;
    assert!(p.opus.got().is_empty(), "not after who knows how long");
    p.does("again", json!({ "talk": talk })).await;
    assert_eq!(p.opus.nth(1).await.text, "first");
}
