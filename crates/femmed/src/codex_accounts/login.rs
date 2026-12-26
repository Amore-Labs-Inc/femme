//! The device sign-in that adds an account: `codex login --device-auth` run with `CODEX_HOME` in a
//! pending folder of the daemon's own, never the box's `~/.codex`. The link and code go to the page;
//! when the sign-in ends well, its auth.json becomes the next account, or replaces the login of the
//! account it signs into (the same ChatGPT account signing in again keeps its number).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{mpsc, oneshot};

use super::home::NAMELESS;
use super::refresh::{identity, user_of};
use super::{lock, pretty, refresh, store, CodexAccounts, CodexError, State};
use crate::providers::{code_in, link_in, strip_ansi};

/// How long the link and code may take to print.
const WAIT: Duration = Duration::from_secs(20);
/// How long a sign-in may wait for the browser (codex itself gives up after 15 minutes).
const SIGN_IN: Duration = Duration::from_secs(16 * 60);

/// A sign-in in progress, or the last one's result until the next one starts.
pub(crate) struct Flow {
    /// Its pending folder: the sign-in's identity, and where its auth.json lands.
    pub(crate) dir: PathBuf,
    pub(crate) url: String,
    pub(crate) code: Option<String>,
    /// `waiting`, `done` or `failed`.
    pub(crate) state: &'static str,
    pub(crate) message: String,
    /// Ends the waiting sign-in (dropping the process kills it).
    cancel: Option<oneshot::Sender<()>>,
}

/// The sign-in as the page reads it, or `null`.
pub(super) fn view(st: &State) -> Value {
    match &st.login {
        Some(f) => json!({
            "url": f.url,
            "code": f.code,
            "state": f.state,
            "message": f.message,
        }),
        None => Value::Null,
    }
}

/// Why another person's sign-in is refused: a workspace has one person here ([`super::home`]).
/// How it begins; [`other_person`] is the whole.
const OTHER_PERSON: &str = "this ChatGPT workspace has an account here already";

/// The refusal, with the accounts that are in the way: their numbers, and the names the card shows.
pub(super) fn other_person(there: &[(u32, Option<String>)]) -> String {
    let name = |(n, email): &(u32, Option<String>)| match email {
        Some(email) => format!("account {n} ({email})"),
        None => format!("account {n}"),
    };
    let names = there.iter().map(name).collect::<Vec<_>>().join(" and ");
    format!(
        "{OTHER_PERSON}, {names}, and this sign-in is another person's, or that account does not say \
         whose it is. Nothing was changed. To use this one instead: close the Codex chats, and any \
         codex in a terminal, remove {names} (if it shows no `remove`, update the FEMME app first), \
         then sign in again"
    )
}

/// The rule a sign-in was refused by for good; one that was is not kept to be tried once more.
fn for_good(e: &str) -> Option<&'static str> {
    match e {
        _ if e.starts_with(OTHER_PERSON) => {
            Some("a sign-in of another person or beside a nameless account")
        }
        NAMELESS => Some("a sign-in that names no user"),
        _ => None,
    }
}

