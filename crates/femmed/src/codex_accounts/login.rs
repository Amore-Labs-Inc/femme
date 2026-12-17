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

use super::refresh::identity;
use super::{lock, pretty, store, CodexAccounts, CodexError, State};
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
        let mut child = match Command::new("codex")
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

    /// Ends the sign-in in progress (its process is killed and its folder removed), or does nothing.
    pub fn login_cancel(&self) {
        let flow = lock(&self.state).login.take();
        if let Some(mut f) = flow {
            if let Some(tx) = f.cancel.take() {
                let _ = tx.send(());
            }
            let _ = std::fs::remove_dir_all(&f.dir);
        }
    }

    /// Removes pending folders a crash left behind (no sign-in is running when this is called).
    fn clear_pending(&self) {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return;
        };
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().starts_with("pending-") {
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
            // Cancelled: the page already dropped the flow; only the folder is left to remove.
            None => {
                let _ = child.start_kill();
                let _ = std::fs::remove_dir_all(&dir);
                return;
            }
            Some(Ok(Ok(status))) if status.success() => self.capture(&dir).await,
            Some(Ok(Ok(_))) | Some(Ok(Err(_))) => {
                Err("codex did not finish the sign-in; start it again".to_string())
            }
            Some(Err(_)) => {
                let _ = child.start_kill();
                Err("the sign-in timed out; start it again".to_string())
            }
        };
        drop(stdin);
        let _ = std::fs::remove_dir_all(&dir);
        let mut st = lock(&self.state);
        if let Some(flow) = st.login.as_mut().filter(|f| f.dir == dir) {
            flow.cancel = None;
            match outcome {
                Ok(()) => {
                    flow.state = "done";
                    flow.message = "signed in".into();
                }
                Err(e) => {
                    flow.state = "failed";
                    flow.message = e;
                }
            }
        }
    }

    /// Takes the login a sign-in left in `dir` as an account: a new one, or the account of the same
    /// ChatGPT account with its login replaced. Then its usage is read, so the page has it at once.
    pub(super) async fn capture(&self, dir: &Path) -> Result<(), String> {
        let _op = self.ops.lock().await;
        let auth = store::read_auth(&dir.join("auth.json"))
            .map_err(|_| "the sign-in left no login".to_string())?;
        let t = store::tokens_of(&auth).ok_or("the sign-in gave no tokens")?;
        let existing = self
            .load()
            .book
            .by_account_id(&t.account_id)
            .map(|a| a.number);
        let n = match existing {
            Some(n) => {
                self.replace_login(n, &auth, t.id_token.as_deref())?;
                n
            }
            None => {
                let mut st = self.load();
                self.adopt_new(&mut st, &auth)?
            }
        };
        let active = self.load().book.active == Some(n);
        if active {
            store::write_private(&store::home_auth(&self.home), &pretty(&auth))?;
            self.bump();
        }
        let _ = self.usage_of(n).await;
        Ok(())
    }

    /// Puts a new login into account `n` (the same ChatGPT account), its identity from the id token,
    /// and clears its refused state.
    fn replace_login(&self, n: u32, auth: &Value, id: Option<&str>) -> Result<(), String> {
        store::write_private(&store::auth_path(&self.root, n), &pretty(auth))?;
        let mut st = self.load();
        st.revoked.remove(&n);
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
