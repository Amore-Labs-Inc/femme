//! The key vault: API keys the user adds in the desktop app (`Req::Keys`), stored sealed in
//! `<state>/keys.json` under a random master key in `<state>/keys.key` (both 0600). Agents list
//! them (`femmed keys`) and use them by name (`femmed keys run NAME -- <command>`): the command
//! gets the value in its environment and its output streams back with every secret FEMME knows
//! replaced by its label (`apps/scrub.rs`), so the value never enters a transcript. No request
//! answers with a value.
//!
//! What this keeps out: values in chats, logs, grep hits and commits. What it cannot: an agent
//! that runs as the same user and sets out to print a key in a disguised form (the master key is
//! readable by that user). See `docs/keys.md`.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};

use base64::Engine;
use femme_proto::rpc::{KeyInfo, KeyOp};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

use crate::apps::scrub::{pump, Scrubber};

const FILE: &str = "keys.json";
const MASTER: &str = "keys.key";
const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

#[derive(Serialize, Deserialize)]
struct Entry {
    about: String,
    added: i64,
    /// base64 of nonce || ciphertext || tag; the name is the associated data, so a value moved
    /// under another name does not open.
    sealed: String,
}

type File = BTreeMap<String, Entry>;

/// `[A-Z_][A-Z0-9_]*`, at most 64: what the key's environment variable is called.
pub fn valid_name(name: &str) -> bool {
    let mut c = name.chars();
    matches!(c.next(), Some('A'..='Z' | '_'))
        && c.all(|c| matches!(c, 'A'..='Z' | '0'..='9' | '_'))
        && name.len() <= 64
}

fn read(dir: &Path) -> io::Result<File> {
    match fs::read_to_string(dir.join(FILE)) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| io::Error::other(format!("{FILE}: {e}"))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(File::new()),
        Err(e) => Err(e),
    }
}

/// Writes `bytes` to a 0600 sibling and renames it over `path`.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.set_permissions(fs::Permissions::from_mode(0o600))?;
    f.write_all(bytes)?;
    f.sync_all()?;
    fs::rename(tmp, path)
}

fn write(dir: &Path, file: &File) -> io::Result<()> {
    let text = serde_json::to_vec_pretty(file).map_err(io::Error::other)?;
    write_private(&dir.join(FILE), &text)
}

/// The master key, made on first use.
pub(crate) fn master(dir: &Path, make: bool) -> io::Result<LessSafeKey> {
    let path = dir.join(MASTER);
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound && make => {
            let mut b = vec![0u8; 32];
            SystemRandom::new()
                .fill(&mut b)
                .map_err(|_| io::Error::other("no randomness"))?;
            write_private(&path, &b)?;
            b
        }
        Err(e) => return Err(e),
    };
    let key = UnboundKey::new(&CHACHA20_POLY1305, &bytes)
        .map_err(|_| io::Error::other(format!("{MASTER} is not a key")))?;
    Ok(LessSafeKey::new(key))
}

/// `value` sealed under `key`, with `name` as the associated data: base64 of nonce, ciphertext, tag.
pub(crate) fn seal(key: &LessSafeKey, name: &str, value: &str) -> io::Result<String> {
    let mut nonce = [0u8; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| io::Error::other("no randomness"))?;
    let mut buf = value.as_bytes().to_vec();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(name),
        &mut buf,
    )
    .map_err(|_| io::Error::other("seal failed"))?;
    let mut out = nonce.to_vec();
    out.extend(buf);
    Ok(B64.encode(out))
}

/// A value `seal` made under the same `name`, opened.
pub(crate) fn open(key: &LessSafeKey, name: &str, sealed: &str) -> io::Result<String> {
    let bad = || io::Error::other(format!("{name} does not open"));
    let raw = B64.decode(sealed).map_err(|_| bad())?;
    if raw.len() < NONCE_LEN {
        return Err(bad());
    }
    let (nonce, rest) = raw.split_at(NONCE_LEN);
    let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| bad())?;
    let mut rest = rest.to_vec();
    let plain = key
        .open_in_place(nonce, Aad::from(name), &mut rest)
        .map_err(|_| bad())?;
    String::from_utf8(plain.to_vec()).map_err(|_| bad())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// One change of the vault at a time in this process: two at once would share the `.tmp` file
