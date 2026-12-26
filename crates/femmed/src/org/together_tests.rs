//! Several messages read in one go and answered in one: what each of them says became of it.

use serde_json::{json, Value};

use super::solo;
use super::switch_tests::{form, once_in_order, until, Pair, WHO};
use super::turns::{turns, Asked, TOGETHER};

const WORDLESS: &str = "it ended its turn without a word";
const UNKNOWN: &str = "it read this, and no answer to it is recorded";

/// Opus alone, in a process with a name.
async fn pair() -> Pair {
    let p = Pair::new();
    p.opus.runs_in("one");
    p.astra.runs_in("other");
    p.turn_to("opus").await;
    p
}

/// Says `all` to the lead the switch stands on, which reads each of them at once.
async fn says(p: &Pair, all: &[&str]) {
    for text in all {
        let n = p.opus.got().len();
        p.say(text).await;
        p.opus.nth(n + 1).await;
    }
}

/// The talk `text` as the apps read it.
#[track_caller]
fn talk(p: &Pair, text: &str) -> Value {
    let all = p.talks();
    let mut found = all.iter().filter(|t| t["text"] == text);
    let t = found.next().unwrap_or_else(|| panic!("{text}: {all:#?}"));
    assert!(found.next().is_none(), "{text} twice");
    t.clone()
}

/// `text` was answered under `other`.
#[track_caller]
fn is_with(p: &Pair, text: &str, other: &str) {
    let (t, o) = (talk(p, text), talk(p, other));
    assert_eq!((&t["state"], &t["with"]), (&json!("done"), &o["id"]), "{t}");
    assert_eq!(
        (&t["why"], &t["said"]),
        (&json!(TOGETHER), &json!([])),
        "{t}"
    );
    assert_eq!(o["with"], Value::Null, "{o}");
}

/// `text` has no answer, for this reason.
#[track_caller]
fn is_without(p: &Pair, text: &str, state: &str, why: &str) {
    let t = talk(p, text);
    let why = if why.is_empty() {
        Value::Null
    } else {
        json!(why)
    };
    assert_eq!((&t["state"], &t["why"]), (&json!(state), &why), "{t}");
    assert_eq!((&t["with"], &t["said"]), (&Value::Null, &json!([])), "{t}");
}

#[tokio::test]
async fn messages_read_in_one_go_lead_to_the_one_answer() {
    let p = pair().await;
    says(&p, &["red", "blue", "green"]).await;
    super::rounds::turn_ended(&p.d, p.opus.sid);
    for text in ["red", "blue", "green"] {
        assert_eq!(talk(&p, text)["state"], "working", "{text}");
    }
    p.opus.answers("red, blue and green it is");
    is_with(&p, "red", "green");
    is_with(&p, "blue", "green");
    let last = talk(&p, "green");
    assert_eq!(last["said"][0]["text"], "red, blue and green it is");

    // the next one is a turn of its own
    says(&p, &["thanks"]).await;
    p.opus.answers("gladly");
    is_with(&p, "red", "green");
    assert_eq!(talk(&p, "thanks")["said"][0]["text"], "gladly");
}

#[tokio::test]
async fn a_message_read_after_the_lead_spoke_takes_nothing_from_the_one_before() {
    let p = pair().await;
    says(&p, &["red"]).await;
    p.opus.says("I look into it");
    says(&p, &["blue"]).await;
    p.opus.answers("blue it is");
    let t = talk(&p, "red");
    assert_eq!((&t["state"], &t["with"]), (&json!("done"), &Value::Null));
    assert_eq!(t["said"][0]["text"], "I look into it");
}

#[tokio::test]
async fn what_became_of_the_last_one_became_of_all() {
    for (stop, state, why) in [
        (json!("EndTurn"), "done", WORDLESS),
        (json!("Interrupted"), "stopped", ""),
        (json!({ "Error": "no credit" }), "failed", "no credit"),
    ] {
        let p = pair().await;
        says(&p, &["red", "blue"]).await;
        p.opus.ends(stop);
        is_without(&p, "red", state, why);
        is_without(&p, "blue", state, why);
    }
}

#[tokio::test]
async fn a_message_nobody_answered_before_the_box_went_down_is_not_called_answered() {
    let p = pair().await;
    says(&p, &["red"]).await;
    p.opus.runs_in("two");
    says(&p, &["blue"]).await;
    p.opus.answers("blue it is");
    is_without(&p, "red", "done", UNKNOWN);
    assert_eq!(talk(&p, "blue")["said"][0]["text"], "blue it is");
}

