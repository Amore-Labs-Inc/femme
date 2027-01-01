//! Watches over a whole daemon: what wakes the chat that watches, what does not, and that each thing
//! is told once, over a restart too.

use femme_proto::state::{Agent, Attention, Mode, Pane, PaneKind};
use femme_proto::{Id, PaneId};

use super::super::switch_tests::{row, until, Lead, Pair};
use super::super::{call, view};
use super::*;
use crate::session::MAIN;

/// Long enough for anything that is to come.
const LONG: Duration = Duration::from_millis(700);

fn chat_of(p: &Pair, agent: Agent, label: &str) -> Lead {
    let s = Session {
        id: Id(0),
        handle: String::new(),
        rev: 0,
        name: None,
        owner: "board".into(),
        agent,
        mode: Mode::Headless,
        cwd: "/".into(),
        label: Some(label.into()),
        agent_sid: None,
        model: None,
        status: SessionStatus::Idle,
        attention: Attention::None,
        created: 0,
        closed: None,
        permission: None,
        context: None,
        effort: None,
        goal: None,
        bg_tasks: Vec::new(),
        parent: None,
    };
    let made = p.d.write(|tx, _| {
        let s = tx.insert_session(&s)?;
        tx.upsert_pane(&Pane {
            id: PaneId {
                sid: s.id,
                no: MAIN,
            },
            rev: 0,
            kind: PaneKind::Agent,
            title: String::new(),
        })?;
        Ok(s.id)
    });
    p.attends(made.unwrap())
}

/// A chat that watches (`desk`) and one that is watched (`tide`).
struct Two {
    p: Pair,
    desk: Lead,
    tide: Lead,
}

impl Two {
    fn new(agent: Agent) -> Two {
        let p = Pair::new();
        let (desk, tide) = (
            chat_of(&p, Agent::Antigravity, "Desk"),
            chat_of(&p, agent, "Tide"),
        );
        keep(&p.d);
        Two { p, desk, tide }
    }

    fn watch(&self, trouble: bool) -> Value {
        let v = json!({ "by": self.desk.sid.to_string(), "on": self.tide.sid.to_string(),
            "note": "take over", "trouble": trouble });
        add(&self.p.d, &v).unwrap()
    }

    /// The watched chat is given work.
    async fn works(&self) {
        send(&self.p.d, self.tide.sid, "count the boats").await;
    }

    /// The same daemon's files under a new daemon.
    fn restarted(&self) -> Two {
        let p = self.p.killed(|_| ());
        let (desk, tide) = (p.attends(self.desk.sid), p.attends(self.tide.sid));
        Two { p, desk, tide }
    }

    fn shown(&self) -> Value {
        view(&self.p.d)["watch"][self.desk.sid.to_string()].clone()
    }
}

async fn send(d: &Daemon, sid: Sid, text: &str) {
    rounds::send(d, sid, text, &[], None, None).await.unwrap();
}

fn status(l: &Lead, to: SessionStatus) {
    l.d.update(l.sid, |s| s.status = to).unwrap();
}

/// Nothing more comes.
async fn quiet(l: &Lead, n: usize) {
    tokio::time::sleep(LONG).await;
    assert_eq!(l.got().len(), n, "{:#?}", l.got());
}

#[tokio::test]
async fn the_end_of_a_turn_wakes_once_and_is_no_word_of_the_users() {
    let t = Two::new(Agent::Claude);
    t.watch(false);
    t.works().await;
    quiet(&t.desk, 0).await;
    t.tide.answers("There are 4 boats.");
    let got = t.desk.nth(1).await.text;
    let handle = t.p.d.session(t.tide.sid).unwrap().handle;
    let (at, line) = got.split_once(" UTC ").unwrap();
    assert!(at.starts_with("(FEMME: from your watch: at "), "{got}");
    assert_eq!(
        line,
        format!(
            "Tide ({handle}) ended its turn (you watch it for: take over). \
             `femmed read {handle}` shows what was said there.)"
        )
    );
    let item = |c: &_| femme_store::items::page_items(c, t.desk.sid, None, 50);
    let items = t.p.d.store.read(item).unwrap();
    let mut words = items.iter().filter(|i| i.kind == ItemKind::UserMessage);
    assert!(words.all(|i| !super::super::waiting::may_be_users(i)));
    // what the apps show of it
    let b = body_of(&t, 1);
    assert_eq!(b["short"], "Tide ended its turn");
    assert!(now_ms() - b["at"].as_i64().unwrap() < 60_000, "{b}");
    t.desk.answers("Good.");
    quiet(&t.desk, 1).await;
    // and the next turn again
    t.works().await;
    t.tide.answers("Still 4.");
    t.desk.nth(2).await;
}

