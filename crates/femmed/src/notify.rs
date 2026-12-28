//! Phone pushes through ntfy.sh, on attention transitions (replaces server/notify.sh's 5 s poll):
//! `blocked` → "needs you" priority 5, `done` → "finished" priority 3, nothing otherwise.
//! One push per session per 10 s at most.
//! A post has a 10 s timeout, and one that fails is not repeated, except a question's (`needs you`,
//! `asks you`): that one is sent again a few times ([`AGAIN`]) while the chat still waits
//! ([`Standing`]), and never twice ([`arrived`]).
//!
//! ntfy.sh takes 250 messages a day from one address and refuses the rest (429) until the next day.
//! The last of them are not spent on turns that just ended ([`Turn::kept`], [`spare`]): a question
//! still gets through. When the day is used up all the same, one push says at the start of the next
//! how many chats wait ([`missed`]).
//!
//! A chat that asked and was neither answered nor looked at since is not pushed as `asks you` again
//! for an hour ([`ASKED_FOR`]).
//!
//! A transition goes to the box's own `NTFY_TOPIC` and to every phone that registered an ntfy
//! topic (`Req::PushRegister`) whose rules let it through ([`wants`]). The registrations are read
//! from the store again before each fan-out: `femmed devices revoke` runs in another process, and
//! a revoked phone must stop getting pushes at once.
//!
//! A chat the user sits in ([`Here`]) needs no push: its `finished` is dropped, and its `asks you`
//! waits ([`Late`]) until they answer (no push), leave, or five minutes are over.
//!
//! Claude's own words go the same way ([`Notifier::claude_push`]): Claude Code's `PushNotification`
//! tool only delivers through Remote Control, which a FEMME chat does not have.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::here::{Here, Shows};
use crate::hub::ClientId;
use crate::router::asks::Ending;
use chrono::Timelike;
use femme_proto::rpc::{PushPlatform, PushRules};
use femme_proto::state::Attention;
use femme_proto::Sid;
use femme_store::{push, sessions::get_session, Push, Store};

mod missed;

pub const DEBOUNCE: Duration = Duration::from_secs(10);
const NTFY: &str = "https://ntfy.sh/";

/// In bytes: a title that reads as one on a phone (ntfy refuses one over 1,024), and what ntfy still
/// takes as a message's text (4,096). A question may be any length.
const TITLE_MAX: usize = 240;
const MESSAGE_MAX: usize = 4000;

/// The waits before a question's push that failed is sent again; after the last one it is given up.
const AGAIN: [Duration; 4] = [
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(240),
];
/// How long a question of a chat the user sits in waits for their answer before the phone hears of it.
const LATE: Duration = Duration::from_secs(5 * 60);
/// The questions that wait, for the next daemon.
pub(crate) const LATE_FILE: &str = "push-late.json";

/// ntfy's code for a day that is used up; its other 429s pass.
const DAY_USED_UP: u64 = 42908;

/// What is said of a turn that ended and asks nothing: the one push that can be missed, since the
/// chat shows it and nothing waits for the user.
const FINISHED: &str = "finished";
/// What is said of one that ended with an error.
const FAILED: &str = "failed";
/// What is said of one that asks in plain text, and its priority.
const ASKS: &str = "asks you";
const ASKS_AT: u8 = 5;
/// How long an `asks you` stands for the chat's next ones, while the user did not look.
const ASKED_FOR: Duration = Duration::from_secs(60 * 60);

/// The day's last messages, which a turn does not take that others began and that only finished.
const KEPT: u64 = 150;
/// The same when that turn may have asked.
const KEPT_UNSURE: u64 = 100;
/// The same for the user's own turn.
const KEPT_OWN: u64 = 40;
/// The very last ones: for sure questions alone, not even for what looks like one while the router
/// is silent.
const KEPT_TO_ASK: u64 = 20;
/// How long ntfy's count of the messages left is used before it is asked again.
const LEFT_FOR: Duration = Duration::from_secs(60);

/// A turn that ended, as far as a push goes.
#[derive(Clone, Copy)]
pub struct Turn {
    pub ending: Ending,
    /// A worker's or a manager's turn that the user did not begin.
    pub woken: bool,
}

impl From<Ending> for Turn {
    fn from(ending: Ending) -> Turn {
        Turn {
            ending,
            woken: false,
        }
    }
}

impl Turn {
    /// How many of the day's messages must be left over for others when no sure question ended it.
    fn kept(self) -> u64 {
        match (self.ending, self.woken) {
            (Ending::Unread, _) => KEPT_TO_ASK,
            (Ending::Finished, true) => KEPT,
            (_, true) => KEPT_UNSURE,
            (_, false) => KEPT_OWN,
        }
    }
}

/// What ntfy says of the day's messages from this address.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Day {
    left: u64,
    /// When it starts a new count, in unix seconds.
    again: Option<i64>,
}

/// ntfy's last word on the day, and when it was asked. `None` in it: it did not say.
type Left = Arc<tokio::sync::Mutex<Option<(Instant, Option<Day>)>>>;

/// The apps ask here how the phone's pushes stand ([`Notifier::day`]).
pub(crate) const API: &str = "/api/push";

/// What to say for a transition, if anything. Pure.
pub fn decide(prev: Attention, next: Attention) -> Option<(&'static str, u8)> {
    if prev == next {
        return None;
    }
    match next {
        Attention::Blocked => Some(("needs you", 5)),
        Attention::Done => Some((FINISHED, 3)),
        Attention::None => None,
    }
}

/// [`decide`] for a turn whose last words ask the user something (`asks`): its `finished` is said
/// as `asks you`, at the priority of `needs you`, since the chat waits for an answer all the
/// same. Pure.
pub fn decide_asks(prev: Attention, next: Attention, asks: bool) -> Option<(&'static str, u8)> {
    match decide(prev, next) {
        Some((FINISHED, _)) if asks => Some((ASKS, ASKS_AT)),
        said => said,
    }
}

/// The deep link a phone's push opens: the session's chat in the FEMME app.
pub fn session_link(sid: Sid) -> String {
    format!("femme://session/{sid}")
}

/// Whether a phone with `rules` is pushed that session `sid` became `next`, at local hour `hour`.
/// Pure.
pub fn wants(rules: &PushRules, sid: Sid, next: Attention, hour: u8) -> bool {
    let kind = match next {
        Attention::Blocked => rules.blocked,
        Attention::Done => rules.done,
        Attention::None => false,
    };
    kind && allowed(rules, sid, hour)
}

/// [`wants`] for a push that is, or may be, a question or not. A turn that ended with one is both: a
/// phone that takes only `needs you` gets it, and so does one that takes only `finished`. Pure.
fn wants_push(rules: &PushRules, sid: Sid, next: Attention, question: bool, hour: u8) -> bool {
    wants(rules, sid, next, hour) || question && wants(rules, sid, Attention::Blocked, hour)
}

/// Whether a phone with `rules` is pushed Claude's own message from session `sid`
/// ([`Notifier::claude_push`]) at local hour `hour`. Pure.
pub fn wants_claude(rules: &PushRules, sid: Sid, hour: u8) -> bool {
    rules.claude && allowed(rules, sid, hour)
}

/// The session is not muted and the hour is not quiet.
fn allowed(rules: &PushRules, sid: Sid, hour: u8) -> bool {
    !rules.muted.contains(&sid) && !rules.quiet.is_some_and(|q| quiet(q, hour))
}

/// Whether `hour` falls in `[from, to)`, which wraps midnight when `from > to`.
fn quiet((from, to): (u8, u8), hour: u8) -> bool {
    if from <= to {
        (from..to).contains(&hour)
    } else {
        hour >= from || hour < to
    }
}

/// The longest message of Claude's that is pushed, in chars.
const CLAUDE_PUSH_MAX: usize = 300;

/// What was last told of a session.
#[derive(Clone, Copy)]
struct Told {
    attention: Attention,
    /// When it last changed to something worth a push ([`DEBOUNCE`]).
    at: Instant,
    /// Counts its attention's changes.
    change: u64,
}

type Last = Arc<Mutex<HashMap<Sid, Told>>>;

/// A question a push tells of. The push is sent again only while it stands.
#[derive(Clone)]
struct Standing {
    sid: Sid,
    attention: Attention,
    change: u64,
    last: Last,
    store: Option<Arc<Store>>,
}

impl Standing {
    /// The chat still waits, and `phone` (a phone's topic) still wants to hear of it: it may have
    /// been revoked, or the session muted, since.
    fn holds(&self, phone: Option<&str>) -> bool {
        let told = self.last.lock().unwrap().get(&self.sid).copied();
        if told.is_none_or(|t| t.change != self.change) {
            return false;
        }
        let Some(store) = &self.store else {
            return true;
        };
        // not every way a chat goes on tells the notifier
        if let Ok(Some(s)) = store.read(|c| get_session(c, self.sid)) {
            if s.attention != self.attention {
                return false;
            }
        }
        let (Some(topic), Ok(regs)) = (phone, store.read(push::push_list)) else {
            return true;
        };
        let hour = chrono::Local::now().hour() as u8;
        regs.iter()
            .any(|r| r.token == topic && wants_push(&r.rules, self.sid, self.attention, true, hour))
    }
}

/// The questions whose push waits because the user sits in the chat: each with the chat's label.
#[derive(Default)]
struct Late {
    /// What tells one wait from the next of the same chat.
    waits: BTreeMap<Sid, (u64, String)>,
    count: u64,
    /// Kept here, so that a restart loses none.
    file: Option<PathBuf>,
}

impl Late {
    /// Chat `sid` waits; `None` when it did already.
    fn add(&mut self, sid: Sid, label: &str) -> Option<u64> {
        if self.waits.contains_key(&sid) {
            return None;
        }
        self.count += 1;
        self.waits.insert(sid, (self.count, label.to_owned()));
        self.save();
        Some(self.count)
    }

    /// Ends the wait `n` of chat `sid`, or whichever it has. Whether there was one.
    fn end(&mut self, sid: Sid, n: Option<u64>) -> bool {
        let there = self.has(sid, n);
        if there {
            self.waits.remove(&sid);
            self.save();
        }
        there
    }

