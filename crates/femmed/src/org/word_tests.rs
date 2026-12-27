//! Go and Stay in the user's own words, for an app that shows no card.

use femme_proto::state::{Item, ItemKind, ItemStatus};
use femme_proto::{Id, OpId};
use serde_json::{json, Value};

use super::filing::STAYS;
use super::switch_tests::Pair;
use super::word::{answer, reads};

const WHY: &str = "the lease is theirs";

/// Opus has the user's message; Astra's chat is the one of the desk.
async fn pair() -> Pair {
    let p = Pair::new();
    p.turn_to("opus").await;
    p.say("the lease of the flat").await;
    p.opus.nth(1).await;
    p.d.org.change(|st| {
        for who in &mut st.people {
            for s in &mut who.seats {
                if s.sid == Some(p.astra.sid) {
                    s.sid = None;
                }
            }
            if who.id == "desk" {
                who.seats[0].sid = Some(p.astra.sid);
            }
        }
    });
    p
}

/// Opus offers to move the user to the desk and ends its turn.
async fn offered(p: &Pair) {
    let from = p.opus.sid.to_string();
    p.does("move", json!({ "from": from, "to": "desk", "why": WHY }))
        .await;
    p.opus
        .answers("This is the desk's. Move there: go or stay?");
}

async fn says(p: &Pair, text: &str) -> Option<Result<(), String>> {
    let done = answer(&p.d, p.opus.sid, text, op(7)).await;
    done.map(|r| r.map_err(|e| e.to_string()))
}

fn op(n: u128) -> OpId {
    Id(n)
}

fn offers(p: &Pair) -> usize {
    p.d.org.read(|st| st.offers.len())
}

fn items(p: &Pair) -> Vec<(Item, Value)> {
    let page = |c: &rusqlite::Connection| femme_store::items::page_items(c, p.opus.sid, None, 50);
    let all = p.d.store.read(page).unwrap().into_iter();
    all.map(|i| {
        let body = serde_json::from_str(i.body.as_deref().unwrap_or("{}")).unwrap();
        (i, body)
    })
    .collect()
}

/// The user's message sent under [`op`] 7.
fn sent(p: &Pair) -> Option<Item> {
    let mine = |b: &Value| b["op"] == json!(op(7).to_string());
    items(p).into_iter().find(|(_, b)| mine(b)).map(|(i, _)| i)
}

#[test]
fn only_the_one_word_is_an_answer() {
    for go in ["go", "Go", "GO!", " go. ", "git", "Git", "GİT", "git!"] {
        assert_eq!(reads(go), Some(true), "{go}");
    }
    for stay in ["stay", "Stay.", "STAY", "kal", "Kal!", "KAL\n"] {
        assert_eq!(reads(stay), Some(false), "{stay}");
    }
    for other in [
        "",
        ".",
        "go on",
        "go?",
        "don't go",
        "going",
        "stay here",
        "ok",
        "/go",
        "yes",
    ] {
        assert_eq!(reads(other), None, "{other}");
    }
}

#[tokio::test]
async fn go_takes_the_message_there_as_the_button_does() {
    let p = pair().await;
    offered(&p).await;
    assert_eq!(says(&p, "Go").await, Some(Ok(())));
    assert_eq!(offers(&p), 0);
    let got = p.astra.nth(1).await;
    assert!(got.text.starts_with("the lease of the flat"), "{got:?}");
    assert_eq!(p.opus.got().len(), 1, "its agent does not read the word");

    // the app that sent it finds its message, and the chat says where the other one went
    let row = sent(&p).unwrap();
    assert_eq!((row.status, &*row.preview), (ItemStatus::Completed, "Go"));
    let notes: Vec<Item> = items(&p).into_iter().map(|(i, _)| i).collect();
    let note = notes
        .iter()
        .find(|i| i.kind == ItemKind::Event && i.preview.starts_with("moved"));
    let desk = p.d.org.read(|st| st.person("desk").unwrap().title.clone());
    assert!(note.unwrap().preview.contains(&desk), "{note:?}");
}