#[tokio::test]
async fn a_turn_without_an_answer_is_trouble_and_a_good_one_is_not() {
    let t = Two::new(Agent::Claude);
    t.watch(true);
    t.works().await;
    t.tide.answers("There are 4 boats.");
    quiet(&t.desk, 0).await;
    t.works().await;
    t.tide.ends(json!("Interrupted"));
    quiet(&t.desk, 0).await;
    t.works().await;
    t.tide.ends(json!("EndTurn"));
    let got = t.desk.nth(1).await.text;
    assert!(got.contains("ended its turn without an answer"), "{got}");
}

#[tokio::test]
async fn a_chat_that_drops_what_it_read_or_never_gets_it_is_told() {
    let t = Two::new(Agent::Claude);
    t.watch(true);
    t.works().await;
    status(&t.tide, SessionStatus::Idle);
    let got = t.desk.nth(1).await.text;
    assert!(got.contains("stopped in the middle of a turn"), "{got}");
    t.desk.answers("Hm.");
    t.tide.ends(json!("EndTurn"));
    t.desk.nth(2).await;
    t.desk.answers("Hm.");
    t.tide.does_not_read();
    send(&t.p.d, t.tide.sid, "and the sails?").await;
    t.tide.refuses("and the sails?");
    status(&t.tide, SessionStatus::Idle);
    let got = t.desk.nth(3).await.text;
    assert!(got.contains("did not get the last message"), "{got}");
}

#[tokio::test]
async fn a_failure_a_crash_and_a_limit_are_told_by_name() {
    let t = Two::new(Agent::Claude);
    t.watch(true);
    for (n, stop, said, state) in [
        (1, "Internal error", "failed: Internal error", "stopped"),
        (
            2,
            "You've hit your 5-hour limit · resets 3am (UTC)",
            "hit its limit and stands still: You've hit your 5-hour limit · resets 3am (UTC) (you",
            "out",
        ),
    ] {
        t.works().await;
        t.tide.ends(json!({ "Error": stop }));
        let got = t.desk.nth(n).await.text;
        assert!(got.contains(said), "{got}");
        assert_eq!(t.shown()[0]["state"], state);
        t.desk.answers("I see.");
    }
    t.works().await;
    status(&t.tide, SessionStatus::Crashed);
    let got = t.desk.nth(3).await.text;
    assert!(got.contains("crashed"), "{got}");
    assert_eq!(t.shown()[0]["state"], "stopped");
}

#[tokio::test]
async fn an_agent_that_dies_in_its_turn_is_no_stop_of_the_users() {
    let t = Two::new(Agent::Claude);
    t.watch(true);
    t.works().await;
    t.tide.ends(json!("Interrupted"));
    // as the daemon says it, right behind that end
    let line = "Claude exited (killed by signal 9); starting it again in 2 s.";
    row(
        &t.p.d,
        t.tide.sid,
        "x1",
        ItemKind::Event,
        json!({ "text": line }),
    );
    let got = t.desk.nth(1).await.text;
    assert!(
        got.contains("its agent ended (killed by signal 9)"),
        "{got}"
    );
}

#[tokio::test]
async fn codex_out_on_every_account_is_told_and_a_move_to_another_is_not() {
    let t = Two::new(Agent::Codex);
    t.watch(true);
    let limit = json!({ "Error": "You’ve hit your usage limit." });
    t.works().await;
    t.tide.ends(limit.clone());
    // FEMME moves it, and it goes on
    tokio::time::sleep(CALM).await;
    status(&t.tide, SessionStatus::Working);
    quiet(&t.desk, 0).await;
    t.tide.answers("There are 4 boats.");
    quiet(&t.desk, 0).await;
    t.works().await;
    t.tide.ends(limit);
    let line = "every account is out of usage: 1 message waits until 15:00 UTC, in about 2 hours";
    row(
        &t.p.d,
        t.tide.sid,
        "x1",
        ItemKind::Event,
        json!({ "text": line }),
    );
    let got = t.desk.nth(1).await.text;
    assert!(
        got.contains("is out of tokens and stands still") && got.contains("15:00 UTC"),
        "{got}"
    );
    assert_eq!(t.shown()[0]["state"], "out");
    t.desk.answers("I take over.");
    quiet(&t.desk, 1).await;
}