#[tokio::test]
async fn an_answer_another_process_may_have_given_is_not_called_one() {
    let p = pair().await;
    says(&p, &["red", "blue"]).await;
    // gone after it read both; what the next one says is not known to be about them
    p.opus.runs_in("two");
    p.opus.answers("where were we?");
    is_without(&p, "red", "done", UNKNOWN);
}

#[tokio::test]
async fn processes_without_a_name_prove_nothing() {
    let p = Pair::new();
    p.turn_to("opus").await;
    says(&p, &["red", "blue"]).await;
    p.opus.answers("both");
    is_without(&p, "red", "done", UNKNOWN);
}

#[tokio::test]
async fn a_command_is_no_answer_to_the_message_before_it() {
    let p = pair().await;
    says(&p, &["red"]).await;
    let send = super::rounds::send(&p.d, p.opus.sid, "/context", &[], None, None);
    send.await.unwrap();
    p.opus.answers("## Context Usage");
    let all = turns(&p.d, p.opus.sid, 10, 0);
    let kinds: Vec<&Asked> = all.iter().map(|t| &t.kind).collect();
    assert_eq!(kinds, [&Asked::User, &Asked::Command]);
    is_without(&p, "red", "done", UNKNOWN);
}

#[tokio::test]
async fn an_answer_shared_with_a_report_stands_under_the_message_and_only_there() {
    let p = pair().await;
    says(&p, &["red"]).await;
    let report = "[from FEMME chat abc123 \"painter\"] the wall is dry";
    let send = super::rounds::send(&p.d, p.opus.sid, report, &[], None, None);
    send.await.unwrap();
    p.opus.says("The wall is dry,");
    super::rounds::turn_ended(&p.d, p.opus.sid);
    p.opus.answers("and red it is");
    let t = talk(&p, "red");
    assert_eq!((&t["state"], &t["with"]), (&json!("done"), &Value::Null));
    let said: Vec<&str> = t["said"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["text"].as_str().unwrap())
        .collect();
    assert_eq!(said, ["The wall is dry,", "and red it is"]);
    assert_eq!(p.talks().len(), 1, "{:#?}", p.talks());
}

#[tokio::test]
async fn a_round_read_with_a_later_message_takes_the_answer_when_it_is_one() {
    for (answer, state) in [(form("cache it"), "ready"), ("sure".to_owned(), "failed")] {
        let p = pair().await;
        p.turn_to(solo::FIGHT).await;
        let id = p.say("shall we cache?").await["round"].clone();
        p.opus.nth(1).await;
        p.astra.nth(1).await;
        p.turn_to("opus").await;
        says(&p, &["and be quick"]).await;
        super::rounds::turn_ended(&p.d, p.opus.sid);
        let side = || p.round(&id)["sides"]["opus"].clone();
        assert_eq!(side()["state"], "thinking", "{}", side());
        p.opus.answers(&answer);
        until(|| side()["state"] != "thinking").await;
        assert_eq!(side()["state"], state, "{}", side());
        // a blind round shows no lines until both have answered
        p.astra.answers(&form("do not"));
        until(|| p.round(&id)["sides"]["astra"]["state"] == "ready").await;
        until(|| side()["pitch"] != json!([])).await;
        if state == "ready" {
            assert_eq!(side()["pitch"][0], "cache it");
        } else {
            assert!(side().to_string().contains(TOGETHER), "{}", side());
        }
    }
}

#[tokio::test]
async fn the_other_lead_is_told_both_messages_and_the_answer_once() {
    let p = pair().await;
    says(&p, &["paint it red", "or rather blue"]).await;
    p.opus.answers("blue it is");
    p.turn_to("astra").await;
    p.say("what now?").await;
    let before = p.astra.nth(1).await.before.unwrap();
    once_in_order(&before, &["paint it red", "or rather blue", "blue it is"]);
    assert!(!before.contains("still working"), "{before}");
}

#[tokio::test]
async fn a_message_whose_answer_the_user_took_elsewhere_says_so() {
    let p = pair().await;
    says(&p, &["red", "blue"]).await;
    p.opus.answers("both");
    p.d.org.change(|st| {
        let all = st.talks.get_mut(WHO).unwrap();
        all.retain(|t| t.text != "blue");
    });
    let t = talk(&p, "red");
    assert_eq!(
        (&t["with"], &t["why"]),
        (&json!(""), &json!(TOGETHER)),
        "{t}"
    );
}
