//! The org chart (docs/org.md): a few people the user talks with, each with one or two seats
//! (ordinary chats) and a notebook, and every other chat filed under one of them.
//!
//! | file | holds |
//! |---|---|
//! | `mod.rs` | the state (`<state>/org.json`), its long poll, the calls under `/api/org` |
//! | `people.rs` | who there is, and the folder and instructions of a seat |
//! | `rounds.rs` | what co-leads answer blind, the fight, and who runs it |
//! | `solo.rs` | talking to one of them alone, and what catches the other one up |
//! | `outbox.rs` | what is still to be handed to a co-lead's chat, over a restart too |
//! | `turns.rs` | a chat read as turns: what it was asked, what it said, how that ended |
//! | `filing.rs` | which person a chat belongs to, and the offers to move there |
//! | `word.rs` | an offer answered with `go` or `stay`, in an app without the card |
//! | `archive.rs` | which chats the lists put away, and the one rule for it |
//! | `watch.rs` | chats that keep an eye on other chats, and what wakes them |
//! | `cli.rs` | `femmed org` |

pub(crate) mod archive;
#[cfg(test)]
mod archive_tests;
pub(crate) mod cli;
pub(crate) mod filing;
pub(crate) mod hour;
#[cfg(test)]
mod notes_tests;
mod outbox;
mod people;
#[cfg(test)]
mod restart_tests;
mod rounds;
mod solo;
#[cfg(test)]
mod stopped_tests;
#[cfg(test)]
mod switch_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod together_tests;
mod turns;
pub(crate) mod waiting;
pub(crate) mod watch;
pub(crate) mod word;
#[cfg(test)]
mod word_tests;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use femme_proto::rpc::Attachment;
use femme_proto::state::{Item, ItemKind, Session, SessionStatus};
use femme_proto::Sid;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::core::CoreError;
use crate::daemon::{now_ms, Daemon};
use outbox::Owed;
pub(crate) use people::{Person, Seat};
pub(crate) use rounds::{Round, Stage};
use solo::{Caught, Talk};

const PREFIX: &str = "/api/org";
/// The longest a read is held.
pub(crate) const WAIT_MAX: u64 = 25;
/// The most characters of what a manager does, on a phone's line.
const LINE: usize = 140;
/// Rounds kept per person.
const ROUNDS_KEPT: usize = 20;

/// Messages whose ids are kept.
const TAKEN_KEPT: usize = 100;

/// An agent's offer to move the user to another person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Offer {
    pub id: String,
    pub from: Sid,
    pub to: String,
    pub why: String,
    pub at: i64,
    /// The agent itself offered and ended its turn: a Stay has to tell it to go on.
    #[serde(default)]
    pub asked: bool,
    /// The user wrote something else in the chat since: a `go` there answers that now, and only the
    /// card's buttons still answer the offer. Also when it is not known.
    #[serde(default = "yes")]
    pub passed: bool,
    /// The agent read, in a turn after the one it offered in, a message the user had sent before: a
    /// `go` is for the offer until that one is answered ([`word::heard`]). The number of the turn end
    /// that was the last one then.
    #[serde(default)]
    pub late: Option<u64>,
    /// The message a Go took out of its chat, until it is delivered: the next Go takes this one.
    #[serde(default)]
    pub kept: Option<Kept>,
    /// A Go or Stay is on its way. Not saved: after a restart the offer is open again.
    #[serde(skip)]
    pub taken: bool,
}

fn yes() -> bool {
    true
}

/// A message on its way to another person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Kept {
    pub text: String,
    pub blobs: Vec<Attachment>,
    /// What it is sent under, every time: a chat that has it already does not get it again.
    pub op: String,
}

