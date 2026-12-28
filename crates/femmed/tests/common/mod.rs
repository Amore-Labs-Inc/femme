//! What the session suites share: a box (a temp dir with a home, a `PATH` of fake tools and a
//! state dir), a daemon started in it around a real `femme-holder`, and the waits.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use femme_proto::state::{Agent, Mode};
use femme_proto::Sid;
use femmed::config::Config;
use femmed::core::{Core, CreateSession, PaneRef, SessionInfo};
use femmed::daemon::Daemon;

pub fn holder_bin() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let femmed = PathBuf::from(env!("CARGO_BIN_EXE_femmed"));
        let dir = femmed.parent().unwrap();
        let bin = dir.join("femme-holder");
        // Always built (a no-op when fresh): the suites spawn this binary, and a stale one once
        // ran a whole audit against an older wire format.
        {
            let st = std::process::Command::new(env!("CARGO"))
                .args([
                    "build",
                    "-q",
                    "-p",
                    "femme-holder",
                    "--bin",
                    "femme-holder",
                    "--target-dir",
                ])
                .arg(dir.parent().unwrap())
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .status()
                .expect("cargo");
            assert!(st.success(), "building femme-holder");
        }
        assert!(bin.is_file(), "{} missing", bin.display());
        bin
    })
    .clone()
}

/// A `claude` for the suites: headless (`-p`) it speaks the stream-json protocol, otherwise it is
/// a TUI that reports through the hooks. The prompts it understands are listed in the script.
pub const FAKE_CLAUDE: &str = include_str!("../../../femme-agents/fixtures/claude/fake-claude.py");

/// An `agy` that speaks the ACP server (`agy acp`) a headless Antigravity chat needs: it echoes
/// prompts, and a few words make it run a tool, wait to be cancelled, ask a question, and so on
/// (the list is in the script's header).
pub const FAKE_AGY: &str = include_str!("../../../femme-agents/fixtures/agy/fake-agy.py");

/// A `pi` that speaks the little of its RPC mode a resumed chat needs: it answers `get_state`
/// with the session it was started on (`--session-id`), and nothing else.
pub const FAKE_PI: &str = r#"#!/usr/bin/python3 -I
import json, sys
args = sys.argv[1:]
sid = args[args.index("--session-id") + 1] if "--session-id" in args else "new-session"
for line in sys.stdin:
    cmd = json.loads(line)
    if cmd.get("type") == "get_state":
        data = {"sessionId": sid, "model": {"provider": "opengateway", "id": "deepseek/v4"}}
        print(json.dumps({"id": cmd["id"], "type": "response", "command": "get_state",
                          "success": True, "data": data}), flush=True)
"#;

/// A `gh` that clones by `git init` and lists the PR in `<box>/pr-url`, when there is one.
pub const FAKE_GH: &str = r#"#!/bin/bash
case "$1 $2" in
  "repo clone") git init -q -b main "$4" && git -C "$4" -c user.name=t -c user.email=t@x commit -q --allow-empty -m init ;;
  "pr list") f="${0%/*}/../pr-url"; [ -f "$f" ] && printf '%s\n' "$(<"$f")" ;;
esac
"#;

pub struct Box_ {
    // Unix socket paths are limited to 108 bytes: /tmp, not the (long) session scratch dir.
    pub dir: tempfile::TempDir,
}

/// `took` is within `limit`. The limits are promises for a machine that has room: over one while
/// others kept the processors busy says nothing of the app, so that is said and not judged. Ten
/// times the limit is no machine's doing (the worst seen on a busy one was 4.7 times): that fails,
/// busy or not.
pub fn in_time(what: &str, took: Duration, limit: Duration) {
    if took < limit {
        return;
    }
    let waited = cpu_wait();
    if waited > BUSY && took < limit * 10 {
        // past the capture of the test's output, so that it is seen in a run that passes
        let _ = std::io::Write::write_all(
            &mut std::io::stderr(),
            format!(
                "NOT JUDGED: {what} took {took:?}, the limit is {limit:?}, and something waited \
                 for a processor {waited} % of the last 10 s\n"
            )
            .as_bytes(),
        );
        return;
    }
    panic!(
        "{what} took {took:?}; the limit is {limit:?} (something waited for a processor {waited} % \
         of the last 10 s)"
    );
}

/// From this share of the last 10 s (%) in which something waited for a processor, a machine is
/// too busy for a limit in time.
const BUSY: f32 = 10.0;

/// That share, as the kernel counts it; 0 where it does not, so that a limit is judged there.
fn cpu_wait() -> f32 {
    let text = std::fs::read_to_string("/proc/pressure/cpu").unwrap_or_default();
    let avg = text
        .split("avg10=")
        .nth(1)
        .and_then(|r| r.split(' ').next());
    avg.and_then(|n| n.parse().ok()).unwrap_or(0.0)
}

/// Writes the executable `path` through another process: a fork of a test beside this one cannot
/// hold a descriptor this process never had, so it can be run at once ("Text file busy" otherwise).
pub fn write_tool(path: &Path, body: &str) {
    use std::io::Write as _;
    use std::process::{Command, Stdio};
    let mut sh = Command::new("/bin/sh")
        .args(["-c", "cat > \"$0\" && chmod 755 \"$0\""])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    // the pipe closes at the end of this statement: that is the end of the file
    sh.stdin.take().unwrap().write_all(body.as_bytes()).unwrap();
    assert!(
        sh.wait().unwrap().success(),
        "{} not written",
        path.display()
    );
}

