//! A Claude chat's MCP servers. The terminal signs in to one from its `/mcp` panel; `claude -p`
//! has no panel and cannot run a sign-in, so a connector whose sign-in lapsed stayed unusable in a
//! FEMME chat. Here: the list (the driver's `mcp_status`), the sign-in of a claude.ai connector
//! (`claude mcp login "<server>" --no-browser` prints the claude.ai page that authorizes it and
//! exits, checked on 2.1.337), the reconnect after it (`mcp_reconnect`), and as the fallback a
//! restart of the chat's process, which always reads the connectors again.

use std::time::Duration;

use femme_proto::state::{Agent, McpServer, Mode};
use femme_proto::Sid;
use tokio::sync::oneshot;

use super::{gone, Cmd, Head};
use crate::core::CoreError;
use crate::daemon::Daemon;
use crate::session::find_on_path;

/// Where Claude's MCP servers go.
pub(super) type Listed = oneshot::Sender<Result<Vec<McpServer>, CoreError>>;

/// How long the list is waited for: a reconnect dials the server first.
const LIST_WAIT: Duration = Duration::from_secs(30);
/// How long `claude mcp login` may take to print its link before it is killed.
const LOGIN_WAIT: Duration = Duration::from_secs(30);
/// What a claude.ai connector's name starts with, as Claude lists it.
const CLAUDE_AI: &str = "claude.ai ";
/// Where the page that authorizes a connector is.
const LINK: &str = "https://claude.ai/";

/// How to sign in to a server: the page to open, or the command to run.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SignIn {
    Url(String),
    Command(String),
}

impl Head {
    /// Claude's MCP servers, after connecting to `reconnect` again when one is named.
    async fn mcp(&self, reconnect: Option<&str>) -> Result<Vec<McpServer>, CoreError> {
        let (reply, answer) = oneshot::channel();
        let reconnect = reconnect.map(str::to_owned);
        self.tx
            .send(Cmd::Mcp { reconnect, reply })
            .await
            .map_err(|_| gone())?;
        match tokio::time::timeout(LIST_WAIT, answer).await {
            Ok(r) => r.map_err(|_| gone())?,
            Err(_) => Err(CoreError::Busy),
        }
    }
}

/// A server name as it may go on a command line: what Claude lists, never an option.
fn name_ok(server: &str) -> bool {
    !server.is_empty()
        && server.len() <= 200
        && !server.starts_with('-')
        && !server.chars().any(char::is_control)
}

/// The command that signs in to a server FEMME cannot sign in to (it needs the redirect URL
/// pasted back), for the user's terminal.
// ponytail: no paste flow; add one if a server that is not a claude.ai connector lapses often
fn manual(server: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_.:/".contains(c);
    if server.chars().all(plain) {
        format!("claude mcp login {server}")
    } else {
        format!("claude mcp login '{}'", server.replace('\'', "'\\''"))
    }
}

/// Runs `claude mcp login "<server>" --no-browser` (no shell) and gives the claude.ai page it
/// printed. A run that prints none within `wait` is killed.
async fn login(
    claude: &str,
    server: &str,
    cwd: &str,
    env: &[(String, String)],
    wait: Duration,
) -> Result<String, CoreError> {
    let mut cmd = tokio::process::Command::new(claude);
    cmd.args(["mcp", "login", server, "--no-browser"])
        .current_dir(cwd)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    // dropped at the timeout, which kills the child
    let out = match tokio::time::timeout(wait, cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => return Err(CoreError::Internal(format!("claude mcp login: {e}"))),
        Err(_) => {
            return Err(CoreError::Internal(format!(
                "claude mcp login gave no link within {} s",
                wait.as_secs()
            )))
        }
    };
    let said = [out.stdout, out.stderr].concat();
    let said = String::from_utf8_lossy(&said);
    match said.split_whitespace().find(|w| w.starts_with(LINK)) {
        Some(url) => Ok(url.to_owned()),
        None => {
            let why = said.lines().map(str::trim).find(|l| !l.is_empty());
            Err(CoreError::Internal(format!(
                "claude mcp login gave no link: {}",
                why.unwrap_or("it printed nothing")
            )))
        }
    }
}

impl Daemon {
    /// The actor of a headless Claude session, for its MCP servers.
    fn mcp_head(&self, sid: Sid) -> Result<Head, CoreError> {
        let s = self.session(sid)?;
        if s.agent != Agent::Claude || s.mode != Mode::Headless {
            return Err(CoreError::Bad(
                "MCP servers are a headless Claude session's".into(),
            ));
        }
        self.sessions.head(sid).ok_or(CoreError::Busy)
    }

    /// `Req::McpStatus`, and with `reconnect` `Req::McpReconnect`: the session's MCP servers as
    /// its `claude` has them, after connecting to that one again.
    pub async fn mcp_servers(
        &self,
        sid: Sid,
        reconnect: Option<&str>,
    ) -> Result<Vec<McpServer>, CoreError> {
        if reconnect.is_some_and(|s| !name_ok(s)) {
            return Err(CoreError::Bad("not an MCP server's name".into()));
        }
        self.mcp_head(sid)?.mcp(reconnect).await
    }

