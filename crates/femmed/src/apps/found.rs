//! What discovery finds about an app: the part of it that can be looked up.
//!
//! Every source (`dokploy.rs`, `docker.rs`, …) answers with these. An app's manifest names the
//! one that is its own by `kind`, `host` and `name`. No value of an environment variable is
//! ever kept here, only its name.

use chrono::{DateTime, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};

/// One thing a source found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Found {
    /// The source: `dokploy`, `docker`, `systemd`, `aws-ec2`, `bedrock`.
    pub kind: String,
    /// The host of `hosts.toml` it is on.
    pub host: String,
    /// Its name there: what a manifest's `source.name` is.
    pub name: String,
    /// What people call it (Dokploy's own name for the app).
    pub label: String,
    /// The Dokploy project it is in.
    pub project: String,
    /// `up`, `stopped`, `deploying`, `error` or `unknown`.
    pub status: String,
    /// When it was made, RFC 3339, or empty.
    pub created: String,
    /// When it was last deployed, RFC 3339, or empty.
    pub last_deploy: String,
    /// How that deployment ended (`done`, `error`, `running`).
    pub deploy_state: String,
    pub domains: Vec<String>,
    pub repo: String,
    pub branch: String,
    /// The names of its environment variables. Never a value.
    pub env_names: Vec<String>,
    pub image: String,
    pub ports: Vec<String>,
    /// Bytes its containers received since they started.
    pub rx_bytes: Option<u64>,
    pub mem_bytes: Option<u64>,
    /// Dokploy's id for it, for the API.
    pub dokploy_id: String,
    /// A Dokploy compose, not an application.
    pub compose: bool,
    /// The services of a compose that have a container.
    pub services: Vec<String>,
    /// The source's own id for it (an EC2 instance id).
    pub machine_id: String,
    /// When it last ran, RFC 3339, or empty: a machine's stop, a unit's last start.
    pub last_active: String,
}

/// A time a source gave, or nothing for one it did not give or that is not a time.
pub(crate) fn time(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    let zoned = DateTime::parse_from_rfc3339(s).or_else(|_| {
        // Docker's `2026-12-13 08:24:51 +0000 UTC`.
        DateTime::parse_from_str(s.trim_end_matches(" UTC"), "%Y-%m-%d %H:%M:%S %z")
    });
    if let Ok(t) = zoned {
        return Some(t.with_timezone(&Utc));
    }
    // systemd's `Fri 2026-12-04 14:10:19 UTC`: the weekday aside, a time in UTC.
    let bare = s.strip_suffix(" UTC")?;
    let bare = bare
        .split_once(' ')
        .filter(|(day, _)| day.chars().all(|c| c.is_ascii_alphabetic()))
        .map_or(bare, |(_, rest)| rest);
    NaiveDateTime::parse_from_str(bare, "%Y-%m-%d %H:%M:%S")
        .ok()
        .map(|t| t.and_utc())
}

/// How long ago, in whole days.
fn days_ago(then: &str, now: DateTime<Utc>) -> Option<i64> {
    time(then).map(|t| (now - t).num_days())
}

/// The window "in use" looks back over.
pub(crate) const WINDOW_DAYS: i64 = 30;
/// Below this many bytes received, a running container has only been asked whether it is alive.
const RX_FLOOR: u64 = 1_000_000;

impl Found {
    /// Why the app counts as in use in the last 30 days, or nothing when nothing says so:
    /// it was made, deployed or ran in that time, or it is up and has received traffic.
    pub(crate) fn evidence(&self, now: DateTime<Utc>) -> Option<String> {
        let within = |d: &i64| (0..=WINDOW_DAYS).contains(d);
        let ago = |d: i64| match d {
            0 => "today".to_owned(),
            1 => "1 day ago".to_owned(),
            n => format!("{n} days ago"),
        };
        if let Some(d) = days_ago(&self.last_deploy, now).filter(within) {
            return Some(format!("deployed {}", ago(d)));
        }
        if let Some(d) = days_ago(&self.created, now).filter(within) {
            return Some(format!("created {}", ago(d)));
        }
        if let Some(d) = days_ago(&self.last_active, now).filter(within) {
            return Some(format!("ran {}", ago(d)));
        }
        match (self.status.as_str(), self.rx_bytes) {
            ("up", Some(rx)) if rx >= RX_FLOOR => {
                Some(format!("up, {} received since start", bytes(rx)))
            }
            // A source that cannot count traffic (a unit, a machine): running is what it has.
            ("up", None) => Some("up".to_owned()),
            _ => None,
        }
    }
}

