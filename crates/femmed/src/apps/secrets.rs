//! The apps' environment variables, sealed: `<state>/apps/secrets.json` (0600).
//!
//! Each value is sealed with the key vault's own master key and cipher (`keys.rs`), with
//! `app/<id>/<NAME>` as the associated data (`#prev` and `#synced` added for the two other copies
//! kept, `app/<id>#layout` for the layout), so a value moved under another name does not open.
//! The flat `femmed keys` list stays short: these live in their own file.
//!
//! Per variable three values are kept: the vault's (`now`), the one before the last change
//! (`prev`, for undo) and the one the vault and Dokploy last agreed on (`synced`). Any of them can
//! be "not there":
//!
//! - `now` absent, `synced` there: removed in the vault, the removal not yet written to Dokploy
//!   (a tombstone, listed as "removed, to push").
//! - `now` and `synced` absent: gone on both sides; the entry stays only while it holds a `prev`
//!   to undo to, and is not listed.
//!
//! Comparing the three (`plan`) says, per variable, which side changed. The layout is the app's
//! env text as Dokploy last had it, each variable's line replaced by a marker, so that comments,
//! blank lines and order survive a write-back byte for byte.
//!
//! No function here answers with a value except `get` (the daemon's own use and the user's
//! reveal); no error names one.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use ring::aead::LessSafeKey;
use serde::{Deserialize, Serialize};

use crate::keys;

/// The suffix of the associated data of the value before the last change.
const PREV: &str = "#prev";
/// The suffix of the associated data of the last agreed value.
const SYNCED: &str = "#synced";

/// One variable as stored. Every string is sealed.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Var {
    /// The vault's value; `None` when it was removed in the vault.
    sealed: Option<String>,
    /// Secret (masked, scrubbed) or plain.
    secret: bool,
    /// The value before the last change: `None` when there was none, or (for a name in
    /// `last_change`) when the variable was not there before it.
    prev: Option<String>,
    /// The value the vault and Dokploy last agreed on; `None` when that is "not there" or they
    /// never met.
    synced: Option<String>,
    /// When the vault's value last changed, ms.
    changed: i64,
}

/// One app's variables.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct AppEnv {
    vars: BTreeMap<String, Var>,
    /// The env text's layout (`parse`), sealed as one blob: a comment may hold an old secret.
    layout: Option<String>,
    /// The names the last change touched: what `undo` puts back.
    last_change: Vec<String>,
}

/// The whole file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct File {
    apps: BTreeMap<String, AppEnv>,
}

/// One variable, opened.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Plain {
    now: Option<String>,
    secret: bool,
    prev: Option<String>,
    synced: Option<String>,
    changed: i64,
}

impl Plain {
    /// A variable seen for the first time, classified by `value`.
    fn new(name: &str, value: Option<&str>) -> Plain {
        Plain {
            secret: looks_secret(name, value.unwrap_or("")),
            ..Plain::default()
        }
    }

    /// Sets the vault's value, keeping the old one as `prev`.
    fn set(&mut self, value: Option<String>) {
        self.prev = std::mem::replace(&mut self.now, value);
        self.changed = now_ms();
    }

    /// Whether nothing is left in it worth keeping.
    fn empty(&self) -> bool {
        self.now.is_none() && self.synced.is_none() && self.prev.is_none()
    }
}

/// What a reader who must not see values gets for one variable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Masked {
    pub name: String,
    pub secret: bool,
    /// The value's length in characters (0 for a removal).
    pub len: usize,
    /// The value, only for a plain variable.
    pub value: Option<String>,
    /// `synced`, `to push`, `removed, to push` or `never synced`.
    pub state: &'static str,
    /// Whether `undo` has a value before this one to go back to.
    pub has_prev: bool,
}

/// One side's change, per variable, from comparing vault, Dokploy now, and what was last synced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// Both sides agree.
    Same,
    /// Dokploy changed or added it: the vault takes Dokploy's value.
    Pull,
    /// Dokploy removed it: the vault removes it.
    PullRemoval,
    /// The vault changed or added it: to be written to Dokploy.
    Push,
    /// The vault removed it: to be removed from Dokploy.
    PushRemoval,
    /// Both changed it, differently: nothing is overwritten until `resolve`.
    Conflict,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn file(state: &Path) -> PathBuf {
    state.join("apps/secrets.json")
}

