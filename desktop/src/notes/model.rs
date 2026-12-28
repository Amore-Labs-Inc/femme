//! The notes as the daemon gives them (docs/notes.md, "API"), and the requests for them. Pure.

use std::collections::BTreeMap;

use femme_proto::rpc::{Req, Resp};
use femme_proto::Sid;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const PATH: &str = "/api/notes";
/// The longest the daemon holds a list with nothing new in it, in seconds.
pub const HOLD: u32 = 25;

/// A note in a list.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Head {
    pub id: String,
    pub scope: String,
    pub title: String,
    pub snippet: String,
    pub done: usize,
    pub total: usize,
    /// 0: the daemon does not have it yet.
    pub rev: u64,
    /// Unix ms.
    pub updated: i64,
    /// Unix ms, in the list of deleted ones.
    pub deleted: Option<i64>,
}

/// A whole note.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Note {
    #[serde(flatten)]
    pub head: Head,
    pub body: String,
}

/// Whose notes: a chat's, or a manager's as a whole.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Scope {
    pub kind: String,
    pub title: String,
    pub sid: Option<String>,
    pub person: Option<String>,
    pub open: bool,
}

impl Scope {
    pub fn is_manager(&self) -> bool {
        self.kind == "manager"
    }

    /// The chat to go to, when it is still open.
    pub fn chat(&self) -> Option<Sid> {
        self.sid.as_deref().filter(|_| self.open)?.parse().ok()
    }
}

/// The notes of one scope.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Shelf {
    pub scope: String,
    pub notes: Vec<Head>,
}

/// What a list call answers.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct List {
    pub rev: u64,
    /// Whose list it is; empty for All Notes.
    pub scope: String,
    pub notes: Vec<Head>,
    /// The manager's notes, in a chat that is filed under one.
    pub manager: Option<Shelf>,
    pub scopes: BTreeMap<String, Scope>,
}

impl List {
    pub fn head(&self, id: &str) -> Option<&Head> {
        let theirs = self.manager.iter().flat_map(|m| &m.notes);
        self.notes.iter().chain(theirs).find(|n| n.id == id)
    }

    /// `head` as it is now, where it belongs: newest first.
    pub fn put(&mut self, head: Head) {
        self.cut(&head.id);
        let shelf = match &mut self.manager {
            _ if self.scope.is_empty() || self.scope == head.scope => &mut self.notes,
            Some(theirs) if theirs.scope == head.scope => &mut theirs.notes,
            _ => return,
        };
        shelf.insert(0, head);
    }

    pub fn cut(&mut self, id: &str) {
        self.notes.retain(|n| n.id != id);
        if let Some(theirs) = &mut self.manager {
            theirs.notes.retain(|n| n.id != id);
        }
    }

    /// What `scope` is called.
    pub fn name(&self, scope: &str) -> &str {
        match self.scopes.get(scope).map(|s| s.title.as_str()) {
            Some(title) if !title.is_empty() => title,
            _ => "a closed chat",
        }
    }
}

/// Which list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Chat(Sid),
    /// A scope by its key: a pair's screen, with no one chat on show.
    Scope(String),
    All,
    /// All that were deleted lately.
    Deleted,
}

/// Where a new note goes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum To {
    Chat(String),
    Scope(String),
}

impl To {
    /// The scope's key.
    pub fn key(&self) -> String {
        match self {
            To::Chat(sid) => format!("chat:{sid}"),
            To::Scope(scope) => scope.clone(),
        }
    }
}

impl Place {
    /// Of no one chat or manager.
    pub fn is_all(&self) -> bool {
        matches!(self, Place::All | Place::Deleted)
    }

    /// The list's request: with `since`, once it is newer than that.
    pub fn ask(&self, search: &str, since: Option<u64>) -> Req {
        let mut path = match self {
            Place::Chat(sid) => format!("{PATH}?chat={sid}"),
            Place::Scope(scope) => format!("{PATH}?scope={}", escape(scope)),
            Place::All => format!("{PATH}?all=1"),
            Place::Deleted => format!("{PATH}?deleted=1"),
        };
        let search = search.trim();
        if !search.is_empty() {
            path.push_str(&format!("&q={}", escape(search)));
        }
        if let Some(rev) = since {
            path.push_str(&format!("&since={rev}&wait={HOLD}"));
        }
        call("GET", path, None)
    }

    /// The scope's key; empty for All Notes, as in [`List`].
    pub fn key(&self) -> String {
        self.to().map_or(String::new(), |to| to.key())
    }

    pub fn to(&self) -> Option<To> {
        match self {
            Place::Chat(sid) => Some(To::Chat(sid.to_string())),
            Place::Scope(scope) => Some(To::Scope(scope.clone())),
            Place::All | Place::Deleted => None,
        }
    }
}

fn call(method: &str, path: String, body: Option<Value>) -> Req {
    Req::BoardApi {
        method: method.into(),
        path,
        body: body.map(|b| b.to_string()).unwrap_or_default(),
    }
}

