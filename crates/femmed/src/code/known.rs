//! Which repositories are answered for: those a chat of FEMME works in, or worked in. Another one
//! under home is refused, however well its path is known.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use femme_proto::state::{Session, SessionStatus};
use femme_store::sessions;

use super::repos::{self, Tops};
use super::{blocking, no, Said};
use crate::daemon::Daemon;

/// The closed chats whose calls are read, the last closed first. A chat's folder counts always.
const CLOSED_MAX: usize = 100;
/// The most letters of a background task's description that a refusal quotes.
const DESCRIBED: usize = 60;
/// The repositories a chat was seen in since the daemon started. One stays: the tile that shows it
/// is not cut off when the chat goes on to another.
static MET: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

/// The repositories that no chat was found in, and when: every chat was looked through for that.
static REFUSED: Mutex<Option<HashMap<PathBuf, Instant>>> = Mutex::new(None);
/// How long that is not done again. `repos` finds one that a chat goes to meanwhile.
const REFUSED_FOR: Duration = Duration::from_secs(30);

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
    const WHY: &str = "no chat of FEMME works in that repository";
    if is_met(top) {
        return Ok(());
    }
    {
        let mut refused = REFUSED.lock().unwrap();
        let refused = refused.get_or_insert_default();
        refused.retain(|_, at| at.elapsed() < REFUSED_FOR);
        if refused.contains_key(top) {
            return no(403, WHY);
        }
    }
    let (d, at) = (up(d)?, top.to_owned());
    if !blocking(move || Ok(is_known(&d, &at))).await? {
        let mut refused = REFUSED.lock().unwrap();
        let refused = refused.get_or_insert_default();
        refused.insert(top.to_owned(), Instant::now());
        return no(403, WHY);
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
    let chats = d.store.read(|c| sessions::list_sessions(c, true));
    let mut chats = chats.unwrap_or_default();
    let mut here = |cwd: &str| tops.around(Path::new(cwd)).as_deref() == Some(top);
    if chats.iter().any(|s| here(&s.cwd)) {
        return true;
    }
    // the open ones first, then the last closed
    chats.sort_by_key(|s| std::cmp::Reverse(s.closed.unwrap_or(i64::MAX)));
    let open = chats.iter().filter(|s| s.closed.is_none()).count();
    chats.iter().take(open + CLOSED_MAX).any(|s| {
        // the store is let go after each chat, before the disk is asked
        let calls = d.store.read(|c| repos::calls(c, s));
        calls.is_ok_and(|calls| repos::named(&mut tops, &calls).iter().any(|t| t == top))
    })
}

/// Why a chat may be writing now: it is in the middle of a turn, or its turn is over and agents or
/// shells of it go on in the background. A monitor only watches. `None` when it is not.
fn busy_with(s: &Session) -> Option<String> {
    if matches!(
        s.status,
        SessionStatus::Working | SessionStatus::Starting | SessionStatus::Blocked
    ) {
        return Some(" is at work in this repository: stop it or let its turn end first".into());
    }
    let task = s.bg_tasks.iter();
    let task = task
        .filter(|t| !t.task_type.starts_with("monitor"))
        .next()?;
    let kind = match task.task_type.as_str() {
        "local_bash" => "a shell",
        "local_agent" => "an agent",
        _ => "a task",
    };
    let mut what: String = task.description.trim().chars().take(DESCRIBED).collect();
    if what.len() < task.description.trim().len() {
        what.push('…');
    }
    // Its turn is over, so waiting for that does not help: a dev server never ends by itself.
    Some(format!(
        ", which works in this repository, still has {kind} running in the background ({what}): end \
         that first"
    ))
}

/// What to say of each chat that is at work now and named `top` in its newest calls, however many other
/// repositories it names too.
pub(super) async fn at_work(d: &Daemon, top: &Path) -> Said<Vec<String>> {
    let (d, top) = (up(d)?, top.to_owned());
    blocking(move || {
        let mut tops = Tops::new(&d.cfg.home, &d.org.root);
        // what was read of all of them at one moment; not knowing is no reason to write
        let read = d.store.read(|c| {
            let chats = sessions::list_sessions(c, false)?.into_iter();
            let busy = chats.filter_map(|s| Some((busy_with(&s)?, s)));
            busy.map(|(why, s)| Ok((repos::calls(c, &s)?, format!("{}{why}", repos::name(&s)))))
                .collect()
        });
        let read: Vec<(repos::Calls, String)> = read.or_else(repos::failed)?;
        let here = |(calls, said): (repos::Calls, String)| {
            let named = repos::named(&mut tops, &calls);
            named.contains(&top).then_some(said)
        };
        Ok(read.into_iter().filter_map(here).collect())
    })
    .await
}
