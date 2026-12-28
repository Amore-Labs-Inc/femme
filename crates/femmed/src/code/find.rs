//! `GET find`: what the user clicked in a message, as a file or a commit of the chat's repositories.
//! `POST names`: which words of the messages on screen would be found, so that only those are links.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use femme_proto::Sid;

use super::git::{self, git};
use super::repos::{self, Tops};
use super::{blocking, decoded, known, no, place, Said};
use crate::daemon::Daemon;

/// The most words `names` looks for at once, and the longest one.
const NAMES: usize = 300;
const NAME_MAX: usize = 1024;

/// A word of a message without what an address has around the path.
fn plain(text: &str) -> Said<String> {
    let text = text.trim();
    Ok(match text.strip_prefix("file://") {
        // `file://<this machine>/…` too
        Some(url) => decoded(url.find('/').map_or(url, |i| &url[i..]))?,
        None => text.to_owned(),
    })
}

fn is_absolute(text: &str) -> bool {
    text.starts_with('/') || text.starts_with("~/")
}

/// Those of `words` that `what` finds, each repository read once for all of them.
pub(super) async fn names_there(d: &Daemon, sid: Sid, words: Vec<String>) -> Said<Value> {
    let words = words.into_iter().filter(|w| w.len() <= NAME_MAX);
    let words: Vec<(String, String)> = words
        .take(NAMES)
        .filter_map(|w| plain(&w).ok().map(|p| (w, p)))
        .collect();
    let (whole, short): (Vec<_>, Vec<_>) = words.into_iter().partition(|(_, p)| is_absolute(p));
    let mut there: Vec<String> = Vec::new();

    let home = d.cfg.home.clone();
    let mut tops = Tops::new(&home, &d.org.root);
    let found = blocking(move || {
        let of = |(word, path): (String, String)| {
            let (root, _) = on_disk(&mut tops, &home, &path)?;
            Some((word, root))
        };
        Ok(whole.into_iter().filter_map(of).collect::<Vec<_>>())
    })
    .await?;
    let mut ours: HashMap<PathBuf, bool> = HashMap::new();
    for (word, root) in found {
        let known = match ours.get(&root) {
            Some(known) => *known,
            None => {
                let known = known::check(d, &root).await.is_ok();
                ours.insert(root, known);
                known
            }
        };
        there.extend(known.then_some(word));
    }

    let mut left = short;
    let roots = match left.is_empty() {
        true => Vec::new(),
        false => repos::tops(d, sid).await?,
    };
    for root in roots.into_iter().map(|f| f.top) {
        if left.is_empty() {
            break;
        }
        let asked: Vec<&str> = left.iter().map(|(_, p)| p.as_str()).collect();
        // one repository that does not read does not hide the next
        let commits = git::which_commits(&root, &asked).await.unwrap_or_default();
        let listing = Listing::lately(&root).await.unwrap_or_default();
        let (hits, rest) = blocking(move || {
            let is_there = |(_, p): &(String, String)| {
                commits.contains(p)
                    || names(p)
                        .iter()
                        .any(|(n, _)| listing.find(&root, n).is_some())
            };
            Ok(left.into_iter().partition::<Vec<_>, _>(is_there))
        })
        .await?;
        there.extend(hits.into_iter().map(|(word, _)| word));
        left = rest;
    }
    Ok(json!({ "there": there }))
}

pub(super) async fn what(d: &Daemon, sid: Sid, text: &str) -> Said<Value> {
    let text = plain(text)?;
    if is_absolute(&text) {
        let home = d.cfg.home.clone();
        let mut tops = Tops::new(&home, &d.org.root);
        let (root, hit) = blocking(move || {
            on_disk(&mut tops, &home, &text)
                .map_or_else(|| no(404, "no such file in a repository"), Ok)
        })
        .await?;
        known::check(d, &root).await?;
        return Ok(hit);
    }
    let roots: Vec<PathBuf> = repos::tops(d, sid)
        .await?
        .into_iter()
        .map(|f| f.top)
        .collect();
    if git::is_hash(&text) {
        for root in &roots {
            // one repository that does not read does not hide the next
            if let Ok(Some(hash)) = git::commit(root, &text).await {
                let root = root.to_string_lossy();
                return Ok(json!({ "kind": "commit", "root": root, "hash": hash }));
            }
        }
    }
    let mut all = Vec::with_capacity(roots.len());
    for root in roots {
        all.push((Listing::read(&root).await.unwrap_or_default(), root));
    }
    blocking(move || {
        for (name, line) in names(&text) {
            for (listing, root) in &all {
                if let Some(path) = listing.find(root, &name) {
                    return Ok(file(root, &path, line));
                }
            }
        }
        no(404, "nothing by that name in this chat's repositories")
    })
    .await
}

