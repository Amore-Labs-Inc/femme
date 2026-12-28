//! Comments that are not sent yet, between runs: beside the chat's draft (`composer/disk.rs`), in
//! `drafts/<sid>.code/`. `comments.json` has them, the half-written ones too, and is written whole on
//! every change, through a file renamed into place. With the last comment the folder goes.
//!
//! No copy of a commented file is kept: it may hold secrets, or be found to later. To find its lines
//! again a comment has the lines it is about, which it quotes, and a mark for every line of the file
//! ([`marks`]). Those are in a file of their own, written once, so that a letter typed does not write
//! them again.

use std::fmt::Write as _;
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

/// The file `text` as a mark for each line: the first 32 bits of its hash. Two versions of a file can be
/// compared by them. They do not say what a line is, but whoever has them can try guesses at a short one.
/// Two lines may have one mark: where a comment lands, its own lines are compared as text.
pub(crate) fn marks(text: &str) -> Arc<str> {
    let mut out = String::with_capacity(text.len().min(text.lines().count() * 9));
    for (i, line) in text.lines().enumerate() {
        let hash = Sha256::digest(line.as_bytes());
        let end = if i == 0 { "" } else { "\n" };
        let _ = write!(
            out,
            "{end}{:02x}{:02x}{:02x}{:02x}",
            hash[0], hash[1], hash[2], hash[3]
        );
    }
    out.into()
}

/// A comment as it is kept.
#[derive(Clone, Debug)]
pub(crate) struct Saved {
    pub comment: Comment,
    /// The [`marks`] of the text its line numbers count in.
    pub marks: Arc<str>,
    /// It is still being written.
    pub unfinished: bool,
    /// The comment it is a change of.
    pub editing: Option<u64>,
}

impl PartialEq for Saved {
    fn eq(&self, other: &Self) -> bool {
        let same = Arc::ptr_eq(&self.marks, &other.marks) || self.marks == other.marks;
        same && self.comment == other.comment
            && (self.unfinished, self.editing) == (other.unfinished, other.editing)
    }
}

/// A line of the list: `marks` is the name of their file. What is added here or to [`Comment`] later needs
/// a `serde(default)`, or the comments of an older version do not read.
#[derive(Serialize, Deserialize)]
struct Entry {
    #[serde(flatten)]
    comment: Comment,
    marks: String,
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
    /// The marks that are there, and the names of their files.
    names: Vec<(Arc<str>, String)>,
    /// Where a list that did not read is to go before anything is written.
    bad: Option<PathBuf>,
}

