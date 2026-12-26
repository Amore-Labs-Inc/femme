//! A lead whose agent ended twice in a row: nothing runs in its chat, and its messages say so.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::solo::{self, GAVE_UP};
use super::switch_tests::{form, until, Pair};

/// Opus alone.
async fn pair() -> Pair {
    let p = Pair::new();
    p.turn_to("opus").await;
    p
}

/// The only message of the user's.
#[track_caller]
fn talk(p: &Pair) -> Value {
    let all = p.talks();
    assert_eq!(all.len(), 1, "{all:#?}");
    all[0].clone()
}

/// It says that it was not delivered, and why; the words are kept.
#[track_caller]
fn is_not_delivered(p: &Pair, text: &str) {
    let t = talk(p);
    let want = (&json!("failed"), &json!(GAVE_UP), &json!(text));
    assert_eq!((&t["state"], &t["why"], &t["text"]), want, "{t}");
    assert_eq!(t["said"], json!([]), "{t}");
}

fn say_again(p: &Pair) {
    let id = talk(p)["id"].as_str().unwrap().to_owned();
    solo::again(&p.d, &id).unwrap();
}

async fn fails(p: &Pair) {
    let t0 = Instant::now();
    until(|| talk(p)["state"] == "failed").await;
    assert!(t0.elapsed() < Duration::from_secs(1), "{:?}", t0.elapsed());
}

/// Long enough for anything that tries again by itself: that is every second.
async fn a_while() {
    tokio::time::sleep(Duration::from_millis(1500)).await;
}

#[tokio::test]
async fn a_message_to_a_lead_that_gave_up_says_so_at_once_and_starts_nothing() {
    let p = pair().await;
    p.opus.gives_up(0);
    p.say("paint it red").await;
    fails(&p).await;
    is_not_delivered(&p, "paint it red");
    a_while().await;
    assert_eq!((p.opus.starts(), p.opus.got().len()), (0, 0));
    is_not_delivered(&p, "paint it red");
}

#[tokio::test]
async fn saying_it_again_starts_the_lead_and_it_gets_the_message_once() {
    let p = pair().await;
    p.opus.gives_up(0);
    p.say("paint it red").await;
    fails(&p).await;
    say_again(&p);
    assert_eq!(p.opus.nth(1).await.text, "paint it red");
    p.opus.answers("red it is");
    let t = talk(&p);
    assert_eq!((&t["state"], &t["why"]), (&json!("done"), &Value::Null));
    assert_eq!(t["said"][0]["text"], "red it is");
    a_while().await;
    assert_eq!((p.opus.starts(), p.opus.got().len()), (1, 1));
}

#[tokio::test]
async fn saying_it_again_while_it_still_cannot_start_tries_once_and_says_so() {
    let p = pair().await;
    p.opus.gives_up(1);
    p.say("paint it red").await;
    fails(&p).await;
    say_again(&p);
    fails(&p).await;
    a_while().await;
    is_not_delivered(&p, "paint it red");
    assert_eq!((p.opus.starts(), p.opus.got().len()), (1, 0));
    // the next press finds it in order again
    say_again(&p);
    p.opus.nth(1).await;
    a_while().await;
    assert_eq!((p.opus.starts(), p.opus.got().len()), (2, 1));
}

#[tokio::test]
async fn a_message_waiting_in_the_chat_when_it_gives_up_was_not_delivered() {
    let p = pair().await;
    p.opus.does_not_read();
    p.say("paint it red").await;
    p.opus.nth(1).await;
    assert_eq!(talk(&p)["state"], "waiting");
    p.opus.gives_up(0);
    is_not_delivered(&p, "paint it red");
    p.opus.reads();
    say_again(&p);
    p.opus.nth(2).await;
    p.opus.answers("red it is");
    assert_eq!(talk(&p)["said"][0]["text"], "red it is");
    assert_eq!(p.opus.starts(), 1);
}

#[tokio::test]
async fn an_older_failure_keeps_its_reason_when_the_chat_gives_up() {
    let p = pair().await;
    p.opus.does_not_read();
    p.say("paint it red").await;
    p.opus.nth(1).await;
    p.opus.refuses("paint it red");
    super::rounds::turn_ended(&p.d, p.opus.sid);
    let before = talk(&p)["why"].clone();
    assert_ne!(before, json!(GAVE_UP));
    p.opus.gives_up(0);
    assert_eq!(talk(&p)["why"], before);
}

#[tokio::test]
async fn a_round_does_not_wait_for_a_side_that_gave_up() {
    let p = Pair::new();
    p.turn_to(solo::FIGHT).await;
    p.opus.gives_up(0);
    let id = p.say("shall we cache?").await["round"].clone();
    p.astra.nth(1).await;
    until(|| p.round(&id)["sides"]["opus"]["state"] == "failed").await;
    p.astra.answers(&form("cache it"));
    until(|| p.round(&id)["stage"] == "open").await;
    let side = p.round(&id)["sides"]["opus"].to_string();
    assert!(side.contains(GAVE_UP), "{side}");
    assert_eq!(p.opus.starts(), 0);
}