/// and lose one of them (the desktop saves the Google app's id and secret together).
static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Runs `op` on the vault in `dir`; the list after it.
pub fn apply(dir: &Path, op: KeyOp) -> Result<Vec<KeyInfo>, String> {
    let _turn = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    let io = |e: io::Error| e.to_string();
    let mut file = read(dir).map_err(io)?;
    match op {
        KeyOp::List => {}
        KeyOp::Put { name, about, value } => {
            if !valid_name(&name) {
                return Err(format!("{name:?} is not a key name: A-Z, 0-9 and _"));
            }
            let value = value.trim();
            if value.is_empty() {
                return Err("the value is empty".into());
            }
            let sealed = seal(&master(dir, true).map_err(io)?, &name, value).map_err(io)?;
            let about = about.trim().to_string();
            file.insert(
                name,
                Entry {
                    about,
                    added: now_ms(),
                    sealed,
                },
            );
            write(dir, &file).map_err(io)?;
        }
        KeyOp::Remove { name } => {
            if file.remove(&name).is_none() {
                return Err(format!("no key {name}"));
            }
            write(dir, &file).map_err(io)?;
        }
    }
    Ok(file
        .into_iter()
        .map(|(name, e)| KeyInfo {
            name,
            about: e.about,
            added: e.added,
        })
        .collect())
}

/// The values of `names`, opened.
fn values(dir: &Path, names: &[String]) -> io::Result<Vec<(String, String)>> {
    let file = read(dir)?;
    let key = master(dir, false)?;
    names
        .iter()
        .map(|n| {
            let e = file
                .get(n)
                .ok_or_else(|| io::Error::other(format!("no key {n} (femmed keys lists them)")))?;
            Ok((n.clone(), open(&key, n, &e.sealed)?))
        })
        .collect()
}

/// One key's value, if the vault has it: for the daemon's own use (the Google client), never
/// for an answer.
pub(crate) fn get(dir: &Path, name: &str) -> io::Result<Option<String>> {
    if !read(dir)?.contains_key(name) {
        return Ok(None);
    }
    Ok(values(dir, &[name.to_string()])?.pop().map(|(_, v)| v))
}

/// Every key in the vault as (name, value): what `run` scrubs out of output.
pub(crate) fn all_values(dir: &Path) -> io::Result<Vec<(String, String)>> {
    let file = read(dir)?;
    if file.is_empty() {
        return Ok(Vec::new());
    }
    let key = master(dir, false)?;
    file.iter()
        .map(|(n, e)| Ok((n.clone(), open(&key, n, &e.sealed)?)))
        .collect()
}

/// Every secret FEMME knows, labelled: the vault's keys by name, the apps' secret variables as
/// `<app>/<NAME>`.
fn known_secrets(dir: &Path) -> io::Result<Vec<(String, String)>> {
    let mut all = all_values(dir)?;
    all.extend(crate::apps::secrets::all_values(dir)?);
    Ok(all)
}

/// `femmed keys run`: `cmd` with each key in its environment under its name. Its output and
/// errors stream back as they come, with every secret FEMME knows (not only the keys asked for)
/// replaced by its label.
pub fn run(dir: &Path, names: &[String], cmd: &[String]) -> ExitCode {
    let fail = |m: String| {
        eprintln!("femmed keys run: {m}");
        ExitCode::FAILURE
    };
    let Some((prog, args)) = cmd.split_first() else {
        return fail("no command after --".into());
    };
    let env = match values(dir, names) {
        Ok(s) => s,
        Err(e) => return fail(e.to_string()),
    };
    // Fail closed: a command whose output cannot be scrubbed does not run.
    let scrubber = match known_secrets(dir) {
        Ok(s) => Scrubber::new(&s),
        Err(e) => return fail(format!("the secrets to scrub do not open: {e}")),
    };
    let mut child = Command::new(prog);
    child
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (n, v) in &env {
        child.env(n, v);
    }
    let mut child = match child.spawn() {
        Ok(c) => c,
        Err(e) => return fail(format!("{prog}: {e}")),
    };
    let (out, err) = (child.stdout.take(), child.stderr.take());
    std::thread::scope(|s| {
        if let Some(out) = out {
            let sc = scrubber.clone();
            s.spawn(move || pump(out, io::stdout(), sc));
        }
        if let Some(err) = err {
            let sc = scrubber.clone();
            s.spawn(move || pump(err, io::stderr(), sc));
        }
    });
    match child.wait().map(|st| st.code()) {
        Ok(Some(0)) => ExitCode::SUCCESS,
        Ok(Some(c)) => ExitCode::from(c.clamp(1, 255) as u8),
        Ok(None) => ExitCode::FAILURE,
        Err(e) => fail(format!("{prog}: {e}")),
    }
}

