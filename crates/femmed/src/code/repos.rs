//! `GET repos`: the repositories a chat works in, and those of the chats it started or manages.
//!
//! A chat's folder says little: agents work in a worktree elsewhere, or on several repositories. What
//! its newest tool calls name says more, so both count, the calls by how new they are.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use femme_proto::state::{Item, ItemKind, Session};
use femme_proto::Sid;
use femme_store::{items, sessions};
use futures::StreamExt;
use rusqlite::Connection;
use serde_json::{json, Value};

use super::git::{self, git};
use super::{blocking, known, no, place, Said};
use crate::daemon::Daemon;

/// The newest items of a chat that are read.
const ITEMS: usize = 150;
/// How many of them may be fetched from where the long ones are kept.
const LONG_MAX: usize = 10;
/// The most repositories of one chat, and in all.
const PER_CHAT: usize = 3;
const IN_ALL: usize = 12;
/// The most of one string of a call that is looked through.
const SCAN_MAX: usize = 16 << 10;
/// Fields of a call that hold what is written, not where.
const NOT_PLACES: [&str; 5] = [
    "content",
    "old_string",
    "new_string",
    "new_source",
    "description",
];

/// A repository and the chat that works in it.
pub(super) struct Found {
    pub top: PathBuf,
    pub sid: Sid,
    chat: String,
    own: bool,
    at: i64,
}

pub(super) async fn list(d: &Daemon, sid: Sid) -> Said<Value> {
    let found = tops(d, sid).await?;
    // `git.rs` runs a few at a time, whatever is asked
    let shown = futures::stream::iter(found).map(|f| async move {
        let shown = repo(&f).await;
        if let Err((_, why)) = &shown {
            tracing::debug!(top = %f.top.display(), why, "a repository left out");
        }
        shown.ok()
    });
    let repos: Vec<Value> = shown
        .buffered(4)
        .filter_map(|r| async { r })
        .collect()
        .await;
    Ok(json!({ "repos": repos }))
}

async fn repo(f: &Found) -> Said<Value> {
    let args = [
        "status",
        "--porcelain=v2",
        "--branch",
        "--no-ahead-behind",
        "-z",
    ];
    let more = ["--untracked-files=all", "--ignore-submodules=dirty"];
    let out = git(&f.top, &[&args[..], &more].concat()).await?;
    let state = State::read(&out);
    let base = git::base(&f.top, state.branch.as_deref()).await?;
    let name = f.top.file_name().unwrap_or_default().to_string_lossy();
    Ok(json!({
        "root": f.top.to_string_lossy(), "name": name, "branch": state.branch, "head": state.head,
        "base": base.as_deref().map(git::short), "dirty": state.changed.len(),
        "sid": f.sid.to_string(), "chat": f.chat, "own": f.own, "at": f.at,
    }))
}

/// What `git status --porcelain=v2 --branch -z` says.
#[derive(Debug, Default, PartialEq)]
pub(super) struct State {
    pub head: Option<String>,
    pub branch: Option<String>,
    /// The changed files' names.
    pub changed: Vec<String>,
}

impl State {
    pub(super) fn read(out: &[u8]) -> State {
        let mut state = State::default();
        let mut words = out.split(|b| *b == 0).map(String::from_utf8_lossy);
        while let Some(word) = words.next() {
            if let Some(head) = word.strip_prefix("# branch.oid ") {
                state.head = Some(head.to_owned()).filter(|h| h != "(initial)");
            } else if let Some(branch) = word.strip_prefix("# branch.head ") {
                state.branch = Some(branch.to_owned()).filter(|b| b != "(detached)");
            }
            // the fields before a name: a change, a rename (its old name follows), a conflict
            let fields = match word.as_bytes().first() {
                Some(b'1') => 8,
                Some(b'2') => 9,
                Some(b'u') => 10,
                Some(b'?') => 1,
                _ => continue,
            };
            if fields == 9 {
                words.next();
            }
            let name = word.splitn(fields + 1, ' ').last().unwrap_or_default();
            // `x/` is a repository of its own in this one
            if !(fields == 1 && name.ends_with('/')) {
                state.changed.push(name.to_owned());
            }
        }
        state
    }
}

/// The repositories of chat `sid`, the best first: its own, then those of the chats under it.
pub(super) async fn tops(d: &Daemon, sid: Sid) -> Said<Vec<Found>> {
    let Some(d) = d.me.upgrade() else {
        return no(500, "the daemon is ending");
    };
    let found = blocking(move || look(&d, sid)).await?;
    found.iter().for_each(|f| known::met(&f.top));
    Ok(found)
}

/// The chats themselves could not be read.
pub(super) fn failed<T>(e: femme_store::Error) -> Said<T> {
    no(500, format!("the chats do not read: {e}"))
}

