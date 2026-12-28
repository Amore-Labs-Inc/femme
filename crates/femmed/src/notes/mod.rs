//! The user's notes (docs/notes.md): per chat, and one set per manager however many seats it has.
//!
//! | file | holds |
//! |---|---|
//! | `mod.rs` | the calls under `/api/notes`, their long poll, whose notes a chat shows |
//! | `list.rs` | a note as the lists carry it, the search |
//! | `merge.rs` | a note saved on two devices at once |
//! | `cli.rs` | `femmed notes`, which only reads |
//!
//! They are the user's alone. Nothing here, and nothing that calls it, may put a title or a text into
//! a prompt, a log or the `ops` table; an agent reads them with `femmed notes`, when the user speaks
//! of them. Every call is safe to repeat: an app chooses a new note's id, and a save says what it was
//! typed over.

pub(crate) mod cli;
mod list;
mod merge;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::time::Duration;

use femme_proto::Sid;
use femme_store::notes::{self as rows, Note};
use femme_store::{sessions, Store};
use serde_json::{json, Value};
use tokio::sync::watch;

use crate::daemon::Daemon;
use list::Words;

const PREFIX: &str = "/api/notes";
/// The longest note, in bytes.
const TEXT_MAX: usize = 256 << 10;
/// How much text one page of `changes` has.
const PAGE_MAX: usize = 512 << 10;
/// How long a deleted note is listed. Its text stays after that too.
const DELETED_FOR_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const CHAT: &str = "chat:";
const ORG: &str = "org:";

/// What the daemon keeps of the notes: the rev of the newest change, for whoever waits for one.
pub(crate) struct Notes(watch::Sender<u64>);

impl Notes {
    pub(crate) fn load(store: &Store) -> Notes {
        let rev = store.read(rows::newest_rev);
        Notes(watch::Sender::new(rev.unwrap_or_else(|e| {
            tracing::error!(%e, "the notes' newest rev does not read");
            0
        })))
    }

    fn changed(&self, rev: u64) {
        self.0.send_if_modified(|r| {
            let newer = rev > *r;
            *r = rev.max(*r);
            newer
        });
    }
}

/// Whether a `BoardApi` call is for the notes.
pub(crate) fn is_ours(path: &str) -> bool {
    path.strip_prefix(PREFIX)
        .is_some_and(|r| r.is_empty() || r.starts_with(['/', '?']))
}

/// The feature a call is a use of, for the usage log. A save is none: the app makes one at every
/// pause in the typing.
pub(crate) fn feature(method: &str, path: &str) -> Option<&'static str> {
    let path = path.split('?').next().filter(|p| is_ours(p))?;
    match method.to_ascii_uppercase().as_str() {
        "POST" if path.ends_with("/restore") => Some("notes: restore"),
        "POST" => Some("notes: new"),
        "DELETE" => Some("notes: delete"),
        _ => None,
    }
}

/// The most a save may weigh beside a usual request: its text and the one it was typed over (up to two
/// merged), each byte of them escaped in the longest way JSON has.
pub(crate) fn body_max(path: &str) -> Option<usize> {
    is_ours(path).then_some(3 * 6 * TEXT_MAX)
}

/// An answer, or its status and what it says.
type Said = Result<Value, (u16, Value)>;

fn no<T>(status: u16, why: &str) -> Result<T, (u16, Value)> {
    Err((status, json!({ "error": why })))
}

fn failed(e: femme_store::Error) -> (u16, Value) {
    let why = match e {
        femme_store::Error::NotFound => return (404, json!({ "error": "no such note" })),
        // names the statement at most, never what a note says
        e => e.to_string(),
    };
    tracing::error!(why, "notes");
    (500, json!({ "error": "the notes do not read" }))
}

/// Answers a call under `/api/notes`.
pub(crate) async fn call(d: &Daemon, method: &str, path: &str, body: &str) -> (u16, String) {
    let (status, v) = match answer(d, method, path, body).await {
        Ok(v) => (200, v),
        Err(no) => no,
    };
    (status, v.to_string())
}

