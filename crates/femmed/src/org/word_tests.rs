//! Go and Stay in the user's own words, for an app that shows no card.

use femme_proto::state::{Item, ItemKind, ItemStatus};
use femme_proto::{Id, OpId};
use serde_json::{json, Value};

use super::filing::STAYS;
use super::switch_tests::{form, until, Lead, Pair};
use super::word::{answer, reads};

const WHY: &str = "the lease is theirs";

/// Opus has the user's message; the desk has a chat of its own.
async fn pair() -> (Pair, Lead) {
    let p = Pair::new();
    let desk = p.desk();
    p.turn_to("opus").await;
    p.say("the lease of the flat").await;
    p.opus.nth(1).await;
    (p, desk)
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
    let (p, desk) = pair().await;
    offered(&p).await;
    assert_eq!(says(&p, "Go").await, Some(Ok(())));
    assert_eq!(offers(&p), 0);
    let got = desk.nth(1).await;
    assert!(got.text.starts_with("the lease of the flat"), "{got:?}");
    assert_eq!(p.opus.got().len(), 1, "its agent does not read the word");

    // the app that sent it finds its message, and the chat says where the other one went
    let row = sent(&p).unwrap();
    assert_eq!((row.status, &*row.preview), (ItemStatus::Completed, "Go"));
    let notes: Vec<Item> = items(&p).into_iter().map(|(i, _)| i).collect();
    let note = notes
        .iter()
        .find(|i| i.kind == ItemKind::Event && i.preview.starts_with("moved"));
    let title = p.d.org.read(|st| st.person("desk").unwrap().title.clone());
    assert!(note.unwrap().preview.contains(&title), "{note:?}");
}

#[tokio::test]
async fn stay_tells_the_agent_to_go_on() {
    let (p, desk) = pair().await;
    offered(&p).await;
    assert_eq!(says(&p, "kal").await, Some(Ok(())));
    assert_eq!(offers(&p), 0);
    assert!(p.opus.nth(2).await.text.starts_with(STAYS));
    assert!(desk.got().is_empty());
    assert_eq!(sent(&p).unwrap().status, ItemStatus::Completed);
}

/// What a phone draws, held until it changes, and where a Go went.
#[tokio::test]
async fn a_phone_reads_little_and_go_names_the_chat() {
    let (p, desk_chat) = pair().await;
    let read = |query: &'static str| {
        let d = p.d.clone();
        async move {
            let (status, said) = super::call(&d, "GET", query, "").await;
            assert_eq!(status, 200);
            serde_json::from_str::<Value>(&said).unwrap()
        }
    };
    assert_eq!(read("/api/org/small").await["offers"], json!([]));
    let rev = p.d.org.read(|st| st.rev);
    let query: &'static str = format!("/api/org/small?since={rev}&wait=20").leak();
    let held = tokio::spawn(read(query));
    offered(&p).await;
    let got = held.await.unwrap();
    let o = &got["offers"][0];
    let desk = p.d.org.read(|st| st.person("desk").unwrap().title.clone());
    assert_eq!((&o["title"], &o["why"]), (&json!(desk), &json!(WHY)));
    assert_eq!(o["from"], json!(p.opus.sid.to_string()));

    // the managers as the whole org has them, without what only the desktop shows
    let whole = read("/api/org").await;
    let (small, all) = (got["people"].as_array(), whole["people"].as_array());
    let (small, all) = (small.unwrap(), all.unwrap());
    assert_eq!(small.len(), all.len());
    for (s, a) in small.iter().zip(all) {
        assert!(s.get("branches").is_none());
        for name in ["id", "title", "area", "top", "to"] {
            assert_eq!(s[name], a[name], "{name}");
        }
        for (s, a) in s["seats"]
            .as_array()
            .unwrap()
            .iter()
            .zip(a["seats"].as_array().unwrap())
        {
            assert_eq!((&s["key"], &s["sid"]), (&a["key"], &a["sid"]));
        }
    }
    assert!(got.get("rounds").is_none() && got.get("talks").is_none());
    assert_eq!(got["filed"], whole["filed"]);
    let lead = |v: &Value| {
        let all = v["people"].as_array().unwrap().iter();
        let mut seats = all.flat_map(|p| p["seats"].as_array().unwrap().clone());
        seats
            .find(|s| s["sid"] == json!(p.opus.sid.to_string()))
            .unwrap()
    };
    assert_eq!(
        lead(&read("/api/org/small").await)["line"],
        "This is the desk's. Move there: go or stay?"
    );
    assert!(lead(&got)["since"].as_i64().unwrap() > 0);
    // one that waits for the user does so since its question, not since its turn began
    let waits = |s: &mut femme_proto::state::Session| {
        s.status = femme_proto::state::SessionStatus::Blocked;
    };
    p.d.update(p.opus.sid, waits).unwrap();
    let shown = lead(&read("/api/org/small").await);
    let newest = items(&p)[0].0.ts;
    assert_eq!(
        (&shown["state"], &shown["since"]),
        (&json!("waiting"), &json!(newest))
    );

    let went = p.does("offer", json!({ "id": o["id"], "go": true })).await;
    assert_eq!(went["sid"], json!(desk_chat.sid.to_string()));
    let line = &items(&p)[0].0;
    assert_eq!(line.kind, ItemKind::Event);
    assert_eq!(
        line.preview,
        format!("moved to {desk}: your message is in their chat")
    );
    assert_eq!(read("/api/org/small").await["offers"], json!([]));
}

