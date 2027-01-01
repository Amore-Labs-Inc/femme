//! The rule of the archive, line by line, and that the apps hear of a change of it and of no other.

use femme_proto::state::{
    Agent, Attention, BgTask, Goal, GoalState, ItemStatus, Mode, Pane, PaneKind,
};
use femme_proto::{Id, PaneId};

use super::archive::{look, QUIET, WROTE};
use super::switch_tests::{until, Pair};
use super::*;

const MINUTE: i64 = 60_000;

/// A daemon that stands still: the tests say what time it is.
struct Rig {
    p: Pair,
    now: i64,
}

impl Rig {
    fn new() -> Rig {
        Rig {
            p: Pair::new(),
            now: now_ms(),
        }
    }

    /// An old chat of the user's that is idle, with an answer as its last word.
    fn chat(&self, edit: impl FnOnce(&mut Session)) -> Sid {
        let mut s = Session {
            id: Id(0),
            handle: String::new(),
            rev: 0,
            name: None,
            owner: "device:x".into(),
            agent: Agent::Claude,
            mode: Mode::Headless,
            cwd: "/".into(),
            label: None,
            agent_sid: None,
            model: None,
            status: SessionStatus::Idle,
            attention: Attention::Done,
            created: self.now - 30 * WROTE,
            closed: None,
            permission: None,
            context: None,
            effort: None,
            goal: None,
            bg_tasks: Vec::new(),
            parent: None,
        };
        edit(&mut s);
        let made = self.p.d.write(|tx, _| {
            let s = tx.insert_session(&s)?;
            tx.upsert_pane(&Pane {
                id: PaneId { sid: s.id, no: 0 },
                rev: 0,
                kind: PaneKind::Agent,
                title: String::new(),
            })?;
            Ok(s.id)
        });
        made.unwrap()
    }

    fn put(&self, sid: Sid, kind: ItemKind, status: ItemStatus, body: Value, ago: i64) {
        self.put_as(new_id(), sid, kind, status, body, ago);
    }

    fn put_as(
        &self,
        item_id: String,
        sid: Sid,
        kind: ItemKind,
        status: ItemStatus,
        body: Value,
        ago: i64,
    ) {
        let item = Item {
            sid,
            item_id,
            seq: 0,
            rev: 0,
            kind,
            status,
            preview: body["text"].as_str().unwrap_or_default().to_owned(),
            body: Some(body.to_string()),
            blob_hash: None,
            ts: self.now - ago,
            parent: None,
        };
        let put = self.p.d.write_items(|tx, _, out| {
            out.push(tx.put_item(&item)?);
            Ok(())
        });
        put.unwrap();
    }

    /// A message a client sent, `ago`.
    fn sent(&self, sid: Sid, text: &str, ago: i64) {
        let body = json!({ "text": text, "op": "01OP", "read_at": 1 });
        let done = ItemStatus::Completed;
        self.put(sid, ItemKind::UserMessage, done, body, ago);
    }

    fn away_at(&self, sid: Sid, now: i64) -> bool {
        look(&self.p.d, None, now);
        self.says(sid)
    }

    fn away(&self, sid: Sid) -> bool {
        self.away_at(sid, self.now)
    }

    /// What the apps are told.
    fn says(&self, sid: Sid) -> bool {
        let all = view(&self.p.d)["archive"].clone();
        all.as_array().unwrap().contains(&json!(sid.to_string()))
    }

    fn rev(&self) -> u64 {
        self.p.d.org.read(|st| st.rev)
    }
}

#[tokio::test]
async fn a_chat_stays_for_three_days_after_the_user_wrote_in_it() {
    let r = Rig::new();
    let sid = r.chat(|_| ());
    assert!(r.away(sid), "nothing was ever written in it");
    r.sent(sid, "hello", WROTE - MINUTE);
    assert!(!r.away(sid));
    assert!(!r.away_at(sid, r.now + MINUTE - 1));
    assert!(r.away_at(sid, r.now + MINUTE));
    // and is back when they write again
    r.sent(sid, "and again", 0);
    assert!(!r.away(sid));
}