async fn answer(d: &Daemon, method: &str, path: &str, body: &str) -> Said {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let rest = path.strip_prefix(PREFIX).unwrap_or_default();
    let rest = rest.trim_matches('/').to_owned();
    let query = Query::read(query);
    let method = method.to_ascii_uppercase();
    if method == "GET" {
        held(d, &query).await;
    }
    let Some(d) = d.me.upgrade() else {
        return no(503, "the daemon is ending");
    };
    let body = body.to_owned();
    // a search reads every note, and a merge may take a moment
    let work = move || match (&*method, rest.split_once('/').unwrap_or((&rest, ""))) {
        ("GET", ("", _)) => lists(&d, &query),
        ("GET", ("changes", "")) => changes(&d, &query),
        ("GET", (id, "")) => one(&d, id),
        ("POST", ("", _)) => create(&d, &json_of(&body)?),
        ("PATCH", (id, "")) if !id.is_empty() => save(&d, id, &json_of(&body)?),
        ("DELETE", (id, "")) if !id.is_empty() => delete(&d, id, &query),
        ("POST", (id, "restore")) => restore(&d, id),
        _ => no(404, "not a notes route"),
    };
    let done = tokio::task::spawn_blocking(work).await;
    done.unwrap_or_else(|_| no(500, "the notes' call failed"))
}

fn json_of(body: &str) -> Said {
    serde_json::from_str(body).or_else(|_| no(400, "not JSON"))
}

/// What follows the `?`, decoded.
struct Query(Vec<(String, String)>);

impl Query {
    fn read(query: &str) -> Query {
        let pairs = query.split('&').filter(|p| !p.is_empty());
        let pair = |p: &str| {
            let (name, value) = p.split_once('=').unwrap_or((p, ""));
            (decoded(name), decoded(value))
        };
        Query(pairs.map(pair).collect())
    }

    fn get(&self, name: &str) -> Option<&str> {
        let found = self.0.iter().find(|(n, _)| n == name);
        found.map(|(_, v)| v.as_str())
    }

    fn number(&self, name: &str) -> Result<Option<u64>, (u16, Value)> {
        match self.get(name).map(str::parse) {
            None => Ok(None),
            Some(Ok(n)) => Ok(Some(n)),
            Some(Err(_)) => no(400, &format!("{name} is not a number")),
        }
    }
}

