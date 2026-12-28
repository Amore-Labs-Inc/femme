//! `GET find`: what the user clicked in a message, as a file or a commit of the chat's repositories.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use femme_proto::Sid;

use super::git::{self, git};
use super::repos::{self, Tops};
use super::{blocking, decoded, known, no, place, Said};
use crate::daemon::Daemon;

pub(super) async fn what(d: &Daemon, sid: Sid, text: &str) -> Said<Value> {
    let text = text.trim();
    let text = match text.strip_prefix("file://") {
        // `file://<this machine>/…` too
        Some(url) => decoded(url.find('/').map_or(url, |i| &url[i..]))?,
        None => text.to_owned(),
    };
    let names = names(&text);
    if text.starts_with('/') || text.starts_with("~/") {
        let home = d.cfg.home.clone();
        let mut tops = Tops::new(&home, &d.org.root);
        let (root, hit) = blocking(move || {
            let hit = names.iter().find_map(|(name, line)| {
                let own = name.strip_prefix("~/").map(|rest| home.join(rest));
                let (root, path) = absolute(&mut tops, &own.unwrap_or_else(|| name.into()))?;
                let hit = file(&root, &path, *line);
                Some((root, hit))
            });
            hit.map_or_else(|| no(404, "no such file in a repository"), Ok)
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
    for (name, line) in &names {
        let name = name.trim_start_matches("./");
        if place::inside(name).is_err() {
            continue;
        }
        for root in &roots {
            if let Ok(Some(path)) = in_repo(root, name).await {
                return Ok(file(root, &path, *line));
            }
        }
    }
    no(404, "nothing by that name in this chat's repositories")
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

/// The file `name` is in `root`: its path there, or the end of exactly one file's path. Files git
/// tracks come first, then new ones.
async fn in_repo(root: &Path, name: &str) -> Said<Option<String>> {
    let (r, n) = (root.to_owned(), name.to_owned());
    if blocking(move || Ok(is_file(&r, &n))).await? {
        return Ok(Some(name.to_owned()));
    }
    let end = format!("/{name}");
    for which in [&["--cached"][..], &["--others", "--exclude-standard"]] {
        let out = git(root, &[&["ls-files", "-z"], which].concat()).await?;
        let paths = out
            .split(|b| *b == 0)
            .filter(|p| p.ends_with(end.as_bytes()));
        // a file in conflict is listed once per side
        let mut hits: Vec<&[u8]> = paths.collect();
        hits.dedup();
        match hits[..] {
            [] => {}
            [hit] => {
                let (root, hit) = (root.to_owned(), String::from_utf8_lossy(hit).into_owned());
                return blocking(move || Ok(is_file(&root, &hit).then_some(hit))).await;
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}
