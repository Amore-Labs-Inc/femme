//! Comments that are not sent yet, between runs: beside the chat's draft (`composer/disk.rs`), in
//! `drafts/<sid>.code/`. `comments.json` has them, the half-written ones too, and is written whole on
//! every change, through a file renamed into place; the text a comment counts its lines in is beside
//! it once, under its hash, so that a letter typed does not write a whole source file again. With the
//! last comment the folder goes.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use femme_proto::Sid;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::comments::Comment;
use crate::notes::outbox::write_private;

const LIST: &str = "comments.json";
/// No file on show has a line so far down: a number over it was not written here.
const LINE_MAX: usize = 4 << 20;

/// A comment as it is kept.
#[derive(Clone, Debug)]
pub(crate) struct Saved {
    pub comment: Comment,
    /// The text its line numbers count in.
    pub basis: Arc<str>,
    /// It is still being written.
    pub unfinished: bool,
    /// The comment it is a change of.
    pub editing: Option<u64>,
}

impl PartialEq for Saved {
    fn eq(&self, other: &Self) -> bool {
        let same = Arc::ptr_eq(&self.basis, &other.basis) || self.basis == other.basis;
        same && self.comment == other.comment
            && (self.unfinished, self.editing) == (other.unfinished, other.editing)
    }
}

/// A line of the list: `basis` is the name of the text's file.
#[derive(Serialize, Deserialize)]
struct Entry {
    #[serde(flatten)]
    comment: Comment,
    basis: String,
    #[serde(default)]
    unfinished: bool,
    #[serde(default)]
    editing: Option<u64>,
}

/// The comments of one chat on this disk.
pub(crate) struct Store {
    dir: PathBuf,
    /// What is there now.
    last: Vec<Saved>,
    /// The names of the texts that are there.
    names: Vec<(Arc<str>, String)>,
}

