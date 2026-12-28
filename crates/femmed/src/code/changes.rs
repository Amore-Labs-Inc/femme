//! `GET changes`: the files a range changed, with how much.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

use serde_json::{json, Value};

use super::git::{self, git};
use super::{blocking, no, place, Said};

/// The most files that are named; the rest is a number.
const FILES_MAX: usize = 2000;
/// The most bytes read to count the lines of files git does not track, per file and in all.
const COUNT_MAX: (u64, u64) = (16 << 20, 64 << 20);
/// What is there before the first commit: git knows it without having it stored.
const NOTHING: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

#[derive(Debug, Default, PartialEq)]
pub(super) struct File {
    pub path: String,
    pub old: Option<String>,
    pub status: char,
    pub add: u64,
    pub del: u64,
    pub bin: bool,
}

pub(super) async fn of(root: &Path, range: &str) -> Said<Value> {
    let (from, to, commit) = match range {
        "uncommitted" => (git::head(root).await?, None, None),
        "branch" => (Some(left_base(root).await?), None, None),
        _ => {
            let hash = match range {
                "last" => match git::head(root).await? {
                    Some(head) => head,
                    None => return no(404, "there is no commit yet"),
                },
                rev => git::known(root, rev).await?,
            };
            let c = git::one(root, &hash).await?;
            // a merge is what it brought to its first parent
            (c.parents.first().cloned(), Some(hash), Some(c))
        }
    };
    let mut files = match &to {
        Some(to) => between(root, from.as_deref(), Some(to)).await?,
        None => to_work(root, from.as_deref()).await?,
    };
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let more = files.len().saturating_sub(FILES_MAX);
    files.truncate(FILES_MAX);
    if to.is_none() {
        files = counted(root, files).await?;
    }
    let shown = |f: &File| {
        json!({
            "path": f.path, "old": f.old, "status": f.status.to_string(),
            "add": f.add, "del": f.del, "bin": f.bin,
        })
    };
    Ok(json!({
        "range": range, "from": from, "to": to.as_deref().unwrap_or("work"),
        "files": files.iter().map(shown).collect::<Vec<_>>(),
        "commit": commit.map(|c| c.shown()), "more": more,
    }))
}

/// The commit where HEAD left the branch it is compared with.
async fn left_base(root: &Path) -> Said<String> {
    let Some(head) = git::head(root).await? else {
        return no(404, "there is no commit yet");
    };
    let branch = git::branch(root).await?;
    let Some(base) = git::base(root, branch.as_deref()).await? else {
        return no(400, "there is no main branch to compare with");
    };
    let args = ["merge-base", &base, &head];
    match git::line(root, &args).await? {
        Some(from) => Ok(from),
        None => {
            let base = git::short(&base);
            no(400, format!("this branch and {base} share no commit"))
        }
    }
}

/// The files that differ between two commits, or a commit and the work tree. A submodule is one
/// entry, its own files are not looked at.
async fn between(root: &Path, from: Option<&str>, to: Option<&str>) -> Said<Vec<File>> {
    let mut args = vec!["diff", "--raw", "--numstat", "-z", "-M"];
    args.extend(["--no-ext-diff", "--no-textconv", "--no-color"]);
    args.extend(["--ignore-submodules=dirty", from.unwrap_or(NOTHING)]);
    args.extend(to);
    args.push("--");
    Ok(read(&git(root, &args).await?))
}

/// Reads `diff --raw --numstat -z`: every file's record, then every file's counts.
pub(super) fn read(out: &[u8]) -> Vec<File> {
    let mut words = out.split(|b| *b == 0).map(String::from_utf8_lossy);
    let mut files: Vec<File> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    while let Some(word) = words.next() {
        let mut next = || words.next().unwrap_or_default().into_owned();
        if let Some(record) = word.strip_prefix(':') {
            let status = record.rsplit(' ').next().and_then(|s| s.chars().next());
            let status = status.unwrap_or('M');
            let first = next();
            let (path, old) = match status {
                'R' | 'C' => (next(), Some(first)),
                _ => (first, None),
            };
            // a file in conflict has a record for that too (`U`); a type that changed (`T`) is one
            // more way to be modified
            let status = if "ADR".contains(status) { status } else { 'M' };
            let i = *at.entry(path.clone()).or_insert(files.len());
            if i == files.len() {
                files.push(File {
                    path,
                    old,
                    status,
                    ..File::default()
                });
            }
            continue;
        }
        let mut parts = word.splitn(3, '\t');
        let (Some(add), Some(del), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let path = match path {
            "" => (next(), next()).1,
            path => path.to_owned(),
        };
        if let Some(f) = at.get(&path).map(|i| &mut files[*i]) {
            f.bin |= add == "-";
            f.add = f.add.max(add.parse().unwrap_or(0));
            f.del = f.del.max(del.parse().unwrap_or(0));
        }
    }
    files
}

/// A commit against the work tree, with the files git does not track yet.
async fn to_work(root: &Path, from: Option<&str>) -> Said<Vec<File>> {
    let args = ["ls-files", "-z", "--others", "--exclude-standard"];
    let (files, others) = tokio::join!(between(root, from, None), git(root, &args));
    let mut files = files?;
    let gone: HashMap<String, usize> = files
        .iter()
        .enumerate()
        .filter(|(_, f)| f.status == 'D')
        .map(|(i, f)| (f.path.clone(), i))
        .collect();
    for path in others?.split(|b| *b == 0) {
        let path = String::from_utf8_lossy(path).into_owned();
        // `x/` is a repository of its own in this one
        if path.is_empty() || path.ends_with('/') {
            continue;
        }
        match gone.get(&path) {
            // taken out of the index and still on the disk: changed at most
            Some(i) => files[*i].status = 'M',
            None => files.push(File {
                path,
                status: '?',
                ..File::default()
            }),
        }
    }
    Ok(files)
}

/// Counts the lines of the files git has no counts for.
async fn counted(root: &Path, mut files: Vec<File>) -> Said<Vec<File>> {
    let root = root.to_owned();
    blocking(move || {
        let mut left = COUNT_MAX.1;
        for f in files.iter_mut().filter(|f| f.status == '?') {
            let Ok(Some(at)) = place::on_disk(&root, &f.path) else {
                continue;
            };
            match at.symlink_metadata() {
                Ok(m) if m.is_symlink() => f.add = 1,
                Ok(m) if m.is_file() && m.len() <= COUNT_MAX.0.min(left) => {
                    left -= m.len();
                    (f.add, f.bin) = lines(&at).unwrap_or_default();
                }
                _ => {}
            }
        }
        Ok(files)
    })
    .await
}

/// A file's lines as git counts them, and whether git calls it binary (a NUL near its start).
fn lines(file: &Path) -> std::io::Result<(u64, bool)> {
    let mut file = std::fs::File::open(file)?.take(COUNT_MAX.0);
    let mut buf = vec![0; 64 << 10];
    let (mut n, mut last, mut seen) = (0, b'\n', 0);
    loop {
        let got = file.read(&mut buf)?;
        if got == 0 {
            return Ok((n + u64::from(last != b'\n'), false));
        }
        let near = 8000usize.saturating_sub(seen).min(got);
        if buf[..near].contains(&0) {
            return Ok((0, true));
        }
        n += buf[..got].iter().filter(|b| **b == b'\n').count() as u64;
        last = buf[got - 1];
        seen += got;
    }
}