fn look(d: &Daemon, sid: Sid) -> Said<Vec<Found>> {
    let family = d.store.read(|c| {
        let Some(asked) = sessions::get_session(c, sid)? else {
            return Ok(None);
        };
        let open = sessions::list_sessions(c, false)?;
        let mut parents: HashMap<Sid, Option<Sid>> =
            open.iter().map(|s| (s.id, s.parent)).collect();
        // a chat may be closed and what it started still open
        for s in &open {
            let mut up = s.parent;
            while let Some(p) = up.filter(|p| !parents.contains_key(p)) {
                up = sessions::get_session(c, p)?.and_then(|s| s.parent);
                parents.insert(p, up);
            }
        }
        Ok(Some((asked, open, parents)))
    });
    let Some((asked, open, parents)) = family.or_else(failed)? else {
        return no(404, "no such chat");
    };
    let is_seat = d.org.read(|st| st.seat_of(sid).is_some());
    let under = under(d, sid, open, &parents);

    let mut tops = Tops::new(&d.cfg.home, &d.org.root);
    let mut found: Vec<Found> = Vec::new();
    add(d, &mut tops, &mut found, &asked, true)?;
    let own = found.len();
    work(d, &mut tops, &mut found, under)?;
    // a manager whose workers are all done still has something to show
    if is_seat && found.len() == own {
        let done = d.store.read(|c| sessions::list_sessions(c, true));
        let mut done = done.or_else(failed)?;
        let parents = done.iter().map(|s| (s.id, s.parent)).collect();
        done.retain(|s| s.closed.is_some());
        let mut done = self::under(d, sid, done, &parents);
        done.sort_by_key(|s| std::cmp::Reverse(s.closed));
        done.truncate(IN_ALL);
        work(d, &mut tops, &mut found, done)?;
    }
    Ok(found)
}

/// Those of `chats` that `sid` started, directly or not, or that are filed under its manager when it
/// is one's seat.
fn under(
    d: &Daemon,
    sid: Sid,
    mut chats: Vec<Session>,
    parents: &HashMap<Sid, Option<Sid>>,
) -> Vec<Session> {
    let parent = |s: Sid| parents.get(&s).copied().flatten();
    let below = |s: Sid| {
        // a chain of spawned chats is short; the bound only stops a loop in bad data
        let up = std::iter::successors(parent(s), |s| parent(*s));
        up.take(16).any(|p| p == sid)
    };
    d.org.read(|st| {
        let manager = st.seat_of(sid).map(|(p, _)| p.id.as_str());
        chats.retain(|s| {
            let filed = || manager.is_some() && st.person_of(s.id, parent) == manager;
            s.id != sid && st.seat_of(s.id).is_none() && (below(s.id) || filed())
        });
    });
    chats
}

/// Adds the repositories of `chats`, the last at work first, until there are enough.
fn work(d: &Daemon, tops: &mut Tops, found: &mut Vec<Found>, chats: Vec<Session>) -> Said<()> {
    let by_time = d.store.read(|c| {
        let mut by_time = Vec::with_capacity(chats.len());
        for s in chats {
            by_time.push((at(&s, &items::page_items(c, s.id, None, 1)?), s));
        }
        Ok(by_time)
    });
    let mut by_time = by_time.or_else(failed)?;
    by_time.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    for (_, s) in by_time {
        if found.len() >= IN_ALL {
            break;
        }
        add(d, tops, found, &s, false)?;
    }
    Ok(())
}

/// When a chat was last at work: its newest item's time.
fn at(s: &Session, newest_first: &[Item]) -> i64 {
    newest_first.first().map_or(s.created, |i| i.ts)
}

/// What a chat is called.
pub(super) fn name(s: &Session) -> &str {
    let label = s.label.as_deref().filter(|l| !l.trim().is_empty());
    label.or(s.name.as_deref()).unwrap_or(&s.handle)
}

/// What the store has of where a chat works: its folder and its newest calls.
pub(super) struct Calls {
    cwd: String,
    /// The bodies of the calls, the newest first, with the place of each among them.
    bodies: Vec<(usize, String)>,
    /// When it was last at work.
    at: i64,
}

/// Reads them, and nothing but them: the store has few readers, and the disk may be slow.
pub(super) fn calls(c: &Connection, s: &Session) -> femme_store::Result<Calls> {
    let items = items::page_items(c, s.id, None, ITEMS)?;
    let at = at(s, &items);
    let mut bodies = Vec::new();
    let mut long = 0;
    let calls = items.into_iter().filter(|i| i.kind == ItemKind::ToolCall);
    for (n, call) in calls.enumerate() {
        let body = match (call.body, &call.blob_hash) {
            (Some(body), _) => Some(body),
            (None, Some(hash)) if long < LONG_MAX => {
                long += 1;
                let bytes = items::get_blob(c, hash)?;
                bytes.and_then(|b| String::from_utf8(b).ok())
            }
            _ => None,
        };
        bodies.extend(body.map(|b| (n, b)));
    }
    Ok(Calls {
        cwd: s.cwd.clone(),
        bodies,
        at,
    })
}