impl Store {
    /// The comments kept for `sid` under `drafts`. A list that does not read is put aside as it is,
    /// and the comments in it that do read go on.
    pub(crate) fn open(drafts: &Path, sid: Sid) -> Self {
        let mut store = Store {
            dir: drafts.join(format!("{sid}.code")),
            last: Vec::new(),
            names: Vec::new(),
        };
        let list = store.dir.join(LIST);
        let bytes = match std::fs::read(&list) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return store,
            read => read.unwrap_or_default(),
        };
        let all: Option<Vec<serde_json::Value>> = serde_json::from_slice(&bytes).ok();
        let mut whole = all.is_some();
        for v in all.unwrap_or_default() {
            let entry = serde_json::from_value::<Entry>(v).ok();
            match entry.filter(|e| is_sound(&e.comment)) {
                Some(entry) => {
                    let saved = store.wake(entry);
                    store.last.push(saved);
                }
                None => whole = false,
            }
        }
        if !whole {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            let aside = format!(
                "{sid}.code-bad-{}.json",
                now.unwrap_or_default().as_millis()
            );
            let put = std::fs::rename(&list, drafts.join(aside)).and_then(|()| {
                // what did read must not wait for the next change to be there again
                let read = std::mem::take(&mut store.last);
                store.write(read)
            });
            if let Err(e) = put {
                eprintln!("femme-desktop: a bad list of code comments of {sid}: {e}");
            }
        }
        store
    }

    fn wake(&mut self, entry: Entry) -> Saved {
        let known = self.names.iter().find(|(_, name)| *name == entry.basis);
        let known = known.map(|(text, _)| text.clone());
        let basis = known.or_else(|| {
            // a name of ours is a hash: nothing in the list leads out of the folder
            let ours = entry.basis.bytes().all(|b| b.is_ascii_hexdigit());
            let read = ours.then(|| std::fs::read_to_string(self.dir.join(&entry.basis)));
            let text: Arc<str> = read?.ok()?.into();
            self.names.push((text.clone(), entry.basis.clone()));
            Some(text)
        });
        let c = &entry.comment;
        // without its text there are still the lines themselves, as far down as they were
        let basis = basis
            .filter(|t| t.lines().count() > c.to)
            .unwrap_or_else(|| ("\n".repeat(c.from) + &c.quote.join("\n")).into());
        Saved {
            comment: entry.comment,
            basis,
            unfinished: entry.unfinished,
            editing: entry.editing,
        }
    }

    pub(crate) fn all(&self) -> &[Saved] {
        &self.last
    }

    /// Makes `now` what is on the disk. A failure is not tried again before the next change.
    pub(crate) fn keep(&mut self, now: Vec<Saved>) -> io::Result<()> {
        if now == self.last {
            return Ok(());
        }
        self.write(now)
    }

    fn write(&mut self, now: Vec<Saved>) -> io::Result<()> {
        self.last = now;
        let list = self.dir.join(LIST);
        if self.last.is_empty() {
            self.names.clear();
            // the list first: comments without their texts are not to come back
            return gone(std::fs::remove_file(list))
                .and_then(|()| gone(std::fs::remove_dir_all(&self.dir)));
        }
        std::fs::create_dir_all(&self.dir)?;
        let mut entries = Vec::with_capacity(self.last.len());
        for s in self.last.clone() {
            entries.push(Entry {
                basis: self.put(&s.basis)?,
                comment: s.comment,
                unfinished: s.unfinished,
                editing: s.editing,
            });
        }
        let tmp = list.with_extension("tmp");
        write_private(&tmp, &serde_json::to_vec(&entries)?)?;
        std::fs::rename(tmp, list)?;
        // only now: until here the old list may have named them
        let dir = &self.dir;
        self.names.retain(|(_, name)| {
            let used = entries.iter().any(|e| e.basis == *name);
            used || std::fs::remove_file(dir.join(name)).is_err()
        });
        Ok(())
    }

    /// The name of `text` in the folder, where it is written unless it is there.
    fn put(&mut self, text: &Arc<str>) -> io::Result<String> {
        if let Some((_, name)) = self.names.iter().find(|(t, _)| Arc::ptr_eq(t, text)) {
            return Ok(name.clone());
        }
        let hash = Sha256::digest(text.as_bytes());
        let name: String = hash.iter().map(|b| format!("{b:02x}")).collect();
        if !self.names.iter().any(|(_, n)| *n == name) {
            write_private(&self.dir.join(&name), text.as_bytes())?;
        }
        self.names.push((text.clone(), name.clone()));
        Ok(name)
    }
}

fn is_sound(c: &Comment) -> bool {
    c.from <= c.to && c.to < LINE_MAX && c.quote.len() == c.to - c.from + 1
}