#[tokio::test]
async fn stay_tells_the_agent_to_go_on() {
    let p = pair().await;
    offered(&p).await;
    assert_eq!(says(&p, "kal").await, Some(Ok(())));
    assert_eq!(offers(&p), 0);
    assert!(p.opus.nth(2).await.text.starts_with(STAYS));
    assert!(p.astra.got().is_empty());
    assert_eq!(sent(&p).unwrap().status, ItemStatus::Completed);
}

#[tokio::test]
async fn without_an_offer_the_word_is_a_message() {
    let p = pair().await;
    p.opus.answers("Shall I deploy it?");
    assert_eq!(says(&p, "go").await, None);
    offered(&p).await;
    assert_eq!(says(&p, "go on with it").await, None);
    assert_eq!((offers(&p), sent(&p)), (1, None));
}

/// The daemon's own offer comes while the agent works on: nobody told the user of it, and the word
/// may answer what the agent asks at the end.
#[tokio::test]
async fn an_offer_the_agent_did_not_tell_of_is_not_answered_by_a_word() {
    let p = pair().await;
    offered(&p).await;
    p.d.org.change(|st| st.offers[0].asked = false);
    assert_eq!(says(&p, "go").await, None);
    assert_eq!(offers(&p), 1);
}

#[tokio::test]
async fn only_the_next_message_answers() {
    let p = pair().await;
    offered(&p).await;
    // another chat's is none of the user's
    let sid = p.opus.sid;
    let peer = "[from FEMME chat peer01; answer with: femmed send peer01 \"<text>\"]\nnews";
    super::rounds::send(&p.d, sid, peer, &[], None, None)
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    assert!(super::word::open(&p.d, sid).is_some());
    super::rounds::send(&p.d, sid, "why?", &[], None, None)
        .await
        .unwrap();
    p.opus.answers("Because it is. And shall I pay it?");
    assert_eq!(says(&p, "go").await, None, "it answers the last question");
}

#[tokio::test]
async fn another_chats_message_does_not_use_up_the_users_next_one() {
    let p = pair().await;
    offered(&p).await;
    let peer = "[from FEMME chat peer01; answer with: femmed send peer01 \"<text>\"]\nnews";
    let sent = super::rounds::send(&p.d, p.opus.sid, peer, &[], None, None);
    sent.await.unwrap();
    p.opus.answers("Noted.");
    assert_eq!(says(&p, "go").await, Some(Ok(())));
    assert!(p
        .astra
        .nth(1)
        .await
        .text
        .starts_with("the lease of the flat"));
}

#[tokio::test]
async fn after_the_card_was_answered_the_word_is_a_message() {
    for go in [true, false] {
        let p = pair().await;
        offered(&p).await;
        let id = p.d.org.read(|st| st.offers[0].id.clone());
        p.does("offer", json!({ "id": id, "go": go })).await;
        let there = p.astra.got().len();
        assert_eq!(says(&p, "go").await, None, "{go}");
        assert_eq!((p.astra.got().len(), sent(&p)), (there, None), "{go}");
    }
}

/// The agent still writes its last line when the user answers.
#[tokio::test]
async fn the_word_does_not_wait_for_the_turn_to_end() {
    for (word, there) in [("go", 1), ("stay", 0)] {
        let p = pair().await;
        let from = p.opus.sid.to_string();
        p.does("move", json!({ "from": from, "to": "desk", "why": WHY }))
            .await;
        let status = p.d.session(p.opus.sid).unwrap().status;
        assert_eq!(status, femme_proto::state::SessionStatus::Working);
        assert_eq!(says(&p, word).await, Some(Ok(())));
        assert_eq!((offers(&p), p.astra.got().len()), (0, there), "{word}");
        assert!(p.opus.got().iter().all(|g| g.text != word), "{word}");
    }
}

#[tokio::test]
async fn a_go_that_fails_says_why_and_leaves_no_message() {
    let p = pair().await;
    offered(&p).await;
    p.d.org.change(|st| st.offers[0].to = "nobody".into());
    let why = says(&p, "go").await.unwrap().unwrap_err();
    assert!(!why.is_empty());
    assert_eq!(sent(&p), None, "the app keeps it as not sent");
}
