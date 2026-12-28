//! Which folders and paths a client may name: a repository under home, and files inside it.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::{blocking, no, Said};

/// The longest path that is looked at.
const PATH_MAX: usize = 4096;

pub(super) fn real(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// Whether `dir` is the top of a git work tree, by the look of it: git passes over a `.git` that is
/// none too. A worktree's and a submodule's `.git` is a file.
pub(super) fn is_top(dir: &Path) -> bool {
    let git = dir.join(".git");
    git.is_file() || git.join("HEAD").symlink_metadata().is_ok()
}

/// The repository `asked` names, resolved: under home, not home itself. A place outside home is
/// refused before the disk is asked about it.
pub(super) async fn root(home: &Path, asked: Said<&str>) -> Said<PathBuf> {
    let (home, asked) = (home.to_owned(), PathBuf::from(asked?));
    blocking(move || {
        let homes = [real(&home), home];
        let climbs = asked.components().any(|c| c.as_os_str() == "..");
        let long = asked.as_os_str().len() > PATH_MAX;
        if climbs || long || !homes.iter().any(|h| asked.starts_with(h)) {
            return no(400, "root: not a folder under home");
        }
        let Ok(top) = asked.canonicalize() else {
            return no(404, "that repository is not there any more");
        };
        if !top.starts_with(&homes[0]) || top == homes[0] {
            return no(400, "root: not a folder under home");
        }
        if !is_top(&top) {
            return no(400, "root: not the top of a git work tree");
        }
        Ok(top)
    })
    .await
}

/// Refuses a `path` that is not plainly one inside a repository, before git or the disk hears of it.
pub(super) fn inside(path: &str) -> Said<()> {
    let bad = |part: &str| matches!(part, "" | "." | "..");
    if path.len() > PATH_MAX || path.contains('\0') || path.split('/').any(bad) {
        return no(400, "path: not a file's path in the repository");
    }
    if path.split('/').any(is_git) {
        return no(400, "path: git's own files are not shown");
    }
    Ok(())
}

fn is_git(part: &str) -> bool {
    part.eq_ignore_ascii_case(".git")
}

/// Where `path` is on the disk: its folder resolved, which must not leave the repository, and its
/// own name not followed. `None` when that folder is not there.
pub(super) fn on_disk(root: &Path, path: &str) -> Said<Option<PathBuf>> {
    inside(path)?;
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let dir = match root.join(dir).canonicalize() {
        Ok(dir) => dir,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        Err(e) => return no(400, format!("path: {e}")),
    };
    held(root, &dir)?;
    Ok(Some(dir.join(name)))
}

/// Refuses a resolved folder outside the repository, or in its `.git`.
pub(super) fn held(root: &Path, dir: &Path) -> Said<()> {
    match dir.strip_prefix(root) {
        Err(_) => no(400, "path: a link on the way leaves the repository"),
        Ok(p) if p.iter().any(|c| c.to_str().is_some_and(is_git)) => {
            no(400, "path: git's own files are not shown")
        }
        Ok(_) => Ok(()),
    }
}
