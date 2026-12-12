//! Drafts between runs: what was typed for a session, in `$XDG_STATE_HOME/femme/drafts/<sid>.txt`
//! (else `~/.local/state/femme/drafts/`), written whole on every change and removed once the text
//! is gone, so a quit or a crash loses nothing and a sent prompt leaves no file behind. The
//! attachments of a draft are kept beside it, in `drafts/<sid>.files/`, one file each: the
//! composer attaches them again (a new upload) when the session is next shown. A chat that follows
//! the router's suggestions without asking has an empty `drafts/<sid>.auto` beside them.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use femme_proto::Sid;

/// The directory, from the two environment variables that decide it: an absolute
/// `XDG_STATE_HOME`, else `HOME`/.local/state, then `femme/drafts`. None when neither is usable.
pub fn dir_from(xdg_state_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let usable = |v: Option<OsString>| v.map(PathBuf::from).filter(|p| p.is_absolute());
    let state =
        usable(xdg_state_home).or_else(|| usable(home).map(|h| h.join(".local").join("state")))?;
    Some(state.join("femme").join("drafts"))
}

/// Where this process keeps its drafts (see [`dir_from`], with the real environment).
pub fn default_dir() -> Option<PathBuf> {
    dir_from(std::env::var_os("XDG_STATE_HOME"), std::env::var_os("HOME"))
}

/// The session's file under `dir`.
pub fn file(dir: &Path, sid: Sid) -> PathBuf {
    dir.join(format!("{sid}.txt"))
}

/// The text saved for `sid`, when there is some.
pub fn load(dir: &Path, sid: Sid) -> Option<String> {
    std::fs::read_to_string(file(dir, sid))
        .ok()
        .filter(|t| !t.is_empty())
}

/// Keeps `text` for `sid`: written whole through a temporary file renamed into place, so a crash
/// mid-write leaves the previous text; an empty `text` removes the file instead.
pub fn save(dir: &Path, sid: Sid, text: &str) -> io::Result<()> {
    let path = file(dir, sid);
    if text.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            r => r,
        };
    }
    std::fs::create_dir_all(dir)?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)
}

/// Where `sid`'s attachments are kept under `dir`.
fn files_dir(dir: &Path, sid: Sid) -> PathBuf {
    dir.join(format!("{sid}.files"))
}

/// Keeps `files` (name, bytes; in the draft's order) as `sid`'s attachments, and nothing else:
/// a file no longer in the draft is removed, one already there is not written again, and with
/// none the directory goes. Each is `<nn>-<name>`, so the order comes back with them.
pub fn save_files(dir: &Path, sid: Sid, files: &[(&str, &[u8])]) -> io::Result<()> {
    let at = files_dir(dir, sid);
    if files.is_empty() {
        return match std::fs::remove_dir_all(&at) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            r => r,
        };
    }
    std::fs::create_dir_all(&at)?;
    // a name is one path component: nothing of it may climb out of the directory
    let names: Vec<String> = (files.iter().enumerate())
        .map(|(i, (name, _))| format!("{i:02}-{}", name.replace(['/', '\\'], "_")))
        .collect();
    for old in std::fs::read_dir(&at)?.flatten() {
        if !names.iter().any(|n| old.file_name() == n.as_str()) {
            std::fs::remove_file(old.path())?;
        }
    }
    for (name, (_, data)) in names.iter().zip(files) {
        let path = at.join(name);
        let there = std::fs::metadata(&path).is_ok_and(|m| m.len() == data.len() as u64);
        if !there {
            let tmp = at.join(format!("{name}.tmp"));
            std::fs::write(&tmp, data)?;
            std::fs::rename(&tmp, &path)?;
        }
    }
    Ok(())
}

/// The attachments saved for `sid`, in the draft's order: each one's name and bytes.
pub fn load_files(dir: &Path, sid: Sid) -> Vec<(String, Vec<u8>)> {
    let Ok(entries) = std::fs::read_dir(files_dir(dir, sid)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.ends_with(".tmp"))
        .collect();
    names.sort();
    names
        .into_iter()
        .filter_map(|n| {
            let data = std::fs::read(files_dir(dir, sid).join(&n)).ok()?;
            let name = n.split_once('-').map_or(n.as_str(), |(_, name)| name);
            Some((name.to_owned(), data))
        })
        .collect()
}