/// The user chose to stay: that chat, the person not to offer for a while, and when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Stayed {
    pub from: Sid,
    pub to: String,
    pub at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct State {
    pub rev: u64,
    pub people: Vec<Person>,
    pub filed: BTreeMap<Sid, String>,
    /// Chats the small model has looked at: one it could not place is not asked about again.
    pub looked: BTreeSet<Sid>,
    pub offers: Vec<Offer>,
    pub stayed: Vec<Stayed>,
    pub rounds: BTreeMap<String, Vec<Round>>,
    /// Which lead of a pair gets the next message alone (`fight`, or nothing: both).
    pub to: BTreeMap<String, String>,
    /// What was said to one lead alone, oldest first.
    pub talks: BTreeMap<String, Vec<Talk>>,
    /// How far a lead's chat has been told of the other one's.
    pub caught: BTreeMap<Sid, Caught>,
    /// From when on a lead's chat is listened to for the talks.
    pub heard: BTreeMap<Sid, i64>,
    /// What is still to be handed to a co-lead's chat, oldest first.
    pub owed: Vec<Owed>,
    /// Messages the user went elsewhere with (Go on an offer), by what they were sent under and
    /// their row: they stay in the chat and are not shown again.
    pub left: Vec<String>,
    /// The newest messages that came with an id of the app's, and what they were answered.
    pub taken: Vec<(String, Value)>,
    /// The chats the lists put away ([`archive`]), as they were last looked at.
    pub archive: BTreeSet<Sid>,
    /// When the user last answered a question of a chat: an answer is no message of theirs, and the
    /// archive asks. Those too old to matter to it are dropped.
    pub answered: BTreeMap<Sid, i64>,
    /// Chats that keep an eye on other chats ([`watch`]), oldest first.
    pub watches: Vec<watch::Watch>,
    /// The message about its watches that is on its way to a chat.
    pub letters: BTreeMap<Sid, watch::Letter>,
    /// What a chat is told in front of its next message: a watch the user took away.
    pub later: BTreeMap<Sid, Vec<String>>,
}

impl State {
    pub(crate) fn person(&self, id: &str) -> Option<&Person> {
        self.people.iter().find(|p| p.id == id)
    }

    /// Whether the user has talked to anyone yet: until then no model is asked anything.
    pub(crate) fn in_use(&self) -> bool {
        self.people
            .iter()
            .any(|p| p.seats.iter().any(|s| s.sid.is_some()))
    }

    /// The person whose seat `sid` is, and the seat's key.
    pub(crate) fn seat_of(&self, sid: Sid) -> Option<(&Person, &Seat)> {
        self.people
            .iter()
            .find_map(|p| Some((p, p.seats.iter().find(|s| s.sid == Some(sid))?)))
    }

    /// The person `sid` belongs to: its own seat, where it is filed, else where its parent is.
    pub(crate) fn person_of(&self, sid: Sid, parent: impl Fn(Sid) -> Option<Sid>) -> Option<&str> {
        let mut at = Some(sid);
        // a chain of spawned chats is short; the bound only stops a loop in bad data
        for _ in 0..16 {
            let s = at?;
            if let Some((p, _)) = self.seat_of(s) {
                return Some(&p.id);
            }
            if let Some(p) = self.filed.get(&s) {
                return Some(p);
            }
            at = parent(s);
        }
        None
    }

    /// What the message `id` was answered when it was taken: an app that did not hear the answer in
    /// time says it again.
    fn taken(&self, id: Option<&str>) -> Option<Value> {
        let mut all = self.taken.iter();
        all.find(|(i, _)| Some(&**i) == id).map(|(_, v)| v.clone())
    }

    fn take(&mut self, id: Option<&str>, answer: &Value) {
        if let Some(id) = id {
            self.taken.push((id.to_owned(), answer.clone()));
            let over = self.taken.len().saturating_sub(TAKEN_KEPT);
            self.taken.drain(..over);
        }
    }

    /// The chat in a person's seat.
    fn chat_of(&self, person: &str, seat: &str) -> Option<Sid> {
        let seats = &self.person(person)?.seats;
        seats.iter().find(|s| s.key == seat)?.sid
    }

    fn round_mut(&mut self, id: &str) -> Option<&mut Round> {
        self.rounds.values_mut().flatten().find(|r| r.id == id)
    }
}

