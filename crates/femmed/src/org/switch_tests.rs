//! The switch and the catch-up over a whole daemon: its store, its API and two leads whose agents
//! are stand-ins that read a message at once and say what the test lets them say.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use femme_proto::state::{Agent, Attention, Item, ItemKind, ItemStatus, Mode, Pane, PaneKind};
use femme_proto::{Id, PaneId};

use super::*;
use crate::config::Config;
use crate::core::CoreError;
use crate::headless::handoff::{RECORD, RECORD_END};
use crate::headless::Head;
use crate::session::MAIN;

/// The pair of the tests.
pub(super) const WHO: &str = "femme";

/// What an agent was handed: the message, and what stood in front of it for the agent alone.
#[derive(Clone, Debug)]
pub(super) struct Got {
    pub text: String,
    pub before: Option<String>,
}

pub(super) struct Lead {
    pub d: Arc<Daemon>,
    pub sid: Sid,
    got: Arc<Mutex<Vec<Got>>>,
    /// Set: the agent takes no message, for this reason.
    pub down: Arc<Mutex<Option<String>>>,
    /// Set: the agent is not ready for a message yet; how often it was asked.
    pub busy: Arc<Mutex<Option<usize>>>,
    /// Set: the agent takes messages and does not read them yet.
    unread: Arc<Mutex<bool>>,
    /// Set: whoever hands the agent its messages ends over the next one, once the agent has it.
    dies: Arc<Mutex<bool>>,
    /// Set: its chat gave up, and so many times more it does not start.
    stopped: Arc<Mutex<Option<usize>>>,
    /// How often its chat was started again.
    starts: Arc<Mutex<usize>>,
    /// Set: a message waits in its chat for an account, until then.
    pub waits: Arc<Mutex<Option<String>>>,
    /// How often it was stopped in its work.
    stops: Arc<Mutex<usize>>,
}

pub(super) fn row(d: &Daemon, sid: Sid, id: &str, kind: ItemKind, body: Value) {
    let item = item(sid, id, kind, &body, 0);
    d.write_items(|tx, now, out| {
        out.push(tx.put_item(&Item { ts: now, ..item })?);
        Ok(())
    })
    .unwrap();
}

fn item(sid: Sid, id: &str, kind: ItemKind, body: &Value, ts: i64) -> Item {
    Item {
        sid,
        item_id: id.to_owned(),
        seq: 0,
        rev: 0,
        kind,
        status: ItemStatus::Completed,
        preview: body["text"].as_str().unwrap_or_default().to_owned(),
        body: Some(body.to_string()),
        blob_hash: None,
        ts,
        parent: None,
    }
}

fn item_of(sid: Sid, id: &str, body: &Value) -> Item {
    item(sid, id, ItemKind::UserMessage, body, now_ms())
}

impl Lead {
    fn sit(d: &Arc<Daemon>, key: &str, agent: Agent) -> Lead {
        Lead::sit_at(d, WHO, key, agent)
    }