    fn has(&self, sid: Sid, n: Option<u64>) -> bool {
        let wait = self.waits.get(&sid);
        wait.is_some_and(|(m, _)| n.is_none_or(|n| n == *m))
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        let waits = self.waits.iter();
        let all = waits.map(|(sid, (_, label))| (sid.to_string(), label));
        keep(file, &all.collect::<BTreeMap<_, _>>());
    }
}

/// Writes what is known of chats that wait for the user, by chat, to `file`.
fn keep(file: &Path, chats: &impl serde::Serialize) {
    let tmp = file.with_extension("json.tmp");
    let text = serde_json::to_vec(chats).unwrap_or_default();
    if let Err(e) = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, file)) {
        tracing::warn!(%e, "the questions that wait for the user are not saved");
    }
}

/// One push to one topic.
struct Out {
    topic: String,
    title: String,
    message: String,
    priority: u8,
    /// ntfy's tap target.
    click: Option<String>,
}

#[derive(Clone)]
pub struct Notifier {
    topic: Option<String>,
    /// The ntfy server, ending in `/`.
    base: String,
    client: reqwest::Client,
    left: Left,
    last: Last,
    again: Vec<Duration>,
    /// The phones' registrations, as last read from `store`.
    regs: Arc<Mutex<Vec<Push>>>,
    store: Option<Arc<Store>>,
    /// What the user has in front of them.
    pub(crate) here: Arc<Here>,
    late: Arc<Mutex<Late>>,
    /// [`LATE`], and how often a wait looks whether the user is still there.
    late_for: (Duration, Duration),
    /// When a chat's `asks you` last went out that the user has not looked at.
    asked: Arc<Mutex<HashMap<Sid, Instant>>>,
    /// When the user last looked at a chat or wrote in it. Only changed under `asked`'s lock.
    seen: Arc<Mutex<HashMap<Sid, Instant>>>,
    missed: Arc<Mutex<missed::Missed>>,
    pause: missed::Pause,
}

impl Notifier {
    /// `topic` empty → the box's own pushes are logged, not sent (same as an unset NTFY_TOPIC).
    pub fn new(topic: Option<String>) -> Notifier {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .expect("reqwest client");
        Notifier {
            topic: topic.filter(|t| !t.is_empty()),
            base: NTFY.into(),
            client,
            left: Left::default(),
            last: Last::default(),
            again: AGAIN.to_vec(),
            regs: Arc::default(),
            store: None,
            here: Arc::default(),
            late: Arc::default(),
            late_for: (LATE, Duration::from_secs(1)),
            asked: Arc::default(),
            seen: Arc::default(),
            missed: Arc::default(),
            pause: missed::PAUSE,
        }
    }

    /// Posts to another ntfy server than ntfy.sh (`NTFY_URL`, a test's stub). Empty keeps ntfy.sh.
    pub fn with_base(mut self, base: impl Into<String>) -> Notifier {
        let base: String = base.into();
        if !base.is_empty() {
            self.base = format!("{}/", base.trim_end_matches('/'));
        }
        self
    }

    /// Reads the phones' registrations from `store`, now and before each fan-out.
    pub fn with_store(mut self, store: Arc<Store>) -> Notifier {
        self.store = Some(store);
        self.reload();
        self
    }

    /// Keeps the questions that wait for the user in `file`, and those a used-up day took no push
    /// of next to it.
    pub(crate) fn with_late(self, file: PathBuf) -> Notifier {
        self.missed.lock().unwrap().file = Some(Self::missed_file(&file));
        self.late.lock().unwrap().file = Some(file);
        self
    }

    /// Sends the questions that waited when the last daemon ended: nobody knows whether the user is
    /// still there.
    pub(crate) fn send_late(&self) {
        self.load_missed();
        let file = self.late.lock().unwrap().file.clone();
        let Some(text) = file.and_then(|f| std::fs::read(f).ok()) else {
            return;
        };
        let waits: BTreeMap<String, String> = serde_json::from_slice(&text).unwrap_or_default();
        for (sid, label) in waits {
            if let Ok(sid) = sid.parse() {
                self.late_now(sid, &label);
            }
        }
        // last: rather one sent twice than one lost
        self.late.lock().unwrap().save();
    }

    /// The user sent chat `sid` a message with app `client`. The agent reads it later, when they
    /// may have left the chat.
    pub(crate) fn wrote(&self, client: ClientId, sid: Sid) {
        self.here.wrote(client, sid, Instant::now());
        self.answered(sid);
    }

    /// The user wrote in chat `sid`: what it asked is answered.
    pub(crate) fn answered(&self, sid: Sid) {
        self.late.lock().unwrap().end(sid, None);
        self.looked(sid);
    }

    /// App `client` shows this from now on.
    pub(crate) fn shows(&self, client: ClientId, shows: Shows) {
        if let Some(sid) = shows.chat() {
            self.looked(sid);
        }
        self.here.says(client, shows, Instant::now());
    }

    /// The user has seen what chat `sid` asked.
    fn looked(&self, sid: Sid) {
        {
            let mut asked = self.asked.lock().unwrap();
            asked.remove(&sid);
            self.seen.lock().unwrap().insert(sid, Instant::now());
        }
        self.missed.lock().unwrap().forget(sid);
    }

    /// Whether the user has seen chat `sid` since its question was pushed at `began`. ntfy's word on
    /// the push may come after their answer.
    fn seen_since(&self, sid: Sid, began: Instant) -> bool {
        let seen = self.seen.lock().unwrap().get(&sid).copied();
        seen.is_some_and(|t| t >= began)
    }

    /// The question of chat `sid`, pushed at `began`, holds back its next ones from now on, unless the
    /// user has seen it meanwhile.
    fn stands(&self, sid: Sid, began: Instant) {
        let mut asked = self.asked.lock().unwrap();
        if !self.seen_since(sid, began) {
            asked.insert(sid, Instant::now());
        }
    }

    /// Whether chat `sid` was pushed as `asks you` a while ago and the user has not looked since.
    fn asked_before(&self, sid: Sid) -> bool {
        let asked = self.asked.lock().unwrap().get(&sid).copied();
        asked.is_some_and(|t| t.elapsed() < ASKED_FOR) && !self.here.shown(sid, Instant::now())
    }

    /// The question of chat `sid`, which the user has in front of them, waits for their answer.
    fn wait(&self, sid: Sid, label: &str) {
        let Some(n) = self.late.lock().unwrap().add(sid, label) else {
            return;
        };
        tracing::info!(%sid, "push waits: the user is in the chat");
        let (me, label) = (self.clone(), label.to_owned());
        tokio::spawn(async move {
            let (most, tick) = me.late_for;
            let began = Instant::now();
            while began.elapsed() < most && me.here.shown(sid, Instant::now()) {
                tokio::time::sleep(tick).await;
                if !me.late.lock().unwrap().has(sid, Some(n)) {
                    return;
                }
            }
            if me.late.lock().unwrap().end(sid, Some(n)) {
                me.late_now(sid, &label);
            }
        });
    }

    /// Sends a question that waited, unless its chat is closed.
    fn late_now(&self, sid: Sid, label: &str) {
        let row = self.store.as_ref().and_then(|s| {
            let row = s.read(|c| get_session(c, sid)).ok()?;
            Some(row.filter(|s| s.closed.is_none()))
        });
        if row == Some(None) {
            return;
        }
        // seen in the app it is no longer marked, and still not answered
        let marked = row.flatten().map_or(Attention::Done, |s| s.attention);
        let question = self.standing(sid, marked);
        let hour = chrono::Local::now().hour() as u8;
        let text = format!("{ASKS} ({label})");
        let say = (label.to_owned(), text, ASKS_AT);
        self.send(
            (sid, label),
            say,
            Attention::Done,
            hour,
            Ending::Asks.into(),
            Some((ASKS, question)),
        );
    }

    /// The question of chat `sid`, which the store has as `marked`. After a restart nothing was told
    /// yet, and a send that fails is tried again only for what was.
    fn standing(&self, sid: Sid, marked: Attention) -> Standing {
        let mut last = self.last.lock().unwrap();
        let told = last.entry(sid).or_insert(Told {
            attention: marked,
            at: Instant::now() - DEBOUNCE,
            change: 0,
        });
        Standing {
            sid,
            attention: marked,
            change: told.change,
            last: self.last.clone(),
            store: self.store.clone(),
        }
    }

    /// Reads the registrations again (after a register or an unregister). A failed read keeps
    /// the ones it had.
    pub fn reload(&self) {
        let Some(store) = &self.store else { return };
        match store.read(push::push_list) {
            Ok(regs) => *self.regs.lock().unwrap() = regs,
            Err(e) => tracing::warn!(%e, "push registrations not read"),
        }
    }

    /// Replaces the registrations (a notifier without a store).
    pub fn set_registrations(&self, regs: Vec<Push>) {
        *self.regs.lock().unwrap() = regs;
    }

    /// Call on every session attention change; `label` names the session in the push
    /// (its label, name or handle).
    pub fn attention(&self, sid: Sid, label: &str, next: Attention) {
        self.attention_asks(sid, label, None, next, Ending::Finished);
    }

    /// [`Notifier::attention`] for a turn whose last words were read ([`Ending`]): the `finished` of
    /// one that asks is said as `asks you`, at the priority of `needs you`, since the chat waits for
    /// an answer all the same; that of one that may ask is sent on a day nearly used up too.
    /// `asked` is what a blocked chat asks: its start is in the title, the whole of it in the
    /// message.
    pub fn attention_asks(
        &self,
        sid: Sid,
        label: &str,
        asked: Option<&str>,
        next: Attention,
        turn: impl Into<Turn>,
    ) {
        let hour = chrono::Local::now().hour() as u8;
        self.attention_at(sid, label, asked, next, hour, turn);
    }