/// `text` for a query: everything but plain letters and digits as `%XX`.
fn escape(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn read(id: &str) -> Req {
    call("GET", format!("{PATH}/{id}"), None)
}

pub fn make(id: &str, to: &To, body: &str) -> Req {
    let mut v = json!({ "id": id, "body": body });
    match to {
        To::Chat(sid) => v["chat"] = json!(sid),
        To::Scope(scope) => v["scope"] = json!(scope),
    }
    call("POST", PATH.into(), Some(v))
}

/// Makes a note that is deleted already. An older daemon makes a usual one.
pub fn put_away(id: &str, to: &To, body: &str) -> Req {
    match make(id, to, body) {
        Req::BoardApi { method, path, body } => {
            let mut v: Value = serde_json::from_str(&body).unwrap_or_default();
            v["deleted"] = json!(true);
            call(&method, path, Some(v))
        }
        req => req,
    }
}

pub fn save(id: &str, body: &str, base: &str, base_rev: u64) -> Req {
    let v = json!({ "body": body, "base": base, "base_rev": base_rev });
    call("PATCH", format!("{PATH}/{id}"), Some(v))
}

pub fn delete(id: &str, base_rev: u64) -> Req {
    call("DELETE", format!("{PATH}/{id}?base_rev={base_rev}"), None)
}

pub fn restore(id: &str) -> Req {
    call(
        "POST",
        format!("{PATH}/{id}/restore"),
        Some(Value::Object(Default::default())),
    )
}

/// Why a call came to nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// The daemon said no: the status and its words.
    No(u16, String),
    /// There was no answer; the call may have been carried out all the same.
    Lost(String),
}

impl Trouble {
    pub fn words(&self) -> &str {
        match self {
            Trouble::No(_, why) | Trouble::Lost(why) => why,
        }
    }

    /// The daemon is older than notes.
    pub fn is_old_daemon(&self) -> bool {
        match self {
            Trouble::No(404, why) => why.contains("route") || why.is_empty(),
            Trouble::Lost(why) => why.starts_with("Bad") || why.starts_with("NotFound"),
            _ => false,
        }
    }
}

/// The JSON of an answer, or why there is none.
fn answer(answer: Result<Resp, String>) -> Result<Value, Trouble> {
    match answer {
        Ok(Resp::BoardApi { status, body }) if (200..300).contains(&status) => {
            serde_json::from_str(&body).map_err(|e| Trouble::Lost(format!("not JSON: {e}")))
        }
        Ok(Resp::BoardApi { status, body }) => {
            let v: Option<Value> = serde_json::from_str(&body).ok();
            let why = v.as_ref().and_then(|v| v["error"].as_str());
            Err(Trouble::No(status, why.unwrap_or_default().to_owned()))
        }
        Ok(_) => Err(Trouble::Lost(
            "the daemon answered something else than notes".into(),
        )),
        Err(e) => Err(Trouble::Lost(e)),
    }
}

fn parsed<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, Trouble> {
    serde_json::from_value(v).map_err(|e| Trouble::Lost(format!("notes that do not read: {e}")))
}

pub fn list_of(resp: Result<Resp, String>) -> Result<List, Trouble> {
    parsed(answer(resp)?)
}

/// The note a call about one note answers with.
pub fn note_of(resp: Result<Resp, String>) -> Result<Note, Trouble> {
    let note: Note = parsed(answer(resp)?["note"].take())?;
    match note.head.id.is_empty() {
        true => Err(Trouble::Lost("an answer without a note".into())),
        false => Ok(note),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(req: Req) -> (String, String, Value) {
        let Req::BoardApi { method, path, body } = req else {
            panic!("a board call")
        };
        (
            method,
            path,
            serde_json::from_str(&body).unwrap_or_default(),
        )
    }

    #[test]
    fn requests_are_the_documented_ones() {
        let sid = Sid::new();
        assert_eq!(
            path(Place::Chat(sid).ask("", Some(7))).1,
            format!("/api/notes?chat={sid}&since=7&wait=25")
        );
        assert_eq!(
            path(Place::Scope("org:femme".into()).ask("", None)).1,
            "/api/notes?scope=org%3Afemme"
        );
        assert_eq!(
            path(Place::All.ask(" süt & x ", None)).1,
            "/api/notes?all=1&q=s%C3%BCt%20%26%20x"
        );
        let (method, _, body) = path(make("n1", &To::Scope("org:femme".into()), "T"));
        assert_eq!(method, "POST");
        assert_eq!(body, json!({"id": "n1", "scope": "org:femme", "body": "T"}));
        let (method, at, body) = path(save("n1", "b", "a", 4));
        assert_eq!((&*method, &*at), ("PATCH", "/api/notes/n1"));
        assert_eq!(body, json!({"body": "b", "base": "a", "base_rev": 4}));
        assert_eq!(path(delete("n1", 4)).1, "/api/notes/n1?base_rev=4");
    }

    #[test]
    fn a_list_reads_with_what_it_does_not_know_left_out() {
        let body = json!({
            "v": 1, "rev": 9, "scope": "chat:a", "new": true,
            "notes": [{"id": "1", "scope": "chat:a", "title": "T", "done": 1, "total": 2, "rev": 9, "updated": 5}],
            "manager": {"scope": "org:femme", "notes": [{"id": "2", "scope": "org:femme"}]},
            "scopes": {"org:femme": {"kind": "manager", "title": "FEMME", "person": "femme", "open": true}},
        });
        let ok = |status, body: Value| {
            Ok(Resp::BoardApi {
                status,
                body: body.to_string(),
            })
        };
        let list = list_of(ok(200, body)).unwrap();
        assert_eq!((list.rev, list.notes[0].done), (9, 1));
        assert!(list.head("2").is_some() && list.head("3").is_none());
        assert_eq!(list.name("org:femme"), "FEMME");
        assert_eq!(list.name("chat:x"), "a closed chat");
        assert!(list.scopes["org:femme"].is_manager());

        let no = note_of(ok(413, json!({"error": "too long"}))).unwrap_err();
        assert_eq!(no, Trouble::No(413, "too long".into()));
        assert!(note_of(ok(200, json!({}))).is_err());
        assert!(note_of(Err("timeout".into())).unwrap_err().words() == "timeout");
        assert!(Trouble::Lost("Bad: no such route".into()).is_old_daemon());
    }
}