    /// Gives the seat `key` of `who` a chat, and the chat an agent that reads whatever it is handed.
    fn sit_at(d: &Arc<Daemon>, who: &str, key: &str, agent: Agent) -> Lead {
        let session = Session {
            id: Id(0),
            handle: String::new(),
            rev: 0,
            name: None,
            owner: "board".into(),
            agent,
            mode: Mode::Headless,
            cwd: "/".into(),
            label: Some(key.into()),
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
        let sid = d
            .write(|tx, _| {
                let s = tx.insert_session(&session)?;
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
            })
            .unwrap();
        d.org.change(|st| {
            let p = st.people.iter_mut().find(|p| p.id == who).unwrap();
            p.seats.iter_mut().find(|s| s.key == key).unwrap().sid = Some(sid);
        });
        Lead::attend(d, sid)
    }

    /// An agent behind the chat `sid`.
    fn attend(d: &Arc<Daemon>, sid: Sid) -> Lead {
        let lead = Lead {
            d: d.clone(),
            sid,
            got: Arc::default(),
            down: Arc::default(),
            busy: Arc::default(),
            unread: Arc::default(),
            dies: Arc::default(),
            stopped: Arc::default(),
            starts: Arc::default(),
            waits: Arc::default(),
            stops: Arc::default(),
        };
        let (me, got, down) = (d.me.clone(), lead.got.clone(), lead.down.clone());
        let (busy, unread) = (lead.busy.clone(), lead.unread.clone());
        let (stopped, starts, up) = (lead.stopped.clone(), lead.starts.clone(), d.me.clone());
        let start = move || {
            *starts.lock().unwrap() += 1;
            let mut stopped = stopped.lock().unwrap();
            if let Some(n) = stopped.as_mut().filter(|n| **n > 0) {
                *n -= 1;
                return Err(CoreError::Busy);
            }
            *stopped = None;
            let idle = |s: &mut Session| s.status = SessionStatus::Idle;
            up.upgrade().unwrap().update(sid, idle)?;
            Ok(())
        };
        let (stopped, dies) = (lead.stopped.clone(), lead.dies.clone());
        let on = move |text, echo: Option<String>, before| {
            if stopped.lock().unwrap().is_some() {
                return Err(CoreError::Busy);
            }
            if let Some(asked) = busy.lock().unwrap().as_mut() {
                *asked += 1;
                return Err(CoreError::Busy);
            }
            if let Some(why) = down.lock().unwrap().clone() {
                return Err(CoreError::Internal(why));
            }
            let d = me.upgrade().unwrap();
            d.update(sid, |s| s.status = SessionStatus::Working)?;
            let echo = echo.unwrap_or_else(new_id);
            let read = item(
                sid,
                &echo,
                ItemKind::UserMessage,
                &json!({ "text": text }),
                0,
            );
            if !*unread.lock().unwrap() {
                d.write_items(|tx, now, out| {
                    let read = Item { ts: now, ..read };
                    // as the daemon does it: what was not saved, a command, is a row of its own
                    if !crate::sent::reconcile(tx, sid, &read, out)? {
                        out.push(tx.put_item(&read)?);
                    }
                    Ok(())
                })?;
            }
            got.lock().unwrap().push(Got { text, before });
            let ends = *dies.lock().unwrap();
            assert!(!ends, "as the test wants it: no word comes back");
            Ok(())
        };
        let (waits, stops) = (lead.waits.clone(), lead.stops.clone());
        d.sessions
            .set_head(sid, Head::stand_in(on, start, waits, stops));
        lead
    }

    /// Its agent ended twice in a row: what it had not read is lost, and nothing runs. The next
    /// `fails` starts do not work either.
    pub fn gives_up(&self, fails: usize) {
        *self.stopped.lock().unwrap() = Some(fails);
        let settle = |tx: &mut femme_store::Tx<'_>, _, out: &mut Vec<Item>| {
            crate::sent::settle(tx, self.sid, &crate::sent::Gone::All, out)
        };
        self.d.write_items(settle).unwrap();
        let failed = |s: &mut Session| s.status = SessionStatus::Failed;
        self.d.update(self.sid, failed).unwrap();
        crate::org::gave_up(&self.d, self.sid);
    }

    pub fn stops(&self) -> usize {
        *self.stops.lock().unwrap()
    }

    pub fn starts(&self) -> usize {
        *self.starts.lock().unwrap()
    }

    /// The agent gets the next message and has not read it yet when all word from its chat ends.
    pub fn dies(&self) {
        *self.unread.lock().unwrap() = true;
        *self.dies.lock().unwrap() = true;
    }

    /// Not ready from now on: a message is tried again every second.
    pub fn is_busy(&self) {
        *self.busy.lock().unwrap() = Some(0);
    }

    /// Waits until it was asked to take a message and was not ready.
    pub async fn was_asked(&self) {
        until(|| self.busy.lock().unwrap().is_some_and(|n| n > 0)).await;
    }

