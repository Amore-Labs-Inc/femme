//! What the list of chats needs of the org, kept on this machine: the app starts with it, so that the
//! list does not stand in folders, with every chat of the archive in it, until the daemon has
//! answered. The list alone reads it ([`Org::for_the_list`]); every other view waits for the answer.
//!
//! Nothing anybody said is in it (no rounds, talks or offers), nor what a seat was doing.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::{env, fs, io};

use serde::{Deserialize, Serialize};

use super::model::{self, Person};
use super::source::Source;
use super::Org;

/// The file, beside the other things this machine remembers of the app.
const FILE_NAME: &str = "org-list.json";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Kept {
    people: Vec<Person>,
    filed: HashMap<String, String>,
    archive: HashSet<String>,
    /// The archive of this machine's own daemon.
    here: HashSet<String>,
}

impl Kept {
    fn of(org: Option<&model::Org>, here: &HashSet<String>) -> Self {
        let mut kept = Self {
            here: here.clone(),
            ..Self::default()
        };
        if let Some(org) = org {
            kept.people = org.people.clone();
            // `filed` has them all
            kept.people.iter_mut().for_each(|p| p.branches.clear());
            for s in kept.people.iter_mut().flat_map(|p| &mut p.seats) {
                s.state = Default::default();
            }
            (kept.filed, kept.archive) = (org.filed.clone(), org.archive.clone());
        }
        kept
    }

    fn org(&self) -> Option<model::Org> {
        (!self.people.is_empty()).then(|| model::Org {
            people: self.people.clone(),
            filed: self.filed.clone(),
            archive: self.archive.clone(),
            ..Default::default()
        })
    }
}

impl Org {
    /// Starts with what was kept. The fake is not the daemon: it starts with nothing.
    pub(super) fn start_with_kept(&mut self) {
        if !matches!(self.source, Source::Daemon(_)) {
            return;
        }
        let kept = path().map(|p| read_from(&p)).unwrap_or_default();
        self.early = kept.org();
        self.away_here = kept.here.clone();
        self.kept = kept;
    }

    /// Who there is and whose each chat is, for the list: as the daemon said it, and until it has as
    /// it was the last time.
    pub fn for_the_list(&self) -> Option<&model::Org> {
        self.data().or(self.early.as_ref())
    }

    /// Keeps what the list needs, when that is something else than what is kept.
    pub(super) fn keep_list(&mut self) {
        if !matches!(self.source, Source::Daemon(_)) {
            return;
        }
        let now = Kept::of(self.for_the_list(), &self.away_here);
        if now == self.kept {
            return;
        }
        // Where it cannot be written, the next start waits for the daemon.
        if let Some(path) = path() {
            let _ = write_to(&path, &now);
        }
        self.kept = now;
    }
}

fn path() -> Option<PathBuf> {
    // a test must not read or change what is the user's
    if cfg!(test) {
        return None;
    }
    let board = crate::board::store::path_from(env::var_os("XDG_STATE_HOME"), env::var_os("HOME"));
    board.map(|p| p.with_file_name(FILE_NAME))
}

/// What is kept; nothing when there is no such file, or none this app understands.
fn read_from(path: &Path) -> Kept {
    let text = fs::read(path).unwrap_or_default();
    serde_json::from_slice(&text).unwrap_or_default()
}

/// Writes beside it first, so that a crash leaves the old one.
fn write_to(path: &Path, kept: &Kept) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, serde_json::to_vec(kept)?)?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use femme_proto::Id;

    const ANSWER: &str = r##"{"rev": 9,
        "people": [{"id": "desk", "title": "Desk", "top": true, "branches": ["00000000000000000000000002"],
            "seats": [{"key": "opus", "color": "#d97757", "state": "working",
                       "sid": "00000000000000000000000001"}]}],
        "filed": {"00000000000000000000000002": "desk"},
        "archive": ["00000000000000000000000002"],
        "offers": [{"id": "o", "to": "desk", "why": "a secret"}],
        "talks": {"desk": [{"id": "t", "text": "a secret"}]}}"##;

    #[test]
    fn the_list_is_the_same_from_what_was_kept() {
        let org = model::parse(ANSWER).unwrap();
        let here = HashSet::from(["01A".to_owned()]);
        let kept = Kept::of(Some(&org), &here);
        let dir = env::temp_dir().join(format!("femme-org-list-{}", std::process::id()));
        let path = dir.join("femme").join(FILE_NAME);
        write_to(&path, &kept).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let read = read_from(&path);
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(read, kept);
        assert_eq!(read.here, here);

        let early = read.org().unwrap();
        for sid in [Id(1), Id(2)] {
            let whose = |o: &model::Org| o.place(sid).map(|p| p.person().id.clone());
            assert_eq!(whose(&early), whose(&org), "{sid}");
        }
        assert_eq!(early.archive, org.archive);
        // what was said stays with the daemon, and a seat does nothing until it says so
        assert!(
            !text.contains("secret") && !text.contains("working"),
            "{text}"
        );
        assert_eq!((early.rev, early.offers.len()), (0, 0));
    }

    #[test]
    fn a_file_that_does_not_read_is_none() {
        let dir = env::temp_dir().join(format!("femme-org-list-bad-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE_NAME);
        assert!(read_from(&path).org().is_none());
        fs::write(&path, "{\"people\": 3").unwrap();
        assert_eq!(read_from(&path), Kept::default());
        fs::remove_dir_all(&dir).unwrap();
        // a daemon without an org leaves nothing to start with
        assert!(Kept::of(None, &HashSet::new()).org().is_none());
    }
}
