//! `GET watch`: held until the repository, or the file on show, is not as it was. Nothing is looked
//! at when nobody waits here.

use std::future::Future;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::time::Instant;

use super::git::git;
use super::repos::State;
use super::{blocking, place, Said};

/// The longest a call is held.
const HELD: Duration = Duration::from_secs(10);
/// How often the one file is looked at, and the whole repository.
const FILE: Duration = Duration::from_millis(300);
const REPO: Duration = Duration::from_secs(2);
/// The most changed files whose size and time are looked at.
const STAT_MAX: usize = 2000;

/// Answers when `stamp` is not how things are, after [`HELD`], or when nobody waits any more.
pub(super) async fn until(
    root: &Path,
    path: Option<&str>,
    stamp: Option<&str>,
    gone: impl Future<Output = ()>,
) -> Said<Value> {
    path.map_or(Ok(()), place::inside)?;
    let answer = |stamp: String, changed: bool| Ok(json!({ "stamp": stamp, "changed": changed }));
    let start = Instant::now();
    let now = whole(root, path).await?;
    let Some(was) = stamp.filter(|s| !s.is_empty()) else {
        return answer(now, false);
    };
    if now != was {
        return answer(now, true);
    }
    // a repository git needs long for is asked less often
    let every = REPO.max(start.elapsed() * 10);
    let changes = async {
        let (_, file_was) = was.split_once('.').unwrap_or((was, ""));
        let mut looked = Instant::now();
        loop {
            tokio::time::sleep(FILE).await;
            let moved = path.is_some() && file(root, path).await? != file_was;
            if moved || looked.elapsed() >= every {
                let now = whole(root, path).await?;
                if now != was {
                    return Ok(now);
                }
                looked = Instant::now();
            }
        }
    };
    tokio::select! {
        now = changes => answer(now?, true),
        () = tokio::time::sleep_until(start + HELD) => answer(was.to_owned(), false),
        () = gone => answer(was.to_owned(), false),
    }
}

/// `<the repository>.<the file>`, both as a hash.
async fn whole(root: &Path, path: Option<&str>) -> Said<String> {
    // The file first: one that is written meanwhile is then seen as changed the next time.
    let file = file(root, path).await?;
    let args = [
        "status",
        "--porcelain=v2",
        "--branch",
        "--no-ahead-behind",
        "-z",
    ];
    let more = ["--untracked-files=all", "--ignore-submodules=dirty"];
    // The head, and for each changed file what the index has of it.
    let out = git(root, &[&args[..], &more].concat()).await?;
    let root = root.to_owned();
    let repo = blocking(move || {
        let mut h = DefaultHasher::new();
        out.hash(&mut h);
        for path in State::read(&out).changed.iter().take(STAT_MAX) {
            look(&root.join(path)).hash(&mut h);
        }
        Ok(h.finish())
    })
    .await?;
    Ok(format!("{repo:016x}.{file}"))
}

async fn file(root: &Path, path: Option<&str>) -> Said<String> {
    let Some(path) = path.map(str::to_owned) else {
        return Ok(String::new());
    };
    let root = root.to_owned();
    blocking(move || {
        let mut h = DefaultHasher::new();
        path.hash(&mut h);
        look(&root.join(path)).hash(&mut h);
        Ok(format!("{:016x}", h.finish()))
    })
    .await
}

/// What tells that a file was written: its size and time, and which file it is.
fn look(at: &Path) -> Option<(u64, i64, i64, u64)> {
    let m = at.symlink_metadata().ok()?;
    Some((m.len(), m.mtime(), m.mtime_nsec(), m.ino()))
}