    /// The agent drops the waiting message `text`; its row.
    pub fn refuses(&self, text: &str) -> String {
        let read = |c: &rusqlite::Connection| {
            let kind = ItemKind::UserMessage;
            femme_store::items::items_with_status(c, self.sid, kind, &[ItemStatus::Pending])
        };
        let rows = self.d.store.read(read).unwrap();
        let row = rows.into_iter().find(|i| i.preview == text).unwrap();
        let body: Value = serde_json::from_str(row.body.as_deref().unwrap()).unwrap();
        let echo = body["echo"].as_str().map(str::to_owned);
        let gone = crate::sent::Gone::Prompts(vec![(echo, text.to_owned())]);
        let settle = |tx: &mut femme_store::Tx<'_>, _, out: &mut Vec<Item>| {
            crate::sent::settle(tx, self.sid, &gone, out)
        };
        self.d.write_items(settle).unwrap();
        row.item_id
    }

    /// The echo of its message `row` comes after all.
    pub fn reads_late(&self, row: &str) {
        let item = |c: &rusqlite::Connection| femme_store::items::get_item(c, self.sid, row);
        let old = self.d.store.read(item).unwrap().unwrap();
        let b: Value = serde_json::from_str(old.body.as_deref().unwrap()).unwrap();
        let echo = b["echo"].as_str().unwrap();
        let echo = item_of(self.sid, echo, &json!({ "text": b["text"] }));
        let pair = |tx: &mut femme_store::Tx<'_>, _, out: &mut Vec<Item>| {
            crate::sent::reconcile(tx, self.sid, &echo, out)
        };
        assert!(self.d.write_items(pair).unwrap());
    }

    /// Another process runs the chat from now on, without anybody having seen the last one end.
    pub fn runs_in(&self, name: &str) {
        let saved = json!({ "run": name }).to_string();
        let set = |tx: &mut femme_store::Tx<'_>, _| tx.set_agent_state(self.sid, 0, &saved);
        self.d.write(set).unwrap();
    }

    pub fn does_not_read(&self) {
        *self.unread.lock().unwrap() = true;
    }

    /// Esc right after sending, in its own chat: the newest message and its turn go.
    pub fn gives_back(&self) {
        let page = |c: &rusqlite::Connection| femme_store::items::page_items(c, self.sid, None, 50);
        let items = self.d.store.read(page).unwrap();
        let mark = items
            .iter()
            .find_map(|i| Some((i, crate::sent::read_row(i)?)));
        let (mark, row) = mark.unwrap();
        let gone = self.d.write_items(|tx, _, _| {
            tx.delete_item(self.sid, &row)?;
            tx.delete_item(self.sid, &mark.item_id)
        });
        gone.unwrap();
        let idle = |s: &mut Session| s.status = SessionStatus::Idle;
        self.d.update(self.sid, idle).unwrap();
        taken_back(&self.d, self.sid);
    }

    pub fn reads(&self) {
        *self.unread.lock().unwrap() = false;
    }

    pub fn got(&self) -> Vec<Got> {
        self.got.lock().unwrap().clone()
    }

    /// Waits until the agent was handed `n` messages, and gives back the last one.
    pub async fn nth(&self, n: usize) -> Got {
        until(|| self.got().len() >= n).await;
        let got = self.got();
        assert_eq!(got.len(), n, "{got:#?}");
        got[n - 1].clone()
    }

    pub fn says(&self, text: &str) {
        let body = json!({ "text": text });
        let kind = ItemKind::AssistantMessage;
        row(&self.d, self.sid, &new_id(), kind, body);
    }

    /// Says `text` and ends its turn on it.
    pub fn answers(&self, text: &str) {
        self.says(text);
        self.ends(json!("EndTurn"));
    }

    pub fn ends(&self, stop: Value) {
        let run = self.d.store.read(|c| Ok(crate::sent::run_of(c, self.sid)));
        let body = json!({ "stop": stop, "run": run.unwrap() });
        row(&self.d, self.sid, &new_id(), ItemKind::TurnEnd, body);
        let idle = |s: &mut Session| s.status = SessionStatus::Idle;
        self.d.update(self.sid, idle).unwrap();
        rounds::turn_ended(&self.d, self.sid);
    }

    /// `/clear` in its chat: every item goes, and the numbers start again.
    pub fn clears(&self) {
        let gone = self
            .d
            .write_items(|tx, _, _| tx.delete_items(self.sid).map(drop));
        gone.unwrap();
    }

    /// A message that comes into its chat from outside this view.
    pub fn hears(&self, text: &str) {
        let body = json!({ "text": text });
        row(&self.d, self.sid, &new_id(), ItemKind::UserMessage, body);
    }
}

pub(super) struct Pair {
    pub d: Arc<Daemon>,
    pub opus: Lead,
    pub astra: Lead,
    pub dir: tempfile::TempDir,
}

fn folder() -> tempfile::TempDir {
    let mut dir = tempfile::Builder::new();
    dir.prefix("femmed-o-").tempdir_in("/tmp").unwrap()
}

fn daemon(home: &Path) -> Arc<Daemon> {
    let mut cfg = Config::from_vars([("HOME".to_string(), home.display().to_string())]);
    cfg.state_dir = home.join("state");
    cfg.runtime_dir = home.join("rt");
    // no `claude` on it: nobody is asked whose a message is
    cfg.tool_path = Some(home.join("bin").display().to_string());
    Daemon::open(cfg).unwrap()
}

impl Pair {
    pub fn new() -> Pair {
        let dir = folder();
        let d = daemon(dir.path());
        let opus = Lead::sit(&d, "opus", Agent::Claude);
        let astra = Lead::sit(&d, "astra", Agent::Codex);
        Pair {
            d,
            opus,
            astra,
            dir,
        }
    }

    /// The daemon dies as it stands, whatever it was in the middle of, and another one starts on
    /// what it left on the disk. `edit` may change `org.json` before that.
    pub fn killed(&self, edit: impl FnOnce(&mut Value)) -> Pair {
        let dir = folder();
        let (from, to) = (self.dir.path().join("state"), dir.path().join("state"));
        std::fs::create_dir_all(&to).unwrap();
        for f in std::fs::read_dir(&from).unwrap().map(Result::unwrap) {
            if f.file_type().unwrap().is_file() {
                std::fs::copy(f.path(), to.join(f.file_name())).unwrap();
            }
        }
        let org = to.join("org.json");
        let mut v = serde_json::from_slice(&std::fs::read(&org).unwrap()).unwrap();
        edit(&mut v);
        std::fs::write(&org, v.to_string()).unwrap();
        let d = daemon(dir.path());
        let opus = Lead::attend(&d, self.opus.sid);
        let astra = Lead::attend(&d, self.astra.sid);
        Pair {
            d,
            opus,
            astra,
            dir,
        }
    }

    /// Another agent behind the chat `sid`.
    pub fn attends(&self, sid: Sid) -> Lead {
        Lead::attend(&self.d, sid)
    }

