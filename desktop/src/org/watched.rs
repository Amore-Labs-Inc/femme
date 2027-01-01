//! The watches the daemons tell of (docs/org.md): which chat keeps an eye on which, and how that one
//! stands. The box's come with the org, the ones of this machine's own chats with [`super::away`].

use std::collections::HashMap;

use femme_proto::Sid;
use gpui::Context;
use serde::Deserialize;
use serde_json::json;

use super::Org;

/// How a watched chat stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// A turn runs.
    Working,
    /// It rests.
    Idle,
    /// It waits for an answer of the user's.
    Asks,
    /// It failed, or was stopped.
    Stopped,
    /// Its usage is used up.
    Out,
    /// Not known yet, and any word this app does not know.
    #[default]
    #[serde(other)]
    Unknown,
}

impl State {
    /// The state in words.
    pub fn word(self) -> &'static str {
        match self {
            State::Working => "working",
            State::Idle => "idle",
            State::Asks => "asks",
            State::Stopped => "stopped",
            State::Out => "out of tokens",
            State::Unknown => "",
        }
    }

    /// Somebody should look at it.
    pub fn is_trouble(self) -> bool {
        matches!(self, State::Asks | State::Stopped | State::Out)
    }
}

/// A watched chat, as the daemon says it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Watched {
    /// What the watch is ended by.
    pub id: String,
    pub(crate) chat: String,
    /// The chat's name, or its handle.
    pub name: String,
    /// How it stands now.
    pub state: State,
    /// Why it is watched, in the words of the chat that does.
    pub note: String,
    /// A `femmed wait` that runs now: it ends by itself.
    pub wait: bool,
}

impl Watched {
    /// The watched chat.
    pub fn chat(&self) -> Option<Sid> {
        self.chat.parse().ok()
    }
}

/// The watches by the chat that watches.
pub type Watches = HashMap<String, Vec<Watched>>;

fn take(all: &mut Watches, by: &str, id: &str) -> Option<(usize, Watched)> {
    let of = all.get_mut(by)?;
    let at = of.iter().position(|w| w.id == id)?;
    Some((at, of.remove(at)))
}

impl Org {
    /// What chat `sid` keeps an eye on.
    pub fn watched_by(&self, sid: Sid) -> &[Watched] {
        let sid = sid.to_string();
        let org = self.data.as_ref().and_then(|d| d.watch.get(&sid));
        org.or_else(|| self.watch_here.get(&sid))
            .map_or(&[], Vec::as_slice)
    }

    /// Ends the watch `id` of chat `by`. It goes at once; a refusal brings it back.
    pub fn unwatch(&mut self, by: Sid, id: &str, cx: &mut Context<Self>) {
        let chat = by.to_string();
        let org = self.data.as_mut().map(|d| &mut d.watch);
        let gone = org.and_then(|all| take(all, &chat, id));
        let here = gone.is_none();
        let Some((at, was)) = gone.or_else(|| take(&mut self.watch_here, &chat, id)) else {
            return;
        };
        cx.notify();
        let sent = self.source.post_for(by, "unwatch", json!({ "id": id }), cx);
        cx.spawn(async move |this, cx| {
            let Err(why) = sent.await else { return };
            eprintln!("femme-desktop: a watch was not ended: {why}");
            this.update(cx, |t, cx| {
                let all = match here {
                    true => Some(&mut t.watch_here),
                    false => t.data.as_mut().map(|d| &mut d.watch),
                };
                let Some(all) = all else { return };
                let of = all.entry(chat).or_default();
                if !of.iter().any(|w| w.id == was.id) {
                    of.insert(at.min(of.len()), was);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_this_app_does_not_know_is_none() {
        let all: Watches = serde_json::from_str(
            r#"{"01A": [{"id": "1", "chat": "no id", "name": "Tide", "state": "out", "note": "n"},
                        {"id": "2", "chat": "01ARZ3NDEKTSV4RRFFQ69G5FAV", "state": "dreams", "wait": true}]}"#,
        )
        .unwrap();
        let [a, b] = &all["01A"][..] else {
            panic!("{all:?}")
        };
        assert_eq!((a.state.word(), a.chat()), ("out of tokens", None));
        assert!(b.state == State::Unknown && b.wait && b.chat().is_some());
        assert!(!b.state.is_trouble() && a.state.is_trouble());
    }
}
