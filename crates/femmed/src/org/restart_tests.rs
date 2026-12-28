//! The daemon dies in the middle of things, as at every deploy, and another one starts on what it
//! left.

use super::switch_tests::{form, until, Pair, WHO};
use super::*;
use femme_proto::state::Mode;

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

/// A release takes hold at the start, not at the user's next click; and it starts nobody.
#[tokio::test]
async fn the_folders_of_those_who_have_a_chat_are_written_at_the_start() {
    let p = Pair::new();
    let root = p.d.org.root.clone();
    let hooks = |seat: &str| root.join(WHO).join(seat).join(".agents/hooks.json");
    furnish(&p.d);
    assert!(hooks("opus").exists() && hooks("astra").exists());
    // nobody else has a chat, so nobody else has a folder, and none was started
    let there: Vec<_> = std::fs::read_dir(&root).unwrap().collect();
    assert_eq!(there.len(), 1, "{there:?}");
    let chats = |p: &Pair| {
        p.d.store
            .read(|c| femme_store::sessions::list_sessions(c, false))
    };
    assert_eq!(chats(&p).unwrap().len(), 2);

    // what says the same is left alone, what does not is put right
    let stamp = || {
        std::fs::metadata(hooks("opus"))
            .unwrap()
            .modified()
            .unwrap()
    };
    let (was, old) = (stamp(), std::fs::read(hooks("astra")).unwrap());
    std::fs::write(hooks("astra"), "{").unwrap();
    std::thread::sleep(Duration::from_millis(20));
    furnish(&p.d);
    assert_eq!(stamp(), was);
    assert_eq!(std::fs::read(hooks("astra")).unwrap(), old);
    let left = std::fs::read_dir(hooks("astra").parent().unwrap()).unwrap();
    assert_eq!(left.count(), 1);

    // a seat whose chat is gone is not furnished, and not given a new one
    let p = p.killed(|v| {
        for person in v["people"].as_array_mut().unwrap() {
            if person["id"] == WHO {
                person["seats"][1]["sid"] = json!(Sid::new());
            }
        }
    });
    furnish(&p.d);
    let seats = p.d.org.root.join(WHO);
    assert!(seats.join("opus").exists() && !seats.join("astra").exists());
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

/// The daemon has started and the chat's holder has not answered yet.
#[tokio::test]
async fn messages_wait_for_a_chat_that_is_back_late_and_arrive_once() {
    let old = Pair::new();
    old.turn_to("opus").await;
    old.opus.is_busy();
    old.say("first").await;
    old.opus.was_asked().await;

    let p = old.killed(|_| ());
    let head = p.d.sessions.head(p.opus.sid).unwrap();
    p.d.sessions.unhead(p.opus.sid);
    started(&p.d);
    a_while().await;
    p.say("second").await;
    a_while().await;
    assert!(p.opus.got().is_empty());
    assert!(p.talks().iter().all(|t| t["state"] == "waiting"));

    p.d.sessions.set_head(p.opus.sid, head);
    until(|| p.opus.got().len() >= 2).await;
    a_while().await;
    assert_eq!(texts(&p.opus), ["first", "second"]);
}

/// One that does not come back: the user is told, and has the button.
#[tokio::test]
async fn a_message_does_not_wait_for_ever_for_a_chat_that_stays_away() {
    let old = Pair::new();
    old.turn_to("opus").await;
    old.opus.is_busy();
    old.say("first").await;
    old.opus.was_asked().await;

    let p = old.killed(|_| ());
    p.d.sessions.unhead(p.opus.sid);
    started(&p.d);
    tokio::time::sleep(Duration::from_secs(17)).await;
    until(|| last(&p)["state"] == "failed").await;
    let why = last(&p)["why"].to_string();
    assert!(why.contains("not back yet"), "{why}");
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

/// A daemon that died after it had saved the message and before the agent had it, and the next one
/// with the chat back: the row is not received.
async fn saved_and_not_handed_over() -> (Pair, String) {
    let old = Pair::new();
    old.turn_to("opus").await;
    old.opus.is_busy();
    old.say("first").await;
    old.opus.was_asked().await;
    old.say("second").await;
    let p = old.killed(|_| ());
    let op = p.d.org.read(|st| st.owed[0].op.parse().unwrap());
    let s = p.d.session(p.opus.sid).unwrap();
    let row = p.d.save_prompt(&s, "first", Some(op)).unwrap().unwrap();
    (p, row.item_id)
}

#[tokio::test]
async fn a_message_saved_but_never_handed_over_is_sent_once() {
    let (p, _) = saved_and_not_handed_over().await;
    p.opus.refuses("first");
    started(&p.d);
    is_back(&p.d, p.opus.sid);
    assert_eq!(p.talks()[0]["state"], "waiting", "nothing is lost yet");
    tokio::time::sleep(Duration::from_secs(3)).await;
    until(|| p.opus.got().len() >= 2).await;
    a_while().await;
    assert_eq!(texts(&p.opus), ["first", "second"]);
    p.opus.answers("both");
    assert!(p.talks().iter().all(|t| t["state"] == "done"));
}

/// As when the restart fell into a compaction, which goes on for a minute.
#[tokio::test]
async fn a_message_lost_while_the_chat_is_at_work_is_sent_when_it_rests() {
    let (p, _) = saved_and_not_handed_over().await;
    let is = |status| p.d.update(p.opus.sid, |s| s.status = status).unwrap();
    is(SessionStatus::Working);
    started(&p.d);
    // longer than a chat at rest is waited for
    tokio::time::sleep(Duration::from_secs(12)).await;
    assert!(p.opus.got().is_empty(), "neither it nor the one after it");
    p.opus.refuses("first");
    p.d.org.came_back(p.opus.sid);
    is(SessionStatus::Idle);
    tokio::time::sleep(Duration::from_secs(3)).await;
    until(|| p.opus.got().len() >= 2).await;
    a_while().await;
    assert_eq!(texts(&p.opus), ["first", "second"]);
}

/// It waits for the user's answer to a question, for as long as that takes: the message has its
/// button, and the one after it is not held up by it.
#[tokio::test]
async fn a_message_under_way_to_a_chat_that_asks_does_not_hold_up_the_next() {
    let (p, _) = saved_and_not_handed_over().await;
    let is = |status| p.d.update(p.opus.sid, |s| s.status = status).unwrap();
    is(SessionStatus::Blocked);
    started(&p.d);
    is_back(&p.d, p.opus.sid);
    tokio::time::sleep(Duration::from_secs(9)).await;
    until(|| p.talks()[0]["state"] == "failed").await;
    assert!(p.talks()[0]["why"]
        .as_str()
        .unwrap()
        .contains("your answer"));
    until(|| p.opus.got().len() == 1).await;
    assert_eq!(texts(&p.opus), ["second"]);
}

/// Its row says that it works and never stops saying so.
#[tokio::test]
async fn a_message_under_way_to_a_chat_at_work_for_good_gets_its_button() {
    let (p, _) = saved_and_not_handed_over().await;
    let is = |status| p.d.update(p.opus.sid, |s| s.status = status).unwrap();
    is(SessionStatus::Working);
    started(&p.d);
    tokio::time::sleep(Duration::from_secs(14)).await;
    assert_eq!(p.talks()[0]["state"], "waiting", "not at once");
    until(|| p.talks()[0]["state"] == "failed").await;
    until(|| p.opus.got().len() == 1).await;
    assert_eq!(texts(&p.opus), ["second"]);
}

/// The row of a message goes when it is sent anew, and what stood in front of it comes again.
#[tokio::test]
async fn a_message_sent_anew_brings_its_record() {
    let old = Pair::new();
    old.turn_to("opus").await;
    old.say("paint it green").await;
    old.opus.nth(1).await;
    old.opus.answers("green it is");
    old.turn_to("astra").await;
    old.astra.is_busy();
    old.say("first").await;
    // how far the record goes is written down by now
    old.astra.was_asked().await;
    let p = old.killed(|_| ());
    let op = p.d.org.read(|st| st.owed[0].op.parse().unwrap());
    let s = p.d.session(p.astra.sid).unwrap();
    p.d.save_prompt(&s, "first", Some(op)).unwrap();
    p.astra.refuses("first");
    started(&p.d);
    is_back(&p.d, p.astra.sid);
    tokio::time::sleep(Duration::from_secs(3)).await;
    let before = p.astra.nth(1).await.before.unwrap();
    assert!(before.contains("green it is"), "{before}");
}

/// The chat has not come back yet: its message is still on the list, and nothing is given away.
#[tokio::test]
async fn nothing_is_given_while_its_chat_is_not_back() {
    let (p, _) = saved_and_not_handed_over().await;
    p.d.org.change(|st| st.owed[0].begun = true);
    started(&p.d);
    tokio::time::sleep(Duration::from_secs(12)).await;
    assert_eq!(p.d.org.read(|st| st.owed.len()), 2, "both still wait");
    assert!(p.opus.got().is_empty());
    // back, and it says it never had the first
    p.opus.refuses("first");
    is_back(&p.d, p.opus.sid);
    until(|| p.opus.got().len() >= 2).await;
    a_while().await;
    assert_eq!(texts(&p.opus), ["first", "second"]);
}

/// The old daemon had called it not received and died before it was sure: the time until that is
/// sure runs from when the chat is back.
#[tokio::test]
async fn what_the_old_daemon_called_lost_waits_for_its_chat_too() {
    let (p, row) = saved_and_not_handed_over().await;
    p.opus.refuses("first");
    started(&p.d);
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(p.opus.got().is_empty(), "its agent may be reading it");
    is_back(&p.d, p.opus.sid);
    p.opus.reads_late(&row);
    until(|| !p.opus.got().is_empty()).await;
    a_while().await;
    assert_eq!(texts(&p.opus), ["second"]);
}

/// Nobody can tell whether it arrived: it is not sent by itself, and it has the button.
async fn has_the_button(p: &Pair) {
    until(|| p.talks()[0]["state"] == "failed").await;
    until(|| !p.opus.got().is_empty()).await;
    solo::hear(&p.d, p.opus.sid);
    let first = p.talks()[0].clone();
    assert_eq!(first["state"], "failed", "its row still waits");
    assert!(first["why"].as_str().unwrap().contains("may have"));
    assert_eq!(texts(&p.opus), ["second"], "the next one goes on");
    p.opus.answers("the second");
    p.does("again", json!({ "talk": first["id"] })).await;
    until(|| p.opus.got().len() >= 2).await;
    assert_eq!(texts(&p.opus), ["second", "first"]);
}

#[tokio::test]
async fn a_message_its_chat_says_nothing_about_has_the_button() {
    let (p, _) = saved_and_not_handed_over().await;
    p.d.org.change(|st| st.owed[0].begun = true);
    started(&p.d);
    is_back(&p.d, p.opus.sid);
    tokio::time::sleep(Duration::from_secs(9)).await;
    has_the_button(&p).await;
}

/// The agent had it after all and reads it when it already stands as failed: the talk goes on, and
/// the button no longer sends it a second time.
#[tokio::test]
async fn a_message_read_after_it_was_called_failed_loses_its_button() {
    let (p, row) = saved_and_not_handed_over().await;
    started(&p.d);
    is_back(&p.d, p.opus.sid);
    tokio::time::sleep(Duration::from_secs(9)).await;
    until(|| p.talks()[0]["state"] == "failed").await;
    let id = p.talks()[0]["id"].clone();
    until(|| !p.opus.got().is_empty()).await;
    p.opus.answers("the second");

    // an agent that reads a message is at work on it
    let works = |s: &mut Session| s.status = SessionStatus::Working;
    p.d.update(p.opus.sid, works).unwrap();
    p.opus.reads_late(&row);
    spoke(&p.d, p.opus.sid);
    a_while().await;
    assert_eq!(p.talks()[0]["state"], "working", "{:#?}", p.talks());
    let (status, _) = p.post("again", json!({ "talk": id })).await;
    assert_eq!(status, 400, "it is not sent twice");
    p.opus.answers("the first");
    until(|| p.talks()[0]["state"] == "done").await;
    assert_eq!(p.talks()[0]["said"][0]["text"], "the first");
    assert_eq!(texts(&p.opus), ["second"]);
}

#[tokio::test]
async fn a_message_whose_chat_does_not_come_back_has_the_button() {
    let (p, _) = saved_and_not_handed_over().await;
    p.d.org.change(|st| st.owed[0].begun = true);
    started(&p.d);
    tokio::time::sleep(Duration::from_secs(14)).await;
    has_the_button(&p).await;
}

/// A chat shown as a terminal keeps no rows to tell by: a talk of it that the list lost is not
/// called not sent.
#[tokio::test]
async fn a_talk_in_a_chat_shown_as_a_terminal_is_left_alone() {
    let old = Pair::new();
    old.turn_to("opus").await;
    old.opus.is_busy();
    old.say("first").await;
    old.opus.was_asked().await;
    let p = old.killed(|v| {
        v.as_object_mut().unwrap().remove("owed");
    });
    p.d.update(p.opus.sid, |s| s.mode = Mode::Tui).unwrap();
    started(&p.d);
    a_while().await;
    assert_eq!(last(&p)["state"], "waiting", "it may well have it");
    assert!(p.opus.got().is_empty());
}

/// A side that was handed over and still thinks is not failed by a restart: its message is in its
/// chat, and the round waits for the answer.
#[tokio::test]
async fn a_side_handed_over_that_still_thinks_is_left_alone_by_a_restart() {
    let old = Pair::new();
    let id = old.say("an idea").await["round"].clone();
    old.opus.nth(1).await;
    old.astra.nth(1).await;
    let p = old.killed(|v| {
        v.as_object_mut().unwrap().remove("owed");
    });
    started(&p.d);
    a_while().await;
    let r = p.round(&id);
    assert_eq!(r["stage"], "blind");
    assert_ne!(r["sides"]["astra"]["state"], "failed");
    assert!(p.opus.got().is_empty() && p.astra.got().is_empty());
    p.opus.answers(&form("opus would cache it"));
    p.astra.answers(&form("astra would delete it"));
    until(|| p.round(&id)["stage"] == "open").await;
}

#[tokio::test]
async fn a_message_the_agent_reads_after_all_is_not_sent_again() {
    let (p, row) = saved_and_not_handed_over().await;
    p.opus.refuses("first");
    started(&p.d);
    is_back(&p.d, p.opus.sid);
    tokio::time::sleep(Duration::from_millis(500)).await;
    p.opus.reads_late(&row);
    until(|| !p.opus.got().is_empty()).await;
    a_while().await;
    assert_eq!(texts(&p.opus), ["second"]);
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

/// What came first in a round, a fight or a run: its mark and the word in it.
fn marked(l: &super::switch_tests::Lead, what: &str) -> usize {
    let mark = format!("[{what} ");
    l.got().iter().filter(|g| g.text.starts_with(&mark)).count()
}

#[tokio::test]
async fn a_round_goes_on_after_a_restart_where_it_was() {
    let old = Pair::new();
    old.astra.is_busy();
    let id = old.say("an idea").await["round"].clone();
    old.opus.nth(1).await;
    old.astra.was_asked().await;
    old.opus.answers(&form("opus would cache it"));
    until(|| old.round(&id)["sides"]["opus"]["state"] == "ready").await;

    let p = old.killed(|_| ());
    started(&p.d);
    let got = p.astra.nth(1).await;
    assert!(got.text.starts_with("[round ") && got.text.ends_with("an idea"));
    assert_eq!(p.round(&id)["stage"], "blind");
    p.astra.answers(&form("astra would delete it"));
    until(|| p.round(&id)["stage"] == "open").await;
    a_while().await;
    assert!(p.opus.got().is_empty(), "the one who had it is left alone");
    p.does("fight", json!({ "round": id })).await;
    p.opus.nth(1).await;
    p.astra.nth(2).await;
}

#[tokio::test]
async fn a_fight_and_a_run_go_on_after_a_restart() {
    let old = Pair::new();
    let id = old.round_answered("an idea").await;
    old.opus.is_busy();
    old.astra.is_busy();
    old.does("fight", json!({ "round": id })).await;
    old.opus.was_asked().await;
    old.astra.was_asked().await;

    let p = old.killed(|_| ());
    started(&p.d);
    p.opus.nth(1).await;
    p.astra.nth(1).await;
    assert_eq!(
        (marked(&p.opus, "fight"), marked(&p.astra, "fight")),
        (1, 1)
    );
    p.opus.answers("- a shot of opus");
    p.astra.answers("- a shot of astra");
    let ready = |v: &Value| {
        v["sides"]["opus"]["state"] == "ready" && v["sides"]["astra"]["state"] == "ready"
    };
    until(|| ready(&p.round(&id))).await;

    p.astra.is_busy();
    let run = json!({ "round": id, "winner": "astra" });
    let asked = p.post("run", run);
    // the one who asked is gone with the daemon
    tokio::select! {
        r = asked => panic!("{r:?}"),
        () = p.astra.was_asked() => {}
    }
    let p = p.killed(|_| ());
    started(&p.d);
    p.astra.nth(1).await;
    assert_eq!(marked(&p.astra, "run"), 1);
    until(|| p.to() == "astra").await;
    let r = p.round(&id);
    assert_eq!(
        (&r["stage"], &r["winner"]),
        (&json!("running"), &json!("astra"))
    );

    // and so does the check of what came out
    p.opus.is_busy();
    p.astra.answers("DONE: it is built");
    p.opus.was_asked().await;
    let p = p.killed(|_| ());
    started(&p.d);
    p.opus.nth(1).await;
    assert_eq!(marked(&p.opus, "check"), 1);
    p.astra.is_busy();
    p.opus.answers("a hole in it");
    p.astra.was_asked().await;
    let p = p.killed(|_| ());
    started(&p.d);
    let told = p.astra.nth(1).await;
    assert!(told.text.starts_with("[checked ") && told.text.contains("a hole in it"));
}

#[tokio::test]
async fn a_run_that_cannot_start_can_be_pressed_again() {
    let p = Pair::new();
    let id = p.round_answered("an idea").await;
    *p.opus.down.lock().unwrap() = Some("its process is gone".into());
    let run = json!({ "round": id, "winner": "opus" });
    let (status, said) = p.post("run", run.clone()).await;
    assert_eq!(status, 502, "{said}");
    assert!(said["error"]
        .as_str()
        .unwrap()
        .contains("its process is gone"));
    let r = p.round(&id);
    assert_eq!((&r["stage"], &r["winner"]), (&json!("open"), &Value::Null));
    *p.opus.down.lock().unwrap() = None;
    p.does("run", run).await;
    assert_eq!(p.to(), "opus");
}

#[tokio::test]
async fn a_round_an_older_daemon_left_hanging_can_be_used() {
    let old = Pair::new();
    old.astra.is_busy();
    let id = old.say("an idea").await["round"].clone();
    old.opus.nth(1).await;
    old.astra.was_asked().await;
    old.opus.answers(&form("opus would cache it"));
    until(|| old.round(&id)["sides"]["opus"]["state"] == "ready").await;

    let p = old.killed(|v| {
        v.as_object_mut().unwrap().remove("owed");
    });
    started(&p.d);
    until(|| p.round(&id)["stage"] == "open").await;
    let r = p.round(&id);
    assert_eq!(r["sides"]["astra"]["state"], "failed");
    assert_eq!(r["sides"]["opus"]["pitch"], json!(["opus would cache it"]));
    p.does("run", json!({ "round": id, "winner": "opus" }))
        .await;
}
