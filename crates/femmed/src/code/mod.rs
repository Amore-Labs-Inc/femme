//! Coding mode's half of the daemon (docs/coding-mode.md, which is the contract): what a repository
//! on this machine looks like now and looked like before, for the desktop's code tile.
//!
//! | file | holds |
//! |---|---|
//! | `mod.rs` | the calls under `/api/code` and what a query says |
//! | `place.rs` | which folders and paths a client may name |
//! | `known.rs` | whether a chat works in a repository, and which are at it now |
//! | `secret.rs` | the files that are not shown |
//! | `git.rs` | how git is run, revisions, commits |
//! | `changes.rs` | the changed files of a range |
//! | `side.rs` | one file as it was in a commit, or is on the disk |
//! | `repos.rs` | which repositories a chat works in |
//! | `find.rs` | the file or commit behind a word of a message |
//! | `watch.rs` | the long poll |
//! | `restore.rs` | an old version put back, the only write |
//!
//! Everything is read from git and the disk, and only in repositories a chat works in (`stamp` alone
//! answers for any file `FsRead` would read). Whoever gets here may read files with `FsRead` too: both
//! are requests of the `ctrl` stream, which only an enrolled device or this machine's own socket has.

mod changes;
mod find;
mod git;
mod known;
mod place;
mod repos;
mod restore;
mod secret;
mod side;
#[cfg(test)]
mod tests;
mod watch;

pub(crate) use git::ask as ask_git;

use std::future::Future;

use femme_proto::rpc::ErrCode;
use femme_proto::Sid;
use serde_json::{json, Value};

use crate::daemon::Daemon;

const PREFIX: &str = "/api/code";
/// The most text one side of a diff, or a restored file, has.
const TEXT_MAX: usize = 2 << 20;
/// How many commits `log` answers with, unasked and at most.
const LOG: (usize, usize) = (50, 200);

/// What was asked for, or a status and why not, in words for the user.
type Said<T> = Result<T, (u16, String)>;

fn no<T>(status: u16, why: impl Into<String>) -> Said<T> {
    Err((status, why.into()))
}

/// Whether a `BoardApi` call is for coding mode.
pub(crate) fn is_ours(path: &str) -> bool {
    path.strip_prefix(PREFIX)
        .is_some_and(|r| r.is_empty() || r.starts_with(['/', '?']))
}

/// The feature a call is a use of, for the usage log. Everything else here is a read the open tile
/// makes by itself.
pub(crate) fn feature(method: &str, path: &str) -> Option<&'static str> {
    let restores = method.eq_ignore_ascii_case("POST") && is_restore(path);
    restores.then_some("code: restore")
}

fn is_restore(path: &str) -> bool {
    path.split('?').next() == Some("/api/code/restore")
}

/// Whether a `POST` only asks: `names` has its words in the body because they are many. They are words of
/// messages, asked for each screenful, and no retry needs the first answer.
pub(crate) fn only_asks(path: &str) -> bool {
    path.split('?').next() == Some("/api/code/names")
}

/// The most a restore may weigh beside a usual request: its text, each byte of it escaped in the
/// longest way JSON has.
pub(crate) fn body_max(path: &str) -> Option<usize> {
    is_restore(path).then_some(6 * TEXT_MAX)
}

/// Answers a call under `/api/code`. `gone` ends when nobody waits for the answer any more.
pub(crate) async fn call(
    d: &Daemon,
    method: &str,
    path: &str,
    body: &str,
    gone: impl Future<Output = ()>,
) -> (u16, String) {
    match answer(d, method, path, body, gone).await {
        Ok(v) => (200, v.to_string()),
        Err((status, why)) => (status, json!({ "error": why }).to_string()),
    }
}