/// The state, kept in memory and written on every change.
pub(crate) struct Org {
    path: PathBuf,
    /// `~/org`: the notebooks and the seats' folders.
    pub(crate) root: PathBuf,
    /// The org of a throwaway daemon (`FEMME_ORG`): see [`Org::fenced`].
    test: bool,
    st: Mutex<State>,
    rev: tokio::sync::watch::Sender<u64>,
    /// One at a time: two calls must not start two chats for one seat.
    opening: tokio::sync::Mutex<()>,
    lanes: solo::Lanes,
    outcomes: outbox::Outcomes,
    /// The chats that said where they stand since this daemon started.
    back: Mutex<BTreeSet<Sid>>,
    pub(crate) news: std::sync::Arc<archive::News>,
    pub(crate) live: std::sync::Arc<watch::Live>,
}

impl Org {
    pub(crate) fn load(state_dir: &Path, home: &Path) -> Org {
        let path = state_dir.join("org.json");
        let mut st: State = match std::fs::read(&path) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                // never written over: the filing is the user's
                let aside = path.with_extension("json.bad");
                tracing::error!(%e, "org.json does not read: put aside as {}", aside.display());
                let _ = std::fs::rename(&path, &aside);
                State::default()
            }),
            Err(_) => State::default(),
        };
        people::seat_everyone(&mut st.people);
        let rev = tokio::sync::watch::Sender::new(st.rev);
        Org {
            path,
            root: root(home),
            test: std::env::var_os("FEMME_ORG").is_some(),
            st: Mutex::new(st),
            rev,
            opening: Default::default(),
            lanes: Default::default(),
            outcomes: Default::default(),
            back: Default::default(),
            news: Default::default(),
            live: Default::default(),
        }
    }

    pub(crate) fn read<T>(&self, f: impl FnOnce(&State) -> T) -> T {
        f(&self.st.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// A change: saved, and told to whoever waits for one.
    pub(crate) fn change<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        let mut out = None;
        self.change_if(|st| {
            out = Some(f(st));
            true
        });
        out.expect("change_if calls it")
    }

    /// The same when `f` says that it changed something.
    pub(crate) fn change_if(&self, f: impl FnOnce(&mut State) -> bool) {
        let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        if !f(&mut st) {
            return;
        }
        st.rev += 1;
        self.save(&st);
        self.rev.send_replace(st.rev);
    }

    /// A change that the apps do not see: saved, and nobody is told.
    pub(crate) fn note(&self, f: impl FnOnce(&mut State)) {
        let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut st);
        self.save(&st);
    }

    fn save(&self, st: &State) {
        if let Err(e) = save(&self.path, st) {
            tracing::error!(%e, "org.json not saved");
        }
    }

    /// Where the workers of a test's leads work.
    fn scratch(&self) -> PathBuf {
        self.root.join("work")
    }

    /// Whether a chat may start another one in `cwd`. The leads of a throwaway daemon are real
    /// agents with real areas, and one of them once put a worker into the checkout it was tested
    /// from: there, only folders under the test's own org will do.
    pub(crate) fn fenced(&self, cwd: &str) -> Result<(), CoreError> {
        let real = |p: &Path| p.canonicalize().ok();
        let inside = || Some(real(Path::new(cwd))?.starts_with(real(&self.root)?));
        if !self.test || inside() == Some(true) {
            return Ok(());
        }
        Err(CoreError::Bad(format!(
            "this is a test copy of FEMME, its chats may not work in {cwd}: use {}",
            self.scratch().display()
        )))
    }

    /// The chat `sid` is back after a restart of the daemon: what it says it did not get counts.
    pub(crate) fn came_back(&self, sid: Sid) {
        let mut back = self.back.lock().unwrap_or_else(|e| e.into_inner());
        back.insert(sid);
    }

    fn has_come_back(&self, sid: Sid) -> bool {
        let back = self.back.lock().unwrap_or_else(|e| e.into_inner());
        back.contains(&sid)
    }

    /// The lock messages to `sid` queue at.
    fn lane(&self, sid: Sid) -> std::sync::Arc<tokio::sync::Mutex<()>> {
        let mut lanes = self.lanes.lock().unwrap_or_else(|e| e.into_inner());
        lanes.entry(sid).or_default().clone()
    }
}

