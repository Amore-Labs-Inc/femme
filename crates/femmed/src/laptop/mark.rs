//! What this machine notes of the chats it started on the laptop, so that the laptop is asked only
//! when there can be an answer: `femmed chats` and a mistyped id are an everyday thing, and the way
//! there takes a second, more when the laptop is asleep.
//!
//! The note is one line in the state folder. None: nothing was ever started there. [`NONE`]: what was
//! started there is closed. Anything else: some of it may be open, and the line says which start it
//! was, so that a list read before that start does not take it back.

use std::path::PathBuf;

use ulid::Ulid;

const NONE: &str = "none";

fn file() -> PathBuf {
    crate::config::Config::load().state_path("laptop-chats")
}

/// Notes that a chat is started there. Before it is: a start whose answer is lost is looked for too.
pub(crate) fn started() -> anyhow::Result<()> {
    let file = file();
    let dir = file.parent().map_or(Ok(()), std::fs::create_dir_all);
    dir.and_then(|()| std::fs::write(&file, Ulid::generate().to_string()))
        .map_err(|e| anyhow::anyhow!("cannot write {}: {e}", file.display()))
}

/// Whether a chat was ever started there.
pub(crate) fn any() -> bool {
    file().exists()
}

/// The note, when a chat that was started there may be open.
pub(crate) fn open() -> Option<String> {
    let note = std::fs::read_to_string(file()).ok()?;
    (note != NONE).then_some(note)
}

/// None of them is open, says a list that was asked for when the note was `note`.
pub(crate) fn none_open(note: &str) {
    if open().as_deref() == Some(note) {
        // left as it is, the laptop is asked once more
        let _ = std::fs::write(file(), NONE);
    }
}