    /// The manager of the desk, who has a chat from now on.
    pub fn desk(&self) -> Lead {
        let key = self
            .d
            .org
            .read(|st| st.person("desk").unwrap().seats[0].key.clone());
        Lead::sit_at(&self.d, "desk", &key, Agent::Claude)
    }

    pub async fn post(&self, what: &str, body: Value) -> (u16, Value) {
        let path = format!("{PREFIX}/{what}");
        let (status, said) = call(&self.d, "POST", &path, &body.to_string()).await;
        (status, serde_json::from_str(&said).unwrap())
    }

    pub async fn does(&self, what: &str, body: Value) -> Value {
        let (status, said) = self.post(what, body).await;
        assert_eq!(status, 200, "{what}: {said}");
        said
    }

    pub async fn turn_to(&self, to: &str) {
        self.does("talk", json!({ "person": WHO, "to": to })).await;
    }

    /// The user's message, to whom the switch stands on.
    pub async fn say(&self, text: &str) -> Value {
        self.does("say", json!({ "person": WHO, "text": text }))
            .await
    }

    /// Where the switch stands, as the apps read it.
    pub fn to(&self) -> String {
        let v = view(&self.d);
        let all = v["people"].as_array().unwrap();
        let p = all.iter().find(|p| p["id"] == WHO).unwrap();
        p["to"].as_str().unwrap().to_owned()
    }

    pub fn talks(&self) -> Vec<Value> {
        let v = view(&self.d);
        v["talks"][WHO].as_array().cloned().unwrap_or_default()
    }

    pub fn round(&self, id: &Value) -> Value {
        let v = view(&self.d);
        let all = v["rounds"][WHO].as_array().unwrap();
        all.iter().find(|r| r["id"] == *id).unwrap().clone()
    }

    /// A round both have answered.
    pub async fn round_answered(&self, text: &str) -> Value {
        self.turn_to(solo::FIGHT).await;
        let (o, a) = (self.opus.got().len(), self.astra.got().len());
        let id = self.say(text).await["round"].clone();
        self.opus.nth(o + 1).await;
        self.astra.nth(a + 1).await;
        self.opus.answers(&form("opus would cache it"));
        self.astra.answers(&form("astra would delete it"));
        until(|| self.round(&id)["stage"] == "open").await;
        id
    }
}

/// An answer to a round.
pub(super) fn form(pitch: &str) -> String {
    format!("## Counterpoint\n- none\n\n## Pitch\n- {pitch}")
}

pub(super) async fn until(done: impl Fn() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("it did not come to that in five seconds");
}

/// Where `parts` stand in `text`: every one of them once, in this order.
#[track_caller]
pub(super) fn once_in_order(text: &str, parts: &[&str]) {
    let mut last = 0;
    for p in parts {
        assert_eq!(text.matches(p).count(), 1, "{p:?} once in:\n{text}");
        let at = text.find(p).unwrap();
        assert!(at >= last, "{p:?} is out of order in:\n{text}");
        last = at;
    }
}

#[tokio::test]
async fn what_a_lead_missed_goes_with_its_next_message_and_only_once() {
    let p = Pair::new();
    p.turn_to("opus").await;
    p.say("paint it green").await;
    // nothing was said before, so nothing stands in front of it
    assert!(p.opus.nth(1).await.before.is_none());
    p.opus.answers("green it is");
    p.say("and the door").await;
    p.opus.nth(2).await;
    p.opus.answers("the door too");
    // typed into its own chat, outside this view
    p.opus.hears("the roof as well");
    p.opus.answers("and the roof");

    // moving the switch wakes nobody
    p.turn_to("astra").await;
    assert!(p.astra.got().is_empty());
    p.say("what colour is the door").await;
    let first = p.astra.nth(1).await;
    // the message itself is the user's words and nothing else
    assert_eq!(first.text, "what colour is the door");
    let record = first.before.unwrap();
    once_in_order(
        &record,
        &[
            RECORD,
            "paint it green",
            "green it is",
            "and the door",
            "the door too",
            "the roof as well",
            "and the roof",
            RECORD_END,
        ],
    );
    p.astra.answers("green");

    // told once: the next one brings nothing
    p.say("thanks").await;
    assert!(p.astra.nth(2).await.before.is_none());
    p.astra.answers("welcome");

    // straight back to the first: only what that one missed
    p.turn_to("opus").await;
    p.say("anything else").await;
    let back = p.opus.nth(3).await.before.unwrap();
    once_in_order(&back, &["what colour is the door", "thanks", "welcome"]);
    assert!(!back.contains("paint it green"), "{back}");
    p.opus.answers("the fence");

    // and what is new since, without what was told already
    p.turn_to("astra").await;
    p.say("so").await;
    let news = p.astra.nth(3).await.before.unwrap();
    once_in_order(&news, &["anything else", "the fence"]);
    assert!(!news.contains("the door too"), "{news}");
}

