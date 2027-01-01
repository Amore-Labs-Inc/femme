//! Guests: people the owner lets talk to agents on the box through the femme MCP server, each in
//! chats of their own.
//!
//! A guest is a name (`onur`) whose SSH key the owner locks to `femmed mcp --guest onur` in
//! `~/.ssh/authorized_keys`:
//!
//! ```text
//! command="/home/<you>/.local/bin/femmed mcp --guest onur",restrict ssh-ed25519 AAAA… onur
//! ```
//!
//! Their MCP server then shows, messages and closes only the chats in their folder,
//! `~/guests/<name>`, and starts new ones there; it cannot resume a conversation of the owner's.
//! This limits what the MCP tools reach. The agent in a guest's chat still runs as the owner's
//! user, with the owner's files and keys: a guest is someone trusted with that.
//!
//! A guest's chat compacts itself once it has been quiet for [`QUIET`] after new work, so the
//! next message starts from a short context ([`compactor`], run by the daemon).

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use femme_proto::rpc::{PromptHow, Req};
use femme_proto::state::{Session, SessionStatus};
use femme_proto::Sid;

use crate::config::Config;

/// How long a guest's chat waits, idle after new work, before it compacts.
pub(crate) const QUIET: Duration = Duration::from_secs(15 * 60);
/// What stands between a guest's name and how the message came.
const MATE: &str = ", a teammate, ";
/// A conversation smaller than this is not worth compacting.
const SMALL: u64 = 20_000;
/// How often the compactor looks.
const TICK: Duration = Duration::from_secs(30);
/// How long a sent `/compact` may take to show before the chat counts as quiet again.
const COMPACT_GRACE: Duration = Duration::from_secs(10 * 60);

/// The guest `name`, if it is one: lowercase letters, digits and `-`, 1 to 32 of them.
pub(crate) fn name(name: &str) -> Option<&str> {
    let ok = (1..=32).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    ok.then_some(name)
}

/// What a guest, or a teammate who writes through one, says in a chat: their name stands over it.
pub(crate) fn said(who: &str, via: &str, text: &str) -> String {
    format!("[{who}{MATE}{via}]\n{text}")
}

/// Whether `text` is such a message, and not the owner's.
pub(crate) fn is_theirs(text: &str) -> bool {
    let first = text.lines().next().unwrap_or_default();
    first.starts_with('[') && first.ends_with(']') && first.contains(MATE)
}

/// Where every guest's chats are, and the folder of guest `name`.
fn root(home: &Path) -> PathBuf {
    home.join("guests")
}

pub(crate) fn dir(home: &Path, name: &str) -> PathBuf {
    root(home).join(name)
}

/// Whether a chat in `cwd` is in `dir` (a path compare by component: `onurx` is not `onur`).
pub(crate) fn owns(dir: &Path, cwd: &str) -> bool {
    let cwd = Path::new(cwd);
    cwd.is_absolute()
        && !cwd.components().any(|c| c == Component::ParentDir)
        && cwd.starts_with(dir)
}

/// The folder a guest's new chat runs in: `want` when it is inside their folder, else the folder
/// itself. Made when missing.
pub(crate) fn folder(dir: &Path, want: Option<&str>) -> std::io::Result<PathBuf> {
    let at = match want {
        Some(w) if owns(dir, w) => PathBuf::from(w),
        Some(w) if !Path::new(w).is_absolute() && owns(dir, &dir.join(w).to_string_lossy()) => {
            dir.join(w)
        }
        _ => dir.to_path_buf(),
    };
    std::fs::create_dir_all(&at)?;
    Ok(at)
}

/// What the compactor knows of one chat.
#[derive(Debug)]
struct Watch {
    /// The conversation's size and compactions when last seen: a change is work done.
    seen: (u64, u32),
    /// Work was done since the last compaction.
    dirty: bool,
    /// Idle since then, with nothing changing.
    quiet_since: Option<Instant>,
    /// A `/compact` was sent then; the next change is its own, not new work.
    sent: Option<Instant>,
}

/// What to do about one chat now: `true` to send it `/compact`.
fn step(w: &mut Watch, s: &Session, now: Instant) -> bool {
    let size = s
        .context
        .as_ref()
        .map_or((0, 0), |c| (c.used, c.compactions));
    if size != w.seen {
        w.seen = size;
        w.quiet_since = None;
        if w.sent.take().is_none() {
            w.dirty = true;
        }
    }
    if w.sent
        .is_some_and(|at| now.duration_since(at) > COMPACT_GRACE)
    {
        w.sent = None;
    }
    if s.status != SessionStatus::Idle || !w.dirty || w.sent.is_some() || size.0 < SMALL {
        w.quiet_since = None;
        return false;
    }
    let since = *w.quiet_since.get_or_insert(now);
    if now.duration_since(since) < QUIET {
        return false;
    }
    w.dirty = false;
    w.quiet_since = None;
    w.sent = Some(now);
    true
}