/// The line FEMME keeps in a chat of Codex about its accounts.
fn account_line(t: &Two, text: &str) {
    let text = json!({ "text": text });
    row(&t.p.d, t.tide.sid, "x1", ItemKind::Event, text);
}

#[tokio::test]
async fn an_old_line_about_the_accounts_is_no_wait() {
    let t = Two::new(Agent::Codex);
    let old = "every account is out of usage: account 1 resets first, 17:02 UTC on Fri 25 Dec";
    account_line(&t, old);
    t.watch(false);
    t.works().await;
    t.tide.answers("There are 4 boats.");
    let got = t.desk.nth(1).await.text;
    assert!(got.contains("ended its turn"), "{got}");
    assert_eq!(t.shown()[0]["state"], "idle");
    t.desk.answers("I see.");
    quiet(&t.desk, 1).await;
}

#[tokio::test]
async fn a_limit_that_a_try_hid_is_told_when_the_try_fails() {
    let t = Two::new(Agent::Codex);
    t.watch(true);
    status(&t.desk, SessionStatus::Working);
    t.works().await;
    t.tide
        .ends(json!({ "Error": "You’ve hit your usage limit." }));
    account_line(
        &t,
        "every account is out of usage: 1 message waits until one has room",
    );
    quiet(&t.desk, 0).await;
    // the one that watches rests just while a try runs
    status(&t.tide, SessionStatus::Working);
    until(|| t.shown()[0]["state"] == "working").await;
    status(&t.desk, SessionStatus::Idle);
    until(|| t.p.d.org.read(|st| st.watches[0].news.is_empty())).await;
    assert!(t.desk.got().is_empty());
    status(&t.tide, SessionStatus::Idle);
    let got = t.desk.nth(1).await.text;
    assert!(got.contains("is out of tokens and stands still"), "{got}");
    t.desk.answers("I take over.");
    quiet(&t.desk, 1).await;
}

/// FEMME tries it again when it expects room, and says in the chat until when it waits then.
#[tokio::test]
async fn a_chat_that_stays_out_is_told_once() {
    let wait = |n| format!("every account is out of usage: 1 message waits until {n}:11 UTC");
    for known in [false, true] {
        let t = Two::new(Agent::Codex);
        let line = |t: &Two, n: u32, text: &str| {
            let text = json!({ "text": text });
            row(&t.p.d, t.tide.sid, &format!("x{n}"), ItemKind::Event, text);
        };
        let out = |t: &Two, n: u32| {
            t.tide
                .ends(json!({ "Error": "You’ve hit your usage limit." }));
            line(t, n, &wait(n));
        };
        let over = |t: &Two, n: u32| line(t, n, "messages waited here for an account");
        if known {
            t.works().await;
            out(&t, 13);
        }
        t.watch(true);
        if !known {
            t.works().await;
            out(&t, 13);
            t.desk.nth(1).await;
            t.desk.answers("I take over.");
        }
        let told = usize::from(!known);
        quiet(&t.desk, told).await;
        // a try an hour later, and one more over a restart
        over(&t, 13);
        status(&t.tide, SessionStatus::Working);
        out(&t, 14);
        quiet(&t.desk, told).await;
        assert_eq!(t.shown()[0]["state"], "out");
        // what it was told before is not counted here
        let t = t.restarted();
        keep(&t.p.d);
        over(&t, 14);
        out(&t, 15);
        quiet(&t.desk, 0).await;
        // it works again, and then the next limit is news
        over(&t, 15);
        t.works().await;
        t.tide.answers("There are 4 boats.");
        let got = t.desk.nth(1).await.text;
        assert!(got.contains("has tokens again"), "{got}");
        t.desk.answers("Good.");
        t.works().await;
        out(&t, 16);
        let got = t.desk.nth(2).await.text;
        assert!(
            got.contains("is out of tokens") && got.contains("16:11 UTC"),
            "{got}"
        );
    }
}

/// A chat of Claude's says it with the end of its turn alone, which is no news when the watch is set.
#[tokio::test]
async fn a_claude_chat_that_was_out_before_the_watch_is_not_told_as_out() {
    let t = Two::new(Agent::Claude);
    let limit = json!({ "Error": "You've hit your 5-hour limit" });
    t.works().await;
    t.tide.ends(limit.clone());
    t.watch(true);
    quiet(&t.desk, 0).await;
    t.works().await;
    t.tide.ends(limit);
    quiet(&t.desk, 0).await;
    assert_eq!(t.shown()[0]["state"], "out");
    t.works().await;
    t.tide.answers("There are 4 boats.");
    let got = t.desk.nth(1).await.text;
    assert!(got.contains("has tokens again"), "{got}");
}

