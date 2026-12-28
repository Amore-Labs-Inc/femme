//! `GET file`: the two sides of one file's diff, each whole.

use std::io::Read;
use std::path::Path;

use serde_json::{json, Value};

use super::git::{self, git};
use super::{blocking, no, place, secret, Said, TEXT_MAX};

/// `from` and `to`, each a revision word and the file's path there.
pub(super) async fn both(root: &Path, from: (&str, &str), to: (&str, &str)) -> Said<Value> {
    place::inside(from.1)?;
    place::inside(to.1)?;
    // A file that holds secrets does not show them under the name it was given since, or had before.
    let secret = secret::is_secret(from.1) || secret::is_secret(to.1);
    let (old, new) = tokio::join!(one(root, from, secret), one(root, to, secret));
    Ok(json!({ "old": old?, "new": new? }))
}

/// A file as it was in a commit, is on the disk, or `null` where there is none.
async fn one(root: &Path, (at, path): (&str, &str), secret: bool) -> Said<Value> {
    match at {
        "none" => Ok(Value::Null),
        "work" => on_disk(root, path, secret).await,
        rev => in_commit(root, &git::known(root, rev).await?, path, secret).await,
    }
}

async fn in_commit(root: &Path, commit: &str, path: &str, secret: bool) -> Said<Value> {
    let args = ["ls-tree", "-z", "-l", "--full-tree", commit, "--", path];
    let out = git(root, &args).await?;
    let out = String::from_utf8_lossy(&out);
    // `100644 blob <hash>    <size>\t<path>`
    let fields = out.split('\t').next().unwrap_or_default();
    let fields: Vec<&str> = fields.split_whitespace().collect();
    match fields[..] {
        [_, "blob", hash, size] => match size.parse::<u64>() {
            Ok(size) if secret => Ok(untold(size, "secret")),
            Ok(size) if size > TEXT_MAX as u64 => Ok(untold(size, "big")),
            _ => Ok(told(git(root, &["cat-file", "blob", hash]).await?)),
        },
        [_, "commit", hash, _] => Ok(submodule(hash)),
        _ => Ok(Value::Null),
    }
}

enum Disk {
    None,
    Side(Value),
    /// A submodule, at the commit checked out there.
    Repo(std::path::PathBuf),
}

async fn on_disk(root: &Path, path: &str, secret: bool) -> Said<Value> {
    let why = match secret {
        true => Some("secret"),
        false => secret::why(root, path).await?,
    };
    let (root, path) = (root.to_owned(), path.to_owned());
    match blocking(move || look(&root, &path, why)).await? {
        Disk::None => Ok(Value::Null),
        Disk::Side(side) => Ok(side),
        Disk::Repo(dir) => Ok(git::head(&dir)
            .await?
            .map_or(Value::Null, |h| submodule(&h))),
    }
}

/// A link is what git keeps of it, the name it points to: it is never followed.
/// With a `why` it is not opened.
fn look(root: &Path, path: &str, why: Option<&str>) -> Said<Disk> {
    use std::os::unix::ffi::OsStringExt;
    let Some(at) = place::on_disk(root, path)? else {
        return Ok(Disk::None);
    };
    let Ok(meta) = at.symlink_metadata() else {
        return Ok(Disk::None);
    };
    if let Some(why) = why.filter(|_| !meta.is_dir()) {
        return Ok(Disk::Side(untold(meta.len(), why)));
    }
    if meta.is_symlink() {
        let to = std::fs::read_link(&at).or_else(unread)?;
        return Ok(Disk::Side(told(to.into_os_string().into_vec())));
    }
    if meta.is_dir() && place::is_top(&at) {
        return Ok(Disk::Repo(at));
    }
    // a pipe would never end
    if !meta.is_file() {
        return Ok(Disk::None);
    }
    if meta.len() > TEXT_MAX as u64 {
        return Ok(Disk::Side(untold(meta.len(), "big")));
    }
    let mut bytes = Vec::new();
    let file = std::fs::File::open(&at).or_else(unread)?;
    // one byte more says that it grew meanwhile
    let mut file = file.take(TEXT_MAX as u64 + 1);
    file.read_to_end(&mut bytes).or_else(unread)?;
    Ok(Disk::Side(told(bytes)))
}

fn unread<T>(e: std::io::Error) -> Said<T> {
    no(400, format!("path: {e}"))
}

fn told(bytes: Vec<u8>) -> Value {
    let len = bytes.len() as u64;
    if bytes.len() > TEXT_MAX {
        return untold(len, "big");
    }
    match String::from_utf8(bytes) {
        Ok(text) if !text.contains('\0') => json!({ "text": text, "len": len, "why": null }),
        _ => untold(len, "binary"),
    }
}

fn untold(len: u64, why: &str) -> Value {
    json!({ "text": null, "len": len, "why": why })
}

/// A submodule as git's diffs write it.
fn submodule(commit: &str) -> Value {
    told(format!("Subproject commit {commit}\n").into_bytes())
}
