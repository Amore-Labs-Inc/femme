//! What was written and is not at the daemon yet (docs/notes.md, "Saving, and two devices at once").
//! Pure but for its file.
//!
//! Every change goes in here first and leaves when the daemon has it. The file keeps it over a crash, a quit
//! and a box that is away, so nothing typed depends on a connection.

use std::collections::{BTreeMap, HashSet};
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
    /// The longest it said before it was made shorter. An emptied note is not saved over its words: it
    /// waits until it is left, and then goes with the fullest text there is.
    #[serde(default)]
    full: Option<String>,
    /// Binned: once the daemon has the text, so that it can be brought back, the note is deleted.
    #[serde(default)]
    bin: bool,
    /// The text that was typed over whole in this note: it is put away as a deleted one of its own, once
    /// that note is left.
    #[serde(default)]
    over: Option<String>,
    /// Most of that text stands in the note again: then there is nothing to put away.
    #[serde(default)]
    back: bool,
    /// Not to be sent for now.
    #[serde(skip)]
    held: bool,
    /// The last call got no answer.
    #[serde(default)]
    unsure: bool,
    #[serde(skip)]
    sending: Option<Sent>,
    /// The daemon refused this text; the next change is tried again.
    #[serde(skip)]
    refused: bool,
}

impl Draft {
    fn new(to: &To, local: bool, base: Option<Base>, text: String) -> Self {
        Draft {
            to: to.clone(),
            local,
            text,
            base,
            tried: Vec::new(),
            full: None,
            bin: false,
            over: None,
            back: false,
            held: false,
            unsure: false,
            sending: None,
            refused: false,
        }
    }

    /// Emptied, and still open.
    fn is_emptied(&self) -> bool {
        is_blank(&self.text) && self.full.is_some()
    }

    /// Backspace held down leaves one letter at the end: what was there before, here or at the daemon, is
    /// what he had.
    fn fullest(&self) -> Option<&String> {
        let there = self.base.iter().map(|b| &b.text);
        let all = self.tried.iter().chain(there).chain(&self.full);
        all.max_by_key(|t| t.len())
    }

    fn bin(&mut self) {
        if self.is_emptied() {
            self.text = self.fullest().cloned().unwrap_or_default();
            self.refused = false;
        }
        self.full = None;
        self.bin = true;
    }

    fn is_given_up(&self) -> bool {
        self.bin && self.refused
    }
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
    /// The same for a binned note: it is to be deleted now, at the daemon on this machine or not.
    Bin(Box<Note>, bool),
    /// A binned note that says something else there by now: it stays.
    Kept(Box<Note>),
    /// There is more to send.
    More,
    /// Not now: why, and whether trying again may help.
    Not(String, bool),
}

