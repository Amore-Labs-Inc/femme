//! A manager is woken all day by its workers' reports and by background results, and each such turn
//! ends with a `finished`: most of a busy day's pushes. The phone hears one of them an hour for each
//! manager. Kept in a small file, so that a restart of the daemon does not start the hour again.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use femme_proto::Sid;

pub(crate) const FILE: &str = "manager-finished.json";
const HOUR_MS: i64 = 3_600_000;

/// When each manager's last such `finished` was let through, in ms.
pub(crate) struct Hour {
    path: PathBuf,
    last: Mutex<HashMap<Sid, i64>>,
}

impl Hour {
    /// What `path` remembers; a file that is missing or cannot be read remembers nothing.
    pub(crate) fn load(path: PathBuf) -> Hour {
        let last = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Hour {
            path,
            last: Mutex::new(last),
        }
    }

    /// Whether manager `sid` may say `finished` at `now`: none was let through in the hour before.
    pub(crate) fn take(&self, sid: Sid, now: i64) -> bool {
        let mut last = self.last.lock().unwrap();
        // a clock set back does not silence a manager
        last.retain(|_, at| (0..HOUR_MS).contains(&(now - *at)));
        if last.contains_key(&sid) {
            return false;
        }
        last.insert(sid, now);
        let tmp = self.path.with_extension("tmp");
        let saved = serde_json::to_vec(&*last)
            .map_err(std::io::Error::from)
            .and_then(|b| std::fs::write(&tmp, b))
            .and_then(|()| std::fs::rename(&tmp, &self.path));
        if let Err(e) = saved {
            tracing::warn!(%e, "the managers' hour is not saved");
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_an_hour_for_each_manager_and_a_restart_does_not_forget_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let (a, b) = (femme_proto::Id(1), femme_proto::Id(2));
        let hour = Hour::load(path.clone());
        assert!(hour.take(a, 1_000));
        assert!(!hour.take(a, 1_000 + HOUR_MS - 1));
        assert!(hour.take(b, 2_000), "another manager has its own");

        let hour = Hour::load(path.clone());
        assert!(!hour.take(a, 3_000), "remembered over a restart");
        // the silent ones do not make the hour longer
        assert!(hour.take(a, 1_000 + HOUR_MS));
        assert!(hour.take(a, 500), "the clock was set back");

        std::fs::write(&path, "not json").unwrap();
        assert!(Hour::load(path).take(a, 3_000));
    }
}