#[tokio::test]
async fn a_chat_that_was_cleared_is_read_from_its_new_beginning() {
    let p = Pair::new();
    p.turn_to("opus").await;
    for i in 1..=3 {
        p.say(&format!("old question {i}")).await;
        p.opus.nth(i).await;
        p.opus.answers("an old answer");
    }
    p.turn_to("astra").await;
    p.say("hello").await;
    assert!(p.astra.nth(1).await.before.is_some());
    p.astra.answers("hi");

    p.opus.clears();
    p.turn_to("opus").await;
    p.say("a new question").await;
    p.opus.nth(4).await;
    p.opus.answers("a new answer");
    p.turn_to("astra").await;
    p.say("and you").await;
    let before = p.astra.nth(2).await.before.unwrap();
    once_in_order(&before, &["a new question", "a new answer"]);
    p.astra.answers("me too");

    // as far as it was told of the new chat, not of the old one
    p.say("fine").await;
    assert!(p.astra.nth(3).await.before.is_none());
    p.turn_to("opus").await;
    p.say("and the fence").await;
    p.opus.nth(5).await;
    p.opus.answers("leave it bare");
    p.turn_to("astra").await;
    p.say("well").await;
    let before = p.astra.nth(4).await.before.unwrap();
    once_in_order(&before, &["and the fence", "leave it bare"]);
    assert!(!before.contains("a new question"), "{before}");
}

#[tokio::test]
async fn a_chat_cleared_long_ago_is_read_again_past_the_old_numbers() {
    let p = Pair::new();
    p.turn_to("opus").await;
    p.say("an old question").await;
    p.opus.nth(1).await;
    p.opus.answers("an old answer");
    p.turn_to("astra").await;
    p.say("hello").await;
    p.astra.nth(1).await;
    p.astra.answers("hi");

    // more was said in the new chat than the old one held
    p.opus.clears();
    p.turn_to("opus").await;
    for i in 1..=4 {
        p.say(&format!("new question {i}")).await;
        p.opus.nth(i + 1).await;
        p.opus.answers("a new answer");
    }
    p.turn_to("astra").await;
    p.say("and you").await;
    let before = p.astra.nth(2).await.before.unwrap();
    let all: Vec<String> = (1..=4).map(|i| format!("new question {i}")).collect();
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    once_in_order(&before, &all);
}

#[tokio::test]
async fn two_quick_messages_bring_the_record_once() {
    let p = Pair::new();
    p.turn_to("opus").await;
    p.say("paint it green").await;
    p.opus.nth(1).await;
    p.opus.answers("green it is");
    p.turn_to("astra").await;
    let (a, b) = tokio::join!(p.say("first"), p.say("second"));
    assert!(a["talk"].is_string() && b["talk"].is_string());
    until(|| p.astra.got().len() == 2).await;
    let told = |g: &&Got| g.before.is_some();
    assert_eq!(p.astra.got().iter().filter(told).count(), 1);
}

#[tokio::test]
async fn a_record_that_never_arrived_is_given_again() {
    let p = Pair::new();
    p.turn_to("opus").await;
    p.say("paint it green").await;
    p.opus.nth(1).await;
    p.opus.answers("green it is");
    p.turn_to("astra").await;

    // two messages wait at the agent, the first with the record; it is refused later
    p.astra.does_not_read();
    p.say("first").await;
    assert!(p.astra.nth(1).await.before.is_some());
    p.say("second").await;
    assert!(p.astra.nth(2).await.before.is_none(), "it waits: told once");
    p.astra.refuses("first");
    p.astra.reads();
    p.say("third").await;
    let before = p.astra.nth(3).await.before.unwrap();
    once_in_order(&before, &["paint it green", "green it is"]);

    // that one arrived, so it is told
    p.say("fourth").await;
    assert!(p.astra.nth(4).await.before.is_none());
}

#[tokio::test]
async fn a_message_sent_again_from_the_lead_s_own_chat_brings_no_record() {
    let p = Pair::new();
    p.turn_to("opus").await;
    p.say("paint it green").await;
    p.opus.nth(1).await;
    p.opus.answers("green it is");
    p.turn_to("astra").await;
    p.astra.does_not_read();
    p.say("first").await;
    assert!(p.astra.nth(1).await.before.is_some());
    let row = p.astra.refuses("first");

    p.astra.reads();
    p.d.resend(p.astra.sid, &row).await.unwrap();
    assert!(p.astra.nth(2).await.before.is_none());
    p.say("second").await;
    let before = p.astra.nth(3).await.before.unwrap();
    once_in_order(&before, &["paint it green", "green it is"]);
}