    /// [`Notifier::attention`] at local hour `hour`.
    pub(crate) fn attention_at(
        &self,
        sid: Sid,
        label: &str,
        asked: Option<&str>,
        next: Attention,
        hour: u8,
        turn: impl Into<Turn>,
    ) {
        let turn = turn.into();
        let asks = turn.ending == Ending::Asks;
        let (msg, change) = {
            let mut g = self.last.lock().unwrap();
            let now = Instant::now();
            let told = g.get(&sid).copied().unwrap_or(Told {
                attention: Attention::None,
                at: now - DEBOUNCE,
                change: 0,
            });
            let (prev, at) = (told.attention, told.at);
            let change = told.change + u64::from(prev != next);
            let d = decide_asks(prev, next, asks);
            let told = Told {
                attention: next,
                at: if d.is_some() { now } else { at },
                change,
            };
            g.insert(sid, told);
            let msg = d.filter(|_| now.duration_since(at) >= DEBOUNCE || prev == Attention::None);
            (msg, change)
        };
        let Some((text, priority)) = msg else { return };
        let failed = text == FINISHED && turn.ending == Ending::Failed;
        let said = if failed { FAILED } else { text };
        if next == Attention::Done && self.here.writing(sid, Instant::now()) {
            match asks {
                true => self.wait(sid, label),
                false => tracing::info!(%sid, "push held back: the user is in the chat"),
            }
            return;
        }
        let (title, message) = match asked {
            Some(q) => (format!("{label}: {q}"), format!("{said}: {q}")),
            None => (label.to_string(), format!("{said} ({label})")),
        };
        let question = (text != FINISHED).then(|| Standing {
            sid,
            attention: next,
            change,
            last: self.last.clone(),
            store: self.store.clone(),
        });
        if text == ASKS && self.asked_before(sid) {
            tracing::info!(%sid, "push held back: the chat's last question was not looked at");
            return;
        }
        let say = (title, message, priority);
        self.send(
            (sid, label),
            say,
            next,
            hour,
            turn,
            question.map(|q| (text, q)),
        );
    }

    /// Sends a title, a message and its priority to everyone who wants it. `question`: what it is
    /// called, and what it asks.
    fn send(
        &self,
        (sid, label): (Sid, &str),
        (title, message, priority): (String, String, u8),
        next: Attention,
        hour: u8,
        turn: Turn,
        question: Option<(&str, Standing)>,
    ) {
        let may_ask = question.is_some() || turn.ending != Ending::Finished;
        self.reload();
        let phones: Vec<String> = self
            .regs
            .lock()
            .unwrap()
            .iter()
            .filter(|r| {
                r.platform == PushPlatform::Ntfy && wants_push(&r.rules, sid, next, may_ask, hour)
            })
            .map(|r| r.token.clone())
            .collect();
        if self.topic.is_none() {
            tracing::info!(%sid, "ntfy (no topic): a push is not sent");
        }
        // A phone's push opens the session when tapped (the app registers the `femme` scheme).
        let own = self.topic.iter().map(|t| (t.clone(), None));
        let phones = phones.into_iter().map(|t| (t, Some(session_link(sid))));
        let outs: Vec<Out> = own
            .chain(phones)
            .map(|(topic, click)| Out {
                topic,
                title: title.clone(),
                message: message.clone(),
                priority,
                click,
            })
            .collect();
        if outs.is_empty() {
            return;
        }
        let Some((text, question)) = question else {
            self.report(sid, outs, turn);
            return;
        };
        said(sid, text, outs.len());
        for out in outs {
            self.ask(out, question.clone(), label.to_owned());
        }
    }

    /// Pushes what Claude asked to tell the user (its `PushNotification` call in session `sid`):
    /// `title` names the session, `message` is Claude's text. Goes to the box's topic and to every
    /// phone whose rules allow Claude's messages (`claude`, its mute and quiet hours hold). Never
    /// debounced: the caller sends one per call. `Err` says why nothing arrived.
    pub async fn claude_push(
        &self,
        sid: Sid,
        title: &str,
        message: &str,
    ) -> Result<(), &'static str> {
        let hour = chrono::Local::now().hour() as u8;
        self.claude_push_at(sid, title, message, hour).await
    }

    /// [`Notifier::claude_push`] at local hour `hour`.
    pub(crate) async fn claude_push_at(
        &self,
        sid: Sid,
        title: &str,
        message: &str,
        hour: u8,
    ) -> Result<(), &'static str> {
        self.reload();
        let (phones, wanting): (usize, Vec<String>) = {
            let regs = self.regs.lock().unwrap();
            let ntfy = regs.iter().filter(|r| r.platform == PushPlatform::Ntfy);
            (
                ntfy.clone().count(),
                ntfy.filter(|r| wants_claude(&r.rules, sid, hour))
                    .map(|r| r.token.clone())
                    .collect(),
            )
        };
        let topics: Vec<String> = self.topic.iter().cloned().chain(wanting).collect();
        if topics.is_empty() {
            return Err(if phones == 0 {
                "no phone registered"
            } else {
                "muted or quiet hours"
            });
        }
        let message: String = message.trim().chars().take(CLAUDE_PUSH_MAX).collect();
        said(sid, "claude", topics.len());
        let mut sent = false;
        // ponytail: one after the other, the caller waits for all; join them if a box has many phones
        for topic in topics {
            let out = Out {
                topic,
                title: title.to_owned(),
                message: message.clone(),
                priority: 4,
                click: Some(session_link(sid)),
            };
            sent |= post(&self.client, &self.base, out.body()).await == Outcome::Taken;
        }
        sent.then_some(()).ok_or("ntfy refused it")
    }

    /// A push about no chat, to the box's own topic and to every phone that takes any push of chats and
    /// has no quiet hours now.
    pub(crate) fn tell_all(&self, title: &str, message: &str, priority: u8) {
        self.reload();
        let hour = chrono::Local::now().hour() as u8;
        let takes = |r: &&Push| {
            let rules = &r.rules;
            r.platform == PushPlatform::Ntfy
                && (rules.blocked || rules.done)
                && !rules.quiet.is_some_and(|q| quiet(q, hour))
        };
        let phones: Vec<String> = {
            let regs = self.regs.lock().unwrap();
            regs.iter().filter(takes).map(|r| r.token.clone()).collect()
        };
        let topics: Vec<String> = self.topic.iter().cloned().chain(phones).collect();
        tracing::info!(kind = "alert", topics = topics.len(), "push");
        for topic in topics {
            let out = Out {
                topic,
                title: title.to_owned(),
                message: message.to_owned(),
                priority,
                click: None,
            };
            let (client, base) = (self.client.clone(), self.base.clone());
            tokio::spawn(async move { post(&client, &base, out.body()).await });
        }
    }

    /// A push to the box's own topic only (the owner's alerts).
    pub fn push(&self, title: String, message: String, priority: u8) {
        let Some(topic) = self.topic.clone() else {
            tracing::info!("ntfy (no topic): an alert is not sent");
            return;
        };
        let out = Out {
            topic,
            title,
            message,
            priority,
            click: None,
        };
        tracing::info!(kind = "alert", topics = 1, "push");
        let (client, base) = (self.client.clone(), self.base.clone());
        tokio::spawn(async move { post(&client, &base, out.body()).await });
    }

    /// What the apps show of the day's messages: how many are `left`, whether they are nearly or all
    /// used up (`low`: fewer than the last ones, which are for questions alone), and when ntfy starts
    /// `again` (unix seconds). All null when no push goes anywhere or the server does not count.
    pub(crate) async fn day(&self) -> serde_json::Value {
        self.reload();
        let ntfy = |r: &Push| r.platform == PushPlatform::Ntfy;
        let pushes = self.topic.is_some() || self.regs.lock().unwrap().iter().any(ntfy);
        let day = match pushes {
            true => day(&self.client, &self.base, &self.left).await,
            false => None,
        };
        serde_json::json!({
            "left": day.map(|d| d.left),
            "low": day.map(|d| d.left < KEPT_TO_ASK),
            "again": day.and_then(|d| d.again),
        })
    }

    /// Posts the push of a turn that ended without a sure question, each in its own task: a failure
    /// is logged and touches no other push. Not sent when ntfy has no more messages left today than
    /// are kept for others.
    fn report(&self, sid: Sid, outs: Vec<Out>, turn: Turn) {
        let kept = turn.kept();
        let kind = match turn.ending {
            Ending::Finished => FINISHED,
            Ending::Failed => FAILED,
            _ => "unsure",
        };
        let (client, base, left) = (self.client.clone(), self.base.clone(), self.left.clone());
        let task = async move {
            if !spare(&client, &base, &left, kept).await {
                tracing::info!(%sid, kind, "push held back: the day is nearly used up");
                return;
            }
            said(sid, kind, outs.len());
            for out in outs {
                let (client, base) = (client.clone(), base.clone());
                tokio::spawn(async move { post(&client, &base, out.body()).await });
            }
        };
        tokio::spawn(task);
    }

    /// Posts a question's push in its own task, and again while ntfy did not take it and the
    /// `question` stands.
    fn ask(&self, out: Out, question: Standing, label: String) {
        let (client, base, again) = (self.client.clone(), self.base.clone(), self.again.clone());
        let me = self.clone();
        let began = Instant::now();
        tokio::spawn(async move {
            // a chat that is blocked may ask again
            let asked = |q: &Standing| {
                if q.attention != Attention::Blocked {
                    me.stands(q.sid, began);
                }
            };
            let phone = out.click.is_some().then_some(out.topic.as_str());
            let body = out.body();
            // an attempt ntfy may have taken without our hearing of it
            let mut unclear = false;
            let mut waits = again.into_iter();
            loop {
                let there = match unclear {
                    true => arrived(&client, &base, &body, began.elapsed()).await,
                    false => Some(false),
                };
                match there {
                    Some(true) => return asked(&question),
                    Some(false) => match post(&client, &base, body.clone()).await {
                        Outcome::Taken => return asked(&question),
                        Outcome::DayOver => {
                            asked(&question);
                            if !me.seen_since(question.sid, began) {
                                me.missed(question.sid, &label, question.attention);
                                // looked at just now, before there was anything to forget
                                if me.seen_since(question.sid, began) {
                                    me.missed.lock().unwrap().forget(question.sid);
                                }
                            }
                            return;
                        }
                        Outcome::Refused => return,
                        Outcome::Unclear => unclear = true,
                        Outcome::Missed => {}
                    },
                    // it may be there: a second copy is worse than another wait
                    None => {}
                }
                let Some(wait) = waits.next() else { break };
                tokio::time::sleep(wait).await;
                if !question.holds(phone) {
                    return;
                }
            }
            tracing::warn!(sid = %question.sid, "a question's push is given up: ntfy did not take it");
        });
    }
}