/// Whether `name` is a variable name a line of env text can carry: `[A-Za-z_][A-Za-z0-9_.-]*`.
pub(crate) fn valid_name(name: &str) -> bool {
    let mut c = name.chars();
    matches!(c.next(), Some('A'..='Z' | 'a'..='z' | '_'))
        && c.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

// ---- Classification ---------------------------------------------------------------------------

/// Words that make a name secret wherever they are in it.
const SECRET_WORDS: [&str; 17] = [
    "KEY",
    "SECRET",
    "TOKEN",
    "PASSWORD",
    "PASSWD",
    "PASS",
    "PRIVATE",
    "CREDENTIAL",
    "DSN",
    "AUTH",
    "SIGNATURE",
    // Where a token hides under another name: request headers, a webhook's address, a code
    // that lets someone in.
    "HEADERS",
    "COOKIE",
    "WEBHOOK",
    "SALT",
    "SESSION",
    "CODE",
];

/// Prefixes of names a build puts into the page sent to every browser: public by design.
const PUBLIC_PREFIXES: [&str; 3] = ["NEXT_PUBLIC_", "VITE_", "PUBLIC_"];

/// Whether `value` holds a URL with a password in it (`scheme://user:pass@host`).
fn has_credentials(value: &str) -> bool {
    let Some((_, rest)) = value.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    authority
        .rsplit_once('@')
        .and_then(|(user, _)| user.split_once(':'))
        .is_some_and(|(_, pass)| !pass.is_empty())
}

/// Whether `value` looks like a generated token: one long word of letters and digits (and a
/// few symbols) that is not a URL, an address or a path.
fn looks_random(value: &str) -> bool {
    let v = value.trim_matches(['"', '\'']);
    let token = v
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '_' | '=' | '-' | '.' | '~'));
    if !token || v.contains("://") || v.starts_with('/') {
        return false;
    }
    let lower = v.chars().any(|c| c.is_ascii_lowercase());
    let upper = v.chars().any(|c| c.is_ascii_uppercase());
    let digit = v.chars().any(|c| c.is_ascii_digit());
    let symbol = v.chars().any(|c| !c.is_ascii_alphanumeric());
    let kinds = [lower, upper, digit, symbol].iter().filter(|k| **k).count();
    (v.len() >= 20 && kinds >= 3) || (v.len() >= 16 && digit && (lower || upper))
}

/// The first guess at a variable's flag: secret by its name (`KEY`, `TOKEN`, …) or by its value
/// (a URL with a password, a long random string). Names a build makes public (`NEXT_PUBLIC_`,
/// `VITE_`, `PUBLIC_`) are always plain. What looks like neither is plain; a long token that is
/// not obviously a URL, address or path counts as secret (fail closed).
pub(crate) fn looks_secret(name: &str, value: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    if PUBLIC_PREFIXES.iter().any(|p| upper.starts_with(p)) {
        return false;
    }
    SECRET_WORDS.iter().any(|w| upper.contains(w)) || has_credentials(value) || looks_random(value)
}

// ---- Env text ---------------------------------------------------------------------------------

/// Starts a marker line in a layout: `\0NAME\0<head><line end>`, where head is the line up to
/// and including `=` (`export KEY = `). A plain line that itself starts with `\0` is kept with
/// one more `\0` in front.
const MARK: char = '\u{0}';

/// `line` split into its body and its end (`\r\n`, `\n` or nothing).
fn split_end(line: &str) -> (&str, &str) {
    if let Some(b) = line.strip_suffix("\r\n") {
        (b, "\r\n")
    } else if let Some(b) = line.strip_suffix('\n') {
        (b, "\n")
    } else {
        (line, "")
    }
}

/// The name of the variable a line sets and the length of its head (up to and including `=` and
/// the spaces after it), or nothing for a comment, a blank line or anything else.
fn var_head(body: &str) -> Option<(&str, usize)> {
    let rest = body.trim_start_matches([' ', '\t']);
    let rest = match rest.strip_prefix("export") {
        Some(r) if r.starts_with([' ', '\t']) => r.trim_start_matches([' ', '\t']),
        _ => rest,
    };
    let name_len = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')))
        .unwrap_or(rest.len());
    let name = &rest[..name_len];
    if !valid_name(name) {
        return None;
    }
    let after = rest[name_len..].trim_start_matches([' ', '\t']);
    // Spaces after `=` belong to the head, not the value (`KEY = "a b"` is `"a b"`).
    let after = after.strip_prefix('=')?.trim_start_matches([' ', '\t']);
    Some((name, body.len() - after.len()))
}