#[tokio::test]
async fn what_others_write_is_not_the_users_word() {
    let r = Rig::new();
    let late = QUIET + MINUTE;
    for text in [
        "[from FEMME chat abc123 \"opus 5.6 high\"; answer with: femmed send abc123 \"<text>\"]\nhi",
        "(FEMME: the usage window has reset. Continue where you left off.)",
        "(FEMME: your worker build (abc123) could not go on: a limit.)",
        "[mona, a teammate, over WhatsApp]\nwhen is the meeting?",
        "Count the tests.\n\n(FEMME: you were started by chat abc123. To tell it something, run it.)",
        "Count them.\n\n(FEMME: you run on the user's laptop and were started from their server by \
         chat abc123. To tell it something, run it.)",
    ] {
        let sid = r.chat(|_| ());
        r.sent(sid, text, late);
        assert!(r.away(sid), "{text}");
    }
    // what FEMME or an agent wrote goes out under no client's id
    let sid = r.chat(|_| ());
    let done = ItemStatus::Completed;
    let own = json!({ "text": "Work on issue 7.", "echo": "u", "read_at": 1 });
    r.put(sid, ItemKind::UserMessage, done, own, late);
    // nor do FEMME's own steps around a compaction, by their mark, whatever they say
    for text in ["/effort low", "/compact", crate::headless::RESUME] {
        let step = json!({ "text": text, "op": "01OP" });
        r.put_as(
            crate::sent::our_id(),
            sid,
            ItemKind::UserMessage,
            done,
            step,
            late,
        );
    }
    let peer = json!({ "text": "are you there?" });
    r.put(sid, ItemKind::PeerMessage, done, peer, late);
    assert!(r.away(sid));
    // the user's word under all that still counts
    r.sent(sid, "stop that", late + MINUTE);
    r.sent(sid, "[from FEMME chat abc123 \"x\"]\nhi", late);
    assert!(!r.away(sid));
}

#[tokio::test]
async fn the_task_of_a_worker_is_its_managers_and_the_next_message_is_the_users() {
    let r = Rig::new();
    let boss = r.chat(|_| ());
    let sid = r.chat(|s| s.parent = Some(boss));
    r.sent(sid, "Count the tests of the store.", QUIET + 2 * MINUTE);
    assert!(r.away(sid));
    r.sent(sid, "and those of the daemon", QUIET + MINUTE);
    assert!(!r.away(sid));
    // the first message of a chat the user opened is their own
    r.sent(boss, "Count the tests of the store.", QUIET + MINUTE);
    assert!(!r.away(boss));
}

#[tokio::test]
async fn a_long_message_is_read_to_its_end() {
    let r = Rig::new();
    let long = "a plan, and ".repeat(2000);
    let (mine, task) = (r.chat(|_| ()), r.chat(|_| ()));
    r.sent(mine, &long, QUIET + MINUTE);
    let brief = format!("{long}\n\n(FEMME: you were started by chat abc123. Tell it.)");
    r.sent(task, &brief, QUIET + MINUTE);
    assert!(!r.away(mine));
    assert!(r.away(task));
}

#[tokio::test]
async fn one_that_works_or_waits_for_the_user_stays() {
    let r = Rig::new();
    let with = |edit: &dyn Fn(&mut Session)| r.away(r.chat(edit));
    use SessionStatus::*;
    for status in [Working, Starting, Blocked] {
        assert!(!with(&|s| s.status = status), "{status:?}");
    }
    for status in [Idle, Paused, Interrupted, Crashed, Failed] {
        assert!(with(&|s| s.status = status), "{status:?}");
    }
    assert!(!with(&|s| s.attention = Attention::Blocked));
    assert!(with(&|s| s.attention = Attention::Done));
}

#[tokio::test]
async fn one_with_a_goal_or_something_in_the_background_stays() {
    let r = Rig::new();
    let goal = |state| {
        let condition = "the tests pass".to_owned();
        let goal = Goal {
            condition,
            state,
            reason: None,
        };
        r.away(r.chat(|s| s.goal = Some(goal)))
    };
    assert!(!goal(GoalState::Active) && !goal(GoalState::NotMet));
    assert!(goal(GoalState::Met) && goal(GoalState::Cleared));
    let task = BgTask {
        task_id: "b1".into(),
        task_type: "local_bash".into(),
        description: "a build".into(),
        since: 0,
    };
    assert!(!r.away(r.chat(|s| s.bg_tasks = vec![task])));
}

#[tokio::test]
async fn one_that_holds_a_message_stays() {
    let r = Rig::new();
    let text = json!({ "text": "[from FEMME chat abc123 \"x\"]\nhi" });
    let held = r.chat(|_| ());
    let user = ItemKind::UserMessage;
    r.put(held, user, ItemStatus::Pending, text, 2 * WROTE);
    assert!(!r.away(held));
    // one the agent never got waits for the user to send it again, until something came after it
    let lost = r.chat(|_| ());
    let mine = json!({ "text": "look at this", "op": "01OP" });
    r.put(lost, user, ItemStatus::Failed, mine, 2 * WROTE);
    assert!(!r.away(lost));
    r.sent(lost, "look at this", 2 * WROTE - MINUTE);
    assert!(r.away(lost));
}