/// The file a whole path names, with or without a line at its end, and the repository it is in.
fn on_disk(tops: &mut Tops, home: &Path, text: &str) -> Option<(PathBuf, Value)> {
    names(text).iter().find_map(|(name, line)| {
        let own = name.strip_prefix("~/").map(|rest| home.join(rest));
        let (root, path) = absolute(tops, &own.unwrap_or_else(|| name.into()))?;
        let hit = file(&root, &path, *line);
        Some((root, hit))
    })
}

fn file(root: &Path, path: &str, line: Option<u64>) -> Value {
    json!({ "kind": "file", "root": root.to_string_lossy(), "path": path, "line": line })
}

/// What `text` may name: itself, or without the `:line`, `:from-to` or `:line:column` at its end.
pub(super) fn names(text: &str) -> Vec<(String, Option<u64>)> {
    let mut all = vec![(text.to_owned(), None)];
    let mut rest = text;
    for _ in 0..2 {
        let Some((name, lines)) = rest.rsplit_once(':') else {
            break;
        };
        let (from, to) = lines.split_once('-').unwrap_or((lines, "0"));
        let (Ok(from), Ok(_)) = (from.parse::<u64>(), to.parse::<u64>()) else {
            break;
        };
        all.push((name.to_owned(), Some(from).filter(|n| *n > 0)));
        rest = name;
    }
    all
}

/// The repository and path of a file on the disk.
fn absolute(tops: &mut Tops, at: &Path) -> Option<(PathBuf, String)> {
    let root = tops.around(at)?;
    // the folder resolved, as the root is; a link's own name stays
    let dir = at.parent()?.canonicalize().ok()?;
    let path = dir.strip_prefix(&root).ok()?.join(at.file_name()?);
    let path = path.to_str()?.to_owned();
    is_file(&root, &path).then_some((root, path))
}

fn is_file(root: &Path, path: &str) -> bool {
    let at = place::on_disk(root, path).ok().flatten();
    let meta = at.and_then(|at| at.symlink_metadata().ok());
    meta.is_some_and(|m| !m.is_dir())
}

/// The names of a repository's files, as git gives them: those it tracks, then the new ones.
#[derive(Default)]
struct Listing([Vec<u8>; 2]);

/// The listings `names` read lately. Every screenful has a word that is in no repository, and that one
/// goes through all of them.
static LATELY: Mutex<Vec<(PathBuf, Instant, Arc<Listing>)>> = Mutex::new(Vec::new());
/// How long one of them is good, and how many are kept.
const LATELY_FOR: Duration = Duration::from_secs(30);
const LATELY_MAX: usize = 24;

impl Listing {
    /// One that may be some seconds old. A click (`find`) reads anew.
    async fn lately(root: &Path) -> Said<Arc<Listing>> {
        let good = |at: &Instant| at.elapsed() < LATELY_FOR;
        let kept = {
            let kept = LATELY.lock().unwrap();
            let kept = kept.iter().find(|(r, at, _)| r == root && good(at));
            kept.map(|(_, _, listing)| listing.clone())
        };
        if let Some(listing) = kept {
            return Ok(listing);
        }
        let listing = Arc::new(Listing::read(root).await?);
        let mut kept = LATELY.lock().unwrap();
        kept.retain(|(r, at, _)| r != root && good(at));
        if kept.len() >= LATELY_MAX {
            kept.remove(0);
        }
        kept.push((root.to_owned(), Instant::now(), listing.clone()));
        drop(kept);
        // a big repository's names are not held for longer than they are of use
        tokio::spawn(async {
            tokio::time::sleep(LATELY_FOR).await;
            let mut kept = LATELY.lock().unwrap();
            kept.retain(|(_, at, _)| at.elapsed() < LATELY_FOR);
        });
        Ok(listing)
    }

    async fn read(root: &Path) -> Said<Listing> {
        let tracked = git(root, &["ls-files", "-z", "--cached"]).await?;
        let new = git(root, &["ls-files", "-z", "--others", "--exclude-standard"]).await?;
        Ok(Listing([tracked, new]))
    }

    /// The file `name` is in `root`: its path there, or the end of exactly one file's path. Reads the
    /// disk.
    fn find(&self, root: &Path, name: &str) -> Option<String> {
        let name = name.trim_start_matches("./");
        place::inside(name).ok()?;
        if is_file(root, name) {
            return Some(name.to_owned());
        }
        let end = format!("/{name}");
        for names in &self.0 {
            let paths = names.split(|b| *b == 0);
            // a file in conflict is listed once per side
            let mut hits: Vec<&[u8]> = paths.filter(|p| p.ends_with(end.as_bytes())).collect();
            hits.dedup();
            match hits[..] {
                [] => {}
                [hit] => {
                    let hit = String::from_utf8_lossy(hit).into_owned();
                    return is_file(root, &hit).then_some(hit);
                }
                _ => return None,
            }
        }
        None
    }
}