/// Where the notebooks and the seats' folders are (`FEMME_ORG` names another place, for a test).
fn root(home: &Path) -> PathBuf {
    std::env::var_os("FEMME_ORG").map_or_else(|| home.join("org"), PathBuf::from)
}

/// Whether `cwd` is a manager's own folder. A chat started there reads the manager's instructions
/// and rules as its own.
pub(crate) fn is_a_seat(cwd: &Path) -> bool {
    std::env::var_os("HOME").is_some_and(|h| seat_in(&root(Path::new(&h)), cwd))
}

/// The same under `root`: `<person>/<seat>`, where the person has a notebook.
fn seat_in(root: &Path, cwd: &Path) -> bool {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
    let (root, cwd) = (real(root), real(cwd));
    let mut parts = cwd.strip_prefix(&root).into_iter().flatten();
    match (parts.next(), parts.next()) {
        (Some(person), Some(_)) => root.join(person).join("NOTEBOOK.md").exists(),
        _ => false,
    }
}

fn save(path: &Path, st: &State) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(st)?)?;
    std::fs::rename(tmp, path)
}

/// Whether a `BoardApi` call is for the org chart.
pub(crate) fn is_ours(path: &str) -> bool {
    path.strip_prefix(PREFIX)
        .is_some_and(|r| r.is_empty() || r.starts_with(['/', '?']))
}

/// The feature a call is a use of, for the usage log: what the user did, not a read.
pub(crate) fn feature(method: &str, path: &str) -> Option<&'static str> {
    if !is_ours(path) || method.eq_ignore_ascii_case("GET") {
        return None;
    }
    Some(match path.rsplit('/').next()? {
        "say" => "org: say",
        "fight" => "org: fight",
        "run" => "org: run",
        "talk" => "org: switch",
        "offer" => "org: offer",
        "file" => "org: file",
        _ => return None,
    })
}

type Said = Result<Value, (u16, String)>;

pub(crate) fn bad<T>(why: impl Into<String>) -> Result<T, (u16, String)> {
    Err((400, why.into()))
}

fn field<'a>(v: &'a Value, name: &str) -> Result<&'a str, (u16, String)> {
    match v[name].as_str().map(str::trim) {
        Some(s) if !s.is_empty() => Ok(s),
        _ => bad(format!("{name} is missing")),
    }
}

fn sid_in(v: &Value, name: &str) -> Result<Sid, (u16, String)> {
    let s = field(v, name)?;
    s.parse().or_else(|_| bad(format!("{s}: not a chat's id")))
}

/// `files` of a `say`: uploaded blobs as attachments, paths as lines under the text.
fn files(v: &Value) -> Result<(Vec<Attachment>, Vec<String>), (u16, String)> {
    let (mut blobs, mut paths) = (Vec::new(), Vec::new());
    for f in v["files"].as_array().into_iter().flatten() {
        if let Some(p) = f.as_str() {
            paths.push(p.to_owned());
            continue;
        }
        let name = field(f, "name")?.to_owned();
        let hex = field(f, "blob")?;
        let mut blob = [0u8; 32];
        let good = hex.len() == 64
            && hex.is_ascii()
            && blob.iter_mut().enumerate().all(|(i, b)| {
                u8::from_str_radix(&hex[2 * i..2 * i + 2], 16)
                    .map(|x| *b = x)
                    .is_ok()
            });
        if !good {
            return bad(format!("{name}: its upload is not named by a hash"));
        }
        blobs.push(Attachment { name, blob });
    }
    Ok((blobs, paths))
}