#[derive(Debug, Default)]
pub struct Outbox {
    file: Option<PathBuf>,
    drafts: BTreeMap<String, Draft>,
    /// The fullest text of the note on show, while it reads just what the daemon has and so has no draft:
    /// on the way to an empty one it may pass there. With the base it was typed over: over another one it
    /// would lack what came with that.
    passed: Option<(String, Base, String)>,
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
                    // Whoever closes the window over an emptied note has left it.
                    if d.is_emptied() {
                        d.bin();
                    }
                    drafts.insert(id, d);
                }
                Err(_) => whole = false,
            }
        }
        let mut out = Outbox {
            file,
            drafts,
            passed: None,
        };
        // Closing the window left the note, too.
        let mut left = Vec::new();
        for d in out.drafts.values_mut() {
            d.held = d.over.is_some() && d.base.is_none() && d.tried.is_empty();
            left.extend(d.over.clone());
        }
        for id in left {
            out.left(&id);
        }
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
        self.drafts
            .iter()
            .filter(|(_, d)| d.base.is_none() && !d.bin)
    }

    pub fn get(&self, id: &str) -> Option<&Draft> {
        self.drafts.get(id)
    }

    pub fn ids(&self) -> Vec<String> {
        self.drafts.keys().cloned().collect()
    }

    /// Note `id` reads `text` now.
    pub fn write(&mut self, id: &str, to: &To, local: bool, base: Option<&Base>, text: &str) {
        if let Some(d) = self.away(id).and_then(|away| self.drafts.get_mut(&away)) {
            d.back = has_most(text, &d.text);
        }
        let passed = self.passed.take();
        let passed = passed.filter(|(of, over, _)| of == id && Some(over) == base);
        let d = self.drafts.entry(id.to_owned()).or_insert_with(|| {
            let there = base.map_or(String::new(), |b| b.text.clone());
            Draft {
                full: passed.map(|(.., full)| full),
                ..Draft::new(to, local, base.cloned(), there)
            }
        });
        d.bin = false;
        let shorter = text.len() < d.text.len() || is_blank(text);
        let fuller = d.full.as_ref().is_none_or(|f| f.len() < d.text.len());
        if shorter && fuller && !is_blank(&d.text) {
            d.full = Some(std::mem::take(&mut d.text));
        }
        d.text = text.to_owned();
        d.refused = false;
        // With a base the caller has not heard of there is one more call to make: its answer says it.
        let settled = d.sending.is_none() && d.tried.is_empty() && d.base.as_ref() == base;
        let nothing_new = match &d.base {
            Some(base) => base.text == text && !d.is_emptied(),
            // A note nobody wrote anything in is none, and a stray letter or two are not either.
            None => is_blank(text) && d.fullest().is_none_or(|t| says_little(t)),
        };
        if settled && nothing_new {
            let full = self.drafts.remove(id).and_then(|d| d.full);
            let passed = base.cloned().zip(full);
            self.passed = passed.map(|(base, full)| (id.to_owned(), base, full));
        }
    }

    /// What was typed over in note `id` since it was opened, by its own id.
    fn away(&self, id: &str) -> Option<String> {
        let mut all = self.drafts.iter();
        all.find_map(|(away, d)| (d.held && d.over.as_deref() == Some(id)).then(|| away.clone()))
    }

    /// One edit of note `id` put `text` in place of all of `old`, which `new` will have. The first such
    /// text counts, for as long as the note is open and does not have most of it again.
    pub fn typed_over(
        &mut self,
        id: &str,
        new: String,
        (to, local): (&To, bool),
        old: String,
        text: &str,
    ) {
        let first = self.away(id);
        if says_little(&old) || first.as_ref().is_some_and(|a| !self.drafts[a].back) {
            return;
        }
        let d = Draft {
            back: has_most(text, &old),
            bin: true,
            over: Some(id.to_owned()),
            held: true,
            ..Draft::new(to, local, None, old)
        };
        self.drafts.insert(new, d);
        if let Some(first) = first {
            self.drafts.remove(&first);
        }
    }

    /// Note `id` is left. Whether a text that was typed over in it is put away now.
    pub fn left(&mut self, id: &str) -> bool {
        self.passed = None;
        // Emptied, it goes with that text itself.
        let gone = self.drafts.get(id).filter(|d| d.bin);
        let gone = gone.map(|d| d.text.clone());
        let mut some = false;
        self.drafts.retain(|_, d| {
            if d.over.as_deref() != Some(id) || !d.held {
                return true;
            }
            d.held = false;
            let goes = !d.back && gone.as_ref() != Some(&d.text);
            some |= goes;
            goes
        });
        some
    }

    pub fn is_put_away(&self, id: &str) -> bool {
        self.drafts.get(id).is_some_and(|d| d.over.is_some())
    }

    /// Bins `id` with what waits for it. `false`: nothing does.
    pub fn bin(&mut self, id: &str) -> bool {
        self.drafts.get_mut(id).map(Draft::bin).is_some()
    }

    /// What `id` said before it was emptied.
    pub fn words(&self, id: &str) -> Option<&str> {
        let d = self.drafts.get(id).filter(|d| d.is_emptied())?;
        d.fullest().map(String::as_str)
    }

    /// The same, when it is to be kept though the note is written anew. A few words tried in a new note and
    /// erased again are not.
    pub fn cleared(&self, id: &str) -> Option<&str> {
        let there = self.drafts.get(id)?.base.is_some();
        let few = |words: &str| matches!(&*said(words), [line] if line.chars().count() <= FEW);
        self.words(id).filter(|words| there || !few(words))
    }

    /// A binned note whose words the daemon refuses: there is nothing to wait for. Its rev there, if it has
    /// the note at all, and whether that is the daemon on this machine.
    pub fn given_up(&self, id: &str) -> Option<(Option<u64>, bool)> {
        let d = self.drafts.get(id).filter(|d| d.is_given_up())?;
        Some((d.base.as_ref().map(|b| b.rev), d.local))
    }

    /// Takes `id` out of the bin again.
    pub fn spare(&mut self, id: &str) {
        if let Some(d) = self.drafts.get_mut(id) {
            d.bin = false;
        }
    }

    pub fn binned(&self) -> impl Iterator<Item = &String> {
        let binned = self.drafts.iter().filter(|(_, d)| d.bin);
        binned.map(|(id, _)| id)
    }

    /// Whether `id` is kept from being sent. Not in the file: after a restart it goes like any other.
    pub fn hold(&mut self, id: &str, held: bool) {
        if let Some(d) = self.drafts.get_mut(id) {
            d.held = held;
        }
    }

    /// Drops what waits for `id`: it has gone into another note.
    pub fn forget(&mut self, id: &str) {
        self.drafts.remove(id);
    }

    /// The next call for `id`, unless one is on its way.
    pub fn next(&mut self, id: &str) -> Option<Req> {
        let d = self.drafts.get_mut(id)?;
        if d.sending.is_some() || d.refused || d.held || d.is_emptied() {
            return None;
        }
        if d.unsure && d.base.is_some() {
            d.sending = Some(Sent::Look);
            return Some(model::read(id));
        }
        let req = match &d.base {
            None if d.over.is_some() => model::put_away(id, &d.to, &d.text),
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
                if d.text == sent && !d.is_emptied() {
                    return self.landed(id, note);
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
        let has_all = |b: &Base| b.text == d.text && b.rev == note.head.rev;
        if !d.is_emptied() && d.base.as_ref().is_some_and(has_all) {
            return self.landed(id, note);
        }
        Came::More
    }

    /// The daemon has the text of `id`; `note` may have another device's words in it too.
    fn landed(&mut self, id: &str, note: Note) -> Came {
        let note = Box::new(note);
        if let Some(d) = self.drafts.get_mut(id).filter(|d| d.over.is_some()) {
            if note.head.deleted.is_none() {
                // An older daemon: it waits here until it is deleted there.
                d.base = Some(Base::of(&note));
                d.tried.clear();
                return Came::Bin(note, d.local);
            }
        }
        match self.drafts.remove(id) {
            Some(d) if d.bin && d.text == note.body => Came::Bin(note, d.local),
            Some(d) if d.bin => Came::Kept(note),
            _ => Came::Saved(note),
        }
    }

    /// Writes the file, or takes it away when nothing waits. What is given up is only in memory, for the way
    /// back.
    pub fn keep(&self) -> std::io::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let waits = |(_, d): &(&String, &Draft)| !d.is_given_up();
        let drafts: BTreeMap<_, _> = self.drafts.iter().filter(waits).collect();
        if drafts.is_empty() {
            return match std::fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = file.with_extension("tmp");
        write_private(&tmp, &serde_json::to_vec(&drafts)?)?;
        std::fs::rename(tmp, file)
    }
}

/// The most letters of one line that are only a few words, spaces too.
const FEW: usize = 40;

/// What the lines of `text` say, marks aside.
fn said(text: &str) -> Vec<&str> {
    let lines = super::text::lines(text);
    let words = lines.iter().map(|l| text[l.words..l.range.end].trim());
    words.filter(|w| !w.is_empty()).collect()
}

/// At most two letters.
fn says_little(text: &str) -> bool {
    said(text).iter().map(|w| w.chars().count()).sum::<usize>() <= 2
}

/// Whether most of the lines of `old` stand in `new`. One alone may be the title both have.
fn has_most(new: &str, old: &str) -> bool {
    let (new, old): (HashSet<_>, _) = (said(new).into_iter().collect(), said(old));
    2 * old.iter().filter(|line| new.contains(*line)).count() > old.len()
}

fn is_blank(text: &str) -> bool {
    text.trim().is_empty()
}

/// A file only the user reads.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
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