    /// `Req::McpRestart`: the chat's process ends and starts again on the same conversation.
    pub async fn mcp_restart(&self, sid: Sid) -> Result<(), CoreError> {
        self.mcp_head(sid)?
            .call(|reply| Cmd::Restart { reply })
            .await
    }

    /// `Req::McpSignIn`: the claude.ai page that authorizes the connector `server`, from the same
    /// `claude`, user, `PATH` and environment (so the same config dir and account) the chat's own
    /// process was started with; a connector's authorization is per claude.ai account. For any
    /// other server the command to run.
    pub(crate) async fn mcp_sign_in(&self, sid: Sid, server: &str) -> Result<SignIn, CoreError> {
        let s = self.session(sid)?;
        if s.agent != Agent::Claude {
            return Err(CoreError::Bad("MCP servers are a Claude session's".into()));
        }
        if !name_ok(server) {
            return Err(CoreError::Bad("not an MCP server's name".into()));
        }
        if !server.starts_with(CLAUDE_AI) {
            return Ok(SignIn::Command(manual(server)));
        }
        let path = self.sessions.path(&self.cfg);
        let claude = find_on_path("claude", &path)
            .ok_or_else(|| CoreError::Internal("claude: not found on PATH".into()))?;
        let env = self.sessions.child_env(&self.cfg, &path);
        login(&claude, server, &s.cwd, &env, LOGIN_WAIT)
            .await
            .map(SignIn::Url)
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A `claude` that runs `script` (sh), and the folder it is in.
    fn fake(script: &str) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("claude");
        std::fs::write(&bin, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let bin = bin.to_string_lossy().into_owned();
        (dir, bin)
    }

    async fn run(bin: &str, dir: &tempfile::TempDir, wait: Duration) -> Result<String, CoreError> {
        let cwd = dir.path().to_string_lossy().into_owned();
        login(bin, "claude.ai Google Drive", &cwd, &[], wait).await
    }

    #[tokio::test]
    async fn the_link_claude_prints_is_the_answer() {
        // the arguments arrive whole: the server's name is one of them, spaces and all
        let (dir, bin) = fake(
            r#"[ "$1 $2" = "mcp login" ] && [ "$3" = "claude.ai Google Drive" ] && [ "$4" = "--no-browser" ] || exit 2
echo "Visit this URL to authorize:"
echo "https://claude.ai/api/organizations/x/mcp/start-auth/y?redirect=z""#,
        );
        assert_eq!(
            run(&bin, &dir, Duration::from_secs(10)).await,
            Ok("https://claude.ai/api/organizations/x/mcp/start-auth/y?redirect=z".to_owned())
        );
    }

    #[tokio::test]
    async fn a_login_that_hangs_is_killed_at_the_timeout_and_says_so() {
        let (dir, bin) = fake(r#"echo $$ > "$PWD/pid"; exec sleep 60"#);
        let r = run(&bin, &dir, Duration::from_millis(400)).await;
        assert_eq!(
            r,
            Err(CoreError::Internal(
                "claude mcp login gave no link within 0 s".into()
            ))
        );
        // killed: gone, or a zombie nobody has reaped yet
        let pid = std::fs::read_to_string(dir.path().join("pid")).unwrap();
        let stat = format!("/proc/{}/stat", pid.trim());
        let mut alive = true;
        for _ in 0..50 {
            let state = std::fs::read_to_string(&stat)
                .ok()
                .and_then(|s| s.rsplit_once(") ").map(|(_, r)| r[..1].to_owned()));
            alive = !matches!(state.as_deref(), None | Some("Z"));
            if !alive {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!alive, "the hung login still runs");
    }

    #[tokio::test]
    async fn a_login_without_a_link_says_what_claude_said() {
        let (dir, bin) = fake(r#"echo 'No MCP server named "claude.ai Google Drive"' >&2; exit 1"#);
        assert_eq!(
            run(&bin, &dir, Duration::from_secs(10)).await,
            Err(CoreError::Internal(
                "claude mcp login gave no link: No MCP server named \"claude.ai Google Drive\""
                    .into()
            ))
        );
    }

    #[test]
    fn a_server_that_is_no_claude_ai_connector_gets_the_command() {
        assert_eq!(manual("context7"), "claude mcp login context7");
        assert_eq!(
            manual("plugin:whiteboard:whiteboard"),
            "claude mcp login plugin:whiteboard:whiteboard"
        );
        assert_eq!(manual("my server"), "claude mcp login 'my server'");
        assert_eq!(manual("it's"), r"claude mcp login 'it'\''s'");
        assert!(name_ok("claude.ai Google Drive"));
        assert!(!name_ok("--help") && !name_ok("") && !name_ok("a\nb"));
    }
}