impl Store {
    /// The comments kept for `sid` under `drafts`. A list that does not read is put aside as it is,
    /// and the comments in it that do read go on.
    pub(crate) fn open(drafts: &Path, sid: Sid) -> Self {
        let mut store = Store {
            dir: drafts.join(format!("{sid}.code")),
            last: Vec::new(),
            names: Vec::new(),
            bad: None,
        };
        let list = store.dir.join(LIST);
        let bytes = match std::fs::read(&list) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // what a crash between two writes may leave
                let _ = std::fs::remove_dir_all(&store.dir);
                return store;
            }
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
            store.bad = Some(drafts.join(aside));
            // what did read must not wait for the next change to be there again
            let read = std::mem::take(&mut store.last);
            if let Err(e) = store.write(read) {
                eprintln!("femme-desktop: a bad list of code comments of {sid}: {e}");
            }
        }
        if store.bad.is_none() {
            store.sweep();
        }
        store
    }

    /// Takes away what nobody names: a crash may come after the list was written and before the marks
    /// of a comment that went are gone.
    fn sweep(&self) {
        for file in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = file.file_name();
            if name != LIST && !self.names.iter().any(|(_, n)| name == n.as_str()) {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }

    fn wake(&mut self, entry: Entry) -> Saved {
        let known = self.names.iter().find(|(_, name)| *name == entry.marks);
        let known = known.map(|(marks, _)| marks.clone());
        let there = known.or_else(|| {
            // a name of ours is a hash: nothing in the list leads out of the folder
            let ours = entry.marks.bytes().all(|b| b.is_ascii_hexdigit());
            let read = ours.then(|| std::fs::read_to_string(self.dir.join(&entry.marks)));
            let marks: Arc<str> = read?.ok()?.into();
            if name_of(&marks) != entry.marks {
                return None;
            }
            self.names.push((marks.clone(), entry.marks.clone()));
            Some(marks)
        });
        let c = &entry.comment;
        // without them, or when they are not what they were, there are still the lines themselves, as far down as they were
        let there = there.filter(|m| m.lines().count() > c.to);
        let marks = there.unwrap_or_else(|| marks(&("\n".repeat(c.from) + &c.quote.join("\n"))));
        Saved {
            comment: entry.comment,
            marks,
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
        if let Some(aside) = &self.bad {
            gone(std::fs::rename(&list, aside))?;
            self.bad = None;
        }
        if self.last.is_empty() {
            self.names.clear();
            // the list first: comments without their marks are not to come back
            return gone(std::fs::remove_file(list))
                .and_then(|()| gone(std::fs::remove_dir_all(&self.dir)));
        }
        std::fs::create_dir_all(&self.dir)?;
        let mut entries = Vec::with_capacity(self.last.len());
        for s in self.last.clone() {
            entries.push(Entry {
                marks: self.put(&s.marks)?,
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
            let used = entries.iter().any(|e| e.marks == *name);
            // a name may be here twice, and its file is gone the second time
            used || gone(std::fs::remove_file(dir.join(name))).is_err()
        });
        Ok(())
    }

    /// The name of the file of `marks` in the folder, where it is written unless it is there.
    fn put(&mut self, marks: &Arc<str>) -> io::Result<String> {
        if let Some((_, name)) = self.names.iter().find(|(t, _)| Arc::ptr_eq(t, marks)) {
            return Ok(name.clone());
        }
        let name = name_of(marks);
        if !self.names.iter().any(|(_, n)| *n == name) {
            write_private(&self.dir.join(&name), marks.as_bytes())?;
        }
        self.names.push((marks.clone(), name.clone()));
        Ok(name)
    }
}

fn name_of(marks: &str) -> String {
    let hash = Sha256::digest(marks.as_bytes());
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

fn is_sound(c: &Comment) -> bool {
    let lines = c.from <= c.to && c.to < LINE_MAX && c.quote.len() == c.to - c.from + 1;
    // the next comment gets a number over it
    lines && c.id < u64::MAX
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

    fn saved(id: u64, line: usize, text: &str) -> Saved {
        let quote = text.lines().nth(line).unwrap().to_owned();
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
            marks: marks(text),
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
        let (a, b) = ("one\ntwo\n", "three\nfour\n");
        let all = vec![saved(0, 1, a), saved(2, 0, a), saved(3, 1, b)];
        let mut store = Store::open(dir.path(), SID);
        assert!(store.all().is_empty() && there(dir.path()).is_empty());
        store.keep(all.clone()).unwrap();
        assert_eq!(
            there(dir.path()).len(),
            3,
            "the list and each file's marks once"
        );
        assert_eq!(Store::open(dir.path(), SID).all(), all);
        // another chat has none of them
        assert!(Store::open(dir.path(), Id(8)).all().is_empty());
        // the marks nobody counts in go with their comment, also in a later run
        let mut store = Store::open(dir.path(), SID);
        store.keep(all[..2].to_vec()).unwrap();
        assert_eq!(there(dir.path()).len(), 2);
        assert_eq!(Store::open(dir.path(), SID).all(), &all[..2]);
        store.keep(Vec::new()).unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// Only the list is written for a letter: a source file may have fifty thousand lines.
    #[test]
    fn a_letter_does_not_write_the_marks_again() {
        let dir = Scratch::new();
        let mut store = Store::open(dir.path(), SID);
        let mut one = saved(0, 1, "one\ntwo\n");
        store.keep(vec![one.clone()]).unwrap();
        let name = there(dir.path()).pop().unwrap();
        let file = dir.path().join(format!("{SID}.code")).join(name);
        std::fs::write(&file, "other").unwrap();
        one.comment.text.push('!');
        store.keep(vec![one.clone()]).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "other");
        // the letter is there, and so are the lines though the marks are not what they were
        let back = Store::open(dir.path(), SID);
        assert_eq!(back.all()[0].comment, one.comment);
        assert_eq!(
            back.all()[0].marks.lines().nth(1),
            marks("two").lines().next()
        );
    }

    #[test]
    fn a_list_that_does_not_read_is_put_aside() {
        let dir = Scratch::new();
        let mut store = Store::open(dir.path(), SID);
        let good = saved(0, 1, "one\ntwo\n");
        store
            .keep(vec![good.clone(), saved(1, 0, "one\ntwo\n")])
            .unwrap();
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

    /// The same text read twice is two texts here, and one file.
    #[test]
    fn marks_that_went_are_written_again_when_they_are_back() {
        let dir = Scratch::new();
        let mut store = Store::open(dir.path(), SID);
        let two = || vec![saved(0, 0, "one\ntwo\n"), saved(1, 1, "one\ntwo\n")];
        store.keep(two()).unwrap();
        store.keep(vec![saved(0, 0, "three\n")]).unwrap();
        assert_eq!(there(dir.path()).len(), 2);
        store.keep(two()).unwrap();
        let name = there(dir.path()).pop().unwrap();
        let file = dir.path().join(format!("{SID}.code")).join(name);
        let written = std::fs::read_to_string(file).unwrap();
        assert_eq!(written, *marks("one\ntwo\n"));
    }

    /// A bad list that cannot be put aside is not written over either.
    #[cfg(unix)]
    #[test]
    fn a_bad_list_that_cannot_go_stays() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = Scratch::new();
        let folder = dir.path().join(format!("{SID}.code"));
        std::fs::create_dir(&folder).unwrap();
        let list = folder.join(LIST);
        std::fs::write(&list, "[{").unwrap();
        let may = |mode| {
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        may(0o500);
        if std::fs::write(folder.join("x"), "").is_ok() {
            // root may do everything
            return;
        }
        let mut store = Store::open(dir.path(), SID);
        assert!(store.keep(vec![saved(0, 0, "one\n")]).is_err());
        assert_eq!(std::fs::read_to_string(&list).unwrap(), "[{");
        // it can go by now: with the next change it does, and the comments are there
        may(0o700);
        store.keep(vec![saved(1, 0, "one\n")]).unwrap();
        assert_eq!(Store::open(dir.path(), SID).all(), [saved(1, 0, "one\n")]);
        let bad = std::fs::read_dir(dir.path()).unwrap().flatten();
        let bad = bad.filter(|e| e.file_name().to_string_lossy().contains("bad"));
        assert_eq!(bad.count(), 1);
    }

    #[test]
    fn what_a_crash_left_goes_with_the_next_look() {
        let dir = Scratch::new();
        let folder = dir.path().join(format!("{SID}.code"));
        let mut store = Store::open(dir.path(), SID);
        let one = saved(0, 0, "one\n");
        store.keep(vec![one.clone()]).unwrap();
        // the list was written, and then the marks of the one that went were not taken away
        std::fs::write(folder.join("abc123"), "left").unwrap();
        std::fs::write(folder.join("comments.tmp"), "[{").unwrap();
        assert_eq!(Store::open(dir.path(), SID).all(), [one]);
        assert_eq!(there(dir.path()).len(), 2);
        // the list went, and then the rest did not
        std::fs::remove_file(folder.join(LIST)).unwrap();
        assert!(Store::open(dir.path(), SID).all().is_empty());
        assert!(!folder.exists());
    }

    /// Code may be nobody else's business on a shared computer.
    #[cfg(unix)]
    #[test]
    fn only_the_user_reads_them() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = Scratch::new();
        let mut store = Store::open(dir.path(), SID);
        store.keep(vec![saved(0, 0, "one\n")]).unwrap();
        for name in there(dir.path()) {
            let file = dir.path().join(format!("{SID}.code")).join(&name);
            let mode = std::fs::metadata(file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{name}");
        }
    }
}