/// Answers a call under `/api/org`.
pub(crate) async fn call(d: &Daemon, method: &str, path: &str, body: &str) -> (u16, String) {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let rest = path
        .strip_prefix(PREFIX)
        .unwrap_or_default()
        .trim_matches('/');
    let said = if method.eq_ignore_ascii_case("GET") && rest.is_empty() {
        Ok(get(d, query).await)
    } else if method.eq_ignore_ascii_case("GET") && rest == "small" {
        Ok(small(d, query).await)
    } else if method.eq_ignore_ascii_case("POST") {
        match serde_json::from_str::<Value>(body) {
            Ok(v) => post(d, rest, &v).await,
            Err(e) => bad(format!("not JSON: {e}")),
        }
    } else {
        Err((404, "not an org route".to_owned()))
    };
    match said {
        Ok(v) => (200, v.to_string()),
        Err((status, why)) => (status, json!({ "error": why }).to_string()),
    }
}

async fn post(d: &Daemon, what: &str, v: &Value) -> Said {
    match what {
        "say" => {
            let (blobs, paths) = files(v)?;
            let to = (field(v, "person")?, v["to"].as_str());
            let text = v["text"].as_str().unwrap_or_default().trim();
            if text.is_empty() && blobs.is_empty() && paths.is_empty() {
                return bad("text is missing");
            }
            let id = v["id"].as_str().filter(|id| !id.is_empty());
            rounds::say(d, to, text, blobs, &paths, "", id).await
        }
        "keep" => {
            let on = v["on"].as_bool().unwrap_or(true);
            rounds::keep(d, field(v, "round")?, field(v, "line")?, on)
        }
        "peek" => rounds::peek(d, field(v, "round")?),
        "fight" => rounds::fight(d, field(v, "round")?).await,
        "run" => rounds::run(d, field(v, "round")?, v["winner"].as_str()).await,
        "talk" => solo::turn_to(d, field(v, "person")?, field(v, "to")?),
        "again" => solo::again(d, field(v, "talk")?),
        "offer" => word::press(d, field(v, "id")?, v["go"].as_bool().unwrap_or(false)).await,
        "move" => filing::offer(d, sid_in(v, "from")?, field(v, "to")?, field(v, "why")?),
        "watch" => watch::add(d, v),
        "unwatch" => watch::remove(d, v),
        "waits" => watch::waits(d, v),
        "file" => filing::file(d, sid_in(v, "sid")?, v["person"].as_str()),
        "open" => {
            let sids = people::open(d, field(v, "person")?, None).await?;
            Ok(json!({ "sids": sids }))
        }
        _ => Err((404, "not an org route".to_owned())),
    }
}

fn sessions(d: &Daemon) -> Vec<Session> {
    d.store
        .read(|c| femme_store::sessions::list_sessions(c, false))
        .unwrap_or_default()
}

/// How a seat's chat reads on its head.
fn seat_state(s: Option<&Session>) -> &'static str {
    match s.map(|s| s.status) {
        None => "none",
        Some(SessionStatus::Blocked) => "waiting",
        Some(SessionStatus::Working | SessionStatus::Starting) => "working",
        Some(SessionStatus::Idle) => "idle",
        // Stopped the way it did not mean to, or by the user: the picture and the tree say which.
        Some(SessionStatus::Paused) => "paused",
        Some(SessionStatus::Interrupted) => "interrupted",
        Some(SessionStatus::Crashed) => "crashed",
        Some(SessionStatus::Failed) => "failed",
        Some(_) => "asleep",
    }
}

async fn get(d: &Daemon, query: &str) -> Value {
    held(d, query).await;
    view(d)
}

