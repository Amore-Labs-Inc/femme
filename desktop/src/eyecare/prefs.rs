//! The two eye care switches kept between runs: the words `blink` and/or `warmth` in
//! `$XDG_STATE_HOME/femme/eyecare` (or `~/.local/state/femme/eyecare`), beside the theme's file.
//! Both are off unless their word is there: a camera and a screen tint are things a person turns on,
//! never things an update or a broken file turns on for them.
//!
//! Beside it, `eyecare-exercises` keeps when the blinking exercises were finished: one unix time
//! (seconds) a line. A line that is not a number is skipped; a missing file is none done.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The name of the file the switches are kept in, in the same directory as the board's.
const FILE_NAME: &str = "eyecare";

/// Which eye care features are on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Prefs {
    /// The blink reminder (the camera watches for blinks while FEMME is the active window).
    pub blink: bool,
    /// The screen warmth that follows the clock.
    pub warmth: bool,
}

/// The name of the file the finished exercises are kept in, beside [`FILE_NAME`].
const EXERCISES: &str = "eyecare-exercises";

/// Where the switches are kept, from the two environment variables that decide it (the board's
/// rule: an absolute `XDG_STATE_HOME`, else `HOME`/.local/state). None when neither is usable.
fn path_from(xdg_state_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    crate::board::store::path_from(xdg_state_home, home).map(|p| p.with_file_name(FILE_NAME))
}

/// Where this process keeps the switches (see [`path_from`], with the real environment).
fn path() -> Option<PathBuf> {
    path_from(std::env::var_os("XDG_STATE_HOME"), std::env::var_os("HOME"))
}

/// What a file's text says: each feature is on when its word is among the whitespace-separated
/// words (any case); every other word is ignored.
fn parse(text: &str) -> Prefs {
    let mut prefs = Prefs::default();
    for w in text.split_whitespace() {
        if w.eq_ignore_ascii_case("blink") {
            prefs.blink = true;
        } else if w.eq_ignore_ascii_case("warmth") {
            prefs.warmth = true;
        }
    }
    prefs
}

/// The text that is written for `prefs`: the words of the features that are on, one per line.
fn text(prefs: Prefs) -> String {
    let mut out = String::new();
    if prefs.blink {
        out.push_str("blink\n");
    }
    if prefs.warmth {
        out.push_str("warmth\n");
    }
    out
}

/// The switches in the file at `path`: all off when the file is missing or cannot be read.
fn read_from(path: &Path) -> Prefs {
    fs::read_to_string(path).map_or_else(|_| Prefs::default(), |t| parse(&t))
}

/// Writes `prefs` to `path`: to a temporary file beside it, then renamed over it, so a crash
/// leaves the old words and never half of the new ones.
fn write_to(path: &Path, prefs: Prefs) -> io::Result<()> {
    write_text(path, &text(prefs))
}

/// The finished exercises a file's text names.
fn parse_times(text: &str) -> Vec<u64> {
    text.split_whitespace()
        .filter_map(|w| w.parse().ok())
        .collect()
}

/// The text written for `times`.
fn times_text(times: &[u64]) -> String {
    times.iter().map(|t| format!("{t}\n")).collect()
}

/// Writes `text` to `path` through a temporary file beside it, renamed over it.
fn write_text(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// When the blinking exercises were finished, unix seconds; none when the file is missing or
/// cannot be read.
pub fn load_exercises() -> Vec<u64> {
    path()
        .and_then(|p| fs::read_to_string(p.with_file_name(EXERCISES)).ok())
        .map_or_else(Vec::new, |t| parse_times(&t))
}

/// Keeps when the blinking exercises were finished. Best effort, as [`save`].
pub fn save_exercises(times: &[u64]) {
    if let Some(path) = path() {
        let _ = write_text(&path.with_file_name(EXERCISES), &times_text(times));
    }
}

/// The saved switches of this process.
pub fn load() -> Prefs {
    path().map_or_else(Prefs::default, |p| read_from(&p))
}

/// Keeps the switches of this process. Best effort: with no home directory, or a disk that
/// refuses, the feature still turns on and is off again at the next start.
pub fn save(prefs: Prefs) {
    if let Some(path) = path() {
        let _ = write_to(&path, prefs);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    /// A fresh directory under the system temp dir, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> TempDir {
            static N: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "femme-eyecare-prefs-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }

        fn file(&self) -> PathBuf {
            self.0.join("femme").join(FILE_NAME)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const BOTH: Prefs = Prefs {
        blink: true,
        warmth: true,
    };

    #[test]
    fn the_file_is_the_themes_neighbour() {
        let p = |x: Option<&str>, h: Option<&str>| path_from(x.map(Into::into), h.map(Into::into));
        assert_eq!(
            p(None, Some("/home/u")),
            Some(PathBuf::from("/home/u/.local/state/femme/eyecare"))
        );
        assert_eq!(
            p(Some("/xdg/state"), Some("/home/u")),
            Some(PathBuf::from("/xdg/state/femme/eyecare"))
        );
        assert_eq!(p(None, None), None);
    }

    #[test]
    fn only_the_two_words_turn_anything_on() {
        assert_eq!(parse(""), Prefs::default());
        assert_eq!(parse("blink warmth"), BOTH);
        assert_eq!(parse(" WARMTH\n\n Blink \r\n"), BOTH);
        assert_eq!(
            parse("blink"),
            Prefs {
                blink: true,
                warmth: false
            }
        );
        assert_eq!(
            parse("warmth\n"),
            Prefs {
                blink: false,
                warmth: true
            }
        );
        for off in [
            "blinking",
            "warm",
            "1",
            "true",
            "on",
            "blink,warmth",
            "dark",
        ] {
            assert_eq!(parse(off), Prefs::default(), "{off:?}");
        }
        for prefs in [
            Prefs::default(),
            BOTH,
            Prefs {
                blink: true,
                warmth: false,
            },
        ] {
            assert_eq!(parse(&text(prefs)), prefs);
        }
    }

    #[test]
    fn finished_exercises_are_one_time_a_line_and_junk_is_skipped() {
        assert_eq!(parse_times(""), [] as [u64; 0]);
        assert_eq!(
            parse_times("1800000000\n1800003600\n"),
            [1800000000, 1800003600]
        );
        assert_eq!(parse_times("x\n-5 12.5\n\u{0}\n42"), [42]);
        assert_eq!(parse_times(&times_text(&[7, 8])), [7, 8]);
        let dir = TempDir::new();
        let file = dir.file().with_file_name(EXERCISES);
        write_text(&file, &times_text(&[9])).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "9\n");
    }

    #[test]
    fn a_missing_or_unreadable_file_is_all_off() {
        let dir = TempDir::new();
        assert_eq!(read_from(&dir.file()), Prefs::default());
        // A directory where the file should be: reading fails, and writing over it fails quietly.
        fs::create_dir_all(dir.file()).unwrap();
        assert_eq!(read_from(&dir.file()), Prefs::default());
        assert!(write_to(&dir.file(), BOTH).is_err());
    }

    #[test]
    fn the_switches_survive_a_round_trip_and_create_the_directory() {
        let dir = TempDir::new();
        let file = dir.file();
        write_to(&file, BOTH).unwrap();
        assert_eq!(read_from(&file), BOTH);
        let warm_only = Prefs {
            blink: false,
            warmth: true,
        };
        write_to(&file, warm_only).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "warmth\n");
        assert_eq!(read_from(&file), warm_only);
        // No temporary file is left beside it.
        let left: Vec<_> = fs::read_dir(file.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, [OsString::from(FILE_NAME)]);
    }
}
