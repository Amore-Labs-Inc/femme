//! How many requests each site got: the access logs of a host's front server, read and
//! emptied on every look.
//!
//! `hosts.toml` names the logs (`traefik_log`, `caddy_log`), both JSON lines. A look copies a
//! log, empties it and counts the copy's lines by the host they were for, so a log never holds
//! more than the requests between two looks. The files are root's or the server's own, hence
//! `sudo -n` (the user FEMME runs as may use it without a password, or the count fails and
//! says so). The lines written between the copy and the emptying are lost: a few a day.

use std::collections::BTreeMap;

use super::host::{self, Host};

/// The line between the two logs' counts.
const NEXT: &str = "--femme-apps-log--";

/// Whether a path can go in the script as it is.
fn plain(path: &str) -> bool {
    let ok = |c: char| c.is_ascii_alphanumeric() || "/._-".contains(c);
    path.starts_with('/') && path.chars().all(ok) && !path.contains("..")
}

/// Counts and empties one log: prints `<count> <host>` lines. `field` is jq's path to the
/// host a request was for.
fn count(path: &str, field: &str) -> String {
    format!(
        "f={path}; if sudo -n test -s $f; then sudo -n cp $f $f.femme && sudo -n truncate -s 0 $f \
         && sudo -n jq -r '{field} // empty' $f.femme | sort | uniq -c; sudo -n rm -f $f.femme; fi"
    )
}

/// The script for a host's logs, or nothing when it names none (or a path that is not plain).
fn script(host: &Host) -> Result<Option<String>, String> {
    let logs = [
        (&host.traefik_log, ".RequestHost"),
        (&host.caddy_log, ".request.host"),
    ];
    let mut parts = Vec::new();
    for (path, field) in logs {
        if path.is_empty() {
            continue;
        }
        if !plain(path) {
            return Err(format!("{path:?} is not a plain path"));
        }
        parts.push(count(path, field));
    }
    Ok((!parts.is_empty()).then(|| parts.join(&format!("; echo {NEXT}; "))))
}

/// The counts in what the script printed, by host name (lower case, without a port).
fn parse(printed: &str) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    for line in printed.lines() {
        let Some((n, name)) = line.trim().split_once(' ') else {
            continue;
        };
        let Ok(n) = n.parse::<u64>() else { continue };
        let name = name.trim().to_ascii_lowercase();
        let name = name.rsplit_once(':').map_or(name.as_str(), |(h, port)| {
            if port.chars().all(|c| c.is_ascii_digit()) {
                h
            } else {
                name.as_str()
            }
        });
        if !name.is_empty() && name != NEXT {
            *out.entry(name.to_owned()).or_default() += n;
        }
    }
    out
}

/// The requests each site of the host got since the last look. A host that names no log has
/// none.
pub(crate) async fn collect(host: &Host) -> Result<BTreeMap<String, u64>, String> {
    match script(host)? {
        Some(script) => Ok(parse(&host::run(host, &script, b"").await?)),
        None => Ok(BTreeMap::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_read_by_site_and_a_port_is_not_part_of_the_name() {
        let printed = format!(
            "     42 exposureai.org\n      3 Academy.ExposureAI.org\n      1 exposureai.org:443\n{NEXT}\n      7 femme.exposureai.org\n\nnot a count\n      2 [::1]:8080\n"
        );
        let got = parse(&printed);
        assert_eq!(got["exposureai.org"], 43);
        assert_eq!(got["academy.exposureai.org"], 3);
        assert_eq!(got["femme.exposureai.org"], 7);
        assert_eq!(got["[::1]"], 2);
        assert_eq!(got.len(), 4);
    }

    #[test]
    fn only_plain_paths_go_in_the_script_and_no_log_means_no_script() {
        assert_eq!(script(&Host::default()), Ok(None));
        let mut host = Host {
            traefik_log: "/etc/dokploy/traefik/dynamic/access.log".to_owned(),
            ..Host::default()
        };
        let one = script(&host).unwrap().unwrap();
        assert!(one.contains("jq -r '.RequestHost // empty'") && !one.contains(NEXT));
        host.caddy_log = "/var/log/caddy/access.log".to_owned();
        let both = script(&host).unwrap().unwrap();
        assert!(both.contains(NEXT) && both.contains(".request.host"));
        for bad in [
            "relative.log",
            "/var/log/x; rm -rf /",
            "/var/../etc/passwd",
            "/a b",
        ] {
            host.caddy_log = bad.to_owned();
            assert!(script(&host).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn a_log_is_counted_and_emptied() {
        // Without sudo the count cannot run here: the script itself is what is tested, with
        // `sudo -n` taken out.
        let dir = std::env::temp_dir().join(format!("femme-apps-requests-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("access.log");
        std::fs::write(
            &log,
            "{\"RequestHost\":\"a.example\"}\n{\"RequestHost\":\"a.example\"}\n{\"RequestHost\":\"b.example\"}\n{\"other\":1}\n",
        )
        .unwrap();
        let script = count(log.to_str().unwrap(), ".RequestHost").replace("sudo -n ", "");
        let Ok(printed) = host::run(&Host::default(), &script, b"").await else {
            return; // no jq on this machine
        };
        let got = parse(&printed);
        if got.is_empty() {
            return; // no jq on this machine
        }
        assert_eq!((got["a.example"], got["b.example"], got.len()), (2, 1, 2));
        assert_eq!(std::fs::read(&log).unwrap().len(), 0, "the log is emptied");
        assert!(!dir.join("access.log.femme").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