impl Box_ {
    pub fn new() -> Box_ {
        let dir = tempfile::Builder::new()
            .prefix("femmed-s-")
            .tempdir_in("/tmp")
            .unwrap();
        let (home, bin) = (dir.path().join("home"), dir.path().join("bin"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let script = FAKE_CLAUDE.replace("__FEMMED__", env!("CARGO_BIN_EXE_femmed"));
        for (name, body) in [
            ("claude", script.as_str()),
            ("gh", FAKE_GH),
            ("pi", FAKE_PI),
            ("agy", FAKE_AGY),
        ] {
            write_tool(&bin.join(name), body);
        }
        for tool in ["git", "sleep"] {
            std::os::unix::fs::symlink(format!("/usr/bin/{tool}"), bin.join(tool)).unwrap();
        }
        Box_ { dir }
    }

    pub fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    pub fn config(&self, http_bind: String) -> Config {
        let mut cfg = Config::from_vars([("HOME".to_string(), self.home().display().to_string())]);
        cfg.state_dir = self.dir.path().join("state");
        cfg.runtime_dir = self.dir.path().join("rt");
        cfg.http_bind = http_bind;
        cfg.tool_path = Some(self.dir.path().join("bin").display().to_string());
        cfg.holder_direct = true;
        cfg.holder_bin = Some(holder_bin());
        cfg.femmed_bin = Some(PathBuf::from(env!("CARGO_BIN_EXE_femmed")));
        cfg
    }

    /// A daemon serving its hook route on `port` (a free one when `None`); the sender stops it.
    pub async fn start(
        &self,
        port: Option<u16>,
    ) -> (Arc<Daemon>, tokio::sync::oneshot::Sender<()>) {
        self.start_with(port, |_| {}).await
    }

    /// [`Box_::start`] with `tweak` applied to the box's config first.
    pub async fn start_with(
        &self,
        port: Option<u16>,
        tweak: impl FnOnce(&mut Config),
    ) -> (Arc<Daemon>, tokio::sync::oneshot::Sender<()>) {
        // The port of a daemon just stopped frees a moment after its stop signal.
        let listener = loop {
            match tokio::net::TcpListener::bind(("127.0.0.1", port.unwrap_or(0))).await {
                Ok(l) => break l,
                Err(e) if port.is_some() && e.kind() == std::io::ErrorKind::AddrInUse => {
                    tokio::time::sleep(Duration::from_millis(50)).await
                }
                Err(e) => panic!("bind: {e}"),
            }
        };
        let mut cfg = self.config(listener.local_addr().unwrap().to_string());
        tweak(&mut cfg);
        let daemon = Daemon::open(cfg).unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let core: Arc<dyn Core> = daemon.clone();
        tokio::spawn(femmed::serve_on(listener, core, async move {
            let _ = stopped.await;
        }));
        (daemon, stop)
    }

    pub fn socket(&self, sid: Sid) -> PathBuf {
        self.dir
            .path()
            .join("rt/femme/s")
            .join(format!("{sid}.sock"))
    }

    /// The arguments the fake `claude` last started with.
    pub fn claude_args(&self) -> Vec<String> {
        let cmd = std::fs::read(format!("/proc/{}/cmdline", self.claude_pid())).unwrap_or_default();
        cmd.split(|b| *b == 0)
            .map(|a| String::from_utf8_lossy(a).into_owned())
            .collect()
    }

    /// The pid the fake `claude` last wrote (each launch overwrites it).
    pub fn claude_pid(&self) -> String {
        std::fs::read_to_string(self.home().join("claude.pid"))
            .unwrap_or_default()
            .trim()
            .to_string()
    }
}

/// A test that fails mid-way leaves its holders up (they outlive daemons by design); they would
/// hold the test's stderr open and so hang the pipeline running it.
impl Drop for Box_ {
    fn drop(&mut self) {
        let _ = std::process::Command::new("pkill")
            .args([
                "-f",
                &format!(
                    "[f]emme-holder --sid .* --runtime-dir {}/rt",
                    self.dir.path().display()
                ),
            ])
            .status();
    }
}

/// The port a daemon of [`Box_::start`] listens on.
pub fn port_of(d: &Daemon) -> u16 {
    d.cfg.http_bind.rsplit(':').next().unwrap().parse().unwrap()
}

/// A Claude in a terminal: its TUI in pane 1.
pub fn claude(home: &Path) -> CreateSession {
    CreateSession {
        effort: None,
        parent: None,
        cwd: home.display().to_string(),
        agent: Agent::Claude,
        mode: Mode::Tui,
        label: Some("t".into()),
        name: None,
        owner: "board".into(),
        model: None,
        resume: None,
        fork: false,
    }
}

/// A headless Claude: a driver in the daemon, no terminal.
pub fn headless(home: &Path) -> CreateSession {
    CreateSession {
        effort: None,
        parent: None,
        mode: Mode::Headless,
        ..claude(home)
    }
}

pub fn pane_of(s: &SessionInfo) -> PaneRef {
    PaneRef {
        machine: s.machine.clone(),
        handle: s.handle.clone(),
        no: 1,
    }
}

pub async fn wait_for(
    d: &Daemon,
    sid: Sid,
    what: &str,
    ok: impl Fn(Option<&SessionInfo>) -> bool,
) -> Option<SessionInfo> {
    let t0 = Instant::now();
    loop {
        let s = d
            .terminals()
            .await
            .unwrap()
            .into_iter()
            .find(|s| s.sid == sid);
        if ok(s.as_ref()) {
            return s;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "timeout waiting for {what}; last: {s:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub async fn wait_screen(d: &Daemon, pane: &PaneRef, needle: &str) -> String {
    let t0 = Instant::now();
    loop {
        let s = d.screen(pane, false).await.unwrap().text;
        if s.contains(needle) {
            return s;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "timeout waiting for {needle:?} on screen:\n{s}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
