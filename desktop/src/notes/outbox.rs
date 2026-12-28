//! What was written and is not at the daemon yet (docs/notes.md, "Saving, and two devices at once").
//! Pure but for its file.
//!
//! Every change goes in here first and leaves when the daemon has it. The file keeps it over a crash, a quit
//! and a box that is away, so nothing typed depends on a connection.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use femme_proto::rpc::Req;
use serde::{Deserialize, Serialize};

use super::model::{self, Note, To, Trouble};

/// The text a note was typed over, and its rev.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Base {
    pub text: String,
    pub rev: u64,
}

impl Base {
    pub fn of(note: &Note) -> Self {
        Base {
            text: note.body.clone(),
            rev: note.head.rev,
        }
    }
}

/// One note's text that is still to be saved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub to: To,
    /// The daemon on this machine has the note, not the box's.
    #[serde(default)]
    pub local: bool,
    pub text: String,
    /// `None`: the daemon has no such note yet.
    pub base: Option<Base>,
    /// What was sent since `base`: the daemon may have any of it.
    #[serde(default)]
    tried: Vec<String>,
    /// The last call got no answer.
    #[serde(default)]
    unsure: bool,
    #[serde(skip)]
    sending: Option<Sent>,
    /// The daemon refused this text; the next change is tried again.
    #[serde(skip)]
    refused: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Sent {
    Text(String),
    /// Looks at what the daemon has, after a call without an answer.
    Look,
}

/// What an answer came to.
#[derive(Clone, Debug, PartialEq)]
pub enum Came {
    /// The daemon has all of it; the note as it stands there.
    Saved(Box<Note>),
    /// There is more to send.
    More,
    /// Not now: why, and whether trying again may help.
    Not(String, bool),
}

#[derive(Debug, Default)]
pub struct Outbox {
    file: Option<PathBuf>,
    drafts: BTreeMap<String, Draft>,
}

impl Outbox {
    /// The outbox kept in `file`, with what is still in there. A file with something in it that does not
    /// read is put aside as it is, and the notes that do read go on.
    pub fn open(file: Option<PathBuf>) -> Self {
        let bytes = file.as_deref().map(std::fs::read);
        let bytes = match bytes {
            Some(Ok(bytes)) => bytes,
            Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => Vec::new(),
            _ => {
                return Outbox {
                    file,
                    ..Outbox::default()
                }
            }
        };
        let all: Option<BTreeMap<String, serde_json::Value>> = serde_json::from_slice(&bytes).ok();
        let mut whole = all.is_some();
        let mut drafts = BTreeMap::new();
        for (id, v) in all.unwrap_or_default() {
            match serde_json::from_value::<Draft>(v) {
                Ok(mut d) => {
                    // A call may have been on its way when the app ended: look before saving over it.
                    d.unsure |= !d.tried.is_empty();
                    drafts.insert(id, d);
                }
                Err(_) => whole = false,
            }
        }
        let out = Outbox { file, drafts };
        if !whole {
            if let Err(e) = out.set_aside() {
                eprintln!("femme-desktop: a bad file of unsaved notes stays where it is: {e}");
            }
        }
        out
    }

