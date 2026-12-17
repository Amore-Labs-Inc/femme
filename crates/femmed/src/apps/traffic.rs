//! How much each app received, day by day: what "in use in the last 30 days" rests on for an
//! app that was neither made nor deployed in that time.
//!
//! A container only says how many bytes it received since it started, so each look takes the
//! difference from the look before and adds it to the day's sum (a count that went down means
//! the container started again: the new count is all new). `<state>/apps/usage.json` keeps
//! `KEEP_DAYS` days.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::found::Found;

/// Days kept: the 30 that are asked about, and room to look back.
const KEEP_DAYS: usize = 45;

/// What is kept: the count each app last showed, and each day's bytes by app.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Usage {
    last: BTreeMap<String, u64>,
    days: BTreeMap<String, BTreeMap<String, u64>>,
    /// Each day's requests by the site (the host name) they were for.
    requests: BTreeMap<String, BTreeMap<String, u64>>,
}

/// The name an app's traffic is kept under: where it was found.
pub(crate) fn key(f: &Found) -> String {
    format!("{}/{}/{}", f.kind, f.host, f.name)
}

fn file(state: &Path) -> PathBuf {
    state.join("apps/usage.json")
}

impl Usage {
    /// What is kept, or nothing yet.
    pub(crate) fn load(state: &Path) -> Usage {
        std::fs::read_to_string(file(state))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Adds a look made on `day` (`2026-12-17`): each app's bytes since the look before.
    pub(crate) fn sample(&mut self, day: &str, found: &[Found]) {
        for f in found {
            let Some(now) = f.rx_bytes else { continue };
            let key = key(f);
            let fresh = match self.last.insert(key.clone(), now) {
                // The first look at an app: what it received before is not this day's.
                None => 0,
                Some(before) if now >= before => now - before,
                Some(_) => now,
            };
            if fresh > 0 {
                *self
                    .days
                    .entry(day.to_owned())
                    .or_default()
                    .entry(key)
                    .or_default() += fresh;
            }
        }
        while self.days.len() > KEEP_DAYS {
            self.days.pop_first();
        }
    }

    /// Adds the requests counted in a look made on `day`, by site.
    pub(crate) fn hits(&mut self, day: &str, counted: &BTreeMap<String, u64>) {
        if counted.is_empty() {
            return;
        }
        let sums = self.requests.entry(day.to_owned()).or_default();
        for (site, n) in counted {
            *sums.entry(site.clone()).or_default() += n;
        }
        while self.requests.len() > KEEP_DAYS {
            self.requests.pop_first();
        }
    }

    /// The requests the sites got on the days from `since` on.
    pub(crate) fn requested(&self, sites: &[String], since: &str) -> u64 {
        let days = self.requests.range(since.to_owned()..);
        days.map(|(_, by)| sites.iter().filter_map(|s| by.get(s)).sum::<u64>())
            .sum()
    }

    /// The bytes an app received on the days from `since` on (days compare as text).
    pub(crate) fn received(&self, key: &str, since: &str) -> u64 {
        self.days
            .range(since.to_owned()..)
            .filter_map(|(_, apps)| apps.get(key))
            .sum()
    }

    /// The last day the app received anything or one of its sites was asked for.
    pub(crate) fn last_day(&self, key: &str, sites: &[String]) -> Option<String> {
        let bytes = self
            .days
            .iter()
            .rev()
            .find(|(_, apps)| apps.contains_key(key));
        let asked = self
            .requests
            .iter()
            .rev()
            .find(|(_, by)| sites.iter().any(|s| by.contains_key(s)));
        let days = [bytes, asked];
        days.into_iter().flatten().map(|(day, _)| day.clone()).max()
    }

    /// Keeps it (through a temporary file).
    pub(crate) fn save(&self, state: &Path) -> std::io::Result<()> {
        let path = file(state);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec(self).unwrap_or_default())?;
        std::fs::rename(&tmp, &path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(rx: Option<u64>) -> Vec<Found> {
        vec![Found {
            kind: "docker".to_owned(),
            host: "box".to_owned(),
            name: "web".to_owned(),
            rx_bytes: rx,
            ..Found::default()
        }]
    }

    #[test]
    fn each_look_adds_what_came_since_the_one_before() {
        let mut u = Usage::default();
        let k = "docker/box/web";
        u.sample("2026-12-01", &at(Some(1_000)));
        assert_eq!(
            u.received(k, "2026-01-01"),
            0,
            "the first look only sets the count"
        );
        u.sample("2026-12-01", &at(Some(1_500)));
        u.sample("2026-12-02", &at(Some(4_000)));
        // It started again: 300 is all new. A look that could not count it changes nothing.
        u.sample("2026-12-03", &at(Some(300)));
        u.sample("2026-12-03", &at(None));
        assert_eq!(u.received(k, "2026-12-01"), 500 + 2_500 + 300);
        assert_eq!(u.received(k, "2026-12-02"), 2_800);
        assert_eq!(u.received(k, "2026-12-04"), 0);
        assert_eq!(u.received("docker/box/other", "2026-01-01"), 0);
        // Requests are kept by site, and an app's are those of its domains.
        let counted =
            |n| BTreeMap::from([("a.example".to_owned(), n), ("b.example".to_owned(), 1)]);
        u.hits("2026-12-01", &counted(40));
        u.hits("2026-12-01", &counted(2));
        u.hits("2026-12-05", &counted(5));
        u.hits("2026-12-06", &BTreeMap::new());
        let sites = ["a.example".to_owned(), "c.example".to_owned()];
        assert_eq!(u.requested(&sites, "2026-12-01"), 47);
        assert_eq!(u.requested(&sites, "2026-12-02"), 5);
        assert_eq!(u.requested(&[], "2026-01-01"), 0);
    }

    #[test]
    fn it_is_kept_and_only_for_so_many_days() {
        let state = std::env::temp_dir().join(format!("femme-apps-usage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        assert_eq!(Usage::load(&state), Usage::default());
        let mut u = Usage::default();
        for day in 0..60u64 {
            u.sample(&format!("2026-01-{day:02}"), &at(Some(day * 10)));
        }
        assert_eq!(u.days.len(), KEEP_DAYS);
        assert_eq!(u.days.keys().next().map(String::as_str), Some("2026-01-15"));
        u.save(&state).unwrap();
        assert_eq!(Usage::load(&state), u);
        let _ = std::fs::remove_dir_all(&state);
    }
}