/// Whether `s` holds a `"` not preceded by `\`.
fn closes(s: &str) -> bool {
    let b = s.as_bytes();
    (0..b.len()).any(|i| b[i] == b'"' && (i == 0 || b[i - 1] != b'\\'))
}

/// A piece of env text: a line kept as it is, or one variable.
enum Piece<'a> {
    Text(&'a str),
    Var {
        name: &'a str,
        head: &'a str,
        value: &'a str,
        end: &'a str,
        raw: &'a str,
    },
}

/// `text` cut into pieces: lines, and variables (one line, or a double-quoted value that runs
/// over lines until its closing quote).
fn pieces(text: &str) -> Vec<Piece<'_>> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut starts = Vec::with_capacity(lines.len());
    let mut at = 0;
    for l in &lines {
        starts.push(at);
        at += l.len();
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let (body, _) = split_end(lines[i]);
        let Some((name, head_len)) = var_head(body) else {
            out.push(Piece::Text(lines[i]));
            i += 1;
            continue;
        };
        let first = &body[head_len..];
        let opened = first.trim_start_matches([' ', '\t']);
        // A quoted value that does not close on its line runs on to the line that closes it;
        // one that never closes is read as one line.
        let last = match opened.strip_prefix('"') {
            Some(inner) if !closes(inner) => (i + 1..lines.len())
                .find(|&j| closes(split_end(lines[j]).0))
                .unwrap_or(i),
            _ => i,
        };
        let (last_body, last_end) = split_end(lines[last]);
        let from = starts[i];
        let value_from = from + head_len;
        let value_to = starts[last] + last_body.len();
        out.push(Piece::Var {
            name,
            head: &text[from..value_from],
            value: &text[value_from..value_to],
            end: last_end,
            raw: &text[from..value_to + last_end.len()],
        });
        i = last + 1;
    }
    out
}

/// Adds `raw` to a layout as plain lines.
fn push_plain(layout: &mut String, raw: &str) {
    for line in raw.split_inclusive('\n') {
        if line.starts_with(MARK) {
            layout.push(MARK);
        }
        layout.push_str(line);
    }
}

/// Env text as Dokploy stores it: its variables (name, value) and its layout.
///
/// A value is taken verbatim after the first `=` and the spaces right after it, quotes and
/// trailing spaces kept. `#` comments, blank lines, `export ` and spaces around `=` stay in the
/// layout. When a name is set twice, the last one counts: the earlier lines stay in the layout
/// as plain text, value and all.
pub(crate) fn parse(text: &str) -> (Vec<(String, String)>, String) {
    let pieces = pieces(text);
    let mut last: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, p) in pieces.iter().enumerate() {
        if let Piece::Var { name, .. } = p {
            last.insert(name, i);
        }
    }
    let (mut vars, mut layout) = (Vec::new(), String::new());
    for (i, p) in pieces.iter().enumerate() {
        match p {
            Piece::Text(t) => push_plain(&mut layout, t),
            Piece::Var {
                name,
                head,
                value,
                end,
                raw,
            } => {
                if last.get(name) == Some(&i) {
                    layout.push(MARK);
                    layout.push_str(name);
                    layout.push(MARK);
                    layout.push_str(head);
                    layout.push_str(end);
                    vars.push(((*name).to_owned(), (*value).to_owned()));
                } else {
                    push_plain(&mut layout, raw);
                }
            }
        }
    }
    (vars, layout)
}

