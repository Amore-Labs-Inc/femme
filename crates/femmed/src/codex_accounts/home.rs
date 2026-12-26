//! The box's own Codex login, `~/.codex/auth.json`: the one place that writes it, and the look every
//! Codex process's start takes at it, both under one lock.
//!
//! A codex process reads that file again before it refreshes its tokens and after a refusal, and
//! takes any login of its own ChatGPT workspace there, also another person's (0.178.0). So a
//! workspace has one person at a time on this box: the book keeps, for each workspace, whose login the
//! file held last ([`Book::people`]), and another person's goes in only while no codex process is alive.
//!
//! [`Book::people`]: super::store::Book::people

use std::fs;
use std::future::Future;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::OwnedMutexGuard;

use super::refresh::user_of;
use super::store::{self, Tokens};
use super::{pretty, CodexAccounts, State};

/// Why a sign-in is refused that does not say whose it is.
pub(super) const NAMELESS: &str = "this sign-in does not say which ChatGPT user it is of, so it \
    cannot be used here. Nothing was changed. Sign in again, as a user of ChatGPT";

/// How a refusal of [`CodexAccounts::none_alive`] begins.
const CLOSE_FIRST: &str = "close the Codex chats first";

/// Whether `e` is one of those: it has its line in the log already.
pub(super) fn waits_for_chats(e: &str) -> bool {
    e.starts_with(CLOSE_FIRST)
}

/// How many codex processes of this user may be on the login in this home.
pub(crate) type Alive = fn(&Path) -> usize;

/// The login in the box's `auth.json` at one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BoxLogin {
    pub generation: u64,
    /// The [`AccountTokens::key`] of its account; `None` when it is of none the daemon knows.
    ///
    /// [`AccountTokens::key`]: super::AccountTokens::key
    pub key: Option<String>,
}

/// A codex process is about to start: the box's login does not change until this is dropped.
pub(crate) struct Starting {
    pub login: BoxLogin,
    _held: OwnedMutexGuard<()>,
}

/// How long a codex process's start may keep the box's login as it is.
const START_WAIT: Duration = Duration::from_secs(10);

impl Starting {
    /// Starts the process with `spawn` while the box's login stays as it is; nothing is held for a chat
    /// that has none. A start that takes long goes on, but no longer holds the login: the other chats
    /// need it, and [`Actor::account_started`] sees when it moved meanwhile.
    ///
    /// [`Actor::account_started`]: crate::headless
    pub(crate) async fn over<T>(held: Option<Starting>, spawn: impl Future<Output = T>) -> T {
        let mut spawn = std::pin::pin!(spawn);
        if held.is_some() {
            if let Ok(done) = tokio::time::timeout(START_WAIT, &mut spawn).await {
                return done;
            }
            tracing::warn!(
                "codex accounts: a codex takes long to start; the box's login is free again"
            );
            drop(held);
        }
        spawn.await
    }
}

impl CodexAccounts {
    /// Before a codex process is started on the box's login. Keep it until the process is there.
    pub(crate) async fn starting(&self) -> Starting {
        let held = self.home_lock.clone().lock_owned().await;
        self.note_box(&mut self.load());
        Starting {
            login: self.read_box(),
            _held: held,
        }
    }

    /// Whose login the box has now.
    pub(crate) async fn box_login(&self) -> BoxLogin {
        let _held = self.home_lock.lock().await;
        self.read_box()
    }

    fn read_box(&self) -> BoxLogin {
        let account = self.on_box().and_then(|t| self.account_of(&t));
        let st = self.load();
        BoxLogin {
            generation: *self.generation.borrow(),
            key: account
                .and_then(|n| st.book.find(n))
                .map(|a| store::key(a.number, &a.account_id)),
        }
    }

    fn on_box(&self) -> Option<Tokens> {
        store::tokens_of(&store::read_home_auth(&self.home)?)
    }

    /// Keeps whose login the box has, also one the daemon has no account for. When that is another
    /// person than the last one of the workspace, a process may be on either: nobody, until none is alive.
    pub(super) fn note_box(&self, st: &mut State) {
        let Some(t) = self.on_box() else { return };
        let who = user_of(&t);
        let had = st.book.people.as_ref().and_then(|p| p.get(&t.account_id));
        let now = match had {
            Some(had) if *had == who => return,
            Some(_) if (self.alive)(&self.home) > 0 => None,
            _ => who,
        };
        if had == Some(&now) {
            return;
        }
        let people = st.book.people.get_or_insert_default();
        people.insert(t.account_id, now);
        if let Err(e) = self.persist(st) {
            tracing::warn!("codex accounts: whose login the box has: {e}");
        }
    }

