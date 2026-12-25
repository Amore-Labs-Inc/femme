//! Whether the sound of every meeting may go to OpenAI: the word `always` in
//! `$XDG_STATE_HOME/femme/meetings-send` (or `~/.local/state/femme/meetings-send`), beside the
//! theme's file. Anything else, or no file, means that each meeting is asked about.

use std::path::{Path, PathBuf};

/// A file of the recorder's own in FEMME's state folder.
pub fn beside(name: &str) -> Option<PathBuf> {
    let env = std::env::var_os;
    crate::board::store::path_from(env("XDG_STATE_HOME"), env("HOME"))
        .map(|p| p.with_file_name(name))
}

fn path() -> Option<PathBuf> {
    beside("meetings-send")
}

fn read_from(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|t| t.trim() == "always")
}

fn write_to(path: &Path, always: bool) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, if always { "always\n" } else { "ask\n" })?;
    std::fs::rename(tmp, path)
}

pub fn load() -> bool {
    path().is_some_and(|p| read_from(&p))
}

pub fn save(always: bool) -> std::io::Result<()> {
    write_to(&path().ok_or(std::io::ErrorKind::NotFound)?, always)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clear_always_is_one() {
        let dir = std::env::temp_dir().join(format!("femme-consent-{}", std::process::id()));
        let file = dir.join("meetings-send");
        assert!(!read_from(&file), "no file");
        write_to(&file, true).unwrap();
        assert!(read_from(&file));
        write_to(&file, false).unwrap();
        assert!(!read_from(&file), "undone");
        std::fs::write(&file, "always not").unwrap();
        assert!(!read_from(&file), "a broken file");
        std::fs::remove_dir_all(dir).ok();
    }
}