/// A byte count for a person: `998 MB`.
pub(crate) fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let (mut v, mut unit) = (n as f64, 0);
    while v >= 1000.0 && unit < UNITS.len() - 1 {
        v /= 1000.0;
        unit += 1;
    }
    if v >= 100.0 || unit == 0 {
        format!("{v:.0} {}", UNITS[unit])
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
}

/// The names in an environment text (`KEY=value` lines; comments, blanks and `export` aside).
pub(crate) fn env_names(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, _)| k.trim().trim_start_matches("export ").trim().to_owned())
        .filter(|k| !k.is_empty() && !k.contains(char::is_whitespace))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        time(s).unwrap()
    }

    #[test]
    fn an_app_is_in_use_when_it_was_deployed_made_or_has_traffic() {
        let now = at("2026-12-17T09:00:00Z");
        let f = |status: &str, created: &str, deploy: &str, rx: Option<u64>| Found {
            status: status.to_owned(),
            created: created.to_owned(),
            last_deploy: deploy.to_owned(),
            rx_bytes: rx,
            ..Found::default()
        };
        let old = "2026-01-26T10:00:00.000Z";
        assert_eq!(
            f("up", old, "2026-12-16T15:42:32.883Z", None).evidence(now),
            Some("deployed today".to_owned())
        );
        assert_eq!(
            f("stopped", "2026-11-23T10:00:00Z", old, None).evidence(now),
            Some("created 23 days ago".to_owned())
        );
        assert_eq!(
            f("up", old, old, Some(3_480_000_000)).evidence(now),
            Some("up, 3.5 GB received since start".to_owned())
        );
        // Up but only health checks reached it; stopped and old; a deployment "in the future".
        assert_eq!(f("up", old, old, Some(126)).evidence(now), None);
        assert_eq!(f("stopped", old, old, Some(9_000_000)).evidence(now), None);
        assert_eq!(
            f("stopped", old, "2027-01-01T00:00:00Z", None).evidence(now),
            None
        );
        assert_eq!(f("up", "", "", None).evidence(now), Some("up".to_owned()));
        // A stopped machine or a timer's unit that last ran in the window; one that ran long ago.
        let ran = |when: &str| Found {
            last_active: when.to_owned(),
            ..f("stopped", old, old, None)
        };
        assert_eq!(
            ran("2026-12-01T19:20:11+00:00").evidence(now),
            Some("ran 15 days ago".to_owned())
        );
        assert_eq!(
            ran("Thu 2026-12-17 08:52:48 UTC").evidence(now),
            Some("ran today".to_owned())
        );
        assert_eq!(ran(old).evidence(now), None);
    }

    #[test]
    fn times_sizes_and_env_names_are_read() {
        assert_eq!(
            time("2026-12-13 08:24:51 +0000 UTC"),
            Some(at("2026-12-13T08:24:51Z"))
        );
        assert_eq!(
            time("Fri 2026-12-04 14:10:19 UTC"),
            Some(at("2026-12-04T14:10:19Z"))
        );
        assert_eq!(
            time("2026-12-04 14:10:19 UTC"),
            Some(at("2026-12-04T14:10:19Z"))
        );
        assert_eq!(time("Fri 2026-12-04 14:10:19 CET"), None);
        assert_eq!(time("never"), None);
        assert_eq!(bytes(126), "126 B");
        assert_eq!(bytes(998_000_000), "998 MB");
        assert_eq!(bytes(1_640_000), "1.6 MB");
        let env = "# db\nDATABASE_URL=postgres://u:p@h/db\n\nexport PORT = 3000\nlinkedin_client_id=x=y\nnot a var\n=empty";
        assert_eq!(
            env_names(env),
            vec!["DATABASE_URL", "PORT", "linkedin_client_id"]
        );
    }
}
