//! Running a command where an app runs, and reading its logs, with every known secret taken
//! out of what comes back.
//!
//! `femmed apps exec <id> -- <command>` runs inside the app's production container (as root
//! unless told otherwise), `femmed apps admin <id> -- <args>` runs the admin CLI its manifest
//! names, `femmed apps logs <id>` prints its logs. Output streams as it comes, through the
//! scrubber (`scrub.rs`): a value that is in the vault or among the apps' secrets prints as
//! `[its name]`. That stops a secret from landing in a transcript by accident, not an agent
//! that sets out to get one (docs/apps.md).

use std::path::Path;
use std::process::{Command, ExitCode, Stdio};

use super::host::{self, Host};
use super::manifest::Manifest;
use super::scrub::{pump, Scrubber};

/// What to do where an app runs.
pub(crate) enum What {
    /// A command: one word is a shell line, several are a program and its arguments.
    Exec {
        cmd: Vec<String>,
        user: Option<String>,
    },
    /// The manifest's admin CLI with these arguments.
    Admin { args: Vec<String> },
    /// Its logs: the last `tail` lines, since a time (`1h`, `2026-12-17`), following or not.
    Logs {
        tail: u32,
        since: Option<String>,
        follow: bool,
    },
}

/// A word as the shell takes it literally.
fn quoted(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// Whether a name can go in a script as it is.
fn plain(name: &str) -> bool {
    let ok = |c: char| c.is_ascii_alphanumeric() || "._-@:".contains(c);
    !name.is_empty() && name.chars().all(ok) && !name.starts_with('-')
}

/// The command as one shell line: a single word is one already.
fn line(cmd: &[String]) -> String {
    match cmd {
        [one] => one.clone(),
        many => many.iter().map(|w| quoted(w)).collect::<Vec<_>>().join(" "),
    }
}

/// Shell that sets `$c` to the app's running container: its Swarm service's, else its compose
/// project's (the service asked for, when one is), else the container of that name.
fn container(name: &str, service: &str) -> String {
    let of_service = match service {
        "" => String::new(),
        s => format!(" --filter label=com.docker.compose.service={s}"),
    };
    format!(
        "c=$(docker ps -q --filter label=com.docker.swarm.service.name={name} | head -n 1); \
         [ -n \"$c\" ] || c=$(docker ps -q --filter label=com.docker.compose.project={name}{of_service} | head -n 1); \
         [ -n \"$c\" ] || c=$(docker ps -q --filter name='^{name}$' | head -n 1); \
         [ -n \"$c\" ] || {{ echo 'no running container for {name}' >&2; exit 125; }}; "
    )
}

/// The script that does `what` for the app, to run on its host. `system`: the app is a systemd
/// unit of the system, not of the user.
pub(crate) fn script(
    m: &Manifest,
    system: bool,
    service: &str,
    what: &What,
) -> Result<String, String> {
    let name = &m.source.name;
    let service = if service.is_empty() {
        &m.admin.service
    } else {
        service
    };
    if !plain(name) || !(service.is_empty() || plain(service)) {
        return Err(format!("{name:?} / {service:?}: not a plain name"));
    }
    let in_container = matches!(m.source.kind.as_str(), "dokploy" | "docker");
    let unit = m.source.kind == "systemd";
    let scope = if system { "" } else { " --user" };
    match what {
        What::Logs {
            tail,
            since,
            follow,
        } => {
            if since.as_ref().is_some_and(|s| !plain(s)) {
                return Err("--since takes a time like 1h, 30m or 2026-12-17".to_owned());
            }
            let follow = if *follow { " -f" } else { "" };
            if in_container {
                let since = since
                    .as_ref()
                    .map_or(String::new(), |s| format!(" --since {s}"));
                Ok(format!(
                    "{}exec docker logs --tail {tail}{since}{follow} \"$c\" 2>&1",
                    container(name, service)
                ))
            } else if unit {
                // journalctl reads `1h` as `-1h`.
                let since = since.as_ref().map_or(String::new(), |s| {
                    let relative = s.chars().last().is_some_and(|c| c.is_ascii_alphabetic());
                    format!(" --since {}{s}", if relative { "-" } else { "" })
                });
                let sudo = if system { "sudo -n " } else { "" };
                Ok(format!(
                    "exec {sudo}journalctl{scope} -u {name} -n {tail}{since}{follow} --no-pager -o cat 2>&1"
                ))
            } else {
                Err(format!(
                    "a {} app has no logs FEMME can read",
                    m.source.kind
                ))
            }
        }
        What::Exec { cmd, user } => {
            if cmd.is_empty() {
                return Err("no command".to_owned());
            }
            if user.as_ref().is_some_and(|u| !plain(u)) {
                return Err("--user takes a user name or id".to_owned());
            }
            if in_container {
                let user = user.as_deref().unwrap_or("0");
                Ok(format!(
                    "{}exec docker exec -i -u {user} \"$c\" sh -c {}",
                    container(name, service),
                    quoted(&line(cmd))
                ))
            } else if unit {
                // A service has no container: the command runs on its host, in its folder.
                Ok(format!(
                    "d=$(systemctl{scope} show -p WorkingDirectory --value {name}); \
                     cd \"${{d:-$HOME}}\" 2>/dev/null; exec sh -c {}",
                    quoted(&line(cmd))
                ))
            } else {
                Err(format!("FEMME has no way into a {} app", m.source.kind))
            }
        }
        What::Admin { args } => {
            if !m.has_admin_cli() {
                return Err(format!(
                    "{} has no admin CLI (`femmed apps edit {} admin.cli=<command>` names one; \
                     `femmed apps exec` still gets you inside)",
                    m.id, m.id
                ));
            }
            let mut words = vec![m.admin.cli.clone()];
            words.extend(args.iter().map(|a| quoted(a)));
            let cli = words.join(" ");
            if m.admin.place == "local" {
                return Ok(format!("exec sh -c {}", quoted(&cli)));
            }
            script(
                m,
                system,
                service,
                &What::Exec {
                    cmd: vec![cli],
                    user: None,
                },
            )
        }
    }
}

/// Runs `script` on the host with this process's stdin and `envs` added to its environment
/// (on this machine only: nothing carries them over ssh), and prints what it writes with the
/// secrets taken out. Answers its exit status.
pub(crate) fn run(
    host: &Host,
    script: &str,
    envs: &[(String, String)],
    secrets: &[(String, String)],
) -> ExitCode {
    let (program, args) = host::argv(host, script);
    let mut child = match Command::new(program)
        .args(args)
        .envs(envs.iter().map(|(k, v)| (k, v)))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(e) => {
            eprintln!("femmed apps: cannot start it: {e}");
            return ExitCode::FAILURE;
        }
    };
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let scrubber = Scrubber::new(secrets);
    let errors = scrubber.clone();
    // stderr on its own thread, so neither pipe fills while the other is read.
    let side = std::thread::spawn(move || {
        if let Some(err) = err {
            let _ = pump(err, std::io::stderr(), errors);
        }
    });
    if let Some(out) = out {
        let _ = pump(out, std::io::stdout(), scrubber);
    }
    let _ = side.join();
    match child.wait() {
        Ok(status) => ExitCode::from(status.code().unwrap_or(1).clamp(0, 255) as u8),
        Err(_) => ExitCode::FAILURE,
    }
}