/// What a phone draws: who there is and how each does, and the open offers. The whole org is much
/// for its line.
async fn small(d: &Daemon, query: &str) -> Value {
    held(d, query).await;
    let chats = sessions(d);
    let by: BTreeMap<Sid, &Session> = chats.iter().map(|s| (s.id, s)).collect();
    let parent = |s: Sid| by.get(&s).and_then(|s| s.parent);
    let sat: Vec<Sid> = d.org.read(|st| {
        let seats = st.people.iter().flat_map(|p| &p.seats);
        seats.filter_map(|s| s.sid).collect()
    });
    let does: BTreeMap<Sid, (i64, String)> = sat
        .into_iter()
        .filter_map(|sid| Some((sid, doing(d, by.get(&sid)?)?)))
        .collect();
    d.org.read(|st| {
        let person = |p: &Person| {
            let mut seats = seats(p, &by);
            let last = st.rounds.get(&p.id).and_then(|all| all.last());
            // what one says is nobody's to see before the other has answered
            let blind = last.is_some_and(|r| r.stage == Stage::Blind);
            for (shown, s) in seats.iter_mut().zip(&p.seats) {
                let does = s.sid.and_then(|sid| does.get(&sid));
                shown["since"] = json!(does.map(|(since, _)| since));
                shown["line"] = json!(does.filter(|_| !blind).map_or("", |(_, line)| line));
            }
            let mut person = json!({
                "id": p.id, "title": p.title, "area": p.area, "top": p.top, "seats": seats,
            });
            if p.seats.len() > 1 {
                person["to"] = json!(st.alone(&p.id).unwrap_or(solo::FIGHT));
            }
            person
        };
        let title = |id: &str| st.person(id).map_or(id.to_owned(), |p| p.title.clone());
        json!({
            "rev": st.rev,
            "people": st.people.iter().map(person).collect::<Vec<_>>(),
            "filed": chats.iter().filter_map(|s| {
                Some((s.id.to_string(), st.person_of(s.id, parent)?))
            }).collect::<BTreeMap<_, _>>(),
            "archive": archive::shown(st, &chats), "watch": watch::shown(d, st, &chats),
            // not one that is being answered: another card would only be told so
            "offers": st.offers.iter().filter(|o| !o.taken).map(|o| json!({
                "id": o.id, "from": o.from.to_string(), "to": o.to, "title": title(&o.to),
                "why": o.why, "at": o.at,
            })).collect::<Vec<_>>(),
        })
    })
}

/// Since when chat `s` does what it does (its turn's start; the last thing in it when none runs or
/// it waits for the user),
/// and its newest words or tool call in one line. `None` for a chat with nothing in it.
fn doing(d: &Daemon, s: &Session) -> Option<(i64, String)> {
    let items = d
        .store
        .read(|c| femme_store::items::page_items(c, s.id, None, 200))
        .ok()?;
    let own = || items.iter().filter(|i| i.parent.is_none());
    let since = match s.status {
        SessionStatus::Working => own()
            .find(|i| i.kind == ItemKind::TurnStart)
            // a long turn: it runs at least since then
            .or(items.last()),
        _ => own().next(),
    };
    let words = |i: &&Item| {
        let said = matches!(i.kind, ItemKind::AssistantMessage | ItemKind::ToolCall);
        said && !i.preview.trim().is_empty()
    };
    let line = own().find(words).map_or(String::new(), |i| {
        let line = i.preview.trim().lines().next().unwrap_or_default();
        line.chars().take(LINE).collect()
    });
    Some((since?.ts, line))
}

/// Waits as `query` says: until the org is not `since` any more, `wait` seconds at most.
async fn held(d: &Daemon, query: &str) {
    let Some((since, wait)) = holds(query) else {
        return;
    };
    let mut rev = d.org.rev.subscribe();
    let moved = rev.wait_for(|r| *r != since);
    let _ = tokio::time::timeout(Duration::from_secs(wait), moved).await;
}

/// The `since` and `wait` of a query that is to be held. An org nobody has touched is at 0, and an
/// app that knows it waits as at any other: else it would ask without end.
fn holds(query: &str) -> Option<(u64, u64)> {
    let q = |name: &str| {
        let mut all = query.split('&');
        let v = all.find_map(|p| p.strip_prefix(name)?.strip_prefix('='))?;
        v.parse::<u64>().ok()
    };
    Some((q("since")?, q("wait")?.min(WAIT_MAX)))
}