#[tokio::test]
async fn one_that_was_at_work_stays_for_six_hours() {
    let r = Rig::new();
    let sid = r.chat(|_| ());
    let done = ItemStatus::Completed;
    r.put(sid, ItemKind::TurnEnd, done, json!({}), QUIET - MINUTE);
    // a note in it is nothing that happened
    r.put(sid, ItemKind::Event, done, json!({}), 0);
    assert!(!r.away(sid));
    assert!(r.away_at(sid, r.now + MINUTE));
    // a new one with nothing in it
    let fresh = r.chat(|s| s.created = r.now - QUIET + MINUTE);
    assert!(!r.away(fresh));
    assert!(r.away_at(fresh, r.now + MINUTE));
}

#[tokio::test]
async fn an_answer_to_a_question_counts_as_a_message_does() {
    let r = Rig::new();
    let sid = r.chat(|_| ());
    assert!(r.away(sid));
    let rev = r.rev();
    archive::answered(&r.p.d, sid, r.now);
    assert_eq!(r.rev(), rev, "the answer alone is no news for the apps");
    assert!(!r.away_at(sid, r.now + WROTE - 1));
    // it outlives a restart, and is forgotten once it is too old to matter
    let p = r.p.killed(|_| ());
    look(&p.d, None, r.now + WROTE - 1);
    assert_eq!(view(&p.d)["archive"], json!([]));
    assert!(r.away_at(sid, r.now + WROTE));
    let other = r.chat(|_| ());
    archive::answered(&r.p.d, other, r.now + WROTE);
    assert_eq!(r.p.d.org.read(|st| st.answered.len()), 1);
}

#[tokio::test]
async fn managers_and_terminals_never_go() {
    let r = Rig::new();
    let later = r.now + 100 * WROTE;
    assert!(!r.away_at(r.p.opus.sid, later));
    let shell = r.chat(|s| (s.agent, s.mode) = (Agent::Shell, Mode::Tui));
    assert!(!r.away(shell));
    // one that gets a seat is out at once, and not at the next look
    let sid = r.chat(|_| ());
    assert!(r.away(sid));
    r.p.d.org.change(|st| {
        let desk = st.people.iter_mut().find(|p| p.id == "desk").unwrap();
        desk.seats[0].sid = Some(sid);
    });
    assert!(!r.says(sid));
}

#[tokio::test]
async fn nothing_but_the_answer_changes() {
    let r = Rig::new();
    let (sid, other) = (r.chat(|_| ()), r.chat(|_| ()));
    let row = |sid| r.p.d.session(sid).unwrap();
    let was = (row(sid), row(other), r.rev());
    assert!(r.away(sid) && r.away(other));
    assert_eq!((row(sid), row(other)), (was.0, was.1));
    // one change for both, and none when everything is where it was
    assert_eq!(r.rev(), was.2 + 1);
    look(&r.p.d, None, r.now + MINUTE);
    look(&r.p.d, Some(&[sid].into()), r.now + MINUTE);
    assert_eq!(r.rev(), was.2 + 1);
    // a look at one leaves the other alone
    r.sent(sid, "hello", 0);
    look(&r.p.d, Some(&[sid].into()), r.now);
    assert!(!r.says(sid) && r.says(other));
    // a closed chat is in no list, and not in this one
    r.p.d.write(|tx, now| tx.close_session(other, now)).unwrap();
    assert!(!r.says(other));
    look(&r.p.d, Some(&[other].into()), r.now);
    assert!(r.p.d.org.read(|st| st.archive.is_empty()));
}

#[tokio::test]
async fn a_message_brings_a_chat_back_while_the_apps_wait() {
    let r = Rig::new();
    let sid = r.chat(|_| ());
    started(&r.p.d);
    assert!(r.says(sid), "the first look is done when the apps come");
    let rev = r.rev();
    let since = format!("since={rev}&wait=20");
    let (told, ()) = tokio::join!(small(&r.p.d, &since), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        r.sent(sid, "hello", 0);
    });
    assert_eq!(told["archive"], json!([]));
    assert!(told["rev"].as_u64() > Some(rev));
    // so does work that starts there
    let idle = r.chat(|_| ());
    until(|| r.says(idle)).await;
    let works = |s: &mut Session| s.status = SessionStatus::Working;
    r.p.d.write(|tx, _| tx.update_session(idle, works)).unwrap();
    until(|| !r.says(idle)).await;
}

#[tokio::test]
async fn what_was_away_is_away_after_a_restart() {
    let r = Rig::new();
    let sid = r.chat(|_| ());
    assert!(r.away(sid));
    let rev = r.rev();
    let p = r.p.killed(|_| ());
    started(&p.d);
    assert_eq!(view(&p.d)["archive"], json!([sid.to_string()]));
    assert_eq!(p.d.org.read(|st| st.rev), rev);
    // a daemon from before the archive left none of it
    let p = r.p.killed(|v| {
        v.as_object_mut().unwrap().remove("archive");
    });
    assert_eq!(view(&p.d)["archive"], json!([]));
    started(&p.d);
    assert_eq!(view(&p.d)["archive"], json!([sid.to_string()]));
}