    /// Writes `auth` as the box's login: the only way there. Another person's than the last one of its
    /// workspace is refused while a codex process is alive; newer tokens of the very login that is
    /// there never are.
    pub(super) async fn put_on_box(&self, auth: &Value) -> Result<(), String> {
        let t = store::tokens_of(auth).ok_or(super::SIGN_IN_AGAIN)?;
        let who = user_of(&t).ok_or(NAMELESS)?;
        let _held = self.home_lock.lock().await;
        {
            let mut st = self.load();
            self.note_box(&mut st);
            let there = self.on_box().is_some_and(|b| {
                b.account_id == t.account_id && user_of(&b).as_ref() == Some(&who)
            });
            let last = st.book.people.as_ref().and_then(|p| p.get(&t.account_id));
            let same = last.is_none_or(|p| p.as_ref() == Some(&who));
            if !same && !there {
                self.none_alive(
                    "another person of the same ChatGPT workspace was on this box before",
                )?;
            }
            if !there {
                // before the file: a crash between the two leaves a name that is not the file's, a doubt
                let people = st.book.people.get_or_insert_default();
                if people.insert(t.account_id, Some(who.clone())) != Some(Some(who)) {
                    self.persist(&st)?;
                }
            }
        }
        store::write_private(&store::home_auth(&self.home), &pretty(auth))?;
        *super::lock(&self.refused) = None;
        Ok(())
    }