/// The watch is set on a chat that is out, and that goes on before anybody looked again.
#[tokio::test]
async fn a_chat_that_goes_on_right_after_the_watch_was_set_has_tokens_again() {
    for agent in [Agent::Claude, Agent::Codex] {
        let t = Two::new(agent);
        t.works().await;
        t.tide
            .ends(json!({ "Error": "You've hit your usage limit." }));
        if agent == Agent::Codex {
            let text = "every account is out of usage: 1 message waits until one has room";
            let text = json!({ "text": text });
            row(&t.p.d, t.tide.sid, "x1", ItemKind::Event, text);
        }
        assert_eq!(t.watch(true)["state"], "out");
        status(&t.tide, SessionStatus::Working);
        let got = t.desk.nth(1).await.text;
        assert!(got.contains("has tokens again and works"), "{got}");
        t.desk.answers("Good.");
        quiet(&t.desk, 1).await;
    }
}

const QUOTA: &str =
    "\n⚠ Individual quota reached. Please upgrade your subscription to increase your \
                     limits. Resets in 50h15m5s.\n";

/// agy ends such a turn like a good one.
#[tokio::test]
async fn an_antigravity_chat_whose_quota_is_used_up_is_out() {
    let t = Two::new(Agent::Antigravity);
    t.watch(true);
    t.works().await;
    t.tide.says("I count them.");
    t.tide.answers(QUOTA);
    let got = t.desk.nth(1).await.text;
    let why = "hit its limit and stands still: Individual quota reached. Resets in 50h15m5s (you";
    assert!(got.contains(why), "{got}");
    assert_eq!(t.shown()[0]["state"], "out");
    t.desk.answers("I take over.");
    // the same again is no news, a turn that does its work is
    t.works().await;
    t.tide.answers(QUOTA);
    quiet(&t.desk, 1).await;
    t.works().await;
    t.tide.answers("There are 4 boats.");
    let got = t.desk.nth(2).await.text;
    assert!(got.contains("has tokens again"), "{got}");
}

#[tokio::test]
async fn a_chat_that_only_writes_about_a_quota_is_not_out() {
    let quoted = format!("The other chat stopped with this:{QUOTA}");
    let after = format!("{QUOTA}That is what it says.");
    for (agent, text) in [
        (Agent::Antigravity, &*quoted),
        (Agent::Antigravity, &*after),
        (Agent::Claude, QUOTA),
    ] {
        let t = Two::new(agent);
        t.watch(true);
        t.works().await;
        t.tide.answers(text);
        quiet(&t.desk, 0).await;
        assert_eq!(t.shown()[0]["state"], "idle", "{text}");
    }
}

/// The turn says on which engine it ran: the chat may have moved since.
#[tokio::test]
async fn a_quota_counts_by_the_engine_of_the_turn() {
    for (agent, engine, state) in [
        (Agent::Codex, "Antigravity", "out"),
        (Agent::Antigravity, "Claude", "idle"),
    ] {
        let t = Two::new(agent);
        t.watch(true);
        t.works().await;
        t.tide.says(QUOTA);
        let end = json!({ "stop": "EndTurn", "engine": engine });
        row(&t.p.d, t.tide.sid, "e1", ItemKind::TurnEnd, end);
        status(&t.tide, SessionStatus::Idle);
        quiet(&t.desk, usize::from(state == "out")).await;
        assert_eq!(t.shown()[0]["state"], state);
    }
}

/// Mostly in the middle of a thought, and after it said something: that is no answer.
#[tokio::test]
async fn an_answer_that_got_too_long_is_trouble() {
    for agent in [Agent::Pi, Agent::Claude] {
        let t = Two::new(agent);
        t.watch(true);
        t.works().await;
        t.tide.says("I count them.");
        t.tide.ends(json!("MaxTokens"));
        let got = t.desk.nth(1).await.text;
        let handle = t.p.d.session(t.tide.sid).unwrap().handle;
        let what = format!(
            "was cut off in the middle, its answer got too long; `femmed send {handle} \"go on\"` \
             continues it"
        );
        assert!(got.contains(&what), "{got}");
        assert_eq!(t.shown()[0]["state"], "stopped");
        t.desk.answers("I tell it to go on.");
        // one that goes on by itself was not cut off
        t.works().await;
        t.tide.ends(json!("MaxTokens"));
        t.works().await;
        t.tide.answers("There are 4 boats.");
        quiet(&t.desk, 1).await;
        assert_eq!(t.shown()[0]["state"], "idle");
    }
}