#[tokio::test]
async fn a_message_that_begins_with_a_path_is_answered_like_any_other() {
    let p = Pair::new();
    p.turn_to("opus").await;
    p.say("paint it green").await;
    p.opus.nth(1).await;
    p.opus.answers("green it is");
    p.turn_to("astra").await;
    let path = "/srv/house/door.txt says blue";
    p.say(path).await;
    let got = p.astra.nth(1).await;
    assert_eq!(got.text, path);
    once_in_order(&got.before.unwrap(), &["paint it green", "green it is"]);
    p.astra.answers("it is old");
    let t = p.talks().last().unwrap().clone();
    assert_eq!((&t["text"], &t["state"]), (&json!(path), &json!("done")));
    assert_eq!(t["said"][0]["text"], "it is old");

    p.turn_to("opus").await;
    p.say("so").await;
    let before = p.opus.nth(2).await.before.unwrap();
    once_in_order(&before, &[path, "it is old"]);
}

#[tokio::test]
async fn a_message_taken_back_in_the_lead_s_own_chat_ends_its_talk_and_its_record() {
    let p = Pair::new();
    p.turn_to("opus").await;
    p.say("paint it green").await;
    p.opus.nth(1).await;
    p.opus.answers("green it is");
    p.turn_to("astra").await;
    let talk = p.say("what colour").await["talk"].clone();
    assert!(p.astra.nth(1).await.before.is_some());
    solo::hear(&p.d, p.astra.sid);
    assert_eq!(p.talks().last().unwrap()["state"], "working");

    p.astra.gives_back();
    let t = p.talks().last().unwrap().clone();
    assert_eq!((&t["id"], &t["state"]), (&talk, &json!("stopped")));
    assert_eq!(t["text"], "what colour", "it is not lost");
    // the record went with it, so it is given again
    p.does("again", json!({ "talk": talk })).await;
    let before = p.astra.nth(2).await.before.unwrap();
    once_in_order(&before, &["paint it green", "green it is"]);
}

#[tokio::test]
async fn a_round_taken_back_in_one_chat_opens_with_the_other_answer() {
    let p = Pair::new();
    let id = p.say("an idea").await["round"].clone();
    p.opus.nth(1).await;
    p.astra.nth(1).await;
    p.opus.answers(&form("opus would cache it"));
    p.astra.gives_back();
    until(|| p.round(&id)["stage"] == "open").await;
    assert_eq!(p.round(&id)["sides"]["astra"]["state"], "failed");
}

#[tokio::test]
async fn a_message_the_user_moved_elsewhere_does_not_come_back() {
    let p = Pair::new();
    p.turn_to("opus").await;
    p.say("the lease of the flat").await;
    p.opus.nth(1).await;
    solo::hear(&p.d, p.opus.sid);
    let offer = json!({ "from": p.opus.sid.to_string(), "to": "desk", "why": "it is theirs" });
    let offer = p.does("move", offer).await["id"].clone();
    let desk = p.desk();
    p.does("offer", json!({ "id": offer, "go": true })).await;
    assert!(desk.nth(1).await.text.starts_with("the lease of the flat"));
    assert!(p.talks().is_empty());

    p.opus.ends(json!("Interrupted"));
    solo::hear(&p.d, p.opus.sid);
    assert!(p.talks().is_empty(), "{:#?}", p.talks());
    p.turn_to("astra").await;
    p.say("hello").await;
    assert!(p.astra.nth(1).await.before.is_none());
}

#[tokio::test]
async fn a_message_moved_before_it_was_sent_is_not_sent() {
    let p = Pair::new();
    p.turn_to("opus").await;
    p.opus.is_busy();
    p.say("the lease of the flat").await;
    p.opus.was_asked().await;
    let offer = json!({ "from": p.opus.sid.to_string(), "to": "desk", "why": "it is theirs" });
    let offer = p.does("move", offer).await["id"].clone();
    let desk = p.desk();
    p.does("offer", json!({ "id": offer, "go": true })).await;
    assert!(desk.nth(1).await.text.starts_with("the lease of the flat"));
    *p.opus.busy.lock().unwrap() = None;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(p.opus.got().is_empty() && p.talks().is_empty());
}

#[tokio::test]
async fn a_lead_that_cannot_start_does_not_stop_a_message_for_the_other() {
    let p = Pair::new();
    p.turn_to("opus").await;
    // no chat, and no program here to start one with
    p.d.org.change(|st| {
        let who = st.people.iter_mut().find(|p| p.id == WHO).unwrap();
        who.seats.iter_mut().find(|s| s.key == "astra").unwrap().sid = None;
    });
    p.say("paint it green").await;
    assert_eq!(p.opus.nth(1).await.text, "paint it green");
    p.turn_to(solo::FIGHT).await;
    let both = json!({ "person": WHO, "text": "an idea" });
    assert_eq!(p.post("say", both).await.0, 502);
}

#[tokio::test]
async fn a_message_said_twice_under_one_id_is_taken_once() {
    let p = Pair::new();
    for to in ["opus", solo::FIGHT] {
        let had = p.opus.got().len();
        p.turn_to(to).await;
        let id = femme_proto::OpId::new().to_string();
        let body = json!({ "person": WHO, "text": "paint it green", "id": id });
        let (a, b) = tokio::join!(p.does("say", body.clone()), p.does("say", body.clone()));
        assert_eq!(a, b);
        assert_eq!(p.does("say", body).await, a);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(p.opus.got().len(), had + 1);
        p.opus.answers("green it is");
    }
    // the same words under another id are another message
    p.turn_to("opus").await;
    let had = p.opus.got().len();
    p.say("paint it green").await;
    p.opus.nth(had + 1).await;
}