fn gone(removed: io::Result<()>) -> io::Result<()> {
    match removed {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::diff::Which;
    use super::*;
    use femme_proto::Id;

    const SID: Sid = Id(7);

    /// A folder of its own, gone with the test.
    pub(in crate::code) struct Scratch(PathBuf);

    impl Scratch {
        pub(in crate::code) fn new() -> Self {
            let name = format!("femme-code-{}", Sid::new());
            let dir = std::env::temp_dir().join(name);
            std::fs::create_dir(&dir).unwrap();
            Scratch(dir)
        }

        pub(in crate::code) fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn saved(id: u64, line: usize, basis: &Arc<str>) -> Saved {
        let quote = basis.lines().nth(line).unwrap().to_owned();
        Saved {
            comment: Comment {
                id,
                root: "/w/shop".into(),
                repo: "shop".into(),
                shown: "fix, not committed".into(),
                path: "a.rs".into(),
                which: Which::New,
                from: line,
                to: line,
                quote: vec![quote],
                text: format!("why {id}?"),
                gone: false,
            },
            basis: basis.clone(),
            unfinished: id > 1,
            editing: (id > 2).then_some(0),
        }
    }

    fn there(drafts: &Path) -> Vec<String> {
        let read = std::fs::read_dir(drafts.join(format!("{SID}.code")));
        let mut names: Vec<String> = (read.into_iter().flatten().flatten())
            .map(|e| e.file_name().into_string().unwrap())
            .collect();
        names.sort_by_key(String::len);
        names
    }

    #[test]
    fn comments_come_back_and_leave_nothing_when_they_go() {
        let dir = Scratch::new();
        let (a, b): (Arc<str>, Arc<str>) = ("one\ntwo\n".into(), "three\nfour\n".into());
        let all = vec![saved(0, 1, &a), saved(2, 0, &a), saved(3, 1, &b)];
        let mut store = Store::open(dir.path(), SID);
        assert!(store.all().is_empty() && there(dir.path()).is_empty());
        store.keep(all.clone()).unwrap();
        assert_eq!(there(dir.path()).len(), 3, "the list and each text once");
        assert_eq!(Store::open(dir.path(), SID).all(), all);
        // another chat has none of them
        assert!(Store::open(dir.path(), Id(8)).all().is_empty());
        // the text nobody counts in goes with its comment, also in a later run
        let mut store = Store::open(dir.path(), SID);
        store.keep(all[..2].to_vec()).unwrap();
        assert_eq!(there(dir.path()).len(), 2);
        assert_eq!(Store::open(dir.path(), SID).all(), &all[..2]);
        store.keep(Vec::new()).unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// Only the list is written for a letter: a source file may be two megabytes.
    #[test]
    fn a_letter_does_not_write_the_text_again() {
        let dir = Scratch::new();
        let basis: Arc<str> = "one\ntwo\n".into();
        let mut store = Store::open(dir.path(), SID);
        let mut one = saved(0, 1, &basis);
        store.keep(vec![one.clone()]).unwrap();
        let name = there(dir.path()).pop().unwrap();
        let file = dir.path().join(format!("{SID}.code")).join(name);
        std::fs::write(&file, "marked").unwrap();
        one.comment.text.push('!');
        store.keep(vec![one.clone()]).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "marked");
        // the letter is there, and so are the lines though their text is not what it was
        let back = Store::open(dir.path(), SID);
        assert_eq!(back.all()[0].comment, one.comment);
        assert_eq!(back.all()[0].basis.lines().nth(1), Some("two"));
    }

    #[test]
    fn a_list_that_does_not_read_is_put_aside() {
        let dir = Scratch::new();
        let basis: Arc<str> = "one\ntwo\n".into();
        let mut store = Store::open(dir.path(), SID);
        let good = saved(0, 1, &basis);
        store.keep(vec![good.clone(), saved(1, 0, &basis)]).unwrap();
        let list = dir.path().join(format!("{SID}.code")).join(LIST);
        let text = std::fs::read_to_string(&list).unwrap();
        let aside = |dir: &Path| {
            let all = std::fs::read_dir(dir).unwrap().flatten();
            let mut bad = all.filter(|e| e.file_name().to_string_lossy().contains("bad"));
            let one = bad.next().map(|e| e.path());
            one.map(|p| {
                let text = std::fs::read_to_string(&p).unwrap();
                std::fs::remove_file(p).unwrap();
                text
            })
        };
        // one of them is not what it was: a line over the end of every file
        let broken = text.replacen("\"to\":0", "\"to\":99999999999", 1);
        assert_ne!(broken, text);
        std::fs::write(&list, &broken).unwrap();
        assert_eq!(
            Store::open(dir.path(), SID).all(),
            std::slice::from_ref(&good)
        );
        assert_eq!(aside(dir.path()).as_deref(), Some(broken.as_str()));
        assert_eq!(Store::open(dir.path(), SID).all(), &[good]);
        // cut in the middle
        std::fs::write(&list, &text[..text.len() / 2]).unwrap();
        assert!(Store::open(dir.path(), SID).all().is_empty());
        assert_eq!(aside(dir.path()).unwrap(), text[..text.len() / 2]);
    }

    /// Code may be nobody else's business on a shared computer.
    #[cfg(unix)]
    #[test]
    fn only_the_user_reads_them() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = Scratch::new();
        let mut store = Store::open(dir.path(), SID);
        store.keep(vec![saved(0, 0, &"one\n".into())]).unwrap();
        for name in there(dir.path()) {
            let file = dir.path().join(format!("{SID}.code")).join(&name);
            let mode = std::fs::metadata(file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{name}");
        }
    }
}
