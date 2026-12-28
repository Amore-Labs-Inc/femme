//! The versions of a file the user can step back to: as it is now, as it was before each edit the
//! panel saw land, and as its commits left it.

use std::collections::HashMap;
use std::sync::Arc;

use super::model::Commit;

/// The most snapshots kept of one file, and the bytes of all of them together.
const KEPT: usize = 40;
const KEPT_BYTES: usize = 24 << 20;

/// The file as it was until an edit replaced it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub id: u64,
    /// When the edit was seen, Unix ms.
    pub until: i64,
    pub text: Arc<str>,
    /// What the edit did.
    pub add: usize,
    pub del: usize,
}

/// One stop of the version line.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Version {
    Now,
    Before(Snapshot),
    Commit(Commit),
}

impl Version {
    /// What tells it from the others, also after the list was read again.
    pub(crate) fn key(&self) -> String {
        match self {
            Version::Now => "now".to_owned(),
            Version::Before(s) => format!("snapshot {}", s.id),
            Version::Commit(c) => c.hash.clone(),
        }
    }
}

/// What the panel saw change while it was open: the files' last known texts and the snapshots.
#[derive(Default)]
pub(crate) struct Seen {
    /// Per file (its whole path): the text on the disk when it was last read.
    last: HashMap<String, Arc<str>>,
    snapshots: HashMap<String, Vec<Snapshot>>,
    next: u64,
}

impl Seen {
    /// The text last read of `file`.
    pub(crate) fn last(&self, file: &str) -> Option<&Arc<str>> {
        self.last.get(file)
    }

    /// `file` reads `text` now. When it read otherwise before, that is kept as a snapshot; `counts`
    /// says what the edit did, from the two texts.
    pub(crate) fn read(
        &mut self,
        file: &str,
        text: &Arc<str>,
        now: i64,
        counts: impl FnOnce(&str, &str) -> (usize, usize),
    ) {
        let Some(was) = self.last.insert(file.to_owned(), text.clone()) else {
            return;
        };
        if was == *text {
            return;
        }
        let (add, del) = counts(&was, text);
        self.keep(file, was, now, (add, del));
    }

    /// `file` is not on the disk any more: what it was is kept.
    pub(crate) fn gone(&mut self, file: &str, now: i64) {
        if let Some(was) = self.last.remove(file) {
            let del = was.lines().count();
            self.keep(file, was, now, (0, del));
        }
    }

    fn keep(&mut self, file: &str, was: Arc<str>, now: i64, (add, del): (usize, usize)) {
        self.next += 1;
        let all = self.snapshots.entry(file.to_owned()).or_default();
        all.push(Snapshot {
            id: self.next,
            until: now,
            text: was,
            add,
            del,
        });
        let over = all.len().saturating_sub(KEPT);
        all.drain(..over);
        self.trim();
    }

    /// Drops the oldest snapshots of all files until they fit.
    fn trim(&mut self) {
        let mut bytes: usize = self
            .snapshots
            .values()
            .flatten()
            .map(|s| s.text.len())
            .sum();
        while bytes > KEPT_BYTES {
            let oldest = self
                .snapshots
                .iter()
                .filter_map(|(file, all)| Some((all.first()?.id, file.clone())))
                .min();
            let Some((_, file)) = oldest else { return };
            if let Some(all) = self.snapshots.get_mut(&file) {
                bytes -= all.remove(0).text.len();
            }
        }
    }

    /// The versions of `file`, newest first: now, the snapshots, the commits.
    pub(crate) fn versions(&self, file: &str, commits: &[Commit]) -> Vec<Version> {
        let mut out = vec![Version::Now];
        let kept = self.snapshots.get(file).into_iter().flatten();
        out.extend(kept.rev().cloned().map(Version::Before));
        out.extend(commits.iter().cloned().map(Version::Commit));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Arc<str> {
        s.into()
    }

    #[test]
    fn an_edit_that_lands_leaves_the_version_before_it() {
        let mut seen = Seen::default();
        let counts = |_: &str, _: &str| (2, 1);
        seen.read("a", &text("one"), 10, counts);
        seen.read("a", &text("one"), 20, |_, _| panic!("nothing changed"));
        seen.read("a", &text("two"), 30, counts);
        seen.read("a", &text("three"), 40, counts);
        let commit = Commit {
            hash: "1bbd415".into(),
            ..Commit::default()
        };
        let all = seen.versions("a", std::slice::from_ref(&commit));
        let keys: Vec<_> = all.iter().map(Version::key).collect();
        assert_eq!(keys, ["now", "snapshot 2", "snapshot 1", "1bbd415"]);
        let Version::Before(newest) = &all[1] else {
            panic!()
        };
        assert_eq!((&*newest.text, newest.until, newest.add), ("two", 40, 2));
        assert_eq!(seen.versions("b", &[]), [Version::Now]);
    }

    #[test]
    fn the_snapshots_stay_within_their_bounds() {
        let mut seen = Seen::default();
        for i in 0..60 {
            seen.read("a", &text(&i.to_string()), i, |_, _| (1, 1));
        }
        assert_eq!(seen.versions("a", &[]).len(), KEPT + 1);
        let big = |c: &str| text(&c.repeat(9 << 20));
        for (i, c) in ["x", "y", "z", "w"].into_iter().enumerate() {
            seen.read("b", &big(c), i as i64, |_, _| (1, 1));
        }
        let kept: usize = seen
            .snapshots
            .values()
            .flatten()
            .map(|s| s.text.len())
            .sum();
        assert!(kept <= KEPT_BYTES);
        assert_eq!(seen.versions("b", &[]).len(), 3, "the newest two are kept");
    }

    #[test]
    fn a_deleted_file_can_be_stepped_back_to() {
        let mut seen = Seen::default();
        seen.read("/w/a", &"one\ntwo\n".into(), 1, |_, _| (0, 0));
        seen.gone("/w/a", 2);
        seen.gone("/w/a", 3);
        let all = seen.versions("/w/a", &[]);
        assert_eq!(all.len(), 2);
        let Version::Before(s) = &all[1] else {
            panic!()
        };
        assert_eq!((&*s.text, s.until, s.del), ("one\ntwo\n", 2, 2));
        assert_eq!(seen.last("/w/a"), None);
    }
}