/// Env text from a layout and the variables: each marker gets its variable's value, a marker
/// whose variable is gone is dropped, and variables without a marker are added at the end as
/// `NAME=value` lines. `render(&layout, &vars)` gives back the text `parse` read.
pub(crate) fn render(layout: &str, vars: &[(String, String)]) -> String {
    let values: BTreeMap<&str, &str> = vars.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
    let mut used = BTreeSet::new();
    let mut out = String::with_capacity(layout.len());
    for line in layout.split_inclusive('\n') {
        let Some(rest) = line.strip_prefix(MARK) else {
            out.push_str(line);
            continue;
        };
        if rest.starts_with(MARK) {
            out.push_str(rest);
            continue;
        }
        let Some((name, head)) = rest.split_once(MARK) else {
            continue;
        };
        let (head, end) = split_end(head);
        if let Some(v) = values.get(name) {
            if used.insert(name) {
                out.push_str(head);
                out.push_str(v);
                out.push_str(end);
            }
        }
    }
    for (n, _) in vars {
        if used.insert(n.as_str()) {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(n);
            out.push('=');
            out.push_str(values[n.as_str()]);
            out.push('\n');
        }
    }
    out
}

// ---- The three-way compare --------------------------------------------------------------------

/// Pure: the three-way compare. `vault`/`dokploy`/`synced` map NAME -> value (absent = not there).
pub(crate) fn plan(
    vault: &BTreeMap<String, String>,
    dokploy: &BTreeMap<String, String>,
    synced: &BTreeMap<String, String>,
) -> BTreeMap<String, Step> {
    let names: BTreeSet<&String> = vault
        .keys()
        .chain(dokploy.keys())
        .chain(synced.keys())
        .collect();
    names
        .into_iter()
        .map(|n| {
            let (v, d, s) = (vault.get(n), dokploy.get(n), synced.get(n));
            let step = match (v == s, d == s) {
                (true, true) => Step::Same,
                (true, false) if d.is_none() => Step::PullRemoval,
                (true, false) => Step::Pull,
                (false, true) if v.is_none() => Step::PushRemoval,
                (false, true) => Step::Push,
                (false, false) if v == d => Step::Same,
                (false, false) => Step::Conflict,
            };
            (n.clone(), step)
        })
        .collect()
}

// ---- Sealing ----------------------------------------------------------------------------------

/// The associated data of one copy of one variable.
fn aad(app: &str, name: &str, copy: &str) -> String {
    format!("app/{app}/{name}{copy}")
}

fn layout_aad(app: &str) -> String {
    format!("app/{app}#layout")
}

fn open_opt(key: &LessSafeKey, ad: &str, sealed: &Option<String>) -> io::Result<Option<String>> {
    sealed.as_ref().map(|s| keys::open(key, ad, s)).transpose()
}

fn seal_opt(key: &LessSafeKey, ad: &str, value: &Option<String>) -> io::Result<Option<String>> {
    value.as_ref().map(|v| keys::seal(key, ad, v)).transpose()
}

/// An app's variables, opened.
fn open_vars(key: &LessSafeKey, app: &str, env: &AppEnv) -> io::Result<BTreeMap<String, Plain>> {
    env.vars
        .iter()
        .map(|(n, v)| {
            let p = Plain {
                now: open_opt(key, &aad(app, n, ""), &v.sealed)?,
                secret: v.secret,
                prev: open_opt(key, &aad(app, n, PREV), &v.prev)?,
                synced: open_opt(key, &aad(app, n, SYNCED), &v.synced)?,
                changed: v.changed,
            };
            Ok((n.clone(), p))
        })
        .collect()
}

/// An app's variables, sealed again; an entry with nothing left in it goes.
fn seal_vars(
    key: &LessSafeKey,
    app: &str,
    vars: &BTreeMap<String, Plain>,
) -> io::Result<BTreeMap<String, Var>> {
    vars.iter()
        .filter(|(_, p)| !p.empty())
        .map(|(n, p)| {
            let v = Var {
                sealed: seal_opt(key, &aad(app, n, ""), &p.now)?,
                secret: p.secret,
                prev: seal_opt(key, &aad(app, n, PREV), &p.prev)?,
                synced: seal_opt(key, &aad(app, n, SYNCED), &p.synced)?,
                changed: p.changed,
            };
            Ok((n.clone(), v))
        })
        .collect()
}

// ---- The file ---------------------------------------------------------------------------------