/// A person's seats, as the apps read them; `by` holds the open chats.
fn seats(p: &Person, by: &BTreeMap<Sid, &Session>) -> Vec<Value> {
    let shown = |s: &Seat| {
        let chat = s.sid.and_then(|sid| by.get(&sid).copied());
        json!({
            "key": s.key, "name": s.name, "look": s.look, "color": s.color,
            "model": chat.and_then(|c| c.model.clone()).unwrap_or(s.pick.clone()),
            "effort": s.effort, "sid": chat.map(|c| c.id.to_string()),
            "state": seat_state(chat),
        })
    };
    p.seats.iter().map(shown).collect()
}

/// Everything, as the apps read it.
pub(crate) fn view(d: &Daemon) -> Value {
    let chats = sessions(d);
    let by: BTreeMap<Sid, &Session> = chats.iter().map(|s| (s.id, s)).collect();
    let parent = |s: Sid| by.get(&s).and_then(|s| s.parent);
    d.org.read(|st| {
        let mut filed: BTreeMap<String, &str> = BTreeMap::new();
        let mut branches: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for s in &chats {
            let Some(p) = st.person_of(s.id, parent) else {
                continue;
            };
            filed.insert(s.id.to_string(), p);
            if st.seat_of(s.id).is_none() {
                branches.entry(p).or_default().push(s.id.to_string());
            }
        }
        let people: Vec<Value> = st
            .people
            .iter()
            .map(|p| {
                let seats = seats(p, &by);
                let mut person = json!({
                    "id": p.id, "title": p.title, "area": p.area, "top": p.top, "seats": seats,
                    "branches": branches.get(p.id.as_str()).cloned().unwrap_or_default(),
                });
                if p.seats.len() > 1 {
                    person["to"] = json!(st.alone(&p.id).unwrap_or(solo::FIGHT));
                }
                person
            })
            .collect();
        let rounds: BTreeMap<&str, Vec<Value>> = st
            .rounds
            .iter()
            .map(|(p, all)| (p.as_str(), all.iter().map(Round::shown).collect()))
            .collect();
        let talks: BTreeMap<&str, Vec<Value>> = st
            .talks
            .iter()
            .map(|(p, all)| (p.as_str(), all.iter().map(|t| t.shown(all)).collect()))
            .collect();
        json!({
            "v": 1, "rev": st.rev, "people": people, "filed": filed, "talks": talks,
            "archive": archive::shown(st, &chats), "watch": watch::shown(d, st, &chats),
            "offers": st.offers.iter().filter(|o| !o.taken).map(|o| json!({
                "id": o.id, "from": o.from.to_string(), "to": o.to, "why": o.why, "at": o.at,
            })).collect::<Vec<_>>(),
            "rounds": rounds,
        })
    })
}

/// A turn of `sid` ended: an answer in a round, news from the one who runs it, or a new chat to
/// file. Called for every chat, so what costs anything is done on a task of its own.
pub(crate) fn turn_ended(d: &Daemon, sid: Sid) {
    if !d.org.read(State::in_use) {
        return;
    }
    let me = d.me.clone();
    let seat = d.org.read(|st| st.seat_of(sid).is_some());
    // the apps draw the seat's state from the poll
    if seat {
        d.org.change(|_| ());
    }
    tokio::spawn(async move {
        // the turn's last lines are stored by the caller, after this returns
        tokio::time::sleep(Duration::from_millis(400)).await;
        let Some(d) = me.upgrade() else { return };
        if seat {
            rounds::turn_ended(&d, sid);
        } else {
            filing::turn_ended(&d, sid).await;
        }
    });
}