/// Compacts guests' chats that have been quiet for [`QUIET`] after new work. Runs for as long as
/// the daemon does, as a client of it; a chat it first sees counts as having new work.
pub(crate) async fn compactor(cfg: Config) {
    let guests = root(&cfg.home);
    let mut watched: HashMap<Sid, Watch> = HashMap::new();
    // the client reconnects by itself once it has started
    let srv = loop {
        tokio::time::sleep(TICK).await;
        if let Ok(srv) = crate::mcp::connect("femmed guests").await {
            break srv;
        }
    };
    loop {
        tokio::time::sleep(TICK).await;
        if !guests.is_dir() {
            continue;
        }
        let open = srv.open().await;
        watched.retain(|sid, _| open.iter().any(|s| s.id == *sid));
        let now = Instant::now();
        for s in open.iter().filter(|s| owns(&guests, &s.cwd)) {
            let w = watched.entry(s.id).or_insert(Watch {
                seen: (0, 0),
                dirty: true,
                quiet_since: None,
                sent: None,
            });
            if step(w, s, now) {
                let req = Req::Prompt {
                    sid: s.id,
                    text: "/compact".to_owned(),
                    attachments: Vec::new(),
                    how: PromptHow::Queue,
                };
                match srv.client.request_timeout(req, TICK).await {
                    Ok(_) => tracing::info!(sid = %s.id, "guest chat quiet: compacting"),
                    Err(e) => tracing::warn!(sid = %s.id, "guest chat compact failed: {e}"),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guest_owns_only_what_is_under_their_own_folder() {
        let d = Path::new("/home/u/guests/onur");
        assert!(owns(d, "/home/u/guests/onur") && owns(d, "/home/u/guests/onur/site"));
        for not in [
            "/home/u/guests/onurx",
            "/home/u/guests/dora",
            "/home/u/guests/onur/../dora",
            "guests/onur",
            "/home/u",
        ] {
            assert!(!owns(d, not), "{not}");
        }
        assert_eq!(name("onur"), Some("onur"));
        assert!(name("Onur").is_none() && name("../x").is_none() && name("").is_none());
    }

    #[test]
    fn a_new_chat_stays_in_the_guests_folder_whatever_it_asks_for() {
        let tmp = std::env::temp_dir().join(format!("femme-guest-{}", std::process::id()));
        let d = tmp.join("guests/onur");
        assert_eq!(folder(&d, None).unwrap(), d);
        assert_eq!(folder(&d, Some("/etc")).unwrap(), d);
        assert_eq!(folder(&d, Some("../dora")).unwrap(), d);
        assert_eq!(folder(&d, Some("site")).unwrap(), d.join("site"));
        let inside = d.join("x").to_string_lossy().into_owned();
        assert_eq!(folder(&d, Some(&inside)).unwrap(), d.join("x"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_chat_compacts_once_after_a_quiet_spell_and_not_again_until_new_work() {
        let json = |used: u64, compactions: u32, status: &str| -> Session {
            serde_json::from_value(serde_json::json!({
                "id": "01HZZZZZZZZZZZZZZZZZZZZZZZ", "handle": "h", "rev": 1, "name": null,
                "owner": "board", "agent": "Claude", "mode": "Headless", "cwd": "/g/onur",
                "label": null, "agent_sid": null, "model": null, "status": status,
                "attention": "None", "created": 0, "closed": null, "permission": null,
                "context": {"used": used, "window": 200000, "compactions": compactions},
                "effort": null, "goal": null, "bg_tasks": [], "parent": null
            }))
            .unwrap()
        };
        let t0 = Instant::now();
        let at = |m: u64| t0 + Duration::from_secs(m * 60);
        let mut w = Watch {
            seen: (0, 0),
            dirty: true,
            quiet_since: None,
            sent: None,
        };
        let big = json(90_000, 0, "Idle");
        assert!(!step(&mut w, &big, at(0)));
        assert!(!step(&mut w, &big, at(14)));
        assert!(step(&mut w, &big, at(15)), "quiet for 15 minutes");
        assert!(!step(&mut w, &big, at(40)), "once");
        // the compaction itself changes the numbers: not new work
        let after = json(12_000, 1, "Idle");
        assert!(!step(&mut w, &after, at(41)) && !step(&mut w, &after, at(90)));
        // a new message: work, then quiet again
        let work = json(30_000, 1, "Working");
        assert!(!step(&mut w, &work, at(91)));
        let done = json(30_000, 1, "Idle");
        assert!(!step(&mut w, &done, at(92)) && !step(&mut w, &done, at(106)));
        assert!(step(&mut w, &done, at(107)));
        // a small conversation is left alone
        let mut small = Watch {
            seen: (0, 0),
            dirty: true,
            quiet_since: None,
            sent: None,
        };
        let tiny = json(5_000, 0, "Idle");
        assert!(!step(&mut small, &tiny, at(0)) && !step(&mut small, &tiny, at(60)));
    }
}
