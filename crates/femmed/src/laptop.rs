//! The user's laptop, seen from the box: `femmed spawn --local` starts chats in the laptop's own
//! daemon (`femmed local`, which the desktop app runs there), and `chats`, `read`, `send`, `stop`,
//! `close` and `wait` reach them.
//!
//! The way there is the link `pc` uses: `ssh pc`, which dials the socket the laptop keeps on the
//! box. Nothing listens anywhere for this, and it can do no more than `pc` does. Over it runs the
//! laptop's `femmed proxy`, so the box is a client of that daemon like the desktop is, with the
//! same requests: what a chat is asked travels in their frames, on stdin, and never in an argument.
//!
//! Only chats that were started from this machine are seen ([`Server::ours`]): the ones the user
//! opened on the laptop are not this machine's to read or write.
//!
//! A laptop that cannot be reached is an error. Nothing here ever falls back to this machine: who
//! asks for the laptop may have a reason why the work must not run anywhere else.
//!
//! [`Server::ours`]: crate::mcp::Server

use std::collections::HashMap;
use std::process::Stdio;
use std::time::Duration;

use femme_client::RequestError;
use femme_proto::Sid;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::mcp::{follow, Server};

/// The laptop's name in `~/.ssh/config`: the one `pc` uses.
const HOST: &str = "pc";
/// How long the laptop may take to say whether it can start a chat.
const LOOK: Duration = Duration::from_secs(10);
/// How long its daemon may take to give its list of chats once it answers.
const LIST: Duration = Duration::from_secs(15);

/// Sets `$s` to the socket of the laptop's daemon and `$f` to its `femmed`. `ssh` runs a shell that
/// has read no profile, so neither is on its `PATH`.
const FIND: &str =
    "s=${FEMME_LAPTOP_SOCK:-${XDG_STATE_HOME:-$HOME/.local/state}/femme-local/femmed.sock}; \
    f=$HOME/.local/bin/femmed; [ -x \"$f\" ] || f=$(command -v femmed)";

/// `ssh pc`, with a connection of its own: a shared one left from before the laptop slept hangs.
fn ssh(script: &str) -> Command {
    let mut cmd = Command::new("ssh");
    cmd.args(["-T", "-q"]);
    for o in [
        "BatchMode=yes",
        "ConnectTimeout=5",
        "ControlMaster=no",
        "ControlPath=none",
        "ServerAliveInterval=5",
        "ServerAliveCountMax=3",
    ] {
        cmd.args(["-o", o]);
    }
    let set = other_sock().map_or(String::new(), |s| format!("FEMME_LAPTOP_SOCK={s}; "));
    // the login shell there may be any: only `sh` reads the script, which has no single quote
    cmd.args(["--", HOST, &format!("sh -c '{set}{FIND}; {script}'")]);
    cmd
}

/// The socket of another daemon there than the app's: how this is tried without touching the user's
/// chats.
fn other_sock() -> Option<String> {
    let sock = std::env::var("FEMME_LAPTOP_SOCK").ok();
    sock.filter(|s| !s.is_empty())
}

/// Whether `s` means itself in a shell, quoted or not.
fn plain_path(s: &str) -> bool {
    let ok = |c: char| c.is_ascii_alphanumeric() || "/._-".contains(c);
    s.starts_with('/') && s.chars().all(ok)
}

/// Whether this machine has a laptop: `~/.ssh/config` says where [`HOST`] is.
pub(crate) async fn linked() -> bool {
    let asked = Command::new("ssh")
        .args(["-G", HOST])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await;
    asked.is_ok_and(|o| knows_host(&String::from_utf8_lossy(&o.stdout)))
}

/// Whether what `ssh -G` says of [`HOST`] is more than its defaults.
fn knows_host(config: &str) -> bool {
    config.lines().any(|l| match l.split_once(' ') {
        Some(("proxycommand" | "proxyjump", how)) => how != "none",
        Some(("hostname", name)) => name != HOST,
        _ => false,
    })
}

/// What the laptop says when asked whether a chat can start in a folder there.
#[derive(Debug, PartialEq, Eq)]
enum Said {
    /// It can, in this folder (`~` written out).
    Ready(String),
    /// The folder is not there.
    NoFolder(String),
    /// No `femmed` is installed there.
    NoFemmed,
    /// Its daemon does not run.
    Off,
    /// Nothing that can be understood.
    Nothing,
}

fn said(out: &str) -> Said {
    let mut lines = out.lines();
    let word = lines.next().unwrap_or("");
    let mut dir = || lines.next().unwrap_or("").to_owned();
    match word {
        "ready" => Said::Ready(dir()),
        "nofolder" => Said::NoFolder(dir()),
        "nofemmed" => Said::NoFemmed,
        "off" => Said::Off,
        _ => Said::Nothing,
    }
}