/// The marker of a chat that follows the router without asking.
fn auto_file(dir: &Path, sid: Sid) -> PathBuf {
    dir.join(format!("{sid}.auto"))
}

/// Whether `sid` follows the router's suggestions without asking (off when nothing says so).
pub fn auto(dir: &Path, sid: Sid) -> bool {
    auto_file(dir, sid).exists()
}

/// Keeps whether `sid` follows the router without asking: the marker is there exactly while on.
pub fn set_auto(dir: &Path, sid: Sid, on: bool) -> io::Result<()> {
    let path = auto_file(dir, sid);
    if on {
        std::fs::create_dir_all(dir)?;
        return std::fs::write(path, "");
    }
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("femme-drafts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_directory_follows_xdg_then_home() {
        let s = |v: &str| Some(OsString::from(v));
        assert_eq!(
            dir_from(s("/st"), s("/home/u")),
            Some(PathBuf::from("/st/femme/drafts"))
        );
        assert_eq!(
            dir_from(None, s("/home/u")),
            Some(PathBuf::from("/home/u/.local/state/femme/drafts"))
        );
        // A relative XDG_STATE_HOME is ignored, as the spec says.
        assert_eq!(
            dir_from(s("rel"), s("/home/u")),
            Some(PathBuf::from("/home/u/.local/state/femme/drafts"))
        );
        assert_eq!(dir_from(None, None), None);
    }

    #[test]
    fn attachments_come_back_in_order_and_follow_the_draft() {
        let dir = scratch("files");
        let sid = femme_proto::Id(7);
        assert!(load_files(&dir, sid).is_empty());
        let (a, b, c): (&[u8], &[u8], &[u8]) = (b"first", b"second", b"third");
        save_files(&dir, sid, &[("b.png", a), ("a.png", b), ("../x/c.png", c)]).unwrap();
        let got = load_files(&dir, sid);
        let names: Vec<&str> = got.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["b.png", "a.png", ".._x_c.png"], "the draft's order");
        assert_eq!(got[1].1, b"second");
        // one removed from the middle: the rest stay, in order, and its file is gone
        save_files(&dir, sid, &[("b.png", a), ("../x/c.png", c)]).unwrap();
        let got = load_files(&dir, sid);
        assert_eq!(got.len(), 2);
        assert_eq!((got[1].0.as_str(), &got[1].1[..]), (".._x_c.png", c));
        // another session has none; an empty draft leaves nothing behind
        assert!(load_files(&dir, femme_proto::Id(8)).is_empty());
        save_files(&dir, sid, &[]).unwrap();
        assert!(!files_dir(&dir, sid).exists());
        save_files(&dir, sid, &[]).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_auto_switch_is_kept_per_chat() {
        let dir = scratch("auto");
        let (sid, other) = (femme_proto::Id(7), femme_proto::Id(8));
        assert!(!auto(&dir, sid), "off by default, even with no directory");
        set_auto(&dir, sid, true).unwrap();
        assert!(auto(&dir, sid));
        assert!(!auto(&dir, other));
        // the draft's own text is not touched by it
        assert_eq!(load(&dir, sid), None);
        set_auto(&dir, sid, false).unwrap();
        assert!(!auto(&dir, sid));
        set_auto(&dir, sid, false).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn text_comes_back_after_a_save_and_an_empty_save_removes_it() {
        let dir = scratch("roundtrip");
        let sid = femme_proto::Id(7);
        assert_eq!(load(&dir, sid), None);
        save(&dir, sid, "half a thought").unwrap();
        assert_eq!(load(&dir, sid).as_deref(), Some("half a thought"));
        save(&dir, sid, "half a thought, then more").unwrap();
        assert_eq!(
            load(&dir, sid).as_deref(),
            Some("half a thought, then more")
        );
        assert!(!file(&dir, sid).with_extension("tmp").exists());
        // Another session's draft is its own file.
        assert_eq!(load(&dir, femme_proto::Id(8)), None);
        save(&dir, sid, "").unwrap();
        assert_eq!(load(&dir, sid), None);
        assert!(!file(&dir, sid).exists());
        // Removing what is not there is fine (a session that never typed).
        save(&dir, sid, "").unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