    /// Takes account `n`'s login off the box, which is left without one.
    pub(super) async fn clear_box(&self, n: u32) -> Result<(), String> {
        let _held = self.home_lock.lock().await;
        self.none_alive("the box runs on this account")?;
        let stored = store::read_auth(&store::auth_path(&self.root, n)).ok();
        let stored = stored.as_ref().and_then(store::tokens_of);
        // the very login that is stored, or a later one of the same person
        let its = |t: &Tokens| {
            stored.is_some_and(|s| s.refresh_token == t.refresh_token) || self.is_login_of(n, t)
        };
        // one the user put there by hand is not this account's, also of the same workspace
        if self.on_box().is_some_and(|t| its(&t)) {
            let path = store::home_auth(&self.home);
            fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(())
    }

    /// Refuses, with `why`, while a codex process is alive.
    pub(super) fn none_alive(&self, why: &str) -> Result<(), String> {
        let n = (self.alive)(&self.home);
        if n == 0 {
            return Ok(());
        }
        self.log_refusal("one person per workspace", n);
        Err(format!(
            "{CLOSE_FIRST}, and any codex in a terminal: {why}, and Codex still runs ({n} process{}). \
             Then try again. If none is open, it was a short look of FEMME's own: try again in a few \
             seconds",
            if n == 1 { "" } else { "es" }
        ))
    }

    pub(super) fn count_refusal(&self) {
        self.refusals.fetch_add(1, Ordering::Relaxed);
    }

    /// One line per refusal: the rule and a count, nobody's name. The rotation tries every minute: the
    /// same refusal is not said again until the box took a login or the count changed.
    pub(super) fn log_refusal(&self, rule: &'static str, alive: usize) {
        self.count_refusal();
        let now = Some((rule, alive));
        if std::mem::replace(&mut *super::lock(&self.refused), now) != now {
            tracing::warn!("codex accounts: refused, {rule}: {alive} codex processes alive");
        }
    }
}

/// The codex processes of this user that read `<home>/.codex`, also one started in a terminal. One
/// that cannot be looked into counts.
pub(super) fn alive(home: &Path) -> usize {
    let own = fs::metadata("/proc/self").map(|m| m.uid());
    let (Ok(own), Ok(all)) = (own, fs::read_dir("/proc")) else {
        return 1;
    };
    all.flatten()
        .filter(|e| e.file_name().to_string_lossy().parse::<u32>().is_ok())
        .filter(|e| on_home(&e.path(), own, home))
        .count()
}

/// Whether the process of the folder `proc` is a codex of user `own` on the login in `home`.
fn on_home(proc: &Path, own: u32, home: &Path) -> bool {
    // gone meanwhile, or a process of the kernel's: no command line
    let Ok(cmd) = fs::read(proc.join("cmdline")) else {
        return false;
    };
    if !is_codex(&cmd) {
        return false;
    }
    let Ok(status) = fs::read_to_string(proc.join("status")) else {
        // still there, and this user's: it counts, as nobody can say that it ended
        return fs::metadata(proc).is_ok_and(|m| m.uid() == own);
    };
    let field = |name: &str| {
        let line = status.lines().find_map(|l| l.strip_prefix(name));
        line.and_then(|l| l.split_whitespace().next())
    };
    // ended, and only not collected yet
    if field("State:").is_none_or(|s| s == "Z" || s == "X") {
        return false;
    }
    if field("Uid:").and_then(|u| u.parse().ok()) != Some(own) {
        return false;
    }
    match fs::read(proc.join("environ")) {
        Ok(env) => reads_home(&env, home),
        Err(_) => true,
    }
}

/// `codex`, itself or through the script that starts it.
fn is_codex(cmdline: &[u8]) -> bool {
    let mut args = cmdline.split(|b| *b == 0).map(|a| {
        let name = a.rsplit(|b| *b == b'/').next().unwrap_or(a);
        String::from_utf8_lossy(name).into_owned()
    });
    let codex = |a: Option<String>| a.is_some_and(|a| a == "codex" || a == "codex.js");
    match args.next() {
        Some(a) if ["node", "bun", "deno"].contains(&a.as_str()) => codex(args.next()),
        first => codex(first),
    }
}

/// Whether a process with the environment `env` has its codex folder in `home`. Only `HOME` and
/// `CODEX_HOME` are looked at.
fn reads_home(env: &[u8], home: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let get = |name: &[u8]| {
        env.split(|b| *b == 0)
            .find_map(|v| v.strip_prefix(name))
            .map(|v| Path::new(std::ffi::OsStr::from_bytes(v)))
    };
    let same = |a: &Path, b: &Path| {
        a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
    };
    match get(b"CODEX_HOME=").filter(|p| !p.as_os_str().is_empty()) {
        Some(own) => same(own, &home.join(".codex")),
        // without a HOME codex looks its user up: the box's
        None => get(b"HOME=").is_none_or(|h| same(h, home)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_codex_counts_when_it_reads_the_logins_folder_of_this_home() {
        let home = Path::new("/home/u");
        let cases: [(&[u8], bool); 7] = [
            (b"PATH=/bin\0HOME=/home/u\0", true),
            (b"HOME=/home/u/\0", true),
            (b"HOME=/tmp/other\0", false),
            // FEMME's own sign-in
            (b"HOME=/home/u\0CODEX_HOME=/state/pending-1\0", false),
            (b"HOME=/tmp/other\0CODEX_HOME=/home/u/.codex\0", true),
            (b"HOME=/home/u\0CODEX_HOME=\0", true),
            (b"PATH=/bin\0", true),
        ];
        for (env, counts) in cases {
            let env_text = String::from_utf8_lossy(env);
            assert_eq!(reads_home(env, home), counts, "{env_text:?}");
        }
    }

    #[test]
    fn a_codex_is_known_by_its_command() {
        let yes: [&[u8]; 4] = [
            b"codex\0app-server\0",
            b"/x/bin/codex\0resume\0",
            b"/x/node\0/x/bin/codex\0",
            b"node\0/x/codex.js\0",
        ];
        let no: [&[u8]; 4] = [
            b"",
            b"/x/codex-code-mode-host\0",
            b"vim\0codex\0",
            b"bash\0-c\0codex login\0",
        ];
        assert!(yes.iter().all(|c| is_codex(c)));
        assert!(!no.iter().any(|c| is_codex(c)));
    }

    /// What cannot be read of a codex that is there does not make it an ended one.
    #[test]
    fn a_codex_whose_status_cannot_be_read_counts() {
        let dir = tempfile::tempdir().unwrap();
        let (proc, home) = (dir.path().join("7"), Path::new("/home/u"));
        fs::create_dir(&proc).unwrap();
        let own = fs::metadata(&proc).unwrap().uid();
        assert!(!on_home(&proc, own, home), "no command line");
        fs::write(proc.join("cmdline"), b"codex\0app-server\0").unwrap();
        assert!(on_home(&proc, own, home));
        assert!(!on_home(&proc, own + 1, home), "another user's");
        fs::write(proc.join("status"), "State:\tZ (zombie)\n").unwrap();
        assert!(!on_home(&proc, own, home), "ended");
    }

    /// Against real processes: a stand-in named `codex`, in this home, in another, and gone.
    #[test]
    fn a_running_codex_is_seen_and_an_ended_one_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let (home, other) = (dir.path().join("home"), dir.path().join("other"));
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&other).unwrap();
        let start = |home: &Path| {
            use std::os::unix::process::CommandExt;
            std::process::Command::new("sleep")
                .arg0("codex")
                .arg("60")
                .env("HOME", home)
                .env_remove("CODEX_HOME")
                .spawn()
                .unwrap()
        };
        assert_eq!(alive(&home), 0);
        let mut away = start(&other);
        assert_eq!(alive(&home), 0);
        let mut here = start(&home);
        assert_eq!(alive(&home), 1);
        here.kill().unwrap();
        here.wait().unwrap();
        assert_eq!(alive(&home), 0);
        away.kill().unwrap();
        away.wait().unwrap();
    }
}