fn read(state: &Path) -> io::Result<File> {
    match fs::read_to_string(file(state)) {
        Ok(t) => serde_json::from_str(&t)
            .map_err(|e| io::Error::other(format!("apps/secrets.json: {e}"))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(File::default()),
        Err(e) => Err(e),
    }
}

/// One change of the file at a time in this process; `secrets.lock` does the same across
/// processes (the daemon and `femmed apps` commands).
static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Both locks, held until dropped.
fn locked(state: &Path) -> io::Result<(std::sync::MutexGuard<'static, ()>, fs::File)> {
    let turn = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    let dir = state.join("apps");
    fs::create_dir_all(&dir)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .open(dir.join("secrets.lock"))?;
    lock.lock()?;
    Ok((turn, lock))
}

/// What a deleted app's variables are kept as: still sealed, with when it was deleted.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Retired {
    at_ms: i64,
    env: AppEnv,
}

/// How long a deleted app's variables are kept, so a wrong delete can be put back by hand.
const RETIRED_MS: i64 = 30 * 24 * 3600 * 1000;

fn retired_file(state: &Path) -> PathBuf {
    state.join("apps/secrets-deleted.json")
}

fn read_retired(state: &Path) -> BTreeMap<String, Retired> {
    let text = fs::read_to_string(retired_file(state)).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

/// Takes a deleted app's variables out of the store. They stay sealed, as they were, in
/// `secrets-deleted.json` for 30 days and are dropped by `purge` after that.
pub(crate) fn retire(state: &Path, app: &str, now_ms: i64) -> io::Result<()> {
    let _held = locked(state)?;
    let mut whole = read(state)?;
    let Some(env) = whole.apps.remove(app) else {
        return Ok(());
    };
    let mut gone = read_retired(state);
    gone.insert(app.to_owned(), Retired { at_ms: now_ms, env });
    let text = serde_json::to_vec_pretty(&gone).map_err(io::Error::other)?;
    keys::write_private(&retired_file(state), &text)?;
    let text = serde_json::to_vec_pretty(&whole).map_err(io::Error::other)?;
    keys::write_private(&file(state), &text)
}

/// Drops the variables of apps deleted more than 30 days ago; answers how many apps.
pub(crate) fn purge(state: &Path, now_ms: i64) -> io::Result<usize> {
    if !retired_file(state).exists() {
        return Ok(0);
    }
    let _held = locked(state)?;
    let mut gone = read_retired(state);
    let before = gone.len();
    gone.retain(|_, r| now_ms - r.at_ms < RETIRED_MS);
    if gone.len() < before {
        let text = serde_json::to_vec_pretty(&gone).map_err(io::Error::other)?;
        keys::write_private(&retired_file(state), &text)?;
    }
    Ok(before - gone.len())
}

/// One app, opened for a change.
struct Open {
    vars: BTreeMap<String, Plain>,
    layout: Option<String>,
    last_change: Vec<String>,
}

/// Runs `f` on app `app`, opened, and writes the result back, holding both locks throughout.
fn change<T>(state: &Path, app: &str, f: impl FnOnce(&mut Open) -> T) -> io::Result<T> {
    let _held = locked(state)?;
    let mut whole = read(state)?;
    let key = keys::master(state, true)?;
    let env = whole.apps.remove(app).unwrap_or_default();
    let mut open = Open {
        vars: open_vars(&key, app, &env)?,
        layout: open_opt(&key, &layout_aad(app), &env.layout)?,
        last_change: env.last_change,
    };
    let out = f(&mut open);
    let env = AppEnv {
        vars: seal_vars(&key, app, &open.vars)?,
        layout: seal_opt(&key, &layout_aad(app), &open.layout)?,
        last_change: open.last_change,
    };
    if !env.vars.is_empty() || env.layout.is_some() {
        whole.apps.insert(app.to_owned(), env);
    }
    let text = serde_json::to_vec_pretty(&whole).map_err(io::Error::other)?;
    keys::write_private(&file(state), &text)?;
    Ok(out)
}

/// The master key when there is anything to open, else nothing.
fn key_for(state: &Path, whole: &File) -> io::Result<Option<LessSafeKey>> {
    if whole.apps.is_empty() {
        return Ok(None);
    }
    keys::master(state, false).map(Some)
}

/// App `app`'s variables and layout, opened, for reading.
fn look(state: &Path, app: &str) -> io::Result<(BTreeMap<String, Plain>, Option<String>)> {
    let whole = read(state)?;
    let (Some(env), Some(key)) = (whole.apps.get(app), key_for(state, &whole)?) else {
        return Ok((BTreeMap::new(), None));
    };
    let layout = open_opt(&key, &layout_aad(app), &env.layout)?;
    Ok((open_vars(&key, app, env)?, layout))
}

fn check_name(app: &str, name: &str) -> io::Result<()> {
    if valid_name(name) {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{app}: {name:?} is not a variable name"
        )))
    }
}