#[tokio::test]
async fn a_message_with_only_a_file_is_taken() {
    let p = Pair::new();
    let blob = p.d.write(|tx, _| tx.put_blob_bytes(b"a picture")).unwrap();
    let hex: String = blob.iter().map(|b| format!("{b:02x}")).collect();
    let file = json!([{ "name": "door.png", "blob": hex }]);
    p.turn_to("opus").await;
    let body = json!({ "person": WHO, "text": "", "files": file });
    p.does("say", body).await;
    assert!(p.opus.nth(1).await.text.contains("door.png"));
    p.opus.answers("a door");
    let t = p.talks().last().unwrap().clone();
    assert_eq!(
        (&t["files"], &t["state"]),
        (&json!(["door.png"]), &json!("done"))
    );
    assert_eq!(p.talks().len(), 1);
    let nothing = json!({ "person": WHO, "text": " " });
    assert_eq!(p.post("say", nothing).await.0, 400);
}

#[tokio::test]
async fn an_answer_to_a_blind_round_is_held_back_until_the_other_has_answered() {
    let p = Pair::new();
    let id = p.say("an idea").await["round"].clone();
    p.opus.nth(1).await;
    p.astra.nth(1).await;
    p.opus.answers(&form("a secret of opus"));
    until(|| p.round(&id)["sides"]["opus"]["state"] == "ready").await;

    // the user turns to the one who still thinks, and to the other and back
    p.turn_to("astra").await;
    p.say("by the way").await;
    let got = p.astra.nth(2).await;
    assert!(got.before.is_none(), "{got:#?}");
    p.turn_to("opus").await;
    p.say("to opus alone").await;
    p.opus.nth(2).await;
    p.opus.answers("said to the user alone");
    p.turn_to("astra").await;
    p.say("still there?").await;
    let got = p.astra.nth(3).await;
    let seen = got.before.unwrap_or_default();
    assert!(!seen.contains("a secret of opus"), "{seen}");
    // the apps do not show it either
    assert!(!view(&p.d).to_string().contains("a secret of opus"));
}

#[tokio::test]
async fn a_shot_is_held_back_and_a_finished_round_is_told() {
    let p = Pair::new();
    let id = p.round_answered("an idea").await;
    p.does("fight", json!({ "round": id })).await;
    let shown = p.astra.nth(2).await;
    assert!(shown.text.contains("opus would cache it"), "{shown:#?}");
    p.opus.nth(2).await;
    p.opus.answers("- a shot of opus");

    p.turn_to("astra").await;
    p.say("by the way").await;
    let before = p.astra.nth(3).await.before.unwrap_or_default();
    assert!(!before.contains("a shot of opus"), "{before}");
    // its own chat had the first answer with the fight already
    assert!(!before.contains("opus would cache it"), "{before}");
}

#[tokio::test]
async fn a_round_without_a_fight_is_told_once_it_is_open() {
    let p = Pair::new();
    p.round_answered("an idea").await;
    p.turn_to("astra").await;
    p.say("and now").await;
    let before = p.astra.nth(2).await.before.unwrap();
    once_in_order(&before, &["opus would cache it"]);
}

#[tokio::test]
async fn a_lead_that_cannot_answer_keeps_the_switch_and_the_message() {
    let p = Pair::new();
    p.turn_to("astra").await;
    p.say("paint it green").await;
    p.astra.nth(1).await;
    p.astra.answers("green it is");
    p.turn_to("opus").await;

    // it does not even take the message
    *p.opus.down.lock().unwrap() = Some("its process is gone".into());
    let talk = p.say("and the door").await["talk"].clone();
    until(|| p.talks().last().unwrap()["state"] == "failed").await;
    let t = p.talks().last().unwrap().clone();
    assert_eq!((&t["id"], &t["text"]), (&talk, &json!("and the door")));
    assert_eq!(t["why"], "its process is gone");
    assert_eq!(p.to(), "opus");
    assert_eq!(p.astra.got().len(), 1, "the other lead never gets it");

    // said again it goes to the same lead, with the record that did not arrive the first time
    *p.opus.down.lock().unwrap() = None;
    p.does("again", json!({ "talk": talk })).await;
    let got = p.opus.nth(1).await;
    assert_eq!(got.text, "and the door");
    once_in_order(&got.before.unwrap(), &["paint it green", "green it is"]);

    // it reads the message and is at its limit
    let limit = "You've hit your limit";
    p.opus.says(limit);
    p.opus.ends(json!({ "Error": limit }));
    let t = p.talks().last().unwrap().clone();
    assert_eq!((&t["state"], &t["why"]), (&json!("failed"), &json!(limit)));
    assert_eq!(t["text"], "and the door");
    // the reason stands there once, not as an answer too
    assert_eq!(t["said"], json!([]));
    assert_eq!(p.to(), "opus");
    assert_eq!(p.astra.got().len(), 1);

    // the other lead learns that it was asked and not answered
    p.turn_to("astra").await;
    p.say("you then").await;
    let before = p.astra.nth(2).await.before.unwrap();
    assert!(before.contains("and the door") && before.contains(limit));
}