async fn answer(
    d: &Daemon,
    method: &str,
    path: &str,
    body: &str,
    gone: impl Future<Output = ()>,
) -> Said<Value> {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let rest = path.strip_prefix(PREFIX).unwrap_or_default();
    let q = Query::read(query)?;
    let root = || root(d, q.need("root"));
    match (method.to_ascii_uppercase().as_str(), rest.trim_matches('/')) {
        ("GET", "repos") => repos::list(d, sid(&q)?).await,
        ("GET", "changes") => changes::of(&root().await?, q.need("range")?).await,
        ("GET", "file") => {
            let path = q.need("path")?;
            let old = q.get("old").filter(|o| !o.is_empty()).unwrap_or(path);
            let (from, to) = (q.need("from")?, q.need("to")?);
            side::both(&root().await?, (from, old), (to, path)).await
        }
        ("GET", "log") => {
            let path = q.get("path").filter(|p| !p.is_empty());
            let limit = match q.get("limit").map(str::parse::<usize>) {
                None => LOG.0,
                Some(Ok(n)) => n.clamp(1, LOG.1),
                Some(Err(_)) => return no(400, "limit is not a number"),
            };
            git::log(&root().await?, path, limit).await
        }
        ("GET", "watch") => {
            let path = q.get("path").filter(|p| !p.is_empty());
            watch::until(&root().await?, path, q.get("stamp"), gone).await
        }
        ("GET", "stamp") => {
            // Any file the chat may read, in a repository or not.
            let path = q.need("path")?.to_owned();
            match crate::front::fs::stamp(d, sid(&q)?, path).await {
                Ok(stamp) => Ok(json!({ "stamp": stamp })),
                Err(e) if e.code == ErrCode::NotFound => no(404, e.msg),
                Err(e) => no(400, e.msg),
            }
        }
        ("GET", "find") => find::what(d, sid(&q)?, q.need("text")?).await,
        ("POST", "names") => {
            let v: Value = serde_json::from_str(body).or_else(|_| no(400, "not JSON"))?;
            let sid = v["sid"].as_str().and_then(|s| s.parse().ok());
            let Some(sid) = sid else {
                return no(400, "sid: not a chat's id");
            };
            let words = v["names"].as_array().into_iter().flatten();
            let words = words
                .filter_map(|w| w.as_str().map(str::to_owned))
                .collect();
            find::names_there(d, sid, words).await
        }
        ("POST", "restore") => {
            let v: Value = serde_json::from_str(body).or_else(|_| no(400, "not JSON"))?;
            restore::put(d, &v).await
        }
        _ => no(404, "not a code route"),
    }
}

/// The repository a call names, which has to be one of the chats'.
async fn root(d: &Daemon, asked: Said<&str>) -> Said<std::path::PathBuf> {
    let top = place::root(&d.cfg.home, asked).await?;
    known::check(d, &top).await?;
    Ok(top)
}

fn sid(q: &Query) -> Said<Sid> {
    let s = q.need("sid")?;
    s.parse().or_else(|_| no(400, "sid: not a chat's id"))
}

/// Runs disk or database work off the async workers.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Said<T> + Send + 'static) -> Said<T> {
    let done = tokio::task::spawn_blocking(f).await;
    done.unwrap_or_else(|_| no(500, "reading the disk failed"))
}

/// What follows the `?`, percent-decoded. A `+` is a `+`: file names have them.
struct Query(Vec<(String, String)>);

impl Query {
    fn read(query: &str) -> Said<Query> {
        let pairs = query.split('&').filter(|p| !p.is_empty());
        let pair = |p: &str| {
            let (name, value) = p.split_once('=').unwrap_or((p, ""));
            Ok((name.to_owned(), decoded(value)?))
        };
        pairs.map(pair).collect::<Said<_>>().map(Query)
    }

    fn get(&self, name: &str) -> Option<&str> {
        let found = self.0.iter().find(|(n, _)| n == name);
        found.map(|(_, v)| v.as_str())
    }

    fn need(&self, name: &str) -> Said<&str> {
        match self.get(name) {
            Some(v) if !v.is_empty() => Ok(v),
            _ => no(400, format!("{name} is missing")),
        }
    }
}

/// Percent-decoded; what does not decode to text is refused, not guessed at.
fn decoded(s: &str) -> Said<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.as_bytes();
    while let Some((&b, rest)) = bytes.split_first() {
        let hex = |b: &u8| (*b as char).to_digit(16);
        let code = match rest {
            [a, c, ..] if b == b'%' => hex(a).zip(hex(c)).map(|(a, c)| (a * 16 + c) as u8),
            _ => None,
        };
        bytes = if code.is_some() { &rest[2..] } else { rest };
        out.push(code.unwrap_or(b));
    }
    String::from_utf8(out).or_else(|_| no(400, "a value is not UTF-8"))
}
