//! Whether the user sits in a chat right now, so that their phone need not tell them of it: they wrote
//! in it a moment ago, and the app they wrote with still shows it. Each app says what it shows
//! (`POST /api/push/here`); of one that never does nothing is known, and the phone is told.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use femme_proto::Sid;
use serde::Deserialize;

use crate::hub::ClientId;

/// How long after their message the user is taken to sit in the chat.
const WROTE: Duration = Duration::from_secs(5 * 60);
/// A window that is not in front for less than this has not been left: on some desktops the focus
/// follows the mouse.
const GLANCE: Duration = Duration::from_secs(30);

/// Where the apps say it.
pub(crate) const API: &str = "/api/push/here";

/// What an app shows.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub(crate) struct Shows {
    /// The chat that is open in it.
    #[serde(default)]
    sid: Option<Sid>,
    /// Its window is in front, or the app on a phone's screen.
    #[serde(default)]
    front: bool,
}

impl Shows {
    /// The chat the user has in front of them.
    pub(crate) fn chat(&self) -> Option<Sid> {
        self.sid.filter(|_| self.front)
    }
}

/// An app that is connected.
#[derive(Default)]
struct App {
    shows: Shows,
    /// Since when it is not in front, when it was.
    behind: Option<Instant>,
    wrote: HashMap<Sid, Instant>,
}

impl App {
    fn on(&self, sid: Sid, now: Instant) -> bool {
        let seen = self.shows.front || self.behind.is_some_and(|t| now - t < GLANCE);
        self.shows.sid == Some(sid) && seen
    }
}

#[derive(Default)]
pub(crate) struct Here(Mutex<HashMap<ClientId, App>>);

impl Here {
    /// App `client` connected.
    pub(crate) fn came(&self, client: ClientId) {
        self.0.lock().unwrap().insert(client, App::default());
    }

    /// App `client` shows this from `now` on.
    pub(crate) fn says(&self, client: ClientId, shows: Shows, now: Instant) {
        let mut apps = self.0.lock().unwrap();
        // a request may be answered after its connection ended
        let Some(app) = apps.get_mut(&client) else {
            return;
        };
        app.behind = match (app.shows.front, shows.front) {
            (true, false) => Some(now),
            (false, false) => app.behind,
            (_, true) => None,
        };
        app.shows = shows;
    }

    /// The user sent a message to chat `sid` with app `client`.
    pub(crate) fn wrote(&self, client: ClientId, sid: Sid, now: Instant) {
        let mut apps = self.0.lock().unwrap();
        if let Some(app) = apps.get_mut(&client) {
            app.wrote.retain(|_, t| now - *t < WROTE);
            app.wrote.insert(sid, now);
        }
    }

    /// The connection of app `client` ended.
    pub(crate) fn gone(&self, client: ClientId) {
        self.0.lock().unwrap().remove(&client);
    }

    /// Whether the user wrote in chat `sid` a moment ago and still has it in front of them.
    pub(crate) fn writing(&self, sid: Sid, now: Instant) -> bool {
        let lately = |a: &App| a.wrote.get(&sid).is_some_and(|t| now - *t < WROTE);
        let apps = self.0.lock().unwrap();
        apps.values().any(|a| lately(a) && a.on(sid, now))
    }

    /// Whether an app has chat `sid` in front.
    pub(crate) fn shown(&self, sid: Sid, now: Instant) -> bool {
        self.0.lock().unwrap().values().any(|a| a.on(sid, now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use femme_proto::Id;

    const CHAT: Sid = Id(1);

    fn with(clients: &[ClientId]) -> Here {
        let h = Here::default();
        clients.iter().for_each(|c| h.came(*c));
        h
    }

    #[test]
    fn a_connection_that_ended_says_nothing_more() {
        let (h, t) = (with(&[7]), Instant::now());
        h.gone(7);
        h.says(7, shows(Some(CHAT), true), t);
        h.wrote(7, CHAT, t);
        assert!(!h.shown(CHAT, t) && !h.writing(CHAT, t));
    }

    fn shows(sid: Option<Sid>, front: bool) -> Shows {
        Shows { sid, front }
    }

    #[test]
    fn the_user_is_in_a_chat_they_wrote_in_and_still_see() {
        let (h, t) = (with(&[7, 8, 9]), Instant::now());
        let at = |s| t + Duration::from_secs(s);
        h.wrote(7, CHAT, t);
        assert!(!h.writing(CHAT, t), "the app never said what it shows");
        h.says(7, shows(Some(CHAT), true), t);
        assert!(h.writing(CHAT, at(299)) && !h.writing(CHAT, at(300)));
        assert!(!h.writing(Id(2), t));

        // another app that shows it is not the one they wrote with
        h.gone(7);
        h.says(8, shows(Some(CHAT), true), t);
        assert!(!h.writing(CHAT, t) && h.shown(CHAT, t));
    }

    #[test]
    fn a_short_loss_of_focus_is_no_leaving_and_another_chat_is() {
        let (h, t) = (with(&[7, 8, 9]), Instant::now());
        let at = |s| t + Duration::from_secs(s);
        h.says(7, shows(Some(CHAT), true), t);
        h.wrote(7, CHAT, t);
        h.says(7, shows(Some(CHAT), false), at(10));
        // said again: it counts from the first time
        h.says(7, shows(Some(CHAT), false), at(30));
        assert!(h.writing(CHAT, at(39)) && !h.writing(CHAT, at(40)));
        h.says(7, shows(Some(CHAT), true), at(50));
        assert!(h.writing(CHAT, at(51)), "back again");
        h.says(7, shows(Some(Id(2)), true), at(52));
        assert!(!h.writing(CHAT, at(52)) && !h.shown(CHAT, at(52)));
        h.says(7, shows(None, true), at(53));
        assert!(!h.shown(Id(2), at(53)));

        // one that never was in front is not
        h.says(9, shows(Some(CHAT), false), t);
        assert!(!h.shown(CHAT, t));
    }
}
