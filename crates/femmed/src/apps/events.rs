//! What happened to the apps: a log of the changes between one look and the next.
//!
//! `<state>/apps/events.jsonl`, one event a line, numbered (`rev`) so a reader can ask for
//! what came after the last one it saw. The file is cut back to its newest lines when it
//! grows past `KEEP`.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::found::Found;

/// How many events are kept; the file is cut back when it holds a tenth more.
const KEEP: usize = 5000;

/// One thing that happened to one app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Event {
    pub rev: u64,
    /// When it was seen, RFC 3339.
    pub ts: String,
    /// The app's id.
    pub app: String,
    /// `created`, `removed`, `up`, `down`, `stopped`, `error`, `deploying`, `deployed`,
    /// `deploy_failed`, `env_changed`, `domain_changed`.
    pub kind: String,
    pub detail: String,
}

fn file(state: &Path) -> PathBuf {
    state.join("apps/events.jsonl")
}

/// What is in `b` and not in `a`, as `+x`, and the other way round as `-x`.
fn changed(a: &[String], b: &[String]) -> String {
    let added = b.iter().filter(|x| !a.contains(x)).map(|x| format!("+{x}"));
    let gone = a.iter().filter(|x| !b.contains(x)).map(|x| format!("-{x}"));
    added.chain(gone).collect::<Vec<_>>().join(" ")
}

/// What changed between two looks, as (app, kind, detail). `before` and `after` are the apps
/// by id. A machine named in `unread` could not be looked at this time, so nothing is said
/// about its apps. The first look ever (`before` empty) says nothing: everything would be new.
pub(crate) fn diff(
    before: &BTreeMap<String, Found>,
    after: &BTreeMap<String, Found>,
    unread: &[String],
) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    if before.is_empty() {
        return out;
    }
    for (id, old) in before {
        if unread.contains(&old.host) {
            continue;
        }
        let Some(new) = after.get(id) else {
            out.push((
                id.to_owned(),
                "removed".to_owned(),
                format!("{} on {}", old.kind, old.host),
            ));
            continue;
        };
        if new.last_deploy != old.last_deploy || new.deploy_state != old.deploy_state {
            let kind = match new.deploy_state.as_str() {
                "done" => "deployed",
                "error" => "deploy_failed",
                "running" => "deploying",
                _ => "",
            };
            if !kind.is_empty() {
                out.push((id.to_owned(), kind.to_owned(), new.last_deploy.clone()));
            }
        }
        if new.status != old.status {
            let kind = match new.status.as_str() {
                "up" | "down" | "stopped" | "error" | "deploying" => new.status.as_str(),
                _ => "",
            };
            // A deployment says `deploying` by itself already.
            let said = out.last().is_some_and(|(a, k, _)| a == id && k == kind);
            if !kind.is_empty() && !said {
                out.push((
                    id.to_owned(),
                    kind.to_owned(),
                    format!("was {}", old.status),
                ));
            }
        }
        if new.env_names != old.env_names {
            out.push((
                id.to_owned(),
                "env_changed".to_owned(),
                changed(&old.env_names, &new.env_names),
            ));
        }
        if new.domains != old.domains {
            out.push((
                id.to_owned(),
                "domain_changed".to_owned(),
                changed(&old.domains, &new.domains),
            ));
        }
    }
    for (id, new) in after {
        if !before.contains_key(id) && !unread.contains(&new.host) {
            out.push((
                id.to_owned(),
                "created".to_owned(),
                format!("{} on {}", new.kind, new.host),
            ));
        }
    }
    out
}

/// When the log was last written: what a held request watches.
pub(crate) fn stamp(state: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(file(state))
        .and_then(|m| m.modified())
        .ok()
}

