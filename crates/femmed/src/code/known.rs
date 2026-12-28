//! Which repositories are answered for: those a chat of FEMME works in, or worked in. Another one
//! under home is refused, however well its path is known.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use femme_proto::state::{Session, SessionStatus};
use femme_store::sessions;

use super::repos::{self, Tops};
use super::{blocking, no, Said};
use crate::daemon::Daemon;

/// The closed chats whose calls are read, the last closed first. A chat's folder counts always.
const CLOSED_MAX: usize = 100;
/// The repositories a chat was seen in since the daemon started. One stays: the tile that shows it
/// is not cut off when the chat goes on to another.
static MET: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

pub(super) fn met(top: &Path) {
    let mut met = MET.lock().unwrap();
    met.get_or_insert_default().insert(top.to_owned());
}

fn is_met(top: &Path) -> bool {
    let met = MET.lock().unwrap();
    met.as_ref().is_some_and(|m| m.contains(top))
}

/// Refuses the repository `top` when no chat ever worked there.
pub(super) async fn check(d: &Daemon, top: &Path) -> Said<()> {
    if is_met(top) {
        return Ok(());
    }
    let (d, at) = (up(d)?, top.to_owned());
    if !blocking(move || Ok(is_known(&d, &at))).await? {
        return no(403, "no chat of FEMME works in that repository");
    }
    met(top);
    Ok(())
}

fn up(d: &Daemon) -> Said<std::sync::Arc<Daemon>> {
    d.me.upgrade()
        .map_or_else(|| no(500, "the daemon is ending"), Ok)
}

/// A store that does not read knows none.
fn is_known(d: &Daemon, top: &Path) -> bool {
    let mut tops = Tops::new(&d.cfg.home, &d.org.root);
    let known = d.store.read(|c| {
        let mut chats = sessions::list_sessions(c, true)?;
        let mut here = |cwd: &str| tops.around(Path::new(cwd)).as_deref() == Some(top);
        if chats.iter().any(|s| here(&s.cwd)) {
            return Ok(true);
        }
        // the open ones first, then the last closed
        chats.sort_by_key(|s| std::cmp::Reverse(s.closed.unwrap_or(i64::MAX)));
        let open = chats.iter().filter(|s| s.closed.is_none()).count();
        for s in chats.iter().take(open + CLOSED_MAX) {
            let (named, _) = repos::named(c, &mut tops, s)?;
            if named.iter().any(|t| t == top) {
                return Ok(true);
            }
        }
        Ok(false)
    });
    known.unwrap_or(false)
}

/// Whether a chat may be writing now: in the middle of a turn, or its turn is over and agents or
/// shells of it go on in the background. A monitor only watches.
fn is_busy(s: &Session) -> bool {
    let turn = matches!(
        s.status,
        SessionStatus::Working | SessionStatus::Starting | SessionStatus::Blocked
    );
    turn || s
        .bg_tasks
        .iter()
        .any(|t| !t.task_type.starts_with("monitor"))
}

/// The names of the chats that are at work now and named `top` in their newest calls, however many
/// other repositories they name too.
pub(super) async fn at_work(d: &Daemon, top: &Path) -> Said<Vec<String>> {
    let (d, top) = (up(d)?, top.to_owned());
    blocking(move || {
        let mut tops = Tops::new(&d.cfg.home, &d.org.root);
        let busy = d.store.read(|c| {
            let mut busy = Vec::new();
            for s in sessions::list_sessions(c, false)? {
                if !is_busy(&s) {
                    continue;
                }
                let (named, _) = repos::named(c, &mut tops, &s)?;
                if named.contains(&top) {
                    busy.push(repos::name(&s).to_owned());
                }
            }
            Ok(busy)
        });
        // not knowing is no reason to write
        busy.or_else(repos::failed)
    })
    .await
}