/// The repositories a chat works in, the one it names most first.
pub(super) fn named(tops: &mut Tops, calls: &Calls) -> Vec<PathBuf> {
    // how much each repository counts, in the order they were met
    let mut named: Vec<(PathBuf, usize)> = Vec::new();
    let mut count = |top: PathBuf, n: usize| match named.iter_mut().find(|(t, _)| *t == top) {
        Some((_, sum)) => *sum += n,
        None => named.push((top, n)),
    };
    if let Some(top) = tops.around(Path::new(&calls.cwd)) {
        count(top, ITEMS);
    }
    for (n, body) in &calls.bodies {
        let mut paths = Vec::new();
        if let Ok(body) = serde_json::from_str::<Value>(body) {
            tops.paths_in(&body["input"], &mut paths);
        }
        let here: HashSet<PathBuf> = paths.iter().filter_map(|p| tops.around(p)).collect();
        for top in here {
            count(top, ITEMS - n);
        }
    }
    named.sort_by(|(a, m), (b, n)| n.cmp(m).then_with(|| a.cmp(b)));
    named.into_iter().map(|(top, _)| top).collect()
}

fn add(d: &Daemon, tops: &mut Tops, found: &mut Vec<Found>, s: &Session, own: bool) -> Said<()> {
    let calls = d.store.read(|c| calls(c, s)).or_else(failed)?;
    let at = calls.at;
    for top in named(tops, &calls).into_iter().take(PER_CHAT) {
        if found.len() < IN_ALL && !found.iter().any(|f| f.top == top) {
            found.push(Found {
                top,
                sid: s.id,
                chat: name(s).to_owned(),
                own,
                at,
            });
        }
    }
    Ok(())
}

/// Finds the repository around a path by looking for `.git` on the way up, each folder once.
pub(super) struct Tops {
    /// Home as the disk resolves it and as configured.
    homes: [PathBuf; 2],
    /// The seats' own folders: a repository there is a notebook, not work.
    org: PathBuf,
    seen: HashMap<PathBuf, Option<PathBuf>>,
}

impl Tops {
    pub(super) fn new(home: &Path, org: &Path) -> Tops {
        Tops {
            homes: [place::real(home), home.to_owned()],
            org: place::real(org),
            seen: HashMap::new(),
        }
    }

    /// The top of the repository `path` is in, also when the path itself is gone.
    pub(super) fn around(&mut self, path: &Path) -> Option<PathBuf> {
        let climbs = path.components().any(|c| c == Component::ParentDir);
        if climbs || !self.homes.iter().any(|h| path.starts_with(h)) {
            return None;
        }
        let there = path.ancestors().find_map(|a| a.canonicalize().ok())?;
        let mut passed = Vec::new();
        let mut top = None;
        for dir in there.ancestors() {
            if dir == self.homes[0] || !dir.starts_with(&self.homes[0]) {
                break;
            }
            if let Some(known) = self.seen.get(dir) {
                top = known.clone();
                break;
            }
            passed.push(dir.to_owned());
            if place::is_top(dir) {
                top = Some(dir.to_owned()).filter(|t| !t.starts_with(&self.org));
                break;
            }
        }
        self.seen
            .extend(passed.into_iter().map(|p| (p, top.clone())));
        top
    }

    /// The paths under home that a call's input names.
    pub(super) fn paths_in(&self, input: &Value, out: &mut Vec<PathBuf>) {
        match input {
            Value::String(s) => self.paths(s, out),
            Value::Array(all) => all.iter().for_each(|v| self.paths_in(v, out)),
            Value::Object(all) => {
                let places = all
                    .iter()
                    .filter(|(k, _)| !NOT_PLACES.contains(&k.as_str()));
                places.for_each(|(_, v)| self.paths_in(v, out));
            }
            _ => {}
        }
    }

    fn paths(&self, s: &str, out: &mut Vec<PathBuf>) {
        // a field that is a path, whatever is in its name
        if s.starts_with('/') && !s.contains('\n') {
            out.push(s.into());
        }
        let mut end = s.len().min(SCAN_MAX);
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        let s = &s[..end];
        let homes = self.homes.iter().map(|h| format!("{}/", h.display()));
        let mut starts: Vec<String> = homes.collect();
        starts.dedup();
        starts.extend(["~/", "$HOME/", "${HOME}/"].map(str::to_owned));
        for start in &starts {
            for (i, _) in s.match_indices(start.as_str()) {
                let before = s[..i].chars().next_back();
                if before.is_some_and(|c| c.is_alphanumeric() || "._-/~".contains(c)) {
                    continue;
                }
                let rest = &s[i + start.len()..];
                let quote = before.filter(|c| "\"'`".contains(*c));
                let end = match quote {
                    Some(q) => rest.find([q, '\n']),
                    None => rest
                        .find(|c: char| c.is_whitespace() || "\"'`;|&<>()$*?[]{},:=\\".contains(c)),
                };
                out.push(self.homes[0].join(&rest[..end.unwrap_or(rest.len())]));
            }
        }
    }
}