/// The line that says until when it waits stands until a try succeeds.
#[tokio::test]
async fn a_long_try_that_ends_at_the_same_limit_is_told() {
    let t = Two::new(Agent::Codex);
    t.watch(true);
    t.works().await;
    t.tide
        .ends(json!({ "Error": "You’ve hit your usage limit." }));
    let text = "every account is out of usage: 1 message waits until one has room";
    let text = json!({ "text": text });
    row(&t.p.d, t.tide.sid, "x1", ItemKind::Event, text);
    t.desk.nth(1).await;
    t.desk.answers("I take over.");
    status(&t.tide, SessionStatus::Working);
    let got = t.desk.nth(2).await.text;
    assert!(got.contains("has tokens again"), "{got}");
    t.desk.answers("Good.");
    status(&t.tide, SessionStatus::Idle);
    let got = t.desk.nth(3).await.text;
    assert!(got.contains("is out of tokens"), "{got}");
    t.desk.answers("Then I go on.");
    quiet(&t.desk, 3).await;
}

#[tokio::test]
async fn a_chat_that_cannot_be_read_is_not_closed() {
    let t = Two::new(Agent::Claude);
    t.watch(false);
    for sid in [t.tide.sid, t.desk.sid] {
        let agent = |from: &str, to: &str| {
            let sql = format!("update sessions set agent = replace(agent, '{from}', '{to}')");
            let sql = format!("{sql} where id = x'{:032x}'", sid.0);
            t.p.d.write(|tx, _| Ok(tx.execute_batch(&sql)?)).unwrap();
        };
        let is = if sid == t.tide.sid {
            "claude"
        } else {
            "antigravity"
        };
        agent(is, "nonsense");
        assert!(!matches!(
            t.p.d.session(sid),
            Ok(_) | Err(CoreError::NotFound)
        ));
        t.p.d.org.live.wake.notify_one();
        quiet(&t.desk, 0).await;
        assert_eq!(
            t.p.d.org.read(|st| (st.watches.len(), st.watches[0].over)),
            (1, false)
        );
        agent("nonsense", is);
    }
    t.works().await;
    t.tide.answers("There are 4 boats.");
    let got = t.desk.nth(1).await.text;
    assert!(got.contains("ended its turn"), "{got}");
}

#[tokio::test]
async fn a_chat_that_has_tokens_again_is_told_once() {
    for trouble in [true, false] {
        let t = Two::new(Agent::Codex);
        t.watch(trouble);
        t.works().await;
        t.tide
            .ends(json!({ "Error": "You’ve hit your usage limit." }));
        let line = |text: &str| {
            let text = json!({ "text": text });
            row(&t.p.d, t.tide.sid, "x1", ItemKind::Event, text);
        };
        line("every account is out of usage: 1 message waits until one has room");
        t.desk.nth(1).await;
        t.desk.answers("I take over.");
        // a try that fails at once is no news
        status(&t.tide, SessionStatus::Working);
        tokio::time::sleep(CALM).await;
        status(&t.tide, SessionStatus::Idle);
        quiet(&t.desk, 1).await;
        assert_eq!(t.shown()[0]["state"], "out");
        line("messages waited here for an account");
        status(&t.tide, SessionStatus::Working);
        let got = t.desk.nth(2).await.text;
        assert!(got.contains("has tokens again and works"), "{got}");
        assert_eq!(t.shown()[0]["state"], "working");
        t.desk.answers("Good.");
        quiet(&t.desk, 2).await;
    }
}

#[tokio::test]
async fn a_short_turn_after_a_limit_says_that_there_are_tokens() {
    let t = Two::new(Agent::Claude);
    t.watch(true);
    let list = json!({ "accounts": [
        { "usageStatus": "ok", "usage": { "fiveHour": { "pct": 100.0 }, "sevenDay": { "pct": 9.0 } } },
        { "usageStatus": "ok", "usage": { "fiveHour": { "pct": 2.0 }, "sevenDay": { "pct": 9.0 } } },
    ]});
    t.p.d.claude_accounts.heard(&list);
    t.works().await;
    t.tide
        .ends(json!({ "Error": "You've hit your 5-hour limit" }));
    let got = t.desk.nth(1).await.text;
    let free = "Another account has room, but it does not go on by itself";
    assert!(got.contains(free), "{got}");
    t.desk.answers("I send it on.");
    t.works().await;
    t.tide.answers("There are 4 boats.");
    let got = t.desk.nth(2).await.text;
    assert!(got.contains("has tokens again"), "{got}");
    t.desk.answers("Good.");
    // the next good turn is no news
    t.works().await;
    t.tide.answers("Still 4.");
    quiet(&t.desk, 2).await;
}