impl Out {
    /// ntfy's JSON, the title and message cut to what it takes.
    fn body(&self) -> serde_json::Value {
        let mut body = serde_json::json!({ "topic": self.topic, "title": cut(&self.title, TITLE_MAX),
            "message": cut(&self.message, MESSAGE_MAX), "priority": self.priority });
        if let Some(click) = &self.click {
            body["click"] = click.as_str().into();
        }
        body
    }
}

/// The log's line for a push that goes out, so that a day's messages can be counted. Never what it
/// says, nor a topic's name.
fn said(sid: Sid, kind: &str, topics: usize) {
    tracing::info!(%sid, kind, topics, "push");
}

/// Whether ntfy has more than `kept` messages left today. A server that does not
/// say how many are left (a user's own) has them.
async fn spare(client: &reqwest::Client, base: &str, left: &Left, kept: u64) -> bool {
    let day = day(client, base, left).await;
    day.is_none_or(|d| d.left > kept)
}

/// ntfy's word on the day, asked once a minute at most.
async fn day(client: &reqwest::Client, base: &str, left: &Left) -> Option<Day> {
    let mut known = left.lock().await;
    if let Some((_, day)) = known.filter(|(at, _)| at.elapsed() < LEFT_FOR) {
        return day;
    }
    let day = ask_day(client, base).await;
    *known = Some((Instant::now(), day));
    if let Some(d) = day.filter(|d| d.left <= KEPT) {
        tracing::info!(
            left = d.left,
            "ntfy's day is running out: turns that just ended are held back"
        );
    }
    day
}

async fn ask_day(client: &reqwest::Client, base: &str) -> Option<Day> {
    let answer = client.get(format!("{base}v1/account")).send().await.ok()?;
    let account: serde_json::Value = answer.json().await.ok()?;
    let stats = &account["stats"];
    Some(Day {
        left: stats["messages_remaining"].as_u64()?,
        again: stats["reset_at"].as_i64(),
    })
}

/// `text` in at most `max` bytes, ending in an ellipsis when something was cut.
fn cut(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max - '…'.len_utf8();
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", text[..end].trim_end())
}

/// What became of a post.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Outcome {
    Taken,
    /// The day is used up.
    DayOver,
    /// ntfy will not take it later either: the push is wrong.
    Refused,
    /// It did not reach ntfy, or ntfy is busy.
    Missed,
    /// No clear answer (a timeout, a 5xx): ntfy may have it.
    Unclear,
}

/// Posts one push; a failure is logged, without the topic: whoever knows it can read the pushes.
async fn post(client: &reqwest::Client, base: &str, body: serde_json::Value) -> Outcome {
    let priority = &body["priority"];
    match client.post(base).json(&body).send().await {
        Ok(r) if r.status().is_success() => Outcome::Taken,
        Ok(r) => {
            let status = r.status();
            let said: Option<serde_json::Value> = r.json().await.ok();
            let code = said.and_then(|v| v["code"].as_u64());
            tracing::warn!(%status, code, %priority, "ntfy push failed");
            match status.as_u16() {
                // one that does not say why counts as the day's end
                429 if code.is_some_and(|c| c != DAY_USED_UP) => Outcome::Missed,
                429 => Outcome::DayOver,
                500.. => Outcome::Unclear,
                _ => Outcome::Refused,
            }
        }
        Err(e) => {
            tracing::warn!(%e, %priority, "ntfy push failed");
            if e.is_connect() {
                Outcome::Missed
            } else {
                Outcome::Unclear
            }
        }
    }
}