/// The vault's current variables, sorted by name.
fn current(vars: &BTreeMap<String, Plain>) -> Vec<(String, String)> {
    vars.iter()
        .filter_map(|(n, p)| Some((n.clone(), p.now.clone()?)))
        .collect()
}

// ---- The API ----------------------------------------------------------------------------------

/// App `app`'s variables as a reader who must not see secret values gets them: the vault's
/// current ones, and removals not yet pushed.
pub(crate) fn list(state: &Path, app: &str) -> io::Result<Vec<Masked>> {
    let (vars, _) = look(state, app)?;
    Ok(vars
        .into_iter()
        .filter(|(_, p)| p.now.is_some() || p.synced.is_some())
        .map(|(name, p)| {
            let state = match (&p.now, &p.synced) {
                (None, _) => "removed, to push",
                (Some(_), None) => "never synced",
                (now, synced) if now == synced => "synced",
                _ => "to push",
            };
            let len = p.now.as_deref().map_or(0, |v| v.chars().count());
            Masked {
                name,
                secret: p.secret,
                len,
                value: if p.secret { None } else { p.now },
                state,
                has_prev: p.prev.is_some(),
            }
        })
        .collect())
}

/// One variable's current value: for the daemon's own use and the user's reveal, never for an
/// agent.
pub(crate) fn get(state: &Path, app: &str, name: &str) -> io::Result<Option<String>> {
    Ok(look(state, app)?.0.remove(name).and_then(|p| p.now))
}

/// Sets a variable in the vault, keeping the old value as `prev`. `secret`: the flag, or `None`
/// to keep the one it has (or guess one for a new variable).
pub(crate) fn put(
    state: &Path,
    app: &str,
    name: &str,
    value: &str,
    secret: Option<bool>,
) -> io::Result<()> {
    check_name(app, name)?;
    change(state, app, |o| {
        let p = o
            .vars
            .entry(name.to_owned())
            .or_insert_with(|| Plain::new(name, Some(value)));
        if let Some(s) = secret {
            p.secret = s;
        }
        if p.now.as_deref() != Some(value) {
            p.set(Some(value.to_owned()));
            o.last_change = vec![name.to_owned()];
        }
    })
}

/// Flips a variable between secret and plain; false when the vault has no such variable.
pub(crate) fn set_flag(state: &Path, app: &str, name: &str, secret: bool) -> io::Result<bool> {
    change(state, app, |o| match o.vars.get_mut(name) {
        Some(p) if p.now.is_some() => {
            p.secret = secret;
            true
        }
        _ => false,
    })
}

/// Removes a variable from the vault; it stays as a tombstone until the removal is pushed.
/// False when the vault has no such variable.
pub(crate) fn remove(state: &Path, app: &str, name: &str) -> io::Result<bool> {
    change(state, app, |o| match o.vars.get_mut(name) {
        Some(p) if p.now.is_some() => {
            p.set(None);
            o.last_change = vec![name.to_owned()];
            true
        }
        _ => false,
    })
}

/// Puts back the values before the last change (a `put`, `remove`, `resolve` or the pulls of
/// one `absorb`); answers the names it put back. The value undone becomes the new `prev`, so a
/// second undo redoes.
pub(crate) fn undo(state: &Path, app: &str) -> io::Result<Vec<String>> {
    change(state, app, |o| {
        let names = o.last_change.clone();
        for n in &names {
            if let Some(p) = o.vars.get_mut(n) {
                let before = p.prev.take();
                p.set(before);
            }
        }
        names
    })
}