/// A seat's turn started: its head wakes up, and what the user said to a manager who is alone is
/// looked over for whose it is (a round is looked over where it starts).
pub(crate) fn turn_started(d: &Daemon, sid: Sid) {
    let Some(seats) = d.org.read(|st| Some(st.seat_of(sid)?.0.seats.len())) else {
        return;
    };
    d.org.change(|_| ());
    if seats > 1 {
        return spoke(d, sid);
    }
    let me = d.me.clone();
    tokio::spawn(async move {
        // the message is stored by the caller, after this returns
        tokio::time::sleep(Duration::from_millis(400)).await;
        let Some(d) = me.upgrade() else { return };
        filing::look(&d, sid, &filing::newest_words(&d, sid)).await;
    });
}

/// A chat read a message or said something: a co-lead's is shown while its turn still runs.
pub(crate) fn spoke(d: &Daemon, sid: Sid) {
    let pair = |st: &State| st.seat_of(sid).is_some_and(|(p, _)| p.seats.len() > 1);
    if !d.org.read(pair) {
        return;
    }
    let me = d.me.clone();
    tokio::spawn(async move {
        // stored by the caller, after this returns
        tokio::time::sleep(Duration::from_millis(400)).await;
        if let Some(d) = me.upgrade() {
            solo::hear(&d, sid);
        }
    });
}

/// A lead whose chat is `sid`, and a message to it alone that its chat was given under `op`.
#[cfg(test)]
pub(crate) fn seated(d: &Daemon, sid: Sid, op: &str) {
    d.org.change(|st| {
        let p = st.people.iter_mut().find(|p| p.seats.len() > 1).unwrap();
        p.seats[0].sid = Some(sid);
        let (person, seat) = (p.id.clone(), p.seats[0].key.clone());
        let talk = json!({ "id": "t", "seat": seat, "text": "hi", "files": [], "at": 0, "state": "waiting",
            "said": [], "op": op });
        st.add_talk(&person, serde_json::from_value(talk).unwrap());
    });
}

/// Whether `sid` is the chat of one of two co-leads.
pub(crate) fn is_lead(d: &Daemon, sid: Sid) -> bool {
    d.org
        .read(|st| st.seat_of(sid).is_some_and(|(p, _)| p.seats.len() > 1))
}

/// A chat gave up: what waited in it was not got, and nobody is thinking there any more.
pub(crate) fn gave_up(d: &Daemon, sid: Sid) {
    if d.org.read(|st| st.seat_of(sid).is_some()) {
        d.org.change(|_| ());
        rounds::turn_ended(d, sid);
    }
}

/// The user took a message of `sid` back: its rows are gone.
pub(crate) fn taken_back(d: &Daemon, sid: Sid) {
    if d.org.read(|st| st.seat_of(sid).is_some()) {
        outbox::taken_back(d, sid);
    }
}

/// A chat is back after a restart of the daemon, and what it had not got is settled.
pub(crate) fn is_back(d: &Daemon, sid: Sid) {
    d.org.came_back(sid);
    if d.org.read(|st| st.seat_of(sid).is_some()) {
        rounds::turn_ended(d, sid);
    }
}

/// The managers' folders say what this FEMME says. Before the running chats are taken back, which may
/// take a minute: until then a manager works under what the old one wrote.
pub(crate) fn furnish(d: &Daemon) {
    people::furnish_seated(d);
}

/// The daemon has started: what was still to be sent is sent, and what co-leads said while there was
/// none is taken in. The second look is
/// for chats that take a while to come back.
pub(crate) fn started(d: &Daemon) {
    archive::keep(d);
    watch::keep(d);
    outbox::resume(d);
    let me = d.me.clone();
    tokio::spawn(async move {
        for wait in [5, 25] {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            let Some(d) = me.upgrade() else { return };
            let leads: Vec<Sid> = d.org.read(|st| {
                let pairs = st.people.iter().filter(|p| p.seats.len() > 1);
                pairs.flat_map(|p| &p.seats).filter_map(|s| s.sid).collect()
            });
            for sid in leads {
                rounds::turn_ended(&d, sid);
            }
        }
    });
}

/// A short id for a round or an offer.
fn new_id() -> String {
    ulid::Ulid::generate().to_string()
}

fn at() -> i64 {
    now_ms()
}