#[tokio::test]
async fn after_a_worker_s_report_a_lead_speaks_in_the_talk_once_and_in_its_place() {
    let p = Pair::new();
    let id = p.round_answered("an idea").await;
    p.does("run", json!({ "round": id, "winner": "opus" }))
        .await;
    p.opus.nth(2).await;
    p.opus.answers("a worker is on it");
    until(|| p.round(&id)["notes"].as_array().unwrap().len() == 1).await;

    p.say("how is it going").await;
    p.opus.nth(3).await;
    p.opus.answers("half way");
    let report = "[from FEMME chat abc123 \"worker\"; answer with: femmed send abc123] built";
    p.opus.hears(report);
    p.opus.says("The worker is back.");
    p.opus.answers("It is built and I looked at it.");
    p.say("show me").await;
    p.opus.nth(4).await;
    p.opus.answers("here");
    // every end of a turn reads the chat again
    rounds::turn_ended(&p.d, p.opus.sid);
    rounds::turn_ended(&p.d, p.opus.sid);

    let talks = p.talks();
    let asked: Vec<_> = talks.iter().map(|t| t["text"].as_str().unwrap()).collect();
    assert_eq!(asked, ["how is it going", "", "show me"]);
    let whole = view(&p.d).to_string();
    for once in ["The worker is back.", "It is built and I looked at it."] {
        assert_eq!(whole.matches(once).count(), 1, "{once}");
    }
    // the report is between the two chats, and not under the round either
    assert!(!whole.contains("abc123"));
    assert_eq!(p.round(&id)["notes"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn an_open_round_stays_usable_when_the_switch_moves() {
    let p = Pair::new();
    let id = p.round_answered("an idea").await;
    p.does(
        "keep",
        json!({ "round": id, "line": "opus:pitch:0", "on": true }),
    )
    .await;
    p.turn_to("opus").await;
    p.say("a word with you").await;
    p.opus.nth(2).await;
    p.opus.answers("yes");
    p.does(
        "keep",
        json!({ "round": id, "line": "astra:pitch:0", "on": true }),
    )
    .await;
    assert_eq!(p.round(&id)["kept"].as_array().unwrap().len(), 2);
    // the one who is not on the switch can still be picked, and the switch goes along
    p.does("run", json!({ "round": id, "winner": "astra" }))
        .await;
    let run = p.astra.nth(2).await;
    assert!(run.text.contains("opus would cache it") && run.text.contains("astra would delete it"));
    assert_eq!(p.to(), "astra");
}

#[tokio::test]
async fn the_switch_and_the_talks_are_there_after_a_restart() {
    let p = Pair::new();
    p.turn_to("opus").await;
    p.say("paint it green").await;
    p.opus.nth(1).await;
    p.opus.answers("green it is");
    let again = Org::load(&p.dir.path().join("state"), p.dir.path());
    again.read(|st| {
        assert_eq!(st.alone(WHO), Some("opus"));
        assert_eq!(st.talks[WHO][0].said[0].text, "green it is");
    });
}

#[test]
fn a_test_s_workers_stay_in_the_test_s_folder() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("org");
    std::fs::create_dir_all(root.join("work/deep")).unwrap();
    let real = dir.path().join("checkout");
    std::fs::create_dir_all(&real).unwrap();
    std::os::unix::fs::symlink(&real, root.join("work/link")).unwrap();
    let mut org = Org::load(dir.path(), dir.path());
    let may = |org: &Org, cwd: &Path| org.fenced(&cwd.display().to_string()).is_ok();
    // the user's own daemon has no fence
    assert!(may(&org, &real));
    (org.root, org.test) = (root.clone(), true);
    assert!(may(&org, &root.join("work")) && may(&org, &root.join("work/deep")));
    for out in [
        real.clone(),
        root.join("../checkout"),
        root.join("work/link"),
        root.join("not there"),
    ] {
        assert!(!may(&org, &out), "{}", out.display());
    }
    let why = org.fenced(&real.display().to_string()).unwrap_err();
    assert!(why
        .to_string()
        .contains(&root.join("work").display().to_string()));

    // and a lead is told so
    let st = org.read(|st| st.people.clone());
    let p = st.iter().find(|p| p.id == WHO).unwrap();
    people::furnish(&org, p, &p.seats[0], &st).unwrap();
    let told = std::fs::read_to_string(root.join(WHO).join(&p.seats[0].key).join("CLAUDE.md"));
    assert!(told.unwrap().contains("test copy of FEMME"));
}