#[test]
fn news_that_waited_say_when_it_was() {
    let at = 1_798_812_120_000; // 2027-01-01 14:02 UTC
    let n = News {
        key: "end:1".into(),
        line: "Tide ended its turn".into(),
        at,
        short: String::new(),
    };
    assert_eq!(n.told(at + 3_600_000), "at 14:02 UTC Tide ended its turn");
    let later = n.told(at + 86_400_000);
    assert_eq!(later, "at 14:02 UTC on Fri 01 Jan Tide ended its turn");
}

#[tokio::test]
async fn a_question_is_told_once_and_not_when_it_was_answered_meanwhile() {
    let t = Two::new(Agent::Claude);
    t.watch(true);
    let ask = |id: &str| {
        let q = json!({ "text": "Which one?" });
        row(&t.p.d, t.tide.sid, id, ItemKind::Question, q);
        status(&t.tide, SessionStatus::Blocked);
    };
    t.works().await;
    ask("q1");
    let got = t.desk.nth(1).await.text;
    assert!(
        got.contains("waits for an answer of the user's: “Which one?”"),
        "{got}"
    );
    assert_eq!(t.shown()[0]["state"], "asks");
    // the chat that watches still works while another is asked and answered
    status(&t.tide, SessionStatus::Working);
    ask("q2");
    tokio::time::sleep(LONG).await;
    status(&t.tide, SessionStatus::Working);
    tokio::time::sleep(LONG).await;
    t.desk.answers("I see.");
    quiet(&t.desk, 1).await;
}

#[tokio::test]
async fn what_happens_while_the_watching_chat_works_comes_as_one_message() {
    let t = Two::new(Agent::Claude);
    let reef = chat_of(&t.p, Agent::Claude, "Reef");
    t.watch(false);
    let on = json!({ "by": t.desk.sid.to_string(), "on": reef.sid.to_string() });
    add(&t.p.d, &on).unwrap();
    send(&t.p.d, t.desk.sid, "hello").await;
    for _ in 0..2 {
        t.works().await;
        t.tide.answers("Done.");
        tokio::time::sleep(LONG).await;
    }
    send(&t.p.d, reef.sid, "and you?").await;
    reef.ends(json!({ "Error": "Internal error" }));
    quiet(&t.desk, 1).await;
    t.desk.answers("Hello.");
    let got = t.desk.nth(2).await.text;
    assert_eq!(got.matches("ended its turn").count(), 1, "{got}");
    assert!(
        got.contains("\n- at ")
            && got.contains(" UTC Reef")
            && got.contains("failed: Internal error"),
        "{got}"
    );
    assert_eq!(body_of(&t, 1)["short"], "2 chats have news");
    t.desk.answers("I see.");
    quiet(&t.desk, 2).await;
}

#[tokio::test]
async fn femmes_own_steps_are_no_turns() {
    let t = Two::new(Agent::Claude);
    t.watch(false);
    for text in ["/effort low", "/compact"] {
        let id = crate::sent::our_id();
        row(
            &t.p.d,
            t.tide.sid,
            &id,
            ItemKind::UserMessage,
            json!({ "text": text }),
        );
        t.tide.ends(json!("EndTurn"));
    }
    quiet(&t.desk, 0).await;
    // the turn before such a step is told all the same
    t.works().await;
    t.tide.says("There are 4 boats.");
    let end = json!({ "stop": "EndTurn" });
    row(&t.p.d, t.tide.sid, "e1", ItemKind::TurnEnd, end.clone());
    let id = crate::sent::our_id();
    row(
        &t.p.d,
        t.tide.sid,
        &id,
        ItemKind::UserMessage,
        json!({ "text": "/compact" }),
    );
    t.tide.ends(json!("EndTurn"));
    t.desk.nth(1).await;
    t.desk.answers("Good.");
    quiet(&t.desk, 1).await;
}