/// Whether ntfy has the push `body` among its topic's messages of the last `ago`; `None` when it
/// does not say.
async fn arrived(
    client: &reqwest::Client,
    base: &str,
    body: &serde_json::Value,
    ago: Duration,
) -> Option<bool> {
    let topic = body["topic"].as_str()?;
    let url = format!("{base}{topic}/json?poll=1&since={}s", ago.as_secs() + 5);
    let answer = client.get(url).send().await.ok()?;
    let lines = answer.error_for_status().ok()?.text().await.ok()?;
    // ntfy trims what it takes
    let same = |m: &serde_json::Value, field: &str| {
        let text = |v: &serde_json::Value| v[field].as_str().unwrap_or_default().trim().to_owned();
        text(m) == text(body)
    };
    Some(lines.lines().any(|l| {
        serde_json::from_str::<serde_json::Value>(l)
            .is_ok_and(|m| ["title", "message", "click"].iter().all(|f| same(&m, f)))
    }))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    #[test]
    fn transitions() {
        assert_eq!(
            decide(Attention::None, Attention::Blocked),
            Some(("needs you", 5))
        );
        assert_eq!(
            decide(Attention::Blocked, Attention::Done),
            Some(("finished", 3))
        );
        assert_eq!(decide(Attention::Blocked, Attention::Blocked), None);
        // a turn that closed with a question to the user waits like a blocked one
        assert_eq!(
            decide_asks(Attention::None, Attention::Done, true),
            Some(("asks you", 5))
        );
        assert_eq!(
            decide_asks(Attention::None, Attention::Done, false),
            Some(("finished", 3))
        );
        assert_eq!(
            decide_asks(Attention::None, Attention::Blocked, true),
            Some(("needs you", 5))
        );
        assert_eq!(decide_asks(Attention::Done, Attention::Done, true), None);
        assert_eq!(decide(Attention::Done, Attention::None), None);
    }

    #[tokio::test]
    async fn debounce_per_session() {
        let n = Notifier::new(None);
        let sid = femme_proto::Id(1);
        // first blocked: sent (logged); flip to done within 10 s: suppressed by the debounce
        n.attention(sid, "x", Attention::Blocked);
        let g = n.last.lock().unwrap();
        assert_eq!(g[&sid].attention, Attention::Blocked);
    }

    fn rules(blocked: bool, done: bool) -> PushRules {
        PushRules {
            blocked,
            done,
            claude: true,
            ..PushRules::default()
        }
    }

    #[test]
    fn rules_pick_the_transition() {
        let sid = femme_proto::Id(1);
        let both = rules(true, true);
        assert!(wants(&both, sid, Attention::Blocked, 12));
        assert!(wants(&both, sid, Attention::Done, 12));
        assert!(!wants(&both, sid, Attention::None, 12));
        assert!(wants(&rules(true, false), sid, Attention::Blocked, 12));
        assert!(!wants(&rules(true, false), sid, Attention::Done, 12));
        assert!(!wants(&rules(false, true), sid, Attention::Blocked, 12));
        assert!(wants(&rules(false, true), sid, Attention::Done, 12));
        assert!(!wants(&PushRules::default(), sid, Attention::Blocked, 12));
        // a turn that ended by asking goes to a phone that takes either; a `finished` does not
        let done = |r: &PushRules, question| wants_push(r, sid, Attention::Done, question, 12);
        assert!(done(&rules(true, false), true) && !done(&rules(true, false), false));
        assert!(done(&rules(false, true), true) && done(&rules(false, true), false));
        assert!(!done(&rules(false, false), true));
        // Claude's own message has its own switch, under the same mute and quiet hours
        assert!(wants_claude(&both, sid, 12));
        assert!(!wants_claude(
            &PushRules {
                claude: false,
                ..both.clone()
            },
            sid,
            12
        ));
        assert!(!wants_claude(
            &PushRules {
                muted: vec![sid],
                ..both.clone()
            },
            sid,
            12
        ));
        assert!(!wants_claude(
            &PushRules {
                quiet: Some((22, 6)),
                ..both
            },
            sid,
            23
        ));
    }

    #[test]
    fn muted_sessions_are_never_pushed() {
        let (a, b) = (femme_proto::Id(1), femme_proto::Id(2));
        let r = PushRules {
            muted: vec![a],
            ..rules(true, true)
        };
        assert!(!wants(&r, a, Attention::Blocked, 12));
        assert!(wants(&r, b, Attention::Blocked, 12));
    }

    #[test]
    fn quiet_hours_wrap_midnight() {
        let sid = femme_proto::Id(1);
        let night = PushRules {
            quiet: Some((23, 7)),
            ..rules(true, true)
        };
        for h in [23, 0, 3, 6] {
            assert!(!wants(&night, sid, Attention::Blocked, h), "{h}h is quiet");
        }
        for h in [7, 12, 22] {
            assert!(wants(&night, sid, Attention::Blocked, h), "{h}h is not");
        }
        let lunch = PushRules {
            quiet: Some((12, 14)),
            ..rules(true, true)
        };
        assert!(!wants(&lunch, sid, Attention::Done, 12));
        assert!(!wants(&lunch, sid, Attention::Done, 13));
        assert!(wants(&lunch, sid, Attention::Done, 14));
        assert!(wants(&lunch, sid, Attention::Done, 11));
        let never = PushRules {
            quiet: Some((5, 5)),
            ..rules(true, true)
        };
        assert!((0..24).all(|h| wants(&never, sid, Attention::Done, h)));
    }

    /// An ntfy stand-in on loopback: every posted body comes out of the channel; a post to the
    /// topic `broken` is answered 500. It does not say how many messages are left.
    pub(crate) fn stub() -> (String, mpsc::Receiver<serde_json::Value>) {
        stub_with(None)
    }

    /// [`stub`] with `left` messages for today on its account page.
    fn stub_with(left: Option<u64>) -> (String, mpsc::Receiver<serde_json::Value>) {
        let (tx, rx) = mpsc::channel();
        let base = stub_by(move |first, body| {
            if first.starts_with("GET /v1/account ") {
                return Some(match left {
                    Some(n) => {
                        let page = serde_json::json!({"stats": {"messages_remaining": n}});
                        (200, page.to_string())
                    }
                    None => (404, String::new()),
                });
            }
            let status = if body["topic"] == "broken" { 500 } else { 200 };
            let _ = tx.send(body.clone());
            Some((status, String::new()))
        });
        (base, rx)
    }

    /// A [`stub_by`] of this test: it ends with the test (each runs on a thread of its own).
    struct Stub {
        at: std::net::SocketAddr,
        over: Arc<AtomicBool>,
    }

    impl Drop for Stub {
        fn drop(&mut self) {
            self.over.store(true, Ordering::SeqCst);
            let _ = std::net::TcpStream::connect(self.at); // it waits for a caller
        }
    }

    thread_local! {
        static STUBS: std::cell::RefCell<Vec<Stub>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    #[test]
    fn a_stub_ends_with_the_test_that_made_it() {
        let here = stub_by(|_, _| None);
        let there = std::thread::spawn(|| stub_by(|_, _| None)).join().unwrap();
        let at = |base: &str| base["http://".len()..].trim_end_matches('/').to_owned();
        let gone = || std::net::TcpStream::connect(at(&there)).is_err();
        assert!((0..500).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            gone()
        }));
        assert!(std::net::TcpStream::connect(at(&here)).is_ok());
    }

    /// An HTTP server on loopback: `answer` gets each request's first line and JSON body (null
    /// without one) and gives the status and text, or nothing to hang up without a word.
    pub(crate) fn stub_by(
        mut answer: impl FnMut(&str, &serde_json::Value) -> Option<(u16, String)> + Send + 'static,
    ) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        let base = format!("http://{at}/");
        let over = Arc::new(AtomicBool::new(false));
        let stub = Stub {
            at,
            over: over.clone(),
        };
        STUBS.with_borrow_mut(|s| s.push(stub));
        std::thread::spawn(move || {
            for conn in l.incoming() {
                let Ok(mut conn) = conn else { return };
                if over.load(Ordering::SeqCst) {
                    return;
                }
                let mut r = BufReader::new(conn.try_clone().unwrap());
                let mut len = 0;
                let mut first = String::new();
                r.read_line(&mut first).unwrap();
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; len];
                r.read_exact(&mut body).unwrap();
                let body = serde_json::from_slice(&body).unwrap_or_default();
                if let Some((status, text)) = answer(&first, &body) {
                    let _ = write!(
                        conn,
                        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                        text.len()
                    );
                }
            }
        });
        base
    }

    /// How a [`flaky`] ntfy treats a post.
    #[derive(Clone, Copy)]
    enum Does {
        Takes,
        /// Takes it and hangs up: the sender hears nothing.
        TakesSilently,
        Fails(u16, &'static str),
    }
    use Does::*;

    /// An ntfy that treats its posts as `script` says, in turn, and takes the ones after that. It
    /// lists what it took. Out of the channel: every post, and whether it was taken.
    fn flaky(script: Vec<Does>) -> (String, mpsc::Receiver<(String, bool)>) {
        let (tx, rx) = mpsc::channel();
        let (mut script, mut took) = (script.into_iter(), Vec::new());
        let base = stub_by(move |first, body| {
            if first.starts_with("GET /") {
                return Some((200, took.join("\n")));
            }
            let does = script.next().unwrap_or(Takes);
            let taken = !matches!(does, Fails(..));
            if taken {
                took.push(body.to_string());
            }
            let _ = tx.send((body["message"].as_str().unwrap().to_owned(), taken));
            match does {
                Takes => Some((200, String::new())),
                TakesSilently => None,
                Fails(status, text) => Some((status, text.to_owned())),
            }
        });
        (base, rx)
    }

    /// A notifier to `base` whose waits are short.
    fn quick(base: String) -> Notifier {
        let mut n = Notifier::new(Some("owner".into())).with_base(base);
        n.again = vec![Duration::from_millis(300); 3];
        n
    }

    /// What is posted until nothing comes for longer than any wait of [`quick`].
    fn posts(rx: &mpsc::Receiver<(String, bool)>) -> Vec<(String, bool)> {
        std::iter::from_fn(|| rx.recv_timeout(Duration::from_millis(1500)).ok()).collect()
    }

    const ID: Sid = femme_proto::Id(1);

    fn blocked(n: &Notifier) {
        n.attention_at(ID, "docs", None, Attention::Blocked, 12, Ending::Finished);
    }

    fn reg(token: &str, rules: PushRules) -> Push {
        Push {
            device: femme_proto::Id(9),
            platform: PushPlatform::Ntfy,
            token: token.into(),
            rules,
            created: 0,
        }
    }

    /// The bodies posted until none comes for a moment, by topic.
    pub(crate) fn drain(
        rx: &mpsc::Receiver<serde_json::Value>,
    ) -> HashMap<String, serde_json::Value> {
        let mut got = HashMap::new();
        while let Ok(v) = rx.recv_timeout(Duration::from_secs(2)) {
            got.insert(v["topic"].as_str().unwrap().to_string(), v);
        }
        got
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_transition_fans_out_to_the_phones_that_want_it() {
        let (base, rx) = stub();
        let n = Notifier::new(Some("owner".into())).with_base(base);
        let (sid, other) = (femme_proto::Id(1), femme_proto::Id(2));
        n.set_registrations(vec![
            reg("broken", rules(true, true)),
            reg("all", rules(true, true)),
            reg("done-only", rules(false, true)),
            reg(
                "muted",
                PushRules {
                    muted: vec![sid],
                    ..rules(true, true)
                },
            ),
            reg(
                "asleep",
                PushRules {
                    quiet: Some((22, 6)),
                    ..rules(true, true)
                },
            ),
            Push {
                platform: PushPlatform::Apns,
                ..reg("apns", rules(true, true))
            },
        ]);
        n.attention_at(
            sid,
            "fix-ci",
            None,
            Attention::Blocked,
            23,
            Ending::Finished,
        );
        let got = drain(&rx);
        let mut topics: Vec<&str> = got.keys().map(String::as_str).collect();
        topics.sort();
        // `broken` was answered 500, and the others were posted all the same
        assert_eq!(topics, ["all", "broken", "owner"]);
        // a phone's push opens the session when tapped; the owner's topic has no click
        assert_eq!(
            got["all"],
            serde_json::json!({"topic": "all", "title": "fix-ci",
                "message": "needs you (fix-ci)", "priority": 5,
                "click": format!("femme://session/{sid}")})
        );
        assert_eq!(
            got["owner"],
            serde_json::json!({"topic": "owner", "title": "fix-ci",
                "message": "needs you (fix-ci)", "priority": 5})
        );

        // the same session again within 10 s: debounced for everyone
        n.attention_at(sid, "fix-ci", None, Attention::Done, 12, Ending::Finished);
        assert!(drain(&rx).is_empty());

        // another session finishing at noon
        n.attention_at(other, "docs", None, Attention::Done, 12, Ending::Finished);
        let got = drain(&rx);
        let mut topics: Vec<&str> = got.keys().map(String::as_str).collect();
        topics.sort();
        assert_eq!(
            topics,
            ["all", "asleep", "broken", "done-only", "muted", "owner"]
        );
        assert_eq!(got["done-only"]["message"], "finished (docs)");
        assert_eq!(got["done-only"]["priority"], 3);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_long_question_is_cut_to_what_ntfy_takes() {
        let (base, rx) = stub();
        let n = Notifier::new(Some("owner".into())).with_base(base);
        // the widest characters are 4 bytes
        let long = "🟪".repeat(2000);
        let blocked = Attention::Blocked;
        n.attention_at(
            femme_proto::Id(1),
            "fix-ci",
            Some(&long),
            blocked,
            12,
            Ending::Finished,
        );
        let got = drain(&rx);
        let of = |field: &str| got["owner"][field].as_str().unwrap().to_owned();
        let (title, message) = (of("title"), of("message"));
        assert!(title.starts_with("fix-ci: 🟪") && title.ends_with('…'));
        assert!(title.len() <= 240, "{} bytes", title.len());
        assert!(message.starts_with("needs you: 🟪") && message.ends_with('…'));
        assert!(
            (3990..=4096).contains(&message.len()),
            "{} bytes",
            message.len()
        );
        assert_eq!(cut("abcdef", 6), "abcdef");
        assert_eq!(cut("abcdefg", 6), "abc…");
        assert_eq!(cut("ab 🟪🟪", 9), "ab…");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_question_is_whole_in_the_message_and_begins_in_the_title() {
        let (base, rx) = stub();
        let n = Notifier::new(Some("owner".into())).with_base(base);
        let q = format!("Which one?\n{}\nthe last line", "an option ".repeat(180));
        let blocked = Attention::Blocked;
        n.attention_at(
            femme_proto::Id(1),
            "fix-ci",
            Some(&q),
            blocked,
            12,
            Ending::Finished,
        );
        let got = drain(&rx);
        assert_eq!(got["owner"]["message"], format!("needs you: {q}"));
        let title = got["owner"]["title"].as_str().unwrap();
        assert!(title.starts_with("fix-ci: Which one?") && title.ends_with('…'));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_days_last_messages_are_not_spent_on_finished() {
        let told = |left| async move {
            let (base, rx) = stub_with(left);
            let n = Notifier::new(Some("owner".into())).with_base(base);
            let id = femme_proto::Id;
            let woken = |ending| Turn {
                ending,
                woken: true,
            };
            n.attention_at(id(1), "a", None, Attention::Done, 12, Ending::Finished);
            n.attention_at(
                id(5),
                "e",
                None,
                Attention::Done,
                12,
                woken(Ending::Finished),
            );
            n.attention_at(id(6), "f", None, Attention::Done, 12, woken(Ending::Unsure));
            n.attention_at(id(7), "g", None, Attention::Done, 12, woken(Ending::Asks));
            n.attention_at(id(8), "h", None, Attention::Done, 12, Ending::Unread);
            n.attention_at(id(9), "i", None, Attention::Done, 12, woken(Ending::Unread));
            n.attention_at(id(2), "b", None, Attention::Done, 12, Ending::Asks);
            n.attention_at(id(3), "c", None, Attention::Blocked, 12, Ending::Finished);
            n.attention_at(id(4), "d", None, Attention::Done, 12, Ending::Unsure);
            n.push("rent".into(), "due tomorrow".into(), 3);
            let said = tokio::task::spawn_blocking(move || {
                let next = || rx.recv_timeout(Duration::from_secs(2)).ok();
                std::iter::from_fn(next).collect::<Vec<_>>()
            });
            let mut said: Vec<String> = said
                .await
                .unwrap()
                .iter()
                .map(|v| v["message"].as_str().unwrap().to_owned())
                .collect();
            said.sort();
            said
        };
        let sent = |ended: &str| -> Vec<String> {
            let ended = ended.chars().map(|c| format!("finished ({c})"));
            let first = ["asks you (b)", "asks you (g)", "due tomorrow"];
            let first = first.into_iter().map(String::from);
            first
                .chain(ended)
                .chain(["needs you (c)".to_owned()])
                .collect()
        };
        // a, d, h: the user's own turns; e, f, i: turns that others began. a and e finished, d and f
        // may ask, h and i look like it and the router was silent
        let left = [
            (Some(151), "adefhi"),
            (Some(150), "adfhi"),
            (Some(101), "adfhi"),
            (Some(100), "adhi"),
            (Some(41), "adhi"),
            (Some(40), "hi"),
            (Some(21), "hi"),
            (Some(20), ""),
            (None, "adefhi"),
        ];
        let got = futures::future::join_all(left.map(|(n, _)| told(n))).await;
        for ((n, ended), got) in left.into_iter().zip(got) {
            assert_eq!(got, sent(ended), "{n:?} left");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_apps_hear_that_the_day_is_nearly_used_up_and_when_it_starts_again() {
        let day = |left: u64| {
            stub_by(move |first, _| {
                assert!(first.starts_with("GET /v1/account "), "{first}");
                let stats =
                    serde_json::json!({"messages_remaining": left, "reset_at": 1_800_000_000});
                Some((200, serde_json::json!({ "stats": stats }).to_string()))
            })
        };
        let of = |left| Notifier::new(Some("owner".into())).with_base(day(left));
        for (left, low) in [(0, true), (19, true), (20, false), (250, false)] {
            let want = serde_json::json!({"left": left, "low": low, "again": 1_800_000_000});
            assert_eq!(of(left).day().await, want);
        }
        let nothing = serde_json::json!({"left": null, "low": null, "again": null});
        // a server that does not count, and a box that pushes nowhere: nobody is asked
        let (base, _rx) = stub();
        let n = Notifier::new(Some("owner".into())).with_base(base);
        assert_eq!(n.day().await, nothing);
        let n = Notifier::new(None).with_base(day(0));
        assert_eq!(n.day().await, nothing);
        // a phone alone is reason enough
        n.set_registrations(vec![reg("phone", rules(true, true))]);
        assert_eq!(n.day().await["left"], 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_question_goes_out_on_a_used_up_day_and_to_a_phone_without_finished() {
        let (base, rx) = stub_with(Some(KEPT_TO_ASK));
        let n = Notifier::new(Some("owner".into())).with_base(base);
        n.set_registrations(vec![
            reg("needs-you", rules(true, false)),
            reg("done-only", rules(false, true)),
            reg("neither", rules(false, false)),
        ]);
        n.attention_at(
            femme_proto::Id(1),
            "docs",
            None,
            Attention::Done,
            12,
            Ending::Asks,
        );
        let got = drain(&rx);
        let mut topics: Vec<&str> = got.keys().map(String::as_str).collect();
        topics.sort();
        assert_eq!(topics, ["done-only", "needs-you", "owner"]);
        assert_eq!(got["needs-you"]["message"], "asks you (docs)");
        assert_eq!(got["needs-you"]["priority"], 5);

        // a turn that only finished is not worth the day's last messages, for anyone
        n.attention_at(
            femme_proto::Id(2),
            "ci",
            None,
            Attention::Done,
            12,
            Ending::Finished,
        );
        assert!(drain(&rx).is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_question_that_failed_is_sent_again_until_it_is_taken() {
        let (base, rx) = flaky(vec![Fails(502, ""), Fails(429, r#"{"code":42901}"#), Takes]);
        let n = quick(base);
        blocked(&n);
        assert_eq!(
            posts(&rx),
            [false, false, true].map(|taken| ("needs you (docs)".to_owned(), taken))
        );

        // ... but not for ever
        let (base, rx) = flaky(vec![Fails(503, ""); 9]);
        let n = quick(base);
        blocked(&n);
        assert_eq!(posts(&rx).len(), 4);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_question_ntfy_took_without_a_word_is_not_sent_twice() {
        let (base, rx) = flaky(vec![TakesSilently]);
        let n = quick(base);
        blocked(&n);
        assert_eq!(posts(&rx).len(), 1);

        // a server that does not show its messages: it may have it
        let (tx, rx) = mpsc::channel();
        let n = quick(stub_by(move |first, _| {
            if first.starts_with("GET /") {
                return Some((403, String::new()));
            }
            let _ = tx.send((String::new(), true));
            None
        }));
        blocked(&n);
        assert_eq!(posts(&rx).len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_used_up_day_and_a_finished_are_not_tried_again() {
        for said in [r#"{"code":42908}"#, ""] {
            let (base, rx) = flaky(vec![Fails(429, said)]);
            let n = quick(base);
            blocked(&n);
            assert_eq!(posts(&rx).len(), 1, "{said}");
        }
        let (base, rx) = flaky(vec![Fails(500, "")]);
        let n = quick(base);
        n.attention_at(ID, "docs", None, Attention::Done, 12, Ending::Finished);
        assert_eq!(posts(&rx).len(), 1);
    }

    /// Chat `sid` goes on and ends asking something.
    fn asks(n: &Notifier, sid: Sid, label: &str) {
        n.attention_at(sid, label, None, Attention::None, 12, Ending::Finished);
        // as if the pause between two pushes were over
        if let Some(t) = n.last.lock().unwrap().get_mut(&sid) {
            t.at -= DEBOUNCE;
        }
        n.attention_at(sid, label, None, Attention::Done, 12, Ending::Asks);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_chat_that_asked_unseen_does_not_ask_again_for_an_hour() {
        let (base, rx) = stub();
        let n = Notifier::new(Some("owner".into())).with_base(base);
        let told = || {
            let said = within(&rx, Duration::from_millis(700));
            // the server hears of a push before the notifier knows that it was taken
            std::thread::sleep(Duration::from_millis(100));
            said
        };
        n.here.came(7);
        let asked = Some("asks you (docs)".to_owned());
        asks(&n, ID, "docs");
        assert_eq!(told(), asked);
        asks(&n, ID, "docs");
        assert_eq!(told(), None);
        // another chat's question, and one that blocks it, go out
        asks(&n, femme_proto::Id(2), "site");
        assert_eq!(told().as_deref(), Some("asks you (site)"));
        n.last.lock().unwrap().get_mut(&ID).unwrap().at -= DEBOUNCE;
        blocked(&n);
        assert_eq!(told().as_deref(), Some("needs you (docs)"));
        // the user looked, or answered, or the hour is over
        n.shows(7, shows(ID, true));
        n.shows(7, shows(femme_proto::Id(3), true));
        asks(&n, ID, "docs");
        assert_eq!(told(), asked);
        n.answered(ID);
        asks(&n, ID, "docs");
        assert_eq!(told(), asked);
        *n.asked.lock().unwrap().get_mut(&ID).unwrap() -= ASKED_FOR;
        asks(&n, ID, "docs");
        assert_eq!(told(), asked);
    }

    /// The user answers while the push is under way, before ntfy's word on it is back: the chat's next
    /// question is not held back as one they have not looked at.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_question_answered_before_ntfy_took_it_does_not_silence_the_next() {
        let (tx, rx) = mpsc::channel();
        let (go, wait) = mpsc::channel::<()>();
        let n = Notifier::new(Some("owner".into())).with_base(stub_by(move |_, body| {
            let _ = tx.send(body["message"].as_str().unwrap().to_owned());
            let _ = wait.recv();
            Some((200, String::new()))
        }));
        let told = || rx.recv_timeout(Duration::from_secs(5)).ok();
        let heard = || {
            go.send(()).unwrap();
            // the notifier hears of it a moment after the server has said it
            std::thread::sleep(Duration::from_millis(300));
        };
        let asked = Some("asks you (docs)".to_owned());
        asks(&n, ID, "docs");
        assert_eq!(told(), asked);
        n.answered(ID);
        heard();
        asks(&n, ID, "docs");
        assert_eq!(told(), asked, "the first one was answered");
        // this one is not
        heard();
        asks(&n, ID, "docs");
        assert_eq!(rx.recv_timeout(Duration::from_millis(700)).ok(), None);
    }

    /// An ntfy whose day is used up until `new` says so, and says it starts `at`. Out of the
    /// channel: what it took.
    fn used_up(
        new: Arc<std::sync::atomic::AtomicBool>,
        at: Option<i64>,
    ) -> (String, mpsc::Receiver<serde_json::Value>) {
        let (tx, rx) = mpsc::channel();
        let base = stub_by(move |first, body| {
            let new = new.load(std::sync::atomic::Ordering::SeqCst);
            if first.starts_with("GET ") {
                let left = if new { 250 } else { 0 };
                let stats = serde_json::json!({"messages_remaining": left, "reset_at": at});
                return Some((200, serde_json::json!({ "stats": stats }).to_string()));
            }
            if !new {
                return Some((429, r#"{"code":42908}"#.to_owned()));
            }
            let _ = tx.send(body.clone());
            Some((200, String::new()))
        });
        (base, rx)
    }

    const SHORT: missed::Pause = missed::Pause {
        start: Duration::from_millis(100),
        unknown: Duration::from_millis(400),
        quiet: Duration::from_millis(100),
    };

    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_day_says_once_how_many_chats_wait() {
        let new = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let at = chrono::Utc::now().timestamp() + 3;
        let (base, rx) = used_up(new.clone(), Some(at));
        let mut n = Notifier::new(Some("owner".into())).with_base(base);
        n.pause = SHORT;
        n.set_registrations(vec![reg("phone", rules(true, true))]);
        let chat = |i| femme_proto::Id(i);
        for (i, label) in [(1, "docs"), (2, "site"), (3, "seen"), (4, "goes on")] {
            asks(&n, chat(i), label);
        }
        tokio::time::sleep(Duration::from_millis(700)).await;
        n.answered(chat(3));
        // others make it go on: the user has still not seen what it asked
        n.attention_at(
            chat(4),
            "goes on",
            None,
            Attention::None,
            12,
            Ending::Finished,
        );
        // held back within the hour, and it still waits
        asks(&n, chat(2), "site");
        new.store(true, std::sync::atomic::Ordering::SeqCst);
        let mut got: Vec<serde_json::Value> = Vec::new();
        while let Ok(v) = rx.recv_timeout(Duration::from_secs(5)) {
            got.push(v);
            if got.len() == 2 {
                break;
            }
        }
        assert!(chrono::Utc::now().timestamp() >= at);
        let topics: Vec<&str> = got.iter().filter_map(|v| v["topic"].as_str()).collect();
        assert_eq!(topics, ["owner", "phone"]);
        for v in &got {
            assert_eq!(v["title"], "3 chats wait for you");
            assert_eq!(v["message"], "docs, goes on, site");
        }
        assert!(rx.recv_timeout(Duration::from_millis(900)).is_err());
        // the next used-up day is waited for again
        new.store(false, std::sync::atomic::Ordering::SeqCst);
        asks(&n, chat(5), "later");
        tokio::time::sleep(Duration::from_millis(300)).await;
        new.store(true, std::sync::atomic::Ordering::SeqCst);
        let v = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(v["title"], "1 chat waits for you");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_day_in_the_quiet_hours_is_told_at_their_end() {
        let new = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (base, rx) = used_up(new.clone(), None);
        let mut n = Notifier::new(Some("owner".into())).with_base(base);
        n.pause = SHORT;
        let phone = |quiet| {
            let rules = PushRules {
                quiet,
                ..rules(true, true)
            };
            vec![reg("phone", rules)]
        };
        n.set_registrations(phone(Some((22, 8))));
        assert!(n.quiet_now(23) && n.quiet_now(7) && !n.quiet_now(8));
        // one that is always quiet has no end to wait for
        n.set_registrations(phone(Some((0, 24))));
        assert!(!n.quiet_now(3));

        // quiet for the test's hour and the ones next to it
        let hour = chrono::Local::now().hour() as u8;
        n.set_registrations(phone(Some(((hour + 23) % 24, (hour + 2) % 24))));
        let (one, two) = (femme_proto::Id(1), femme_proto::Id(2));
        asks(&n, one, "docs");
        asks(&n, two, "site");
        tokio::time::sleep(Duration::from_millis(300)).await;
        new.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(rx.recv_timeout(Duration::from_millis(1500)).is_err());
        // counted at the end of the quiet hours, not at the start of the day
        n.answered(two);
        n.set_registrations(phone(None));
        for _ in 0..2 {
            let v = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(v["title"], "1 chat waits for you");
            assert_eq!(v["message"], "docs");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_missed_questions_outlive_the_daemon() {
        let dir = tempfile::tempdir().unwrap();
        let new = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let far = chrono::Utc::now().timestamp() + 9000;
        let (base, rx) = used_up(new.clone(), Some(far));
        let daemon = || {
            let n = Notifier::new(Some("owner".into())).with_base(base.clone());
            let mut n = n.with_late(dir.path().join(LATE_FILE));
            n.pause = SHORT;
            n
        };
        let n = daemon();
        asks(&n, ID, "docs");
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(rx.try_recv().is_err());
        // the next daemon starts when the new day has begun
        new.store(true, std::sync::atomic::Ordering::SeqCst);
        daemon().send_late();
        let v = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(v["message"], "docs");
        tokio::time::sleep(Duration::from_millis(300)).await;
        daemon().send_late();
        assert!(rx.recv_timeout(Duration::from_millis(700)).is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_question_answered_meanwhile_is_not_sent_again() {
        let (base, rx) = flaky(vec![Fails(500, "")]);
        let n = quick(base);
        blocked(&n);
        assert!(!rx.recv().unwrap().1);
        n.attention_at(ID, "docs", None, Attention::None, 12, Ending::Finished);
        assert!(posts(&rx).is_empty());
    }

    /// The row of a chat that needs the user.
    fn waiting_row() -> femme_proto::state::Session {
        use femme_proto::state::{Agent, Mode, Session, SessionStatus};
        Session {
            id: Sid::default(),
            handle: String::new(),
            rev: 0,
            name: None,
            owner: "board".into(),
            agent: Agent::Claude,
            mode: Mode::Headless,
            cwd: "/".into(),
            label: None,
            agent_sid: None,
            model: None,
            status: SessionStatus::Blocked,
            attention: Attention::Blocked,
            created: 0,
            closed: None,
            permission: None,
            context: None,
            effort: None,
            goal: None,
            bg_tasks: Vec::new(),
            parent: None,
        }
    }

    #[test]
    fn a_question_stands_while_the_row_says_so_and_the_phone_wants_it() {
        let store = Arc::new(Store::open_memory().unwrap());
        let row = waiting_row();
        let sid = store.write(|tx| Ok(tx.insert_session(&row)?.id)).unwrap();
        let device = store
            .write(|tx| tx.enroll_device("phone", &[7; 32], 0))
            .unwrap();
        let register = |rules: PushRules| {
            store
                .write(|tx| tx.push_register(device, PushPlatform::Ntfy, "phone", &rules))
                .unwrap();
        };
        register(rules(true, false));
        let told = Told {
            attention: Attention::Blocked,
            at: Instant::now(),
            change: 1,
        };
        let question = Standing {
            sid,
            attention: Attention::Blocked,
            change: 1,
            last: Arc::new(Mutex::new(HashMap::from([(sid, told)]))),
            store: Some(store.clone()),
        };
        assert!(question.holds(None) && question.holds(Some("phone")));

        // the phone muted the session, or is gone: only the box's own topic still hears of it
        register(PushRules {
            muted: vec![sid],
            ..rules(true, false)
        });
        assert!(question.holds(None) && !question.holds(Some("phone")));
        register(rules(true, false));
        assert!(!question.holds(Some("revoked")));

        // the chat went on without the notifier hearing of it
        store
            .write(|tx| tx.update_session(sid, |s| s.attention = Attention::None))
            .unwrap();
        assert!(!question.holds(None) && !question.holds(Some("phone")));
    }

    /// Of the questions a used-up day took no push of, those count whose chat is still marked, and those
    /// the user had seen and not answered. A phone that muted the chat hears nothing of it.
    #[tokio::test]
    async fn a_missed_question_counts_while_its_chat_is_open_and_not_seen_since() {
        let store = Arc::new(Store::open_memory().unwrap());
        let row = |handle: &str| femme_proto::state::Session {
            handle: handle.into(),
            ..waiting_row()
        };
        let add = |handle| store.write(|tx| Ok(tx.insert_session(&row(handle))?.id));
        let (one, two) = (add("one").unwrap(), add("two").unwrap());
        let device = store
            .write(|tx| tx.enroll_device("phone", &[7; 32], 0))
            .unwrap();
        let muted = PushRules {
            muted: vec![one],
            ..rules(true, false)
        };
        store
            .write(|tx| tx.push_register(device, PushPlatform::Ntfy, "phone", &muted))
            .unwrap();
        let n = Notifier::new(Some("owner".into())).with_base("http://127.0.0.1:9/");
        let n = n.with_store(store.clone());
        let mark = |sid, a| {
            store
                .write(|tx| tx.update_session(sid, |s| s.attention = a))
                .unwrap();
        };
        let counted = || -> Vec<(String, String)> {
            let chats = n.missed.lock().unwrap().chats.clone();
            let outs = n.count(&chats).into_iter();
            outs.map(|o| (o.topic, o.message)).collect()
        };
        let says = |topic: &str, message: &str| (topic.to_owned(), message.to_owned());
        n.missed(one, "one", Attention::Blocked);
        n.missed(two, "two", Attention::Done);
        assert_eq!(counted(), [says("owner", "one, two"), says("phone", "two")]);
        mark(two, Attention::None);
        assert_eq!(counted(), [says("owner", "one")]);
        // it was missed when the user had it in front of them, and left without an answer
        n.missed(two, "two", Attention::None);
        assert_eq!(counted(), [says("owner", "one, two"), says("phone", "two")]);
        store
            .write(|tx| tx.update_session(two, |s| s.closed = Some(1)))
            .unwrap();
        assert_eq!(counted(), [says("owner", "one")]);
        n.answered(one);
        assert!(counted().is_empty());
        // one at work when the push goes is not marked: it is kept, not forgotten
        let mut n = n;
        n.pause = SHORT;
        n.set_registrations(Vec::new());
        store
            .write(|tx| {
                tx.update_session(one, |s| {
                    (s.status, s.attention) =
                        (femme_proto::state::SessionStatus::Working, Attention::None);
                })
            })
            .unwrap();
        n.missed(one, "one", Attention::Done);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(n.missed.lock().unwrap().chats.contains_key(&one));
    }

    /// What concerns no single chat goes to the phones of the app too, not in their quiet hours.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_alert_for_all_reaches_the_phones() {
        let (base, rx) = stub();
        let n = Notifier::new(None).with_base(base);
        let quiet = PushRules {
            quiet: Some((0, 24)),
            ..rules(true, true)
        };
        n.set_registrations(vec![
            reg("phone", rules(true, false)),
            reg("asleep", quiet),
            reg("off", rules(false, false)),
        ]);
        n.tell_all("Codex works again", "text", 3);
        let v = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            (&v["topic"], &v["title"]),
            (&"phone".into(), &"Codex works again".into())
        );
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_ending_that_may_ask_goes_to_a_phone_that_takes_either() {
        let (base, rx) = stub();
        let n = Notifier::new(None).with_base(base);
        n.set_registrations(vec![
            reg("needs-you", rules(true, false)),
            reg("done-only", rules(false, true)),
            reg("neither", rules(false, false)),
        ]);
        n.attention_at(ID, "docs", None, Attention::Done, 12, Ending::Unsure);
        let got = drain(&rx);
        let mut topics: Vec<&str> = got.keys().map(String::as_str).collect();
        topics.sort();
        assert_eq!(topics, ["done-only", "needs-you"]);
        assert_eq!(got["needs-you"]["message"], "finished (docs)");
        assert_eq!(got["needs-you"]["priority"], 3);
    }

    /// A notifier whose waits are short, and the user writing in chat [`ID`] with app 7.
    fn in_the_chat(base: String) -> Notifier {
        let mut n = Notifier::new(Some("owner".into())).with_base(base);
        n.late_for = (Duration::from_secs(3), Duration::from_millis(20));
        n.here.came(7);
        n.here.says(7, shows(ID, true), Instant::now());
        n.here.wrote(7, ID, Instant::now());
        n
    }

    fn shows(sid: Sid, front: bool) -> crate::here::Shows {
        let said = serde_json::json!({"sid": sid.to_string(), "front": front});
        serde_json::from_value(said).unwrap()
    }

    fn done(n: &Notifier, sid: Sid, ending: Ending) {
        n.attention_at(sid, "docs", None, Attention::Done, 12, ending);
    }

    /// The next message posted within `most`.
    fn within(rx: &mpsc::Receiver<serde_json::Value>, most: Duration) -> Option<String> {
        let got = rx.recv_timeout(most).ok()?;
        Some(got["message"].as_str().unwrap().to_owned())
    }

    const SOON: Duration = Duration::from_millis(1500);

    #[tokio::test(flavor = "multi_thread")]
    async fn a_chat_the_user_is_writing_in_does_not_push_that_it_finished() {
        for ending in [Ending::Finished, Ending::Unsure] {
            let (base, rx) = stub();
            let n = in_the_chat(base);
            done(&n, ID, ending);
            assert_eq!(within(&rx, SOON), None, "{ending:?}");
            // another chat does, and one that needs them always does
            done(&n, femme_proto::Id(2), ending);
            assert_eq!(within(&rx, SOON).as_deref(), Some("finished (docs)"));
            n.attention_at(ID, "docs", None, Attention::None, 12, Ending::Finished);
            blocked(&n);
            assert_eq!(within(&rx, SOON).as_deref(), Some("needs you (docs)"));
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_question_waits_for_the_user_who_is_there_and_goes_out_when_they_are_not() {
        let asks = Some("asks you (docs)".to_owned());
        // they do not answer
        let (base, rx) = stub();
        let n = in_the_chat(base);
        done(&n, ID, Ending::Asks);
        assert_eq!(within(&rx, SOON), None, "it waits");
        assert_eq!(within(&rx, Duration::from_secs(4)), asks, "long enough");
        assert_eq!(within(&rx, SOON), None, "once");

        // they answer
        let (base, rx) = stub();
        let n = in_the_chat(base);
        done(&n, ID, Ending::Asks);
        n.answered(ID);
        assert_eq!(within(&rx, Duration::from_secs(4)), None);

        // they go to another chat, or the app is gone
        let leaves: [fn(&Notifier); 2] = [
            |n| {
                n.here
                    .says(7, shows(femme_proto::Id(2), true), Instant::now())
            },
            |n| n.here.gone(7),
        ];
        for leave in leaves {
            let (base, rx) = stub();
            let n = in_the_chat(base);
            done(&n, ID, Ending::Asks);
            leave(&n);
            assert_eq!(within(&rx, SOON), asks);
        }

        // the window loses the focus for a moment
        let (base, rx) = stub();
        let n = in_the_chat(base);
        done(&n, ID, Ending::Asks);
        n.here.says(7, shows(ID, false), Instant::now());
        assert_eq!(within(&rx, SOON), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_user_who_answers_and_leaves_at_once_is_not_asked_again() {
        let (base, rx) = stub();
        let n = in_the_chat(base);
        done(&n, ID, Ending::Asks);
        n.wrote(7, ID);
        n.here
            .says(7, shows(femme_proto::Id(77), true), Instant::now());
        assert_eq!(within(&rx, SOON), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_question_that_waits_outlives_the_daemon() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(LATE_FILE);
        let (base, rx) = stub();
        let mut n = in_the_chat(base.clone()).with_late(file.clone());
        n.late_for.0 = Duration::from_secs(600);
        done(&n, ID, Ending::Asks);
        assert_eq!(within(&rx, SOON), None);

        let next = || Notifier::new(Some("owner".into())).with_base(base.clone());
        next().with_late(file.clone()).send_late();
        assert_eq!(within(&rx, SOON).as_deref(), Some("asks you (docs)"));
        next().with_late(file.clone()).send_late();
        assert_eq!(within(&rx, SOON), None, "once");

        // one that fails is sent again, as any question
        done(&n, ID, Ending::Asks);
        n.late.lock().unwrap().save();
        let (base2, rx2) = flaky(vec![Fails(502, ""), Takes]);
        quick(base2).with_late(file.clone()).send_late();
        assert_eq!(posts(&rx2).len(), 2);

        // an answered one is not in the file any more
        n.answered(ID);
        n.attention_at(ID, "docs", None, Attention::None, 12, Ending::Finished);
        done(&n, ID, Ending::Asks);
        n.answered(ID);
        next().with_late(file).send_late();
        assert_eq!(within(&rx, SOON), None);
    }

    /// What is logged, for a test that runs on one thread.
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<u8>>>);

    impl Write for Log {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(b)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn the_log_counts_the_pushes_and_never_says_what_is_in_them() {
        // With one listener alone, a line that another test's thread comes to first is asked of that
        // thread, which has none, and is silent from then on in all of them.
        let _second = tracing::Dispatch::new(tracing_subscriber::fmt().finish());
        let log = Log::default();
        let to = log.clone();
        let _on = tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_ansi(false)
                .with_writer(move || to.clone())
                .finish(),
        );
        let (base, rx) = stub_with(Some(KEPT));
        let n = Notifier::new(Some("owner-topic".into())).with_base(base);
        n.set_registrations(vec![reg("phone-topic", rules(true, true))]);
        let id = femme_proto::Id;
        let asked = Some("the secret question");
        n.attention_at(
            id(1),
            "docs",
            asked,
            Attention::Blocked,
            12,
            Ending::Finished,
        );
        n.attention_at(id(2), "docs", None, Attention::Done, 12, Ending::Asks);
        n.attention_at(id(3), "docs", None, Attention::Done, 12, Ending::Unsure);
        let woken = Turn {
            ending: Ending::Finished,
            woken: true,
        };
        n.attention_at(id(4), "docs", None, Attention::Done, 12, woken);
        n.push("rent".into(), "due".into(), 3);
        n.claude_push_at(id(5), "docs", "tests green", 12)
            .await
            .unwrap();
        let drained = tokio::task::spawn_blocking(move || {
            std::iter::from_fn(|| rx.recv_timeout(Duration::from_secs(2)).ok()).count()
        });
        assert_eq!(drained.await.unwrap(), 9);

        let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
        let sid = |n| id(n).to_string();
        for (sid, kind) in [
            (sid(1), "needs you"),
            (sid(2), "asks you"),
            (sid(3), "unsure"),
            (sid(5), "claude"),
        ] {
            let line = log.lines().find(|l| l.contains(&sid)).unwrap();
            assert!(line.contains(kind) && line.contains("topics=2"), "{line}");
        }
        let held = log.lines().find(|l| l.contains(&sid(4))).unwrap();
        assert!(held.contains("held back"), "{held}");
        assert!(log.contains("alert"));
        for text in ["secret", "docs", "rent", "due", "green", "-topic"] {
            assert!(!log.contains(text), "{text}: {log}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn claudes_push_goes_to_the_box_and_the_phones_that_allow_it() {
        let (base, rx) = stub();
        let n = Notifier::new(Some("owner".into())).with_base(base.clone());
        let sid = femme_proto::Id(1);
        n.set_registrations(vec![
            reg("phone", rules(false, false)),
            reg(
                "no-claude",
                PushRules {
                    claude: false,
                    ..rules(true, true)
                },
            ),
            reg(
                "muted",
                PushRules {
                    muted: vec![sid],
                    ..rules(true, true)
                },
            ),
            reg(
                "asleep",
                PushRules {
                    quiet: Some((22, 6)),
                    ..rules(true, true)
                },
            ),
        ]);
        let long = format!("  tests green {}", "x".repeat(400));
        assert_eq!(n.claude_push_at(sid, "fix-ci", &long, 23).await, Ok(()));
        let got = drain(&rx);
        let mut topics: Vec<&str> = got.keys().map(String::as_str).collect();
        topics.sort();
        assert_eq!(topics, ["owner", "phone"]);
        let message: String = long.trim().chars().take(300).collect();
        for topic in ["owner", "phone"] {
            assert_eq!(
                got[topic],
                serde_json::json!({"topic": topic, "title": "fix-ci", "message": message,
                    "priority": 4, "click": format!("femme://session/{sid}")})
            );
        }

        // not debounced: the next call's push goes out too
        assert_eq!(n.claude_push_at(sid, "fix-ci", "again", 12).await, Ok(()));
        assert_eq!(drain(&rx).len(), 3, "owner, phone and the one that slept");

        // nothing arrived: the reason
        let none = Notifier::new(None).with_base(base.clone());
        assert_eq!(
            none.claude_push_at(sid, "x", "m", 12).await,
            Err("no phone registered")
        );
        none.set_registrations(vec![reg(
            "muted",
            PushRules {
                muted: vec![sid],
                ..rules(true, true)
            },
        )]);
        assert_eq!(
            none.claude_push_at(sid, "x", "m", 12).await,
            Err("muted or quiet hours")
        );
        none.set_registrations(vec![reg("broken", rules(true, true))]);
        assert_eq!(
            none.claude_push_at(sid, "x", "m", 12).await,
            Err("ntfy refused it")
        );
    }
}
