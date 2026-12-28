//! Which names in the messages on screen are links. A word in code that looks like a file or a commit
//! (`words.rs`) is one only when the box finds it in a repository of the chat, so it is asked: once for
//! all the words of a screenful, when they are drawn, and for nothing that is not.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

use femme_proto::Sid;
use gpui::{App, EntityId, Global, Task};
use serde::Deserialize;

use super::model::{answer, TOO_OLD};
use super::wire::Wire;
use crate::net::BoxId;

/// The words of a screenful are drawn one after the other: they go in one call.
const TOGETHER: Duration = Duration::from_millis(150);
/// A name that was not there may be a file the agent writes now: it is asked again when it is drawn
/// after this long, then after twice as long each time. So is everything after a call that failed.
const AGAIN: Duration = Duration::from_secs(90);
const AGAIN_MAX: Duration = Duration::from_secs(15 * 60);

/// What the box said of a name.
struct Known {
    there: bool,
    at: Instant,
    /// How long that holds when it was not there.
    holds: Duration,
}

#[derive(Deserialize)]
struct There {
    there: HashSet<String>,
}

struct Names {
    wire: Wire,
    /// The chats beside the one on show, by the view that draws them, and the one on show.
    beside: Vec<(EntityId, Sid)>,
    shown: Option<Sid>,
    known: HashMap<(Sid, String), Known>,
    /// What is not asked yet.
    open: HashMap<Sid, BTreeSet<String>>,
    /// The views that drew such words: they are drawn again when an answer comes.
    readers: HashSet<EntityId>,
    asking: Option<Task<()>>,
    /// The boxes that cannot say, as their FEMME is older. One is asked again after it was away: a
    /// new version starts it again.
    old: HashSet<BoxId>,
}

impl Global for Names {}

pub(crate) fn install(wire: Wire, cx: &mut App) {
    cx.set_global(Names {
        wire,
        beside: Vec::new(),
        shown: None,
        known: HashMap::new(),
        open: HashMap::new(),
        readers: HashSet::new(),
        asking: None,
        old: HashSet::new(),
    });
}

/// Which chats are on screen, told before each frame.
pub(crate) fn on_screen(shown: Option<Sid>, beside: Vec<(EntityId, Sid)>, cx: &mut App) {
    let Some(names) = cx.try_global::<Names>() else {
        return;
    };
    if names.shown == shown && names.beside == beside {
        return;
    }
    let names = cx.global_mut::<Names>();
    (names.shown, names.beside) = (shown, beside);
    let readers = names.readers.clone();
    readers.into_iter().for_each(|view| cx.notify(view));
}

/// The connection to `on` is up, for the first time or again: it may be a newer FEMME now, and what was
/// not found may only not have been answered.
pub(crate) fn connected(on: BoxId, cx: &mut App) {
    if cx.try_global::<Names>().is_none() {
        return;
    }
    let names = cx.global_mut::<Names>();
    names.old.remove(&on);
    names.known.retain(|_, k| k.there);
    let readers = names.readers.clone();
    readers.into_iter().for_each(|view| cx.notify(view));
}

/// Whether `word`, in a message that `view` draws, is a file or a commit of its chat's repositories.
/// Not known yet is no; the view is drawn again when it is.
pub(crate) fn is_there(view: EntityId, word: &str, cx: &mut App) -> bool {
    if cx.try_global::<Names>().is_none() {
        return false;
    }
    let names = cx.global_mut::<Names>();
    names.readers.insert(view);
    let beside = names.beside.iter().find(|(v, _)| *v == view);
    let Some(sid) = beside.map(|(_, sid)| *sid).or(names.shown) else {
        return false;
    };
    let wire = names.wire.clone();
    if cx.global::<Names>().old.contains(&wire.box_of(sid, cx)) {
        return false;
    }
    let names = cx.global_mut::<Names>();
    let known = names.known.get(&(sid, word.to_owned()));
    let there = known.is_some_and(|k| k.there);
    if there || known.is_some_and(|k| k.at.elapsed() < k.holds) {
        return there;
    }
    names.open.entry(sid).or_default().insert(word.to_owned());
    if names.asking.is_none() {
        let task = cx.spawn(async move |cx| {
            cx.background_executor().timer(TOGETHER).await;
            let calls = cx.update(ask);
            for (sid, words, said) in calls {
                let said = answer::<There>(said.await);
                cx.update(|cx| learn(sid, words, said, cx));
            }
            cx.update(|cx| {
                cx.global_mut::<Names>().asking = None;
                // drawn while the answers were on their way
                let more = !cx.global::<Names>().open.is_empty();
                let readers = cx.global::<Names>().readers.clone();
                readers
                    .into_iter()
                    .filter(|_| more)
                    .for_each(|view| cx.notify(view));
            });
        });
        cx.global_mut::<Names>().asking = Some(task);
    }
    false
}

type Call = (
    Sid,
    BTreeSet<String>,
    Task<Result<femme_proto::rpc::Resp, String>>,
);