impl CodexAccounts {
    /// Starts a device sign-in and answers once its link (and code) printed. An earlier one ends first.
    pub async fn login_start(self: &Arc<Self>) -> Result<(), CodexError> {
        self.login_cancel();
        store::make_dir(&self.root).map_err(CodexError::Upstream)?;
        self.clear_pending();
        let dir = self
            .root
            .join(format!("pending-{}", ulid::Ulid::generate()));
        store::make_dir(&dir).map_err(CodexError::Upstream)?;
        let mut child = match Command::new(&self.codex)
            .args(["login", "--device-auth"])
            .env("CODEX_HOME", &dir)
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(c) => c,
            Err(_) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(CodexError::Upstream("could not start codex".into()));
            }
        };
        let stdin = child.stdin.take();
        let mut lines = read_lines(&mut child);
        let (url, code) = match wait_for_link(&mut lines).await {
            Some(found) => found,
            None => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(CodexError::Upstream("codex printed no sign-in link".into()));
            }
        };
        let (cancel_tx, cancel_rx) = oneshot::channel();
        lock(&self.state).login = Some(Flow {
            dir: dir.clone(),
            url,
            code,
            state: "waiting",
            message: String::new(),
            cancel: Some(cancel_tx),
        });
        let me = Arc::clone(self);
        tokio::spawn(async move {
            me.watch(child, stdin, cancel_rx, dir).await;
        });
        Ok(())
    }

    /// Ends the sign-in in progress (its process is killed and its folder removed, unless it was
    /// done), or does nothing.
    pub fn login_cancel(&self) {
        let flow = lock(&self.state).login.take();
        if let Some(tx) = flow.and_then(|mut f| f.cancel.take()) {
            let _ = tx.send(());
        }
    }

    /// The folders with a finished sign-in that is not stored, and its login. Not the one a sign-in
    /// that is running now writes to.
    pub(super) fn left(&self) -> Vec<(PathBuf, store::Tokens)> {
        let running = lock(&self.state).login.as_ref().map(|f| f.dir.clone());
        let dirs = std::fs::read_dir(&self.root).into_iter().flatten();
        dirs.flatten()
            .filter(|e| {
                let name = e.file_name();
                let name = name.to_string_lossy();
                name.starts_with("pending-") || name.starts_with("signed-")
            })
            .map(|e| e.path())
            .filter(|dir| Some(dir) != running.as_ref())
            .filter_map(|dir| signed_in(&dir).map(|t| (dir, t)))
            .collect()
    }

    /// The folders of [`CodexAccounts::left`] that are account `n`'s.
    pub(super) fn left_of(&self, n: u32) -> Vec<PathBuf> {
        let mut left = self.left();
        left.retain(|(_, t)| self.is_login_of(n, t));
        left.into_iter().map(|(dir, _)| dir).collect()
    }

    /// Takes the sign-ins that were done when the daemon ended, before it had them (once, at start).
    pub(super) async fn adopt_finished(&self) {
        for (dir, _) in self.left() {
            match self.capture(&dir, &|| false).await {
                Ok(_) => {
                    tracing::info!("codex accounts: a sign-in the last daemon left is settled");
                    let _ = std::fs::remove_dir_all(&dir);
                }
                Err(e) if for_good(&e).is_some() => {
                    let _ = std::fs::remove_dir_all(&dir);
                }
                Err(e) => tracing::warn!("codex accounts: a sign-in left behind stays: {e}"),
            }
        }
    }

    /// Whether account `n` takes the login `auth`; `false` when it has a newer one. `live`: the
    /// user signed in just now. One found later may have been taken before, its refresh token used up
    /// since: without two times that say which is newer that cannot be told, and is an error.
    fn takes(&self, n: u32, auth: &Value, live: bool) -> Result<bool, String> {
        let ours = store::read_auth(&store::auth_path(&self.root, n)).ok();
        let Some(tokens) = ours.as_ref().and_then(store::tokens_of) else {
            return Ok(true);
        };
        let revoked = self.load().revoked.contains(&n);
        let ours_at = ours.as_ref().and_then(refresh::refreshed_at);
        let theirs_at = refresh::refreshed_at(auth);
        if store::tokens_of(auth).is_some_and(|t| t.refresh_token == tokens.refresh_token) {
            // the same: once more, as the first time may have ended before the box's login
            return Ok(ours_at <= theirs_at);
        }
        match (ours_at, theirs_at) {
            (Some(ours), Some(theirs)) if theirs > ours => Ok(true),
            (Some(ours), Some(theirs)) if theirs < ours => Ok(live && revoked),
            _ if live => Ok(true),
            _ => Err(format!("account {n}: it does not say which login is newer")),
        }
    }

    /// Removes pending folders a crash left behind (no sign-in is running when this is called). One
    /// with a login in it is left to [`CodexAccounts::adopt_finished`].
    fn clear_pending(&self) {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return;
        };
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().starts_with("pending-")
                && !e.path().join("auth.json").exists()
            {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }

    /// Waits for the sign-in to end (or be cancelled), captures its login and records the result.
    async fn watch(
        self: Arc<Self>,
        mut child: Child,
        stdin: Option<ChildStdin>,
        mut cancel: oneshot::Receiver<()>,
        dir: PathBuf,
    ) {
        let waited = tokio::select! {
            _ = &mut cancel => None,
            r = tokio::time::timeout(SIGN_IN, child.wait()) => Some(r),
        };
        let outcome = match waited {
            // the page already dropped the flow
            None => {
                let _ = child.kill().await;
                Err("cancelled".to_string())
            }
            Some(Ok(Ok(status))) if status.success() => Ok(String::new()),
            Some(Ok(Ok(_))) | Some(Ok(Err(_))) => {
                Err("codex did not finish the sign-in; start it again".to_string())
            }
            Some(Err(_)) => {
                let _ = child.kill().await;
                Err("the sign-in timed out; start it again".to_string())
            }
        };
        drop(stdin);
        // however codex ended: a login it left is a finished sign-in, and is not removed before it is
        // stored. What cannot be stored now is taken at the next start.
        let outcome = match (outcome, signed_in(&dir)) {
            (outcome, None) => {
                let _ = std::fs::remove_dir_all(&dir);
                outcome.and(Err("the sign-in left no login".to_string()))
            }
            (_, Some(_)) => {
                // under a name that a new sign-in, which removes this one's folder, does not know
                let id = ulid::Ulid::generate();
                let kept = self.root.join(format!("signed-{id}"));
                let from = match std::fs::rename(&dir, &kept) {
                    Ok(()) => &kept,
                    Err(_) => &dir,
                };
                // cancelled, or another sign-in was started since: not what the user did last
                let live = || {
                    lock(&self.state)
                        .login
                        .as_ref()
                        .is_some_and(|f| f.dir == dir)
                };
                let taken = self.capture(from, &live).await;
                // refused: the card says so, and nobody else has the login
                if taken
                    .as_ref()
                    .map_or_else(|e| for_good(e).is_some(), |_| true)
                {
                    let _ = std::fs::remove_dir_all(from);
                }
                taken
            }
        };
        let mut st = lock(&self.state);
        if let Some(flow) = st.login.as_mut().filter(|f| f.dir == dir) {
            flow.cancel = None;
            match outcome {
                Ok(message) => {
                    flow.state = "done";
                    flow.message = message;
                }
                Err(e) => {
                    flow.state = "failed";
                    flow.message = e;
                }
            }
        }
    }

    /// Takes the login a sign-in left in `dir` as an account: a new one, or the account of the same
    /// ChatGPT account with its login replaced, unless that has a newer one ([`CodexAccounts::takes`]).
    /// `live`, asked once nothing else is under way: whether this is the sign-in the user waits for now.
    /// Then its usage is read, so the page has it at once. Answers what the card says.
    pub(super) async fn capture(
        &self,
        dir: &Path,
        live: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<String, String> {
        let taken = self.take_in(dir, live).await;
        if let Some(rule) = taken.as_ref().err().and_then(|e| for_good(e)) {
            self.count_refusal();
            let accounts = self.load().book.accounts.len();
            tracing::warn!("codex accounts: refused, {rule}: {accounts} accounts stored");
        }
        taken
    }

    async fn take_in(
        &self,
        dir: &Path,
        live: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<String, String> {
        let done = || Ok("signed in".to_owned());
        let op = self.ops.lock().await;
        let live = live();
        let auth = store::read_auth(&dir.join("auth.json"))
            .map_err(|_| "the sign-in left no login".to_string())?;
        let t = store::tokens_of(&auth).ok_or("the sign-in gave no tokens")?;
        user_of(&t).ok_or(NAMELESS)?;
        let was = self.load().book.active;
        let n = match self.account_of(&t) {
            Some(n) if !self.takes(n, &auth, live)? => return done(),
            Some(n) => {
                self.replace_login(n, &auth, t.id_token.as_deref())?;
                n
            }
            None => {
                let mut st = self.load();
                let same = st.book.accounts.iter();
                let same = same.filter(|a| a.account_id == t.account_id);
                let there: Vec<_> = same.map(|a| (a.number, a.email.clone())).collect();
                if !there.is_empty() {
                    return Err(other_person(&there));
                }
                self.adopt_new(&mut st, &auth)?
            }
        };
        let active = self.load().book.active == Some(n);
        let mut says = done();
        if active {
            if let Err(e) = self.put_on_box(&auth).await {
                // stored all the same; the box's login stays as it was
                says = Ok(format!(
                    "signed in, but the box does not run on it yet: {e}"
                ));
                if was.is_none() {
                    // the rotation or the user's switch puts it there
                    self.set_active(None)?;
                }
            }
            self.bump();
        }
        lock(&self.state).usage_failed.remove(&n);
        drop(op);
        let _ = self.usage_of(n).await;
        says
    }

    /// Puts a new login into account `n` (the same ChatGPT account), its identity from the id token,
    /// and clears its refused state.
    fn replace_login(&self, n: u32, auth: &Value, id: Option<&str>) -> Result<(), String> {
        store::write_private(&store::auth_path(&self.root, n), &pretty(auth))?;
        let mut st = self.load();
        st.revoked.remove(&n);
        *st.signed.entry(n).or_default() += 1;
        if let (Some(id), Some(a)) = (id, st.book.find_mut(n)) {
            let (email, plan) = identity(id);
            if email.is_some() {
                a.email = email;
            }
            if plan.is_some() {
                a.plan = plan;
            }
        }
        self.persist(&st)
    }
}

/// The login a sign-in left in `dir`, when it was done.
fn signed_in(dir: &Path) -> Option<store::Tokens> {
    store::tokens_of(&store::read_auth(&dir.join("auth.json")).ok()?)
}

/// The lines codex prints, both streams, without colour codes. Read until the pipes close.
fn read_lines(child: &mut Child) -> mpsc::UnboundedReceiver<String> {
    let (tx, rx) = mpsc::unbounded_channel::<String>();
    let mut outs: Vec<Box<dyn tokio::io::AsyncRead + Unpin + Send>> = Vec::new();
    if let Some(o) = child.stdout.take() {
        outs.push(Box::new(o));
    }
    if let Some(e) = child.stderr.take() {
        outs.push(Box::new(e));
    }
    for out in outs {
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                let _ = tx.send(strip_ansi(&l));
            }
        });
    }
    rx
}

/// The sign-in link and the code, as the first lines carrying them come; `None` when they do not
/// print within [`WAIT`].
async fn wait_for_link(
    lines: &mut mpsc::UnboundedReceiver<String>,
) -> Option<(String, Option<String>)> {
    let found = tokio::time::timeout(WAIT, async {
        let (mut url, mut code) = (None, None);
        while let Some(l) = lines.recv().await {
            url = url.or_else(|| link_in(&l));
            if url.is_some() {
                code = code.or_else(|| code_in(&l));
            }
            if let (Some(u), Some(c)) = (&url, &code) {
                return Some((u.clone(), Some(c.clone())));
            }
        }
        url.map(|u| (u, code))
    })
    .await;
    found.ok().flatten()
}
