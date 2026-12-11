//! Carrying a Claude conversation to the other machine, so a chat of the box can be forked on this
//! laptop and one of this laptop on the box (the row menu's `fork`, then `femme` or `this laptop`).
//!
//! A fork is Claude's `--resume <uuid> --fork-session`, which reads
//! `~/.claude/projects/<folder slug>/<uuid>.jsonl` on the machine it runs on. The daemons do not
//! pass transcripts around (one can be hundreds of MB), so the desktop copies the file over the
//! box's ssh alias, compressed, the way the ssh fallback link already reaches the box: this app
//! runs on the laptop, so one end is a plain local file. The copy lands under the slug of the
//! folder the fork will run in: the same path as on the other machine when it exists here too
//! (a synced project), else the home folder.
//!
//! Blocking: call from the background executor.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::net::BoxId;

/// Claude Code's folder name for a working directory: every character that is not a letter or a
/// digit becomes `-` (`/home/cem/Web_Apps/x` is `-home-cem-Web-Apps-x`).
// ponytail: Claude shortens a slug over 200 characters with a hash; such a path forks into home's
// neighbour folder and Claude does not find it. Add the hash when a project path is that long.
pub(super) fn slug(cwd: &str) -> String {
    cwd.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// A conversation id as Claude writes them: hex digits and dashes only, so it can go into a
/// shell line and a file name as it is.
pub(super) fn is_uuid(s: &str) -> bool {
    (8..=64).contains(&s.len()) && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// `text` as one word of a POSIX shell line.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn home() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set".to_owned())
}

fn ssh(host: &str, line: &str) -> Command {
    let mut c = Command::new("ssh");
    // Never a password prompt behind a window; `--` keeps a host that starts with `-` a host.
    c.args(["-o", "BatchMode=yes", "-C", "--", host, line]);
    c
}

/// The shell line that prints conversation `uuid` of the box, wherever under its projects it is.
fn send_line(uuid: &str) -> String {
    format!("cat \"$HOME\"/.claude/projects/*/{uuid}.jsonl")
}

/// The shell line that saves stdin as conversation `uuid` of the box under the slug of `cwd`
/// (home when the box has no such folder) and prints the folder it chose.
fn take_line(uuid: &str, cwd: &str) -> String {
    format!(
        "d={cwd}; [ -d \"$d\" ] || d=\"$HOME\"; \
         s=$(printf %s \"$d\" | sed 's/[^A-Za-z0-9]/-/g'); p=\"$HOME/.claude/projects/$s\"; \
         mkdir -p \"$p\" && cat > \"$p/{uuid}.jsonl.part\" && \
         mv \"$p/{uuid}.jsonl.part\" \"$p/{uuid}.jsonl\" && printf %s \"$d\"",
        cwd = quoted(cwd),
    )
}

/// Copies conversation `uuid` to machine `to` from the other one, over ssh alias `host`, for a
/// fork that runs in `cwd` there. Answers the folder the fork must run in: `cwd`, or the home
/// folder of `to` when it has no `cwd`.
pub(super) fn carry(host: &str, uuid: &str, to: BoxId, cwd: &str) -> Result<String, String> {
    if !is_uuid(uuid) {
        return Err("not a conversation id".to_owned());
    }
    match to {
        BoxId::Local => {
            let home = home()?;
            let run_in = if Path::new(cwd).is_dir() {
                cwd.to_owned()
            } else {
                home.to_string_lossy().into_owned()
            };
            let dir = home.join(".claude/projects").join(slug(&run_in));
            fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let part = dir.join(format!("{uuid}.jsonl.part"));
            let out = File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
            let done = ssh(host, &send_line(uuid))
                .stdin(Stdio::null())
                .stdout(out)
                .stderr(Stdio::piped())
                .output()
                .map_err(|e| format!("ssh: {e}"))?;
            let empty = fs::metadata(&part).map(|m| m.len() == 0).unwrap_or(true);
            if !done.status.success() || empty {
                // best effort: a half file must not look like a conversation
                let _ = fs::remove_file(&part);
                return Err(failed(host, &done.stderr));
            }
            fs::rename(&part, dir.join(format!("{uuid}.jsonl"))).map_err(|e| e.to_string())?;
            Ok(run_in)
        }
        BoxId::Remote => {
            let file = find(&home()?, uuid).ok_or("that conversation has no transcript here")?;
            let input = File::open(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            let done = ssh(host, &take_line(uuid, cwd))
                .stdin(input)
                .stderr(Stdio::piped())
                .output()
                .map_err(|e| format!("ssh: {e}"))?;
            let run_in = String::from_utf8_lossy(&done.stdout).trim().to_owned();
            if !done.status.success() || run_in.is_empty() {
                return Err(failed(host, &done.stderr));
            }
            Ok(run_in)
        }
    }
}

/// What the status line says when the copy did not arrive: ssh's own last line.
fn failed(host: &str, stderr: &[u8]) -> String {
    let said = String::from_utf8_lossy(stderr);
    let last = said.lines().rev().find(|l| !l.trim().is_empty());
    format!(
        "could not copy the conversation over ssh {host}: {}",
        last.unwrap_or("no transcript").trim()
    )
}

/// The transcript of conversation `uuid` on this machine: `~/.claude/projects/*/<uuid>.jsonl`.
fn find(home: &Path, uuid: &str) -> Option<PathBuf> {
    let name = format!("{uuid}.jsonl");
    fs::read_dir(home.join(".claude/projects"))
        .ok()?
        .flatten()
        .map(|d| d.path().join(&name))
        .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slug_is_claude_codes_folder_name() {
        assert_eq!(
            slug("/home/cem/Documents/Web_Apps/femme"),
            "-home-cem-Documents-Web-Apps-femme"
        );
        assert_eq!(slug("/srv/a.b c"), "-srv-a-b-c");
    }

    #[test]
    fn only_a_conversation_id_goes_into_a_shell_line() {
        assert!(is_uuid("01a264f2-be86-4d86-8678-05a812827a05"));
        for bad in [
            "",
            "abc",
            "01a264f2;rm -rf ~",
            "../../etc/passwd",
            "a b c d e f",
        ] {
            assert!(!is_uuid(bad), "{bad}");
        }
        assert_eq!(
            carry("box", "x; rm -rf ~", BoxId::Local, "/tmp"),
            Err("not a conversation id".to_owned())
        );
    }

    #[test]
    fn a_folder_with_a_quote_stays_one_word() {
        assert_eq!(quoted("/home/cem/it's"), r"'/home/cem/it'\''s'");
        let line = take_line("abcd1234", "/home/cem/it's; rm -rf ~");
        assert!(
            line.starts_with(r"d='/home/cem/it'\''s; rm -rf ~'; "),
            "{line}"
        );
    }

    /// A folder of the test's own, removed with it.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("femme-carry-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Scratch(fs::canonicalize(dir).unwrap())
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// The two shell lines, run by a real `sh` with a scratch `$HOME`: what the box does.
    #[test]
    fn the_box_side_sends_and_takes_a_transcript() {
        let home = Scratch::new();
        let run = |line: &str, input: &str| {
            use std::io::Write as _;
            let mut c = Command::new("sh")
                .args(["-c", line])
                .env("HOME", home.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            c.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
            let out = c.wait_with_output().unwrap();
            (out.status.success(), String::from_utf8(out.stdout).unwrap())
        };
        // No such folder on the box: the copy goes under home's slug, and home is the answer.
        let (ok, ran_in) = run(&take_line("abcd1234", "/no/such/folder"), "{\"a\":1}\n");
        let home_s = home.path().to_string_lossy().into_owned();
        assert!(ok);
        assert_eq!(ran_in, home_s);
        let saved = home
            .path()
            .join(".claude/projects")
            .join(slug(&home_s))
            .join("abcd1234.jsonl");
        assert_eq!(fs::read_to_string(&saved).unwrap(), "{\"a\":1}\n");
        assert_eq!(find(home.path(), "abcd1234"), Some(saved));
        // A folder that is there is kept, under its own slug.
        let work = home.path().join("work");
        fs::create_dir(&work).unwrap();
        let work_s = work.to_string_lossy().into_owned();
        assert_eq!(run(&take_line("ffff0000", &work_s), "x\n"), (true, work_s));
        // Sending finds it wherever it is; a conversation the box does not have fails.
        assert_eq!(
            run(&send_line("abcd1234"), ""),
            (true, "{\"a\":1}\n".into())
        );
        assert!(!run(&send_line("00000000"), "").0);
    }
}