/// `femmed keys add`: the value from stdin (a pipe, or typed and ended with Enter).
pub fn read_value() -> io::Result<String> {
    let mut s = String::new();
    io::stdin().read_to_string(&mut s)?;
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(dir: &Path, name: &str, value: &str) -> Result<Vec<KeyInfo>, String> {
        apply(
            dir,
            KeyOp::Put {
                name: name.into(),
                about: "for tests".into(),
                value: value.into(),
            },
        )
    }

    #[test]
    fn a_key_is_stored_sealed_listed_without_its_value_and_opens_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let list = put(dir.path(), "GROQ_KEY", " gsk_secret123 \n").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].about, "for tests");
        let on_disk = fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert!(!on_disk.contains("gsk_secret123"));
        for f in [FILE, MASTER] {
            let mode = fs::metadata(dir.path().join(f))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "{f}");
        }
        let v = values(dir.path(), &["GROQ_KEY".into()]).unwrap();
        assert_eq!(v[0].1, "gsk_secret123");
        assert!(values(dir.path(), &["NOPE".into()]).is_err());
    }

    #[test]
    fn a_sealed_value_moved_under_another_name_does_not_open() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "A", "one").unwrap();
        let mut file = read(dir.path()).unwrap();
        let sealed = file.remove("A").unwrap();
        file.insert("B".into(), sealed);
        write(dir.path(), &file).unwrap();
        assert!(values(dir.path(), &["B".into()]).is_err());
    }

    #[test]
    fn names_are_env_names_and_removal_needs_the_key() {
        let dir = tempfile::tempdir().unwrap();
        assert!(put(dir.path(), "lower", "x").is_err());
        assert!(put(dir.path(), "9X", "x").is_err());
        assert!(put(dir.path(), "OK", "  ").is_err());
        put(dir.path(), "OK_1", "x").unwrap();
        assert!(apply(
            dir.path(),
            KeyOp::Remove {
                name: "NOPE".into()
            }
        )
        .is_err());
        assert!(apply(
            dir.path(),
            KeyOp::Remove {
                name: "OK_1".into()
            }
        )
        .unwrap()
        .is_empty());
    }

    #[test]
    fn puts_at_the_same_time_all_land() {
        let dir = tempfile::tempdir().unwrap();
        std::thread::scope(|s| {
            for i in 0..8 {
                let d = dir.path();
                s.spawn(move || put(d, &format!("K{i}"), "v").unwrap());
            }
        });
        assert_eq!(apply(dir.path(), KeyOp::List).unwrap().len(), 8);
    }

    #[test]
    fn output_names_the_key_where_its_value_was_for_every_key_not_only_those_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "ASKED", "abc-value").unwrap();
        put(dir.path(), "OTHER", "hunter2-other").unwrap();
        let s = Scrubber::new(&known_secrets(dir.path()).unwrap());
        let mut s2 = s.clone();
        let mut out = s2.feed(b"x abc-value yabc-valueabc-value hunter2-other");
        out.extend(s2.finish());
        assert_eq!(out, b"x [ASKED] y[ASKED][ASKED] [OTHER]");
        assert!(all_values(tempfile::tempdir().unwrap().path())
            .unwrap()
            .is_empty());
    }
}