    /// Moves the file out of the way of the next [`Outbox::keep`], and writes what could be read of it.
    fn set_aside(&self) -> std::io::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let aside = format!("bad-{}.json", now.unwrap_or_default().as_millis());
        std::fs::rename(file, file.with_extension(aside))?;
        self.keep()
    }

    /// The notes the daemon has none of yet, by their id.
    pub fn unmade(&self) -> impl Iterator<Item = (&String, &Draft)> {
        self.drafts.iter().filter(|(_, d)| d.base.is_none())
    }

    pub fn get(&self, id: &str) -> Option<&Draft> {
        self.drafts.get(id)
    }

    pub fn ids(&self) -> Vec<String> {
        self.drafts.keys().cloned().collect()
    }

    /// Note `id` reads `text` now.
    pub fn write(&mut self, id: &str, to: &To, local: bool, base: Option<&Base>, text: &str) {
        let d = self.drafts.entry(id.to_owned()).or_insert_with(|| Draft {
            to: to.clone(),
            local,
            text: String::new(),
            base: base.cloned(),
            tried: Vec::new(),
            unsure: false,
            sending: None,
            refused: false,
        });
        d.text = text.to_owned();
        d.refused = false;
        // With a base the caller has not heard of there is one more call to make: its answer says it.
        let settled = d.sending.is_none() && d.tried.is_empty() && d.base.as_ref() == base;
        let nothing_new = match &d.base {
            Some(base) => base.text == text,
            // A note nobody wrote anything in is none.
            None => text.trim().is_empty(),
        };
        if settled && nothing_new {
            self.drafts.remove(id);
        }
    }

    /// Drops what waits for `id`: the note is being deleted.
    pub fn forget(&mut self, id: &str) {
        self.drafts.remove(id);
    }

    /// The next call for `id`, unless one is on its way.
    pub fn next(&mut self, id: &str) -> Option<Req> {
        let d = self.drafts.get_mut(id)?;
        if d.sending.is_some() || d.refused {
            return None;
        }
        if d.unsure && d.base.is_some() {
            d.sending = Some(Sent::Look);
            return Some(model::read(id));
        }
        let req = match &d.base {
            None => model::make(id, &d.to, &d.text),
            Some(base) => model::save(id, &d.text, &base.text, base.rev),
        };
        if d.tried.last() != Some(&d.text) {
            d.tried.push(d.text.clone());
        }
        d.sending = Some(Sent::Text(d.text.clone()));
        Some(req)
    }

    /// The answer to the call [`Outbox::next`] gave.
    pub fn answered(&mut self, id: &str, answer: Result<Note, Trouble>) -> Came {
        let Some(d) = self.drafts.get_mut(id) else {
            return Came::More;
        };
        let sent = d.sending.take();
        let note = match answer {
            Ok(note) => note,
            Err(Trouble::Lost(why)) => {
                d.unsure = true;
                return Came::Not(why, true);
            }
            Err(Trouble::No(404, _)) if d.base.is_some() => {
                // The daemon never had it, or lost it: it is made again.
                d.base = None;
                d.unsure = false;
                return Came::More;
            }
            Err(Trouble::No(status, why)) => {
                let may_pass = status >= 500;
                d.refused = !may_pass;
                return Came::Not(why, may_pass);
            }
        };
        d.unsure = false;
        let known = d.tried.contains(&note.body);
        match sent {
            Some(Sent::Text(sent)) if note.body == sent || d.base.is_some() => {
                if d.text == sent {
                    self.drafts.remove(id);
                    return Came::Saved(Box::new(note));
                }
                // The user typed on. What was sent is what they typed over; with somebody else's words
                // merged into it at the daemon, the old rev has the next save merged too.
                let old = d.base.as_ref().map_or(0, |b| b.rev);
                let rev = if note.body == sent {
                    note.head.rev
                } else {
                    old
                };
                d.base = Some(Base { text: sent, rev });
            }
            // Making it found it there: from a try whose answer was lost, and maybe changed since.
            Some(Sent::Text(_)) if !known => {
                let text = d.tried.first().cloned().unwrap_or_default();
                d.base = Some(Base { text, rev: 0 });
            }
            _ if known => d.base = Some(Base::of(&note)),
            // Somebody else changed it: the base stays, and the daemon merges.
            _ => {}
        }
        d.tried.clear();
        if d.base
            .as_ref()
            .is_some_and(|b| b.text == d.text && b.rev == note.head.rev)
        {
            self.drafts.remove(id);
            return Came::Saved(Box::new(note));
        }
        Came::More
    }

    /// Writes the file, or takes it away when nothing waits.
    pub fn keep(&self) -> std::io::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        if self.drafts.is_empty() {
            return match std::fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = file.with_extension("tmp");
        write_private(&tmp, &serde_json::to_vec(&self.drafts)?)?;
        std::fs::rename(tmp, file)
    }
}

/// A file only the user reads.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)?.write_all(bytes)
}

#[cfg(test)]
#[path = "outbox_tests.rs"]
mod tests;