/// Every secret FEMME knows, for the scrubber: the vault's keys and the apps' secret variables.
pub(crate) fn known_secrets(state: &Path) -> Result<Vec<(String, String)>, String> {
    let why = |e: std::io::Error| format!("the secrets cannot be opened, so nothing is run: {e}");
    let mut all = crate::keys::all_values(state).map_err(why)?;
    all.extend(super::secrets::all_values(state).map_err(why)?);
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(kind: &str, name: &str) -> (Manifest, bool) {
        let mut m = Manifest {
            id: "shop".to_owned(),
            ..Manifest::default()
        };
        m.source.kind = kind.to_owned();
        m.source.name = name.to_owned();
        (m, false)
    }

    #[test]
    fn a_command_goes_into_the_container_quoted_and_as_root() {
        let (m, f) = app("dokploy", "shop-abc");
        let exec = |cmd: &[&str], user: Option<&str>| {
            let what = What::Exec {
                cmd: cmd.iter().map(|s| (*s).to_owned()).collect(),
                user: user.map(str::to_owned),
            };
            script(&m, f, "", &what)
        };
        let one = exec(&["ls -la /app | head"], None).unwrap();
        assert!(one.contains("label=com.docker.swarm.service.name=shop-abc"));
        assert!(
            one.ends_with("exec docker exec -i -u 0 \"$c\" sh -c 'ls -la /app | head'"),
            "{one}"
        );
        // Several words are a program and its arguments, each kept whole: the shell gives back
        // exactly the words that went in.
        let many = exec(&["printf", "%s|", "it's", "a b"], Some("node")).unwrap();
        let inner = many.split_once("-u node \"$c\" ").unwrap().1;
        let printed = Command::new("sh").args(["-c", inner]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&printed.stdout), "it's|a b|");
        assert!(exec(&[], None).is_err() && exec(&["id"], Some("x; rm")).is_err());
        let compose = script(
            &m,
            f,
            "web",
            &What::Exec {
                cmd: vec!["id".to_owned()],
                user: None,
            },
        )
        .unwrap();
        assert!(compose.contains("--filter label=com.docker.compose.service=web"));
        let (bad, f) = app("docker", "x; rm -rf /");
        assert!(script(
            &bad,
            f,
            "",
            &What::Exec {
                cmd: vec!["id".to_owned()],
                user: None
            }
        )
        .is_err());
        let (machine, f) = app("aws-ec2", "bench");
        assert!(script(
            &machine,
            f,
            "",
            &What::Exec {
                cmd: vec!["id".to_owned()],
                user: None
            }
        )
        .is_err());
    }

    #[test]
    fn logs_come_from_docker_or_the_journal_and_an_app_without_an_admin_cli_says_so() {
        let (m, f) = app("docker", "wilo-flume");
        let logs = |m: &Manifest, f: bool, since: Option<&str>| {
            script(
                m,
                f,
                "",
                &What::Logs {
                    tail: 50,
                    since: since.map(str::to_owned),
                    follow: true,
                },
            )
        };
        assert!(logs(&m, f, Some("1h"))
            .unwrap()
            .ends_with("exec docker logs --tail 50 --since 1h -f \"$c\" 2>&1"));
        assert!(logs(&m, f, Some("1h; id")).is_err());
        let (unit, f) = app("systemd", "imagegen");
        assert_eq!(
            logs(&unit, f, Some("30m")).unwrap(),
            "exec journalctl --user -u imagegen -n 50 --since -30m -f --no-pager -o cat 2>&1"
        );
        let admin = |m: &Manifest| {
            script(
                m,
                f,
                "",
                &What::Admin {
                    args: vec!["account".to_owned(), "list all".to_owned()],
                },
            )
        };
        let why = admin(&m).unwrap_err();
        assert!(why.contains("shop has no admin CLI"), "{why}");
        let mut with = m.clone();
        with.admin.cli = "stalwart-cli -u http://127.0.0.1:8080".to_owned();
        let inside = admin(&with).unwrap();
        assert!(
            inside.contains("docker exec -i -u 0")
                && inside.contains("stalwart-cli -u http://127.0.0.1:8080")
        );
        with.admin.place = "local".to_owned();
        assert!(admin(&with)
            .unwrap()
            .starts_with("exec sh -c 'stalwart-cli"));
    }

    #[test]
    fn what_a_command_prints_comes_back_without_the_secrets() {
        let secrets = vec![("shop/TOKEN".to_owned(), "s3cr3t-value".to_owned())];
        // The exit status is the command's own; the scrubbed text is the scrubber's test.
        let envs = vec![("SHOP_TOKEN".to_owned(), "s3cr3t-value".to_owned())];
        let script = "test \"$SHOP_TOKEN\" = s3cr3t-value && exit 7";
        let code = run(&Host::default(), script, &envs, &secrets);
        assert_eq!(format!("{code:?}"), format!("{:?}", ExitCode::from(7)));
    }
}
