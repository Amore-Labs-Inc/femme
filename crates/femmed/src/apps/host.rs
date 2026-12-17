//! The machines apps run on (`hosts.toml`), and running a command on one.
//!
//! ```toml
//! [host.darkosxl]
//! ssh = "darkosxl"                    # empty: this machine
//! dokploy = "http://127.0.0.1:3000"   # its Dokploy panel, as that machine reaches it
//! dokploy_key = "DOKPLOY_API_KEY"     # the vault key the panel answers to
//!
//! [host.agentbox]
//! units = ["cpu-gateway", "imagegen"] # systemd user units that are apps
//! system_units = ["caddy"]            # systemd system units that are apps
//! caddy = false                       # leave its Caddy sites out
//!
//! [aws]
//! regions = ["eu-central-1", "eu-north-1"] # EC2 machines, asked with this machine's `aws`
//! ```
//!
//! Every remote thing goes through one door, `ssh <host> <script>` with what the script reads
//! on stdin, so a secret is never an argument. `FEMME_APPS_SSH` names another program to run in
//! place of `ssh` (a test's fake).

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use tokio::io::AsyncWriteExt;

/// How long one command on a host may take.
const WAIT: Duration = Duration::from_secs(45);

/// One machine.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub(crate) struct Host {
    /// Its ssh alias; empty for this machine.
    pub ssh: String,
    /// Its Dokploy panel's address, from that machine; empty when it has none.
    pub dokploy: String,
    /// The name of the vault key the panel answers to.
    pub dokploy_key: String,
    /// `false` leaves its Docker containers out.
    pub docker: Option<bool>,
    /// Its Traefik's access log (JSON lines), read and emptied on every look for the requests
    /// each site got; empty when it has none.
    pub traefik_log: String,
    /// Its Caddy's access log, the same.
    pub caddy_log: String,
    /// `false` leaves its systemd services out.
    pub services: Option<bool>,
    /// The systemd user units on it that are apps.
    pub units: Vec<String>,
    /// The systemd system units on it that are apps.
    pub system_units: Vec<String>,
    /// `false` leaves its Caddy sites out; otherwise they are read when there are any.
    pub caddy: Option<bool>,
}

/// `hosts.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub(crate) struct Hosts {
    pub host: BTreeMap<String, Host>,
    pub aws: Aws,
}

/// The `[aws]` table: where to look for EC2 machines.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub(crate) struct Aws {
    /// The regions asked (`eu-north-1`); none, and AWS is not asked.
    pub regions: Vec<String>,
}

impl Hosts {
    /// The hosts file in the manifests' folder: nothing when there is none (then nothing is
    /// looked for and no command runs anywhere), or why it cannot be read.
    pub(crate) fn load(dir: &Path) -> Result<Option<Hosts>, String> {
        match std::fs::read_to_string(dir.join("hosts.toml")) {
            Ok(text) => toml::from_str(&text)
                .map(Some)
                .map_err(|e| format!("hosts.toml: {}", e.to_string().lines().next().unwrap_or(""))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("hosts.toml: {e}")),
        }
    }
}

/// The program and the arguments that run `script` on the host: `sh -c` here, `ssh` elsewhere.
pub(crate) fn argv(host: &Host, script: &str) -> (String, Vec<String>) {
    if host.ssh.is_empty() {
        return ("sh".to_owned(), vec!["-c".to_owned(), script.to_owned()]);
    }
    let ssh = std::env::var("FEMME_APPS_SSH").unwrap_or_else(|_| "ssh".to_owned());
    // One connection per host is kept for ten minutes, so a second command costs no handshake.
    let run = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".to_owned());
    let mut args: Vec<String> = [
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "ControlMaster=auto",
        "-o",
        "ControlPersist=600",
    ]
    .map(str::to_owned)
    .to_vec();
    args.extend(["-o".to_owned(), format!("ControlPath={run}/femme-apps-%C")]);
    args.extend([host.ssh.clone(), "--".to_owned(), script.to_owned()]);
    (ssh, args)
}

/// The command that runs `script` on the host.
fn command(host: &Host, script: &str) -> tokio::process::Command {
    let (program, args) = argv(host, script);
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args);
    cmd
}

/// Runs `script` on the host with `stdin`, and answers what it printed, or why it failed (its
/// exit status and the end of what it wrote to stderr).
pub(crate) async fn run(host: &Host, script: &str, stdin: &[u8]) -> Result<String, String> {
    let mut child = command(host, script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("cannot start it: {e}"))?;
    if let Some(mut pipe) = child.stdin.take() {
        // A script that reads nothing closes the pipe early: that is not a failure.
        let _ = pipe.write_all(stdin).await;
    }
    let out = tokio::time::timeout(WAIT, child.wait_with_output())
        .await
        .map_err(|_| format!("no answer in {} s", WAIT.as_secs()))?
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let last = err
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("");
    Err(format!("{}: {}", out.status, last.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hosts_file_is_read_and_a_missing_one_is_nothing() {
        let dir = std::env::temp_dir().join(format!("femme-apps-hosts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(Hosts::load(&dir), Ok(None));
        let text = "[host.darkosxl]\nssh = \"darkosxl\"\ndokploy = \"http://127.0.0.1:3000\"\n\
                    dokploy_key = \"DOKPLOY_API_KEY\"\n[host.agentbox]\nunits = [\"imagegen\"]\n\
                    system_units = [\"caddy\"]\ncaddy = false\n\
                    [aws]\nregions = [\"eu-central-1\", \"eu-north-1\"]\n";
        std::fs::write(dir.join("hosts.toml"), text).unwrap();
        let hosts = Hosts::load(&dir).unwrap().unwrap();
        assert_eq!(hosts.host["darkosxl"].dokploy_key, "DOKPLOY_API_KEY");
        assert_eq!(hosts.host["agentbox"].units, vec!["imagegen"]);
        assert!(hosts.host["agentbox"].ssh.is_empty());
        assert_eq!(hosts.host["agentbox"].system_units, vec!["caddy"]);
        assert_eq!(
            (hosts.host["agentbox"].caddy, hosts.host["darkosxl"].caddy),
            (Some(false), None)
        );
        assert_eq!(hosts.aws.regions, vec!["eu-central-1", "eu-north-1"]);
        std::fs::write(dir.join("hosts.toml"), "[host").unwrap();
        assert!(Hosts::load(&dir).unwrap_err().starts_with("hosts.toml: "));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_command_gets_its_stdin_and_a_failure_says_why() {
        let here = Host::default();
        assert_eq!(
            run(&here, "cat; echo done", b"in\n").await.unwrap(),
            "in\ndone\n"
        );
        let why = run(&here, "echo first >&2; echo no such thing >&2; exit 3", b"")
            .await
            .unwrap_err();
        assert!(
            why.ends_with(": no such thing") && why.contains('3'),
            "{why}"
        );
    }
}
