//! `POST restore`: an old version put in the place of a file, when the user confirmed it. The only
//! write of coding mode, so it overwrites nothing it was not told about: the file must be what the
//! user saw, and its bytes are in git before they are gone from the disk. One file is written, and
//! nothing else of the repository: no reset, checkout, stash or branch. While a chat is in the middle
//! of a turn there, nothing is.

use std::io::{ErrorKind, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{blocking, git, known, no, place, secret, Said, TEXT_MAX};
use crate::daemon::Daemon;

/// The biggest file that is replaced: its old bytes are held in memory on their way to git.
const OLD_MAX: u64 = 64 << 20;
/// One at a time, so that two cannot both find the file as it was.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What the file must be: these bytes, or not there.
#[derive(Clone, PartialEq)]
enum Is {
    None,
    Hash(String),
}

pub(super) async fn put(d: &Daemon, v: &Value) -> Said<Value> {
    let field = |name: &str| match v[name].as_str() {
        Some(s) => Ok(s),
        None => no(400, format!("{name} is missing")),
    };
    let (path, text) = (field("path")?.to_owned(), field("text")?.to_owned());
    if text.len() > TEXT_MAX {
        return no(400, "a file over 2 MB is not restored");
    }
    let expect = match field("expect")? {
        "none" => Is::None,
        h if h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Is::Hash(h.to_ascii_lowercase())
        }
        _ => return no(400, "expect: a SHA-256, or \"none\""),
    };
    place::inside(&path)?;
    let root = super::root(d, field("root")).await?;
    if secret::why(&root, &path).await?.is_some() {
        return no(400, "a file that is not shown here is not put back either");
    }

    let _one = ONE.lock().await;
    let busy = known::at_work(d, &root).await?;
    if let Some(first) = busy.first() {
        let who = match busy.len() {
            1 => format!("{first} is"),
            n => format!("{first} and {} more are", n - 1),
        };
        return no(
            409,
            format!("{who} at work in this repository: stop it or let its turn end first"),
        );
    }
    let (r, p, e) = (root.clone(), path.clone(), expect.clone());
    let (at, old) = blocking(move || {
        let at = at(&r, &p, e == Is::None)?;
        let old = there(&at)?;
        same(old.as_deref(), &e)?;
        Ok((at, old))
    })
    .await?;
    let was = match &old {
        Some(bytes) => Some(kept(&root, bytes).await?),
        None => None,
    };
    let runs = old.is_none() && ran(&root, &path).await;
    blocking(move || replace(&at, text.as_bytes(), &expect, runs)).await?;
    tracing::info!(root = %root.display(), path, was, "coding mode: a version was put back");
    Ok(json!({ "was": was }))
}

fn changed<T>() -> Said<T> {
    no(409, "the file changed meanwhile: look at it again")
}

fn failed<T>(e: std::io::Error) -> Said<T> {
    no(400, format!("the file cannot be written: {e}"))
}

/// Where the file goes. A folder that went with a deleted file is made again, inside the repository.
fn at(root: &Path, path: &str, make: bool) -> Said<PathBuf> {
    if let Some(at) = place::on_disk(root, path)? {
        return Ok(at);
    }
    if !make {
        return changed();
    }
    let full = root.join(path);
    let dir = full.parent().unwrap_or(root);
    // The deepest folder that is there decides: a link on the way must not have the rest made
    // somewhere else, and one that points nowhere is in the way.
    let there = dir.ancestors().find(|a| a.symlink_metadata().is_ok());
    match there.map(Path::canonicalize) {
        Some(Ok(there)) => place::held(root, &there)?,
        _ => return no(400, "path: a link on the way leads nowhere"),
    }
    std::fs::create_dir_all(dir).or_else(failed)?;
    place::on_disk(root, path)?.map_or_else(changed, Ok)
}

/// The file's bytes. A link is refused: its old version is a name, not the text of what it points to.
fn there(at: &Path) -> Said<Option<Vec<u8>>> {
    let meta = match at.symlink_metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return failed(e),
    };
    if !meta.is_file() {
        return no(400, "only a plain file is restored, not a link or a folder");
    }
    if meta.len() > OLD_MAX {
        return no(400, "the file there now is too big to be kept first");
    }
    std::fs::read(at).map(Some).or_else(failed)
}

fn same(old: Option<&[u8]>, expect: &Is) -> Said<()> {
    let is = old.map_or(Is::None, |b| Is::Hash(format!("{:x}", Sha256::digest(b))));
    if is == *expect {
        Ok(())
    } else {
        changed()
    }
}

/// Stores `bytes` as a git blob, as they are.
async fn kept(root: &Path, bytes: &[u8]) -> Said<String> {
    let out = git::run(root, &["hash-object", "-w", "--stdin"], bytes).await?;
    let hash = String::from_utf8_lossy(&out.good()?).trim().to_owned();
    if hash.is_empty() {
        return no(500, "git did not keep the old version");
    }
    Ok(hash)
}

/// Whether HEAD has the deleted file as one that can be run.
async fn ran(root: &Path, path: &str) -> bool {
    let args = ["ls-tree", "-z", "--full-tree", "HEAD", "--", path];
    let out = git::git(root, &args).await;
    out.is_ok_and(|o| o.starts_with(b"100755 "))
}

/// Removes the file it names unless that was moved on.
struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Writes beside the file and renames over it: whoever reads it finds the old one or the new one.
fn replace(at: &Path, text: &[u8], expect: &Is, runs: bool) -> Said<()> {
    let name = format!(".femme-{}", ulid::Ulid::generate());
    let temp = Temp(at.with_file_name(name));
    let mut new = std::fs::File::create_new(&temp.0).or_else(failed)?;
    let mut mode = new.metadata().or_else(failed)?.permissions();
    if let Ok(old) = at.symlink_metadata() {
        mode = old.permissions();
    } else if runs {
        // for whoever may read it
        mode.set_mode(mode.mode() | (mode.mode() & 0o444) >> 2);
    }
    new.write_all(text).or_else(failed)?;
    new.set_permissions(mode).or_else(failed)?;
    new.sync_all().or_else(failed)?;
    // git took a moment, and an agent may have written since
    same(there(at)?.as_deref(), expect)?;
    match expect {
        // a link fails where a rename would overwrite one that came just now
        Is::None => match std::fs::hard_link(&temp.0, at) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => changed(),
            done => done.or_else(failed),
        },
        Is::Hash(_) => std::fs::rename(&temp.0, at).or_else(failed),
    }
}