/// Every event kept, oldest first.
fn all(state: &Path) -> Vec<Event> {
    std::fs::read_to_string(file(state))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// The events after `since` (0: all that are kept), oldest first, `last` at most (the newest).
pub(crate) fn read(state: &Path, since: u64, last: usize) -> Vec<Event> {
    let mut events: Vec<Event> = all(state).into_iter().filter(|e| e.rev > since).collect();
    let skip = events.len().saturating_sub(last);
    events.drain(..skip);
    events
}

/// Writes down what happened, at `ts`, and answers the events as numbered.
pub(crate) fn append(
    state: &Path,
    ts: &str,
    happened: Vec<(String, String, String)>,
) -> std::io::Result<Vec<Event>> {
    if happened.is_empty() {
        return Ok(Vec::new());
    }
    let kept = all(state);
    let mut rev = kept.last().map_or(0, |e| e.rev);
    let new: Vec<Event> = happened
        .into_iter()
        .map(|(app, kind, detail)| {
            rev += 1;
            Event {
                rev,
                ts: ts.to_owned(),
                app,
                kind,
                detail,
            }
        })
        .collect();
    let line = |e: &Event| serde_json::to_string(e).unwrap_or_default() + "\n";
    let path = file(state);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if kept.len() + new.len() > KEEP + KEEP / 10 {
        let every: Vec<&Event> = kept.iter().chain(&new).collect();
        let text: String = every[every.len() - KEEP..]
            .iter()
            .map(|e| line(e))
            .collect();
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)?;
    } else {
        let text: String = new.iter().map(line).collect();
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?
            .write_all(text.as_bytes())?;
    }
    Ok(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(status: &str, deploy: &str, state: &str) -> Found {
        Found {
            kind: "dokploy".to_owned(),
            host: "prod".to_owned(),
            status: status.to_owned(),
            last_deploy: deploy.to_owned(),
            deploy_state: state.to_owned(),
            ..Found::default()
        }
    }

    fn apps(list: &[(&str, Found)]) -> BTreeMap<String, Found> {
        list.iter()
            .map(|(id, f)| ((*id).to_owned(), f.clone()))
            .collect()
    }

    #[test]
    fn two_looks_say_what_was_deployed_went_down_came_or_left() {
        let mut env = app("up", "d1", "done");
        env.env_names = vec!["A".to_owned(), "B".to_owned()];
        let mut env2 = env.clone();
        env2.env_names = vec!["B".to_owned(), "C".to_owned()];
        env2.domains = vec!["shop.example".to_owned()];
        let before = apps(&[
            ("web", app("up", "d1", "done")),
            ("bot", app("up", "d1", "done")),
            ("old", app("stopped", "d1", "done")),
            ("job", app("up", "d1", "done")),
            ("env", env),
        ]);
        let after = apps(&[
            ("web", app("up", "d2", "done")),
            ("bot", app("down", "d1", "done")),
            ("job", app("deploying", "d2", "running")),
            ("env", env2),
            ("new", app("up", "d1", "done")),
        ]);
        let got = diff(&before, &after, &[]);
        let said: Vec<(&str, &str, &str)> = got
            .iter()
            .map(|(a, k, d)| (a.as_str(), k.as_str(), d.as_str()))
            .collect();
        assert_eq!(
            said,
            vec![
                ("bot", "down", "was up"),
                ("env", "env_changed", "+C -A"),
                ("env", "domain_changed", "+shop.example"),
                ("job", "deploying", "d2"),
                ("old", "removed", "dokploy on prod"),
                ("web", "deployed", "d2"),
                ("new", "created", "dokploy on prod"),
            ]
        );
        // The first look says nothing, and neither does a machine that could not be read.
        assert!(diff(&BTreeMap::new(), &after, &[]).is_empty());
        assert!(diff(&before, &BTreeMap::new(), &["prod".to_owned()]).is_empty());
    }

    #[test]
    fn events_are_numbered_kept_and_read_from_a_number_on() {
        let state = std::env::temp_dir().join(format!("femme-apps-events-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        let one = |app: &str| (app.to_owned(), "up".to_owned(), String::new());
        assert!(append(&state, "t0", Vec::new()).unwrap().is_empty());
        assert!(!file(&state).exists());
        let first = append(&state, "t1", vec![one("a"), one("b")]).unwrap();
        assert_eq!((first[0].rev, first[1].rev), (1, 2));
        let third = append(&state, "t2", vec![one("c")]).unwrap();
        assert_eq!(third[0].rev, 3);
        let apps = |since, last| -> Vec<String> {
            read(&state, since, last)
                .into_iter()
                .map(|e| e.app)
                .collect()
        };
        assert_eq!(apps(0, 10), vec!["a", "b", "c"]);
        assert_eq!(apps(1, 10), vec!["b", "c"]);
        assert_eq!(apps(0, 2), vec!["b", "c"]);
        // Past the cap the oldest go, and the numbers go on.
        let many: Vec<_> = (0..KEEP + KEEP / 10).map(|_| one("x")).collect();
        append(&state, "t3", many).unwrap();
        let kept = read(&state, 0, usize::MAX);
        assert_eq!(kept.len(), KEEP);
        assert_eq!(kept.last().unwrap().rev, 3 + (KEEP + KEEP / 10) as u64);
        let _ = std::fs::remove_dir_all(&state);
    }
}