/// Asks the laptop whether its daemon runs and whether `dir` is a folder there; the folder, as a
/// chat is started in it. Every reason why not is one plain sentence.
pub(crate) async fn ready(dir: &str) -> anyhow::Result<String> {
    anyhow::ensure!(
        linked().await,
        "no laptop is linked to this machine (~/.ssh/config has no `Host {HOST}`)"
    );
    // never the app's daemon instead of the one that was named
    anyhow::ensure!(
        other_sock().is_none_or(|s| plain_path(&s)),
        "FEMME_LAPTOP_SOCK is not a plain absolute path"
    );
    let ask = "IFS= read -r d; [ -n \"$f\" ] || { echo nofemmed; exit; }; \
        FEMME_SOCK=$s \"$f\" proxy </dev/null >/dev/null 2>&1 || { echo off; exit; }; \
        case $d in \"~\") d=$HOME;; \"~/\"*) d=$HOME/${d#??};; esac; \
        if [ -d \"$d\" ]; then echo ready; else echo nofolder; fi; printf \"%s\\n\" \"$d\"";
    let mut child = ssh(ask)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| anyhow::anyhow!("cannot run ssh: {e}"))?;
    if let Some(mut to) = child.stdin.take() {
        // an ssh that ended already is said below
        let _ = to.write_all(format!("{dir}\n").as_bytes()).await;
    }
    let answer = match tokio::time::timeout(LOOK, child.wait_with_output()).await {
        Ok(Ok(o)) if o.status.success() => said(&String::from_utf8_lossy(&o.stdout)),
        _ => Said::Nothing,
    };
    match answer {
        Said::Ready(dir) => Ok(dir),
        Said::NoFolder(dir) => {
            anyhow::bail!("{dir} is not a folder on the laptop: say one with --cwd")
        }
        Said::NoFemmed => anyhow::bail!("femmed is not installed on the laptop"),
        Said::Off => anyhow::bail!(
            "FEMME is not open on the laptop: its app runs the chats there, and has to be started"
        ),
        Said::Nothing => {
            anyhow::bail!("the laptop does not answer: it is asleep or away, or its link is down")
        }
    }
}

/// A client of the laptop's daemon that sees the chats started from this machine: those whose line
/// of parents leads to one of `here`. Call [`ready`] first: this one waits for a laptop that is away.
pub(crate) async fn connect(name: &str, here: HashMap<Sid, String>) -> anyhow::Result<Server> {
    let mut srv = tokio::time::timeout(
        LIST,
        follow(name, ssh("exec env FEMME_SOCK=$s \"$f\" proxy")),
    )
    .await
    .map_err(|_| anyhow::anyhow!("the laptop does not answer: its link went down"))??;
    srv.ours = Some(here);
    Ok(srv)
}

/// [`ready`] and [`connect`], for a chat that runs there already.
pub(crate) async fn reach(name: &str, here: HashMap<Sid, String>) -> anyhow::Result<Server> {
    ready("/").await?;
    connect(name, here).await
}

/// `e` as the one who asked reads it. A request is sent again on every new connection under its own
/// number, which the laptop's daemon runs once; only when the link stays away is it not known what
/// came of it.
pub(crate) fn unknown(e: anyhow::Error) -> anyhow::Error {
    match e.downcast_ref::<RequestError>() {
        Some(RequestError::Timeout) => anyhow::anyhow!(
            "the link to the laptop went down before it answered: it is not known whether this \
             arrived. Look with `femmed chats` and `femmed read` once it is back, before you do it again"
        ),
        _ => e,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_laptop_is_one_the_ssh_config_says_where_to_find() {
        assert!(knows_host(
            "user me\nhostname pc\nproxycommand nc -U /x/pc.ssh\n"
        ));
        assert!(knows_host("user me\nhostname 192.0.2.7\n"));
        assert!(!knows_host("user me\nhostname pc\nport 22\n"));
        assert!(!knows_host("hostname pc\nproxycommand none\n"));
        assert!(!knows_host(""));
    }

    #[test]
    fn what_the_laptop_says_is_understood_or_nothing() {
        assert_eq!(said("ready\n/w/a b\n"), Said::Ready("/w/a b".into()));
        assert_eq!(said("nofolder\n/w/x\n"), Said::NoFolder("/w/x".into()));
        assert_eq!(said("nofemmed\n"), Said::NoFemmed);
        assert_eq!(said("off\n"), Said::Off);
        assert_eq!(said(""), Said::Nothing);
        assert_eq!(said("Welcome to the laptop\nready\n/w\n"), Said::Nothing);
    }

    #[test]
    fn the_script_cannot_be_broken_out_of() {
        assert!(!FIND.contains('\''));
        assert!(plain_path("/tmp/a-b_c/femmed.sock"));
        for bad in [
            "/tmp/a b",
            "/tmp/a'b",
            "/tmp/$(x)",
            "/tmp/a;b",
            "tmp/a",
            "~/a",
            "",
        ] {
            assert!(!plain_path(bad), "{bad}");
        }
    }

    #[test]
    fn only_a_lost_link_leaves_it_open_what_happened() {
        let lost = unknown(RequestError::Timeout.into()).to_string();
        assert!(lost.contains("not known"), "{lost}");
        let no = unknown(anyhow::anyhow!("no chat \"x\"")).to_string();
        assert_eq!(no, "no chat \"x\"");
    }
}