/// Every value to scrub out of output: (`<app>/<NAME>`, value) for every secret variable of
/// every app, its current, previous and last synced values (and, for a quoted value, what is
/// inside the quotes). Plain variables are not scrubbed.
pub(crate) fn all_values(state: &Path) -> io::Result<Vec<(String, String)>> {
    let whole = read(state)?;
    let Some(key) = key_for(state, &whole)? else {
        return Ok(Vec::new());
    };
    let mut out = BTreeSet::new();
    for (app, env) in &whole.apps {
        for (name, p) in open_vars(&key, app, env)? {
            if !p.secret {
                continue;
            }
            let label = format!("{app}/{name}");
            for v in [p.now, p.prev, p.synced].into_iter().flatten() {
                let inner = ['"', '\'']
                    .iter()
                    .find_map(|q| v.strip_prefix(*q).and_then(|r| r.strip_suffix(*q)))
                    .map(str::to_owned);
                if let Some(i) = inner {
                    out.insert((label.clone(), i));
                }
                out.insert((label.clone(), v));
            }
        }
    }
    Ok(out.into_iter().collect())
}

/// The env text to write to Dokploy: the layout last read from it with the vault's current
/// variables (removals left out, new ones at the end).
pub(crate) fn env_text(state: &Path, app: &str) -> io::Result<String> {
    let (vars, layout) = look(state, app)?;
    Ok(render(layout.as_deref().unwrap_or(""), &current(&vars)))
}

/// Takes Dokploy's env text as it is now and settles what can be settled without touching
/// Dokploy: pulls its changes into the vault (old value kept as prev), marks agreed values
/// synced, records the layout. Answers the plan (so the caller knows what to push and what
/// conflicts), never values. The first import of an app is this on an empty store.
pub(crate) fn absorb(
    state: &Path,
    app: &str,
    dokploy_text: &str,
) -> io::Result<BTreeMap<String, Step>> {
    let (pairs, layout) = parse(dokploy_text);
    let dokploy: BTreeMap<String, String> = pairs.into_iter().collect();
    change(state, app, |o| {
        let vault: BTreeMap<String, String> = current(&o.vars).into_iter().collect();
        let synced: BTreeMap<String, String> = o
            .vars
            .iter()
            .filter_map(|(n, p)| Some((n.clone(), p.synced.clone()?)))
            .collect();
        let steps = plan(&vault, &dokploy, &synced);
        let mut pulled = Vec::new();
        for (name, step) in &steps {
            let d = dokploy.get(name).cloned();
            match step {
                Step::Same => {
                    if let Some(p) = o.vars.get_mut(name) {
                        p.synced = d;
                    }
                }
                Step::Pull | Step::PullRemoval => {
                    let p = o
                        .vars
                        .entry(name.clone())
                        .or_insert_with(|| Plain::new(name, d.as_deref()));
                    p.set(d.clone());
                    p.synced = d;
                    pulled.push(name.clone());
                }
                Step::Push | Step::PushRemoval | Step::Conflict => {}
            }
        }
        if !pulled.is_empty() {
            o.last_change = pulled;
        }
        o.layout = Some(layout);
        steps
    })
}

/// After the caller wrote `env_text` to Dokploy successfully: everything in the vault is
/// synced, tombstones go, and the layout becomes that of the text written.
pub(crate) fn pushed(state: &Path, app: &str) -> io::Result<()> {
    change(state, app, |o| {
        let text = render(o.layout.as_deref().unwrap_or(""), &current(&o.vars));
        o.layout = Some(parse(&text).1);
        for p in o.vars.values_mut() {
            p.synced = p.now.clone();
        }
    })
}

/// Settles a conflict by hand: `vault_wins` true keeps the vault's value (to be pushed), false
/// takes Dokploy's (`dokploy_value`, `None` when Dokploy has no such variable).
pub(crate) fn resolve(
    state: &Path,
    app: &str,
    name: &str,
    dokploy_value: Option<&str>,
    vault_wins: bool,
) -> io::Result<()> {
    check_name(app, name)?;
    change(state, app, |o| {
        let d = dokploy_value.map(str::to_owned);
        let p = o
            .vars
            .entry(name.to_owned())
            .or_insert_with(|| Plain::new(name, dokploy_value));
        if !vault_wins && p.now != d {
            p.set(d.clone());
            o.last_change = vec![name.to_owned()];
        }
        p.synced = d;
    })
}

#[cfg(test)]
mod tests;