#[tokio::test]
async fn a_restart_tells_nothing_twice_and_misses_nothing() {
    let t = Two::new(Agent::Claude);
    t.watch(false);
    t.works().await;
    t.tide.answers("There are 4 boats.");
    t.desk.nth(1).await;
    t.desk.answers("Good.");
    tokio::time::sleep(LONG).await;
    let t = t.restarted();
    keep(&t.p.d);
    quiet(&t.desk, 0).await;
    assert_eq!(t.shown()[0]["name"], "Tide");
    // what happened while no daemon looked
    let t = t.restarted();
    t.works().await;
    t.tide.answers("Now 5.");
    keep(&t.p.d);
    t.desk.nth(1).await;
    t.desk.answers("Good.");
    quiet(&t.desk, 1).await;
}

#[tokio::test]
async fn a_message_on_its_way_over_a_restart_arrives_once() {
    let t = Two::new(Agent::Claude);
    t.watch(false);
    // it stands in the chat, and the daemon ends before the agent has read it
    t.desk.does_not_read();
    t.works().await;
    t.tide.answers("There are 4 boats.");
    t.desk.nth(1).await;
    let text = t.desk.got()[0].text.clone();
    let t = t.restarted();
    keep(&t.p.d);
    quiet(&t.desk, 0).await;
    // its agent says that it never got it: then it goes again
    t.desk.refuses(&text);
    status(&t.desk, SessionStatus::Idle);
    assert_eq!(t.desk.nth(1).await.text, text);
    t.desk.answers("Good.");
    quiet(&t.desk, 1).await;
}

#[tokio::test]
async fn a_chat_that_takes_no_message_gets_its_news_later() {
    let t = Two::new(Agent::Claude);
    t.watch(false);
    *t.desk.down.lock().unwrap() = Some("no agent".into());
    t.works().await;
    t.tide.answers("There are 4 boats.");
    quiet(&t.desk, 0).await;
    *t.desk.down.lock().unwrap() = None;
    until(|| t.desk.got().len() == 1).await;
}