fn ask(cx: &mut App) -> Vec<Call> {
    let names = cx.global_mut::<Names>();
    let (open, wire) = (std::mem::take(&mut names.open), names.wire.clone());
    let calls = open.into_iter().map(|(sid, words)| {
        let body = serde_json::json!({ "sid": sid.to_string(), "names": words });
        let path = "/api/code/names".to_owned();
        let said = wire.ask(sid, "POST", path, body.to_string(), cx);
        (sid, words, said)
    });
    calls.collect()
}

fn learn(sid: Sid, words: BTreeSet<String>, said: Result<There, String>, cx: &mut App) {
    let on = cx.global::<Names>().wire.clone().box_of(sid, cx);
    let names = cx.global_mut::<Names>();
    if said.as_ref().is_err_and(|why| why == TOO_OLD) {
        names.old.insert(on);
    }
    let there = said.map(|s| s.there).unwrap_or_default();
    let now = Instant::now();
    let any = !there.is_empty();
    for word in words {
        let there = there.contains(&word);
        let key = (sid, word);
        let before = names.known.get(&key).map(|k| k.holds);
        let holds = next(before);
        names.known.insert(
            key,
            Known {
                there,
                at: now,
                holds,
            },
        );
    }
    if any {
        let readers = names.readers.clone();
        readers.into_iter().for_each(|view| cx.notify(view));
    }
}

/// How long a "not there" holds after one that held `before`.
fn next(before: Option<Duration>) -> Duration {
    before.map_or(AGAIN, |b| (b * 2).min(AGAIN_MAX))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use femme_proto::Id;
    use gpui::{AppContext as _, TestAppContext};

    use super::super::wire::LOCAL;
    use super::*;

    #[test]
    fn a_name_that_is_nowhere_is_asked_for_ever_less_often() {
        let mut holds = None;
        let secs: Vec<u64> = std::iter::repeat_with(|| {
            holds = Some(next(holds));
            holds.unwrap().as_secs()
        })
        .take(6)
        .collect();
        assert_eq!(secs, [90, 180, 360, 720, 900, 900]);
    }

    #[gpui::test]
    fn a_name_is_a_link_once_the_box_has_found_it(cx: &mut TestAppContext) {
        let asked = Rc::new(RefCell::new(Vec::new()));
        let asks = asked.clone();
        let wire = Wire::Fake(Rc::new(move |path, body| {
            asks.borrow_mut().push(format!("{path} {body}"));
            (200, r#"{"there":["a.rs"]}"#.to_owned())
        }));
        let view = cx.new(|_| ()).entity_id();
        let is = |cx: &mut TestAppContext, word: &str| cx.update(|cx| is_there(view, word, cx));
        assert!(!is(cx, "a.rs"), "nobody to ask");
        cx.update(|cx| {
            install(wire, cx);
            on_screen(Some(Id(7)), Vec::new(), cx);
        });
        assert!(!is(cx, "a.rs") && !is(cx, "b.rs"), "not known yet");
        assert!(asked.borrow().is_empty());
        cx.executor().advance_clock(TOGETHER);
        cx.run_until_parked();
        // both in one call, and no other after the answer
        assert!(is(cx, "a.rs") && !is(cx, "b.rs"));
        cx.executor().advance_clock(TOGETHER);
        cx.run_until_parked();
        let said = asked.borrow().clone();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].contains("a.rs") && said[0].contains("b.rs"));
        // the same name of another chat is another question
        cx.update(|cx| on_screen(Some(Id(8)), Vec::new(), cx));
        assert!(!is(cx, "a.rs"));
    }

    #[gpui::test]
    fn an_older_box_is_asked_once_until_it_was_away(cx: &mut TestAppContext) {
        let asked = Rc::new(RefCell::new(0));
        let asks = asked.clone();
        let newer = Rc::new(RefCell::new(false));
        let is_newer = newer.clone();
        // the remote box is old at first, the local one is not
        let wire = Wire::Fake(Rc::new(move |_, body| {
            let local = body.contains(&LOCAL.to_string());
            if local || *is_newer.borrow() {
                return (200, r#"{"there":["a.rs","b.rs"]}"#.to_owned());
            }
            *asks.borrow_mut() += 1;
            (404, String::new())
        }));
        let view = cx.new(|_| ()).entity_id();
        let is = |cx: &mut TestAppContext, sid: Sid, word: &str| {
            cx.update(|cx| {
                on_screen(Some(sid), Vec::new(), cx);
                is_there(view, word, cx);
            });
            cx.executor().advance_clock(TOGETHER);
            cx.run_until_parked();
            cx.update(|cx| is_there(view, word, cx))
        };
        cx.update(|cx| install(wire, cx));
        assert!(!is(cx, Id(7), "a.rs") && !is(cx, Id(7), "b.rs"));
        assert_eq!(*asked.borrow(), 1);
        assert!(is(cx, LOCAL, "a.rs"), "the other box is asked all the same");
        assert!(!is(cx, Id(7), "b.rs"));
        // its daemon was updated, which cuts the connection
        *newer.borrow_mut() = true;
        assert!(!is(cx, Id(7), "a.rs"));
        cx.update(|cx| connected(BoxId::Remote, cx));
        assert!(is(cx, Id(7), "a.rs"));
        assert_eq!(*asked.borrow(), 1);
    }
}