/// Percent-decoded, a `+` being a space.
fn decoded(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.as_bytes();
    while let Some((&b, rest)) = bytes.split_first() {
        let hex = |b: &u8| (*b as char).to_digit(16);
        let code = match rest {
            [a, c, ..] if b == b'%' => hex(a).zip(hex(c)).map(|(a, c)| (a * 16 + c) as u8),
            _ => None,
        };
        bytes = if code.is_some() { &rest[2..] } else { rest };
        out.push(code.unwrap_or(if b == b'+' { b' ' } else { b }));
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Waits as the query says: until the newest change is not `since` any more, `wait` seconds at most.
async fn held(d: &Daemon, query: &Query) {
    let number = |name| query.number(name).ok().flatten();
    let Some((since, wait)) = number("since").zip(number("wait")) else {
        return;
    };
    let mut rev = d.notes.0.subscribe();
    let moved = rev.wait_for(|r| *r != since);
    let wait = Duration::from_secs(wait.min(crate::org::WAIT_MAX));
    let _ = tokio::time::timeout(wait, moved).await;
}

/// Whose notes a chat shows.
struct Whose {
    /// Where its new ones go.
    scope: String,
    /// Closed chats whose conversation it goes on with: theirs are shown as its own.
    before: Vec<String>,
    /// The manager it is filed under.
    manager: Option<String>,
}

fn of_chat(d: &Daemon, sid: Sid) -> Result<Whose, (u16, Value)> {
    let seat = |st: &crate::org::State| Some(format!("{ORG}{}", st.seat_of(sid)?.0.id));
    if let Some(scope) = d.org.read(seat) {
        return Ok(Whose {
            scope,
            before: Vec::new(),
            manager: None,
        });
    }
    // its parents, read before the org is asked: that holds a lock
    let mut parents = BTreeMap::new();
    let found = d.store.read(|c| {
        let Some(s) = sessions::get_session(c, sid)? else {
            return Ok(None);
        };
        let mut up = s.parent.map(|p| (sid, p));
        while let Some((child, parent)) = up.filter(|(child, _)| !parents.contains_key(child)) {
            parents.insert(child, parent);
            let s = sessions::get_session(c, parent)?;
            up = s.and_then(|s| s.parent).map(|p| (parent, p));
        }
        sessions::closed_before(c, sid).map(Some)
    });
    let Some(before) = found.map_err(failed)? else {
        return no(404, "no such chat");
    };
    let manager = d.org.read(|st| {
        let person = st.person_of(sid, |s| parents.get(&s).copied())?;
        st.person(person).map(|p| format!("{ORG}{}", p.id))
    });
    Ok(Whose {
        scope: format!("{CHAT}{sid}"),
        before: before.iter().map(|s| format!("{CHAT}{s}")).collect(),
        manager,
    })
}

fn sid_of(s: &str) -> Result<Sid, (u16, Value)> {
    s.parse().or_else(|_| no(400, "not a chat's id"))
}

/// The scope by its key.
fn of_scope(d: &Daemon, key: &str) -> Result<Whose, (u16, Value)> {
    if let Some(sid) = key.strip_prefix(CHAT) {
        return of_chat(d, sid_of(sid)?);
    }
    let Some(person) = key.strip_prefix(ORG) else {
        return no(400, "a scope is chat:<id> or org:<person>");
    };
    if d.org.read(|st| st.person(person).is_none()) {
        return no(404, "no such manager");
    }
    Ok(Whose {
        scope: key.to_owned(),
        before: Vec::new(),
        manager: None,
    })
}

/// The lists.
fn lists(d: &Daemon, query: &Query) -> Said {
    let deleted = query.get("deleted").is_some();
    let words = Words::of(query.get("q").unwrap_or_default());
    let whose = match (query.get("chat"), query.get("scope"), query.get("all")) {
        (Some(sid), None, None) => Some(of_chat(d, sid_of(sid)?)?),
        (None, Some(key), None) => Some(of_scope(d, key)?),
        (None, None, Some(_)) if !deleted => None,
        (None, None, None) if deleted => None,
        _ => return no(400, "one of chat, scope, all and deleted"),
    };
    let managers = d.org.read(|st| {
        let title = |p: &crate::org::Person| (format!("{ORG}{}", p.id), p.title.clone());
        st.people.iter().map(title).collect::<BTreeMap<_, _>>()
    });
    let read = d.store.read(|c| {
        let of = |scope: Option<&str>| -> femme_store::Result<Vec<Note>> {
            let mut all = rows::list_notes(c, scope)?;
            all.retain(|n| words.are_in(n));
            Ok(all)
        };
        let mut keys: Vec<String> = Vec::new();
        let mut heads = |notes: &[Note]| -> Vec<Value> {
            keys.extend(notes.iter().map(|n| n.scope.clone()));
            notes.iter().map(|n| list::head(n, &words)).collect()
        };
        let mut out = json!({ "v": 1, "rev": rows::newest_rev(c)? });
        match &whose {
            None if deleted => {
                let since = femme_store::now_ms() - DELETED_FOR_MS;
                let mut gone = rows::deleted_notes(c, since)?;
                // one that was emptied has nothing to bring back
                gone.retain(|n| !n.body.trim().is_empty() && words.are_in(n));
                let mut shown = heads(&gone);
                for (head, note) in shown.iter_mut().zip(&gone) {
                    head["deleted"] = json!(note.deleted);
                }
                out["notes"] = shown.into();
            }
            None => out["notes"] = heads(&of(None)?).into(),
            Some(w) => {
                let mut own = of(Some(&w.scope))?;
                for scope in &w.before {
                    own.extend(of(Some(scope))?);
                }
                own.sort_by_key(|n| std::cmp::Reverse(n.rev));
                out["scope"] = json!(w.scope);
                out["notes"] = heads(&own).into();
                out["manager"] = match &w.manager {
                    Some(m) => json!({ "scope": m, "notes": heads(&of(Some(m))?) }),
                    None => Value::Null,
                };
                keys.push(w.scope.clone());
                keys.extend(w.manager.clone());
            }
        }
        out["scopes"] = list::scopes(c, &keys, &managers)?;
        Ok(out)
    });
    read.map_err(failed)
}

fn changes(d: &Daemon, query: &Query) -> Said {
    let Some(since) = query.number("since")? else {
        return no(400, "since is missing");
    };
    let read = d.store.read(|c| {
        let (notes, more) = rows::notes_since(c, since, PAGE_MAX)?;
        let rev = match notes.last() {
            Some(last) if more => last.rev,
            _ => rows::newest_rev(c)?,
        };
        let notes: Vec<Value> = notes.iter().map(list::whole).collect();
        Ok(json!({ "rev": rev, "notes": notes, "more": more }))
    });
    read.map_err(failed)
}

fn one(d: &Daemon, id: &str) -> Said {
    match d.store.read(|c| rows::get_note(c, id)).map_err(failed)? {
        Some(note) => Ok(json!({ "note": list::whole(&note) })),
        None => no(404, "no such note"),
    }
}

/// `s` with its lines ending in `\n` alone: were a `\r` kept, an app that drops it would change every line
/// with its first letter, and a merge would double them.
fn one_way(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// `name` of a body, a text of `max` bytes at most, [`one_way`].
fn text(v: &Value, name: &str, max: usize) -> Result<String, (u16, Value)> {
    match v[name].as_str() {
        None => no(400, &format!("{name} is missing")),
        Some(s) if s.len() > max => no(413, "a note has at most 256 KiB of text"),
        Some(s) => Ok(one_way(s)),
    }
}

/// Makes a note. One that is there already is answered as it stands and not changed: the app sees
/// whether that is what it meant to make.
fn create(d: &Daemon, v: &Value) -> Said {
    let id = match &v["id"] {
        Value::Null => ulid::Ulid::generate().to_string(),
        id => {
            let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
            let good = |s: &&str| (8..=64).contains(&s.len()) && s.bytes().all(plain);
            match id.as_str().filter(good) {
                Some(id) => id.to_owned(),
                None => return no(400, "an id is 8 to 64 letters, digits and -"),
            }
        }
    };
    let body = text(v, "body", TEXT_MAX)?;
    let there = d.store.read(|c| rows::get_note(c, &id)).map_err(failed)?;
    if let Some(note) = there {
        return Ok(json!({ "note": list::whole(&note) }));
    }
    let whose = match (v["chat"].as_str(), v["scope"].as_str()) {
        (Some(sid), None) => of_chat(d, sid_of(sid)?)?,
        // A text that is only put away goes where its note is, though that manager is no more.
        (None, Some(key)) => match of_scope(d, key) {
            Err((404, _)) if v["deleted"] == true && key.len() <= 64 => Whose {
                scope: key.to_owned(),
                before: Vec::new(),
                manager: None,
            },
            whose => whose?,
        },
        _ => return no(400, "one of chat and scope"),
    };
    changed(d, |tx| match rows::get_note(tx, &id)? {
        Some(note) => Ok(note),
        None => {
            let note = tx.note_create(&id, &whose.scope, &body)?;
            // In one go: no list ever has it.
            match v["deleted"] == true {
                true => tx.note_mark(&id, true),
                false => Ok(note),
            }
        }
    })
    .map(|note| json!({ "note": list::whole(&note) }))
}

/// A change of one note, told to whoever waits for one.
fn changed(
    d: &Daemon,
    f: impl FnOnce(&mut femme_store::Tx<'_>) -> femme_store::Result<Note>,
) -> Result<Note, (u16, Value)> {
    let note = d.store.write(f).map_err(failed)?;
    d.notes.changed(note.rev);
    Ok(note)
}

/// The answer to a change that was made over an older note than there is.
fn stale(note: &Note) -> (u16, Value) {
    let why = "the note has changed since";
    (409, json!({ "error": why, "note": list::whole(note) }))
}

fn save(d: &Daemon, id: &str, v: &Value) -> Said {
    let body = text(v, "body", TEXT_MAX)?;
    // What it was typed over may be two long ones merged: it is not refused, or a note that had grown so
    // could never be saved again, not even made shorter.
    let base = match &v["base"] {
        Value::Null => None,
        _ => Some(text(v, "base", 2 * TEXT_MAX)?),
    };
    let Some(base_rev) = v["base_rev"].as_u64() else {
        return no(400, "base_rev is missing");
    };
    let mut refused = false;
    let note = changed(d, |tx| {
        let now = rows::get_note(tx, id)?.ok_or(femme_store::Error::NotFound)?;
        if now.body == body {
            return Ok(now);
        }
        if now.rev == base_rev {
            return tx.note_save(id, &body);
        }
        let Some(base) = &base else {
            refused = true;
            return Ok(now);
        };
        // one stored before they were made one way
        let there = one_way(&now.body);
        let merged = merge::merge(base, &body, &there);
        // nothing of it is new to a note that is there
        if merged == there && (now.deleted.is_none() || body == *base) {
            return Ok(now);
        }
        tx.note_save(id, &merged)
    })?;
    if refused {
        return Err(stale(&note));
    }
    let merged = note.body != body;
    Ok(json!({ "note": list::whole(&note), "merged": merged }))
}

fn delete(d: &Daemon, id: &str, query: &Query) -> Said {
    let base_rev = query.number("base_rev")?;
    let mut refused = false;
    let note = changed(d, |tx| {
        let now = rows::get_note(tx, id)?.ok_or(femme_store::Error::NotFound)?;
        refused = now.deleted.is_none() && base_rev.is_some_and(|r| r != now.rev);
        match refused || now.deleted.is_some() {
            true => Ok(now),
            false => tx.note_mark(id, true),
        }
    })?;
    if refused {
        return Err(stale(&note));
    }
    Ok(json!({ "note": list::whole(&note) }))
}

fn restore(d: &Daemon, id: &str) -> Said {
    let note = changed(d, |tx| {
        let now = rows::get_note(tx, id)?.ok_or(femme_store::Error::NotFound)?;
        match now.deleted {
            Some(_) => tx.note_mark(id, false),
            None => Ok(now),
        }
    })?;
    Ok(json!({ "note": list::whole(&note) }))
}