#[tokio::test]
async fn nobody_watches_itself_or_in_a_ring() {
    let t = Two::new(Agent::Claude);
    let reef = chat_of(&t.p, Agent::Claude, "Reef");
    let set = |by: &Lead, on: &Lead| {
        add(
            &t.p.d,
            &json!({ "by": by.sid.to_string(), "on": on.sid.to_string() }),
        )
    };
    assert_eq!(set(&t.desk, &t.desk).unwrap_err().0, 400);
    set(&t.desk, &t.tide).unwrap();
    assert_eq!(set(&t.tide, &t.desk).unwrap_err().0, 409);
    set(&t.tide, &reef).unwrap();
    let (status, why) = set(&reef, &t.desk).unwrap_err();
    assert!(status == 409 && why.contains("through others"), "{why}");
    // two may watch the same one
    set(&t.desk, &reef).unwrap();
    // set again it is the same watch
    set(&t.desk, &reef).unwrap();
    assert_eq!(t.shown().as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn the_users_cross_wakes_nobody_and_is_told_with_the_next_message() {
    let t = Two::new(Agent::Claude);
    t.watch(false);
    let id = t.shown()[0]["id"].clone();
    let body = json!({ "id": id }).to_string();
    for gone in [true, false] {
        let (status, said) = call(&t.p.d, "POST", "/api/org/unwatch", &body).await;
        assert_eq!((status, said), (200, json!({ "gone": gone }).to_string()));
    }
    assert!(t.shown().is_null());
    t.works().await;
    t.tide.answers("There are 4 boats.");
    quiet(&t.desk, 0).await;
    // not lost when that message does not go out
    *t.desk.down.lock().unwrap() = Some("no agent".into());
    let sent = rounds::send(&t.p.d, t.desk.sid, "hello", &[], None, None).await;
    assert!(sent.is_err());
    *t.desk.down.lock().unwrap() = None;
    send(&t.p.d, t.desk.sid, "hello").await;
    let got = t.desk.nth(1).await;
    assert_eq!(got.text, "hello");
    let before = got.before.unwrap();
    assert!(before.contains("took your watch on Tide"), "{before}");
    let whole = format!("{before}hello");
    assert_eq!(crate::headless::handoff::strip(&whole), Some("hello"));
    send(&t.p.d, t.desk.sid, "and?").await;
    assert_eq!(t.desk.nth(2).await.before, None);
}

#[tokio::test]
async fn a_closed_chat_ends_its_watches() {
    let t = Two::new(Agent::Claude);
    t.watch(true);
    let close = |sid| {
        let closed = t.p.d.write(|tx, now| tx.close_session(sid, now));
        closed.unwrap();
    };
    close(t.tide.sid);
    let got = t.desk.nth(1).await.text;
    assert!(
        got.ends_with("was closed: your watch on it is over (you watch it for: take over).)"),
        "{got}"
    );
    assert!(t.shown().is_null());
    t.desk.answers("I see.");
    quiet(&t.desk, 1).await;
    assert!(t.p.d.org.read(|st| st.watches.is_empty()));
    // and the one who watches
    let reef = chat_of(&t.p, Agent::Claude, "Reef");
    let on = json!({ "by": t.desk.sid.to_string(), "on": reef.sid.to_string() });
    add(&t.p.d, &on).unwrap();
    close(t.desk.sid);
    until(|| t.p.d.org.read(|st| st.watches.is_empty())).await;
}

/// The body of the `n`th message about a watch, oldest first.
fn body_of(t: &Two, n: usize) -> Value {
    let page = |c: &_| femme_store::items::page_items(c, t.desk.sid, None, 50);
    let mut all = t.p.d.store.read(page).unwrap();
    all.retain(|i| i.preview.starts_with("(FEMME: from your watch"));
    all.reverse();
    serde_json::from_str(all[n - 1].body.as_deref().unwrap()).unwrap()
}

#[tokio::test]
async fn what_needs_a_look_is_shown_first_and_then_what_was_set_first() {
    let t = Two::new(Agent::Claude);
    let far = |n: u128, state: &str| {
        let name = format!("{n}{state}");
        json!({ "chat": Id(n).to_string(), "name": name, "state": state })
    };
    let states = ["idle", "", "working", "asks", "stopped", "out", "working"];
    let chats: Vec<Value> = (70..).zip(states).map(|(n, s)| far(n, s)).collect();
    let v = json!({ "id": "w1", "by": t.desk.sid.to_string(), "chats": chats });
    waits(&t.p.d, &v).unwrap();
    // a lasting one that was set later has no better place for that
    tokio::time::sleep(Duration::from_millis(5)).await;
    t.watch(false);
    let names = || -> Vec<String> {
        let all = t.shown();
        let all = all.as_array().unwrap().iter();
        all.map(|v| v["name"].as_str().unwrap().to_owned())
            .collect()
    };
    until(|| names().len() == 8 && t.shown()[7]["state"] == "idle").await;
    let trouble = ["73asks", "74stopped", "75out"];
    let rest = ["70idle", "71", "72working", "76working", "Tide"];
    assert_eq!(names(), [&trouble[..], &rest].concat());
}

#[tokio::test]
async fn a_wait_is_shown_while_it_runs_and_wakes_nobody() {
    let t = Two::new(Agent::Claude);
    let says = |chats: Value| {
        let v = json!({ "id": "w1", "by": t.desk.sid.to_string(), "chats": chats });
        waits(&t.p.d, &v).unwrap();
    };
    let far = Id(77).to_string();
    let both = json!([
        { "chat": t.tide.sid.to_string() },
        { "chat": far, "name": "Foam", "state": "working" },
    ]);
    says(both.clone());
    let tide = || {
        let all = t.shown();
        let mut all = all.as_array().unwrap().iter();
        all.find(|v| v["name"] == "Tide").unwrap().clone()
    };
    assert_eq!(tide()["wait"], true);
    let foam = &t.shown()[1];
    assert_eq!(
        (&foam["name"], &foam["state"]),
        (&json!("Foam"), &json!("working"))
    );
    // the apps hear of it once
    let rev = || t.p.d.org.read(|st| st.rev);
    tokio::time::sleep(CALM).await;
    let was = rev();
    says(both.clone());
    assert_eq!(rev(), was);
    t.works().await;
    until(|| tide()["state"] == "working").await;
    t.tide.answers("There are 4 boats.");
    quiet(&t.desk, 0).await;
    // it was killed: it says nothing any more
    assert!(t.shown().is_null());
    assert!(rev() > was);
    // it ends by itself
    says(both);
    says(json!([]));
    assert!(t.shown().is_null());
    // one that lasts is shown instead of a wait for the same chat
    t.watch(false);
    says(json!([{ "chat": t.tide.sid.to_string() }]));
    assert_eq!(t.shown().as_array().unwrap().len(), 1);
    assert!(t.shown()[0]["wait"].is_null());
}

#[tokio::test]
async fn an_older_state_file_has_no_watches_and_reads() {
    let st: State = serde_json::from_str("{\"rev\": 3}").unwrap();
    assert!(st.watches.is_empty() && st.letters.is_empty() && st.later.is_empty());
}