#[tokio::test]
async fn without_an_offer_the_word_is_a_message() {
    let (p, _desk) = pair().await;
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
    let (p, _desk) = pair().await;
    offered(&p).await;
    p.d.org.change(|st| st.offers[0].asked = false);
    assert_eq!(says(&p, "go").await, None);
    assert_eq!(offers(&p), 1);
}

#[tokio::test]
async fn only_the_next_message_answers() {
    let (p, _desk) = pair().await;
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

/// A message of the user's that waits behind the turn of the agent.
fn queued(p: &Pair, text: &str) -> Item {
    let item = Item {
        sid: p.opus.sid,
        item_id: "queued".into(),
        seq: 0,
        rev: 0,
        kind: ItemKind::UserMessage,
        status: ItemStatus::Pending,
        preview: text.into(),
        body: Some(json!({ "text": text }).to_string()),
        blob_hash: None,
        ts: super::at(),
        parent: None,
    };
    // the one before is what the agent works on
    let was = items(p).into_iter().map(|(i, _)| i);
    for mut i in was.filter(|i| i.kind == ItemKind::UserMessage) {
        i.status = ItemStatus::Completed;
        let put = p.d.write_items(|tx, _, _| tx.put_item(&i).map(drop));
        put.unwrap();
    }
    let put = p.d.write_items(|tx, _, _| tx.put_item(&item).map(drop));
    put.unwrap();
    item
}

/// The agent reads it, and works on it.
async fn reads_it(p: &Pair, mut item: Item) {
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let body = json!({ "text": item.preview, "read_at": super::at() });
    (item.status, item.body) = (ItemStatus::Completed, Some(body.to_string()));
    let put = p.d.write_items(|tx, _, _| tx.put_item(&item).map(drop));
    put.unwrap();
    super::word::heard(&p.d, p.opus.sid, &item.preview);
    let works = |s: &mut femme_proto::state::Session| {
        s.status = femme_proto::state::SessionStatus::Working;
    };
    p.d.update(p.opus.sid, works).unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
}

/// The user wrote it before the offer, the agent reads it after: until it is answered, the word can
/// only be for the offer, and a go takes along what that was about.
#[tokio::test]
async fn an_older_message_read_late_does_not_take_the_word_from_the_offer() {
    for (word, there) in [("go", 1), ("stay", 0)] {
        let (p, desk) = pair().await;
        let older = queued(&p, "and the docs?");
        offered(&p).await;
        assert!(super::word::open(&p.d, p.opus.sid).is_some());
        reads_it(&p, older).await;
        assert_eq!(says(&p, word).await, Some(Ok(())), "{word}");
        assert_eq!((offers(&p), desk.got().len()), (0, there), "{word}");
        if let Some(got) = desk.got().first() {
            assert!(
                got.text.starts_with("the lease of the flat"),
                "{}",
                got.text
            );
            // the older one is still worked on
            assert_eq!(p.opus.stops(), 0);
        }
    }
}

/// Also by the card's button, and while it still waits.
#[tokio::test]
async fn go_does_not_take_along_what_the_agent_had_not_read() {
    for late in [true, false] {
        let (p, desk) = pair().await;
        let older = queued(&p, "and the docs?");
        offered(&p).await;
        if late {
            reads_it(&p, older).await;
        }
        let id = p.d.org.read(|st| st.offers[0].id.clone());
        super::filing::answer(&p.d, &id, true).await.unwrap();
        let got = desk.nth(1).await.text;
        assert!(got.starts_with("the lease of the flat"), "{late}: {got}");
    }
}

/// The agent of `l` reads the message that waits in its chat.
fn reads_waiting(l: &super::switch_tests::Lead) {
    let page = |c: &rusqlite::Connection| femme_store::items::page_items(c, l.sid, None, 50);
    let all = l.d.store.read(page).unwrap();
    let mut waits = all.into_iter().filter(|i| i.status == ItemStatus::Pending);
    let mut item = waits.next().unwrap();
    let mut body: serde_json::Value = serde_json::from_str(item.body.as_deref().unwrap()).unwrap();
    body["read_at"] = json!(super::at());
    (item.status, item.body) = (ItemStatus::Completed, Some(body.to_string()));
    let put = l.d.write_items(|tx, _, _| tx.put_item(&item).map(drop));
    put.unwrap();
    let works = |s: &mut femme_proto::state::Session| {
        s.status = femme_proto::state::SessionStatus::Working;
    };
    l.d.update(l.sid, works).unwrap();
}

async fn presses_go(p: &Pair) {
    let id = p.d.org.read(|st| st.offers[0].id.clone());
    super::filing::answer(&p.d, &id, true).await.unwrap();
}

/// The small model offers by what the user wrote, read or not: whoever works on that stops.
#[tokio::test]
async fn go_stops_the_one_that_reads_what_the_small_model_offered_to_move() {
    let (p, desk) = pair().await;
    let newest = queued(&p, "and the docs?");
    super::filing::put(&p.d, p.opus.sid, "desk", WHY, false).unwrap();
    p.opus.answers("The lease is in the folder.");
    reads_it(&p, newest).await;
    presses_go(&p).await;
    let got = desk.nth(1).await.text;
    assert!(got.starts_with("and the docs?"), "{got}");
    assert_eq!(p.opus.stops(), 1, "it would be answered twice");
}

/// Claude reads what waits at its next step, so mostly still in the turn of the offer.
#[tokio::test]
async fn go_does_not_stop_the_one_that_read_more_in_the_turn_of_the_offer() {
    let (p, desk) = pair().await;
    let older = queued(&p, "and the docs?");
    let from = p.opus.sid.to_string();
    p.does("move", json!({ "from": from, "to": "desk", "why": WHY }))
        .await;
    reads_it(&p, older).await;
    presses_go(&p).await;
    let got = desk.nth(1).await.text;
    assert!(got.starts_with("the lease of the flat"), "{got}");
    assert_eq!(p.opus.stops(), 0, "nobody else has that message");
}

/// The message behind the offer went to both leads: its round stays, and so does who has read it.
#[tokio::test]
async fn go_leaves_a_round_behind_the_offer_alone() {
    for (alone, read) in [(false, true), (false, false), (true, true), (true, false)] {
        let p = Pair::new();
        let desk = p.desk();
        if alone {
            p.turn_to("opus").await;
        }
        p.say("the lease of the flat").await;
        p.opus.nth(1).await;
        p.turn_to(super::solo::FIGHT).await;
        let before = p.astra.got().len();
        p.opus.does_not_read();
        p.astra.does_not_read();
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        let round = p.say("and the docs?").await["round"].clone();
        p.opus.nth(2).await;
        p.astra.nth(before + 1).await;
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        offered(&p).await;
        if read {
            reads_waiting(&p.opus);
            reads_waiting(&p.astra);
        }
        presses_go(&p).await;
        let got = desk.nth(1).await.text;
        assert!(got.starts_with("the lease of the flat"), "{got}");
        let rounds = p.d.org.read(|st| {
            let all = st.rounds.values().flatten();
            all.map(|r| json!(r.id)).collect::<Vec<_>>()
        });
        assert_eq!(rounds, [round], "alone: {alone}, read: {read}");
        // opus rests until it reads on; what went to it alone never was with the other
        let stops = (p.opus.stops(), p.astra.stops());
        let astra = usize::from(!alone && !read);
        assert_eq!(stops, (0, astra), "alone: {alone}, read: {read}");
    }
}

/// Once it is answered, the word may be for that answer.
#[tokio::test]
async fn the_answer_to_an_older_message_closes_the_offer_for_words() {
    let (p, desk) = pair().await;
    let older = queued(&p, "and the docs?");
    offered(&p).await;
    reads_it(&p, older).await;
    p.opus.answers("They are written. Shall I push them?");
    assert_eq!(says(&p, "go").await, None);
    assert!(desk.got().is_empty());
    let again = p.killed(|_| ());
    assert_eq!(says(&again, "go").await, None, "nor after a restart");
    assert_eq!(offers(&again), 1, "the card still answers it");
}

/// Read in the turn of the offer, it is behind what that turn ends with.
#[tokio::test]
async fn a_message_read_in_the_turn_of_the_offer_leaves_it_open() {
    let (p, desk) = pair().await;
    let older = queued(&p, "and the docs?");
    let from = p.opus.sid.to_string();
    p.does("move", json!({ "from": from, "to": "desk", "why": WHY }))
        .await;
    reads_it(&p, older).await;
    p.opus
        .answers("The docs are written. The rest is the desk's: go or stay?");
    assert_eq!(says(&p, "go").await, Some(Ok(())));
    let got = desk.nth(1).await.text;
    assert!(got.starts_with("the lease of the flat"), "{got}");
}

#[tokio::test]
async fn another_chats_message_does_not_use_up_the_users_next_one() {
    let (p, desk) = pair().await;
    offered(&p).await;
    let peer = "[from FEMME chat peer01; answer with: femmed send peer01 \"<text>\"]\nnews";
    let sent = super::rounds::send(&p.d, p.opus.sid, peer, &[], None, None);
    sent.await.unwrap();
    p.opus.answers("Noted.");
    assert_eq!(says(&p, "go").await, Some(Ok(())));
    let got = desk.nth(1).await.text;
    assert!(got.starts_with("the lease of the flat"), "{got}");
}

/// The daemon's own look at the same message comes back after the agent has offered.
#[tokio::test]
async fn the_small_model_does_not_replace_the_offer_the_agent_told_of() {
    let (p, desk) = pair().await;
    offered(&p).await;
    super::filing::put(&p.d, p.opus.sid, "cola", "another guess", false).unwrap();
    assert_eq!(p.d.org.read(|st| st.offers[0].to.clone()), "desk");
    assert_eq!(says(&p, "go").await, Some(Ok(())));
    assert_eq!((desk.got().len(), offers(&p)), (1, 0));

    // nor does it take the offer away when a worker's report begins a turn
    offered(&p).await;
    let before = p.d.org.read(|st| st.offers.clone());
    super::filing::forget_old(&p.d, p.opus.sid);
    assert_eq!(p.d.org.read(|st| st.offers.clone()), before);

    // once the user wrote something else, its guess about that is the newer one
    super::word::wrote(&p.d, p.opus.sid, "and the other contract?");
    super::filing::put(&p.d, p.opus.sid, "cola", "another guess", false).unwrap();
    assert_eq!(p.d.org.read(|st| st.offers[0].to.clone()), "cola");
}

/// With an effort suggestion taken, the newest line in the chat is the app's.
#[tokio::test]
async fn go_moves_the_users_message_and_not_the_effort_behind_it() {
    let (p, desk) = pair().await;
    let send = super::rounds::send(&p.d, desk.sid, "whose is the lease?", &[], None, None);
    send.await.unwrap();
    let from = desk.sid.to_string();
    let offered = p.does("move", json!({ "from": from, "to": "femme", "why": WHY }));
    assert_eq!(
        offered.await["title"],
        "FEMME",
        "for the line the agent ends with"
    );
    let effort = json!({ "text": "/effort medium" });
    super::switch_tests::row(&p.d, desk.sid, "effort", ItemKind::UserMessage, effort);
    let went = answer(&p.d, desk.sid, "go", op(7)).await;
    assert!(went.unwrap().is_ok());
    let got = p.opus.nth(2).await.text;
    assert!(got.starts_with("whose is the lease?"), "{got}");
}

#[tokio::test]
async fn after_the_card_was_answered_the_word_is_a_message() {
    for go in [true, false] {
        let (p, desk) = pair().await;
        offered(&p).await;
        let id = p.d.org.read(|st| st.offers[0].id.clone());
        p.does("offer", json!({ "id": id, "go": go })).await;
        let there = desk.got().len();
        assert_eq!(says(&p, "go").await, None, "{go}");
        assert_eq!((desk.got().len(), sent(&p)), (there, None), "{go}");
    }
}

/// The agent still writes its last line when the user answers.
#[tokio::test]
async fn the_word_does_not_wait_for_the_turn_to_end() {
    for (word, there) in [("go", 1), ("stay", 0)] {
        let (p, desk) = pair().await;
        let from = p.opus.sid.to_string();
        p.does("move", json!({ "from": from, "to": "desk", "why": WHY }))
            .await;
        let status = p.d.session(p.opus.sid).unwrap().status;
        assert_eq!(status, femme_proto::state::SessionStatus::Working);
        assert_eq!(says(&p, word).await, Some(Ok(())));
        assert_eq!((offers(&p), desk.got().len()), (0, there), "{word}");
        assert!(p.opus.got().iter().all(|g| g.text != word), "{word}");
    }
}

/// The offer is open to words only until the user writes something else, however short that is, and
/// however much the agent does after it.
#[tokio::test]
async fn a_long_turn_after_a_short_no_does_not_open_the_offer_again() {
    let (p, desk) = pair().await;
    offered(&p).await;
    let sid = p.opus.sid;
    let no = "no, do it yourself";
    super::rounds::send(&p.d, sid, no, &[], None, None)
        .await
        .unwrap();
    let steps = p.d.write_items(|tx, now, _| {
        for n in 0..1100 {
            tx.put_item(&Item {
                sid,
                item_id: format!("step{n}"),
                seq: 0,
                rev: 0,
                kind: ItemKind::ToolCall,
                status: ItemStatus::Completed,
                preview: "a step".into(),
                body: None,
                blob_hash: None,
                ts: now,
                parent: Some("task".into()),
            })?;
        }
        Ok(())
    });
    steps.unwrap();
    p.opus.answers("Done. Shall I push it?");
    assert_eq!(says(&p, "go").await, None);
    assert!(desk.got().is_empty());
    // the card still answers it, and a restart changes neither
    let again = p.killed(|_| ());
    assert_eq!(says(&again, "go").await, None);
    assert_eq!(offers(&again), 1);
}

#[tokio::test]
async fn an_offer_of_an_older_daemon_is_not_answered_by_a_word() {
    let (p, _desk) = pair().await;
    offered(&p).await;
    let again = p.killed(|v| {
        v["offers"][0].as_object_mut().unwrap().remove("passed");
    });
    assert_eq!(
        says(&again, "go").await,
        None,
        "nobody knows what came after it"
    );
}

#[tokio::test]
async fn a_go_that_fails_can_be_said_again() {
    let (p, desk) = pair().await;
    offered(&p).await;
    *desk.down.lock().unwrap() = Some("its process is gone".into());
    let why = says(&p, "go").await.unwrap().unwrap_err();
    assert!(why.contains("its process is gone"), "{why}");
    assert_eq!((offers(&p), sent(&p)), (1, None));
    // also by a daemon that was started meanwhile
    let kept = p.d.org.read(|st| st.offers[0].kept.clone()).unwrap();
    assert_eq!(kept.text, "the lease of the flat");
    let again = p.killed(|_| ());
    assert_eq!(again.d.org.read(|st| st.offers[0].kept.clone()), Some(kept));

    *desk.down.lock().unwrap() = None;
    assert_eq!(says(&p, "go").await, Some(Ok(())));
    assert!(desk.nth(1).await.text.starts_with("the lease of the flat"));
    assert_eq!(offers(&p), 0);
    assert_eq!(says(&p, "go").await, None, "moved once");
}

/// The user wrote more after the offer and then presses Go: what the offer was about goes.
#[tokio::test]
async fn go_moves_the_message_the_offer_was_about() {
    let (p, desk) = pair().await;
    offered(&p).await;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let body = json!({ "text": "and what is for lunch" });
    super::switch_tests::row(&p.d, p.opus.sid, "later", ItemKind::UserMessage, body);
    let id = p.d.org.read(|st| st.offers[0].id.clone());
    super::filing::answer(&p.d, &id, true).await.unwrap();
    assert!(desk.nth(1).await.text.starts_with("the lease of the flat"));
}

/// Astra has the user's message, which waits for a Codex account, and offered to move them to the desk.
async fn waiting(until: Option<&str>) -> (Pair, Lead) {
    let p = Pair::new();
    let desk = p.desk();
    p.turn_to("astra").await;
    p.say("the lease of the flat").await;
    p.astra.nth(1).await;
    let from = p.astra.sid.to_string();
    p.does("move", json!({ "from": from, "to": "desk", "why": WHY }))
        .await;
    p.astra.answers("This is the desk's: go or stay?");
    *p.astra.waits.lock().unwrap() = until.map(str::to_owned);
    (p, desk)
}

/// FEMME's newest line in a chat.
fn line(p: &Pair, sid: femme_proto::Sid) -> String {
    let page = |c: &rusqlite::Connection| femme_store::items::page_items(c, sid, None, 50);
    let all = p.d.store.read(page).unwrap().into_iter();
    let mut ours = all.filter(|i| i.kind == ItemKind::Event);
    ours.next().map(|i| i.preview).unwrap_or_default()
}

/// The message runs here once an account has room: a Go, typed or pressed, moves nothing and says why, and
/// the offer is over.
#[tokio::test]
async fn a_message_that_waits_for_an_account_is_not_moved() {
    let time = "13:16 UTC on Sun 27 Dec, in about 4 hours";
    let known =
        "Not moved: messages still wait in this chat for a Codex account until 13:16 UTC on Sun \
                 27 Dec and will be answered here. To ask Desk now, write it there.";
    let unknown = "Not moved: messages still wait in this chat and will be answered here.";
    for (until, said) in [(time, known), ("", unknown)] {
        for typed in [true, false] {
            let (p, desk) = waiting(Some(until)).await;
            let sid = p.astra.sid;
            if typed {
                assert!(answer(&p.d, sid, "go", op(7)).await.unwrap().is_ok());
            } else {
                let id = p.d.org.read(|st| st.offers[0].id.clone());
                let pressed = super::word::press(&p.d, &id, true).await;
                assert_eq!(pressed.unwrap_err(), (409, said.to_owned()));
            }
            assert_eq!(line(&p, sid), said);
            assert_eq!(
                (offers(&p), desk.got().len(), p.astra.got().len()),
                (0, 0, 1)
            );
            // the talk is still theirs here
            let talks = p.d.org.read(|st| st.left.clone());
            assert!(talks.is_empty(), "{talks:?}");
        }
    }
}

/// Nothing waits, or not any more: it moves as before, out of a Codex chat too.
#[tokio::test]
async fn a_codex_chat_in_which_nothing_waits_moves_its_message() {
    let (p, desk) = waiting(None).await;
    let went = answer(&p.d, p.astra.sid, "go", op(7)).await;
    assert!(went.unwrap().is_ok());
    assert!(desk.nth(1).await.text.starts_with("the lease of the flat"));
}

/// A go failed and had stopped the answer here; then something else waits in the chat. The question
/// is in no chat any more, so the next go moves it, once.
#[tokio::test]
async fn a_go_after_a_failed_one_does_not_look_at_what_waits_since() {
    let (p, desk) = waiting(None).await;
    let id = p.d.org.read(|st| st.offers[0].id.clone());
    *desk.down.lock().unwrap() = Some("its process is gone".into());
    assert!(super::word::press(&p.d, &id, true).await.is_err());
    *desk.down.lock().unwrap() = None;
    *p.astra.waits.lock().unwrap() = Some(String::new());
    super::word::press(&p.d, &id, true).await.unwrap();
    assert!(desk.nth(1).await.text.starts_with("the lease of the flat"));
    assert_eq!(offers(&p), 0);
}

/// What the offer was about is not in the chat any more: what the user wrote since does not go instead,
/// and nothing is stopped.
#[tokio::test]
async fn a_question_that_is_gone_is_not_moved() {
    let p = Pair::new();
    let desk = p.desk();
    let from = p.opus.sid.to_string();
    p.does("move", json!({ "from": from, "to": "desk", "why": WHY }))
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let body = json!({ "text": "and what is for lunch" });
    super::switch_tests::row(&p.d, p.opus.sid, "later", ItemKind::UserMessage, body);
    let id = p.d.org.read(|st| st.offers[0].id.clone());
    let (status, why) = super::word::press(&p.d, &id, true).await.unwrap_err();
    let said = "Not moved: your question was not found any more. Send it to Desk yourself.";
    assert_eq!((status, &*why), (409, said));
    assert_eq!(line(&p, p.opus.sid), said);
    assert_eq!((offers(&p), desk.got().len()), (0, 0));
}

/// It went to both leads, and only the other one's chat waits with it.
#[tokio::test]
async fn a_round_of_which_one_side_waits_is_not_moved() {
    let p = Pair::new();
    let desk = p.desk();
    p.say("the lease of the flat").await;
    p.opus.nth(1).await;
    p.astra.nth(1).await;
    offered(&p).await;
    *p.astra.waits.lock().unwrap() = Some(String::new());
    assert_eq!(says(&p, "go").await, Some(Ok(())));
    assert!(line(&p, p.opus.sid).starts_with("Not moved: "));
    assert_eq!((offers(&p), desk.got().len()), (0, 0));
}

/// Nobody can tell whether it arrived: the chat has it under its id, and does not get it again.
#[tokio::test]
async fn a_message_that_may_have_arrived_is_not_sent_again() {
    let (p, desk) = pair().await;
    offered(&p).await;
    desk.dies();
    assert!(says(&p, "go").await.unwrap().is_err());
    assert_eq!((desk.got().len(), offers(&p)), (1, 1));
    // a chat that is attended again
    let back = p.attends(desk.sid);
    assert_eq!(says(&p, "go").await, Some(Ok(())));
    assert_eq!((back.got().len(), offers(&p)), (0, 0));
}

/// Any other message is taken back as before: the app that sent it still has the words.
#[tokio::test]
async fn an_ordinary_message_leaves_no_second_copy() {
    let (p, desk) = pair().await;
    desk.dies();
    let sent = super::rounds::send(&p.d, desk.sid, "hello", &[], Some(op(9)), None);
    assert!(sent.await.is_err());
    let row = super::outbox::row_of(&p.d, desk.sid, &op(9).to_string());
    assert_eq!(row, None);
}

/// The same when the daemon dies before it knows that the message arrived.
#[tokio::test]
async fn a_message_on_its_way_keeps_its_id_over_a_restart() {
    let (p, desk) = pair().await;
    offered(&p).await;
    desk.is_busy();
    let id = p.d.org.read(|st| st.offers[0].id.clone());
    let d = p.d.clone();
    let first = tokio::spawn(async move { super::filing::answer(&d, &id, true).await });
    desk.was_asked().await;
    let again = p.killed(|_| ());
    first.abort();
    let there = again.attends(desk.sid);
    let kept = again.d.org.read(|st| st.offers[0].kept.clone()).unwrap();
    // it had arrived
    let body = json!({ "text": kept.text, "op": kept.op });
    let kind = ItemKind::UserMessage;
    super::switch_tests::row(&again.d, desk.sid, "arrived", kind, body);
    assert_eq!(says(&again, "go").await, Some(Ok(())));
    assert_eq!((there.got().len(), offers(&again)), (0, 0));
}

/// Two at once, by the card and in words: one moves the message, the other hears of it.
#[tokio::test]
async fn an_offer_is_answered_once_at_a_time() {
    let (p, desk) = pair().await;
    offered(&p).await;
    desk.is_busy();
    let id = p.d.org.read(|st| st.offers[0].id.clone());
    let d = p.d.clone();
    let first = tokio::spawn(async move { super::filing::answer(&d, &id, true).await });
    desk.was_asked().await;
    for path in ["/api/org", "/api/org/small"] {
        let (_, shown) = super::call(&p.d, "GET", path, "").await;
        let shown: Value = serde_json::from_str(&shown).unwrap();
        assert_eq!(shown["offers"], json!([]), "no card meanwhile: {path}");
    }
    let why = says(&p, "go").await.unwrap().unwrap_err();
    assert!(why.contains("already"), "{why}");
    *desk.busy.lock().unwrap() = None;
    first.await.unwrap().unwrap();
    assert_eq!((desk.got().len(), offers(&p)), (1, 0));
}

/// The user says go, and the other manager is not ready for 40 s, longer than an app waits. An app
/// that finds its message in the chat empties its box, so the word is not there while the go may
/// still fail. FEMME's own lines in the chat after it, newest first.
async fn slow_go(p: &Pair, desk: &Lead, down: Option<&str>) -> (bool, Vec<String>) {
    offered(p).await;
    desk.is_busy();
    tokio::time::pause();
    let (d, sid) = (p.d.clone(), p.opus.sid);
    let going = tokio::spawn(async move { answer(&d, sid, "go", op(7)).await });
    tokio::time::sleep(std::time::Duration::from_secs(40)).await;
    assert!(!going.is_finished());
    assert_eq!(sent(p), None);
    *desk.down.lock().unwrap() = down.map(str::to_owned);
    *desk.busy.lock().unwrap() = None;
    let worked = going.await.unwrap().unwrap().is_ok();
    tokio::time::resume();
    let ours = items(p).into_iter().map(|(i, _)| i);
    let ours = ours.filter(|i| i.kind == ItemKind::Event);
    (worked, ours.map(|i| i.preview).collect())
}

#[tokio::test]
async fn a_slow_go_that_works_is_in_the_chat_then() {
    let (p, desk) = pair().await;
    let (worked, lines) = slow_go(&p, &desk, None).await;
    assert!(worked && sent(&p).is_some());
    assert_eq!((desk.got().len(), offers(&p)), (1, 0));
    assert!(lines[0].starts_with("moved to "), "{lines:?}");
}

#[tokio::test]
async fn a_slow_go_that_fails_says_so_in_the_chat() {
    let (p, desk) = pair().await;
    let (worked, lines) = slow_go(&p, &desk, Some("its process is gone")).await;
    assert!(!worked && sent(&p).is_none());
    assert_eq!((desk.got().len(), offers(&p)), (0, 1));
    assert!(lines[0].starts_with("Not moved: "), "{lines:?}");
    assert!(lines[0].contains("its process is gone"), "{lines:?}");
    assert!(lines[0].ends_with("answer go to try again."), "{lines:?}");

    *desk.down.lock().unwrap() = None;
    assert_eq!(says(&p, "go").await, Some(Ok(())));
    assert_eq!((desk.got().len(), offers(&p)), (1, 0));
}

/// The word is in the chat, and no turn of the agent's began with it.
#[tokio::test]
async fn the_word_begins_no_turn_after_a_restart() {
    let (p, _desk) = pair().await;
    offered(&p).await;
    assert_eq!(says(&p, "go").await, Some(Ok(())));
    assert!(super::word::is_answer(&sent(&p).unwrap()));
    let w = super::waiting::Waiting::recall(&p.d, p.opus.sid, true);
    let without = {
        let (p, _desk) = pair().await;
        offered(&p).await;
        super::waiting::Waiting::recall(&p.d, p.opus.sid, true)
    };
    assert_eq!(format!("{w:?}"), format!("{without:?}"));
}

#[tokio::test]
async fn a_go_that_fails_says_why_and_leaves_no_message() {
    let (p, _desk) = pair().await;
    offered(&p).await;
    p.d.org.change(|st| st.offers[0].to = "nobody".into());
    let why = says(&p, "go").await.unwrap().unwrap_err();
    assert!(!why.is_empty());
    assert_eq!(sent(&p), None, "the app keeps it as not sent");
    assert_eq!(p.opus.got().len(), 1);
}

/// While co-leads answer blind, a phone does not show what one of them says.
#[tokio::test]
async fn a_blind_round_gives_the_phone_no_words() {
    let p = Pair::new();
    let id = p.say("an idea").await["round"].clone();
    p.opus.nth(1).await;
    p.astra.nth(1).await;
    let lines = || async {
        let (_, said) = super::call(&p.d, "GET", "/api/org/small", "").await;
        let v: Value = serde_json::from_str(&said).unwrap();
        let all = v["people"].as_array().unwrap().iter();
        let seats = all.flat_map(|p| p["seats"].as_array().unwrap().clone());
        let lines = seats.map(|s| s["line"].as_str().unwrap().to_owned());
        lines.filter(|l| !l.is_empty()).collect::<Vec<_>>()
    };
    p.opus.answers(&form("opus would cache it"));
    assert_eq!(p.round(&id)["stage"], "blind");
    assert_eq!(lines().await, [""; 0]);
    p.astra.answers(&form("astra would not"));
    until(|| p.round(&id)["stage"] == "open").await;
    assert_eq!(lines().await.len(), 2);
}
