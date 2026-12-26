//! The line in the top bar that says the phone hears nothing more today: ntfy takes so many messages
//! a day, and when the last ones are left the user has to look here. The daemon says how the day
//! stands (`GET /api/push` through `Req::BoardApi`); one too old to know says 404, and nothing shows.
//!
//! The daemon hears from here which chat the user has in front of them (`POST /api/push/here`): their
//! phone is not told of a chat they are writing in.

use std::time::Duration;

use femme_proto::rpc::Resp;
use femme_proto::Sid;
use gpui::{div, Context, Entity, IntoElement, ParentElement, Render, Task, Window};
use serde::Deserialize;
use serde_json::json;

use super::FemmeApp;
use crate::accounts::{api::board, clock};
use crate::frame::Centre;
use crate::net::Net;
use crate::ui;

/// How often the daemon is asked. It asks ntfy once a minute at most.
const EVERY: Duration = Duration::from_secs(120);

/// How the day's messages stand; all `None` when nothing is pushed or nobody counts.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
struct Day {
    left: Option<u64>,
    low: Option<bool>,
    /// When a new count starts, in unix seconds.
    again: Option<i64>,
}

/// What the bar says of `day` at `now` (unix seconds), in a zone `offset` seconds east of UTC.
fn line(day: &Day, now: i64, offset: i64) -> Option<String> {
    // a day that is over is not low any more, whatever was last heard
    if day.low != Some(true) || day.again.is_some_and(|t| t <= now) {
        return None;
    }
    let much = if day.left == Some(0) { "" } else { "nearly " };
    let until = day.again.map_or_else(String::new, |t| {
        // to the nearest minute
        format!(" until about {}", clock::hour_minute(t + 30, offset))
    });
    Some(format!("Phone notifications are {much}used up{until}"))
}

/// The answer to `GET /api/push`; `None` keeps what was known (the daemon is away).
fn heard(answer: Result<Resp, String>) -> Option<Day> {
    match answer {
        Ok(Resp::BoardApi { status: 200, body }) => {
            Some(serde_json::from_str(&body).unwrap_or_default())
        }
        Ok(_) => Some(Day::default()),
        Err(_) => None,
    }
}

pub struct Pushes {
    net: Option<Entity<Net>>,
    day: Day,
    /// The chat the daemon was last told of, and whether the window is in front.
    told: Option<(Option<Sid>, bool)>,
    _poll: Option<Task<()>>,
}

impl Pushes {
    pub fn new(net: Option<Entity<Net>>, cx: &mut Context<Self>) -> Pushes {
        let poll = net.clone().map(|net| {
            cx.spawn(async move |this, cx| loop {
                let req = board("GET", "/api/push", None);
                let sent = net.update(cx, |n, cx| n.try_run(req, cx));
                let day = heard(sent.await);
                let there = this.update(cx, |t, cx| {
                    if let Some(day) = day {
                        t.day = day;
                    }
                    // also when nothing new was heard: the time may have come
                    cx.notify();
                });
                if there.is_err() {
                    break;
                }
                cx.background_executor().timer(EVERY).await;
            })
        });
        Pushes {
            net,
            day: Day::default(),
            told: None,
            _poll: poll,
        }
    }

    /// The window shows the transcript of `sid` (`None`: something else) and is in `front` or not. The
    /// daemon hears of it when that changed.
    pub fn shows(&mut self, sid: Option<Sid>, front: bool, cx: &mut Context<Self>) {
        let Some(net) = &self.net else { return };
        if self.told == Some((sid, front)) {
            return;
        }
        self.told = Some((sid, front));
        let said = json!({ "sid": sid.map(|s| s.to_string()), "front": front });
        let req = board("POST", "/api/push/here", Some(said));
        // an older daemon refuses it: its pushes go out as they did
        net.update(cx, |n, cx| n.try_run(req, cx)).detach();
    }

    /// A new connection knows nothing of what the last one was told.
    pub fn connected(&mut self, cx: &mut Context<Self>) {
        self.told = None;
        cx.notify();
    }
}

impl Render for Pushes {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let now = clock::now();
        let line = line(&self.day, now, clock::local_offset(now));
        div().children(line.map(ui::meta))
    }
}

impl FemmeApp {
    /// Called as the window is drawn: the daemon hears which chat the user has in front of them.
    pub(super) fn say_what_shows(&mut self, window: &Window, cx: &mut Context<Self>) {
        let covered = self.board.read(cx).is_open();
        let sid = match self.centre_now(cx) {
            Centre::Transcript(sid) if !covered => Some(sid),
            _ => None,
        };
        let front = window.is_window_active();
        self.pushes.update(cx, |p, cx| p.shows(sid, front, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(left: u64, again: Option<i64>) -> Day {
        Day {
            left: Some(left),
            low: Some(left < 20),
            again,
        }
    }

    #[test]
    fn it_says_that_the_phone_hears_nothing_and_until_when() {
        // 22:19:54 UTC
        let again = Some(1_798_323_594);
        let now = 1_798_290_000;
        let says = |d: &Day, offset| line(d, now, offset);
        assert_eq!(
            says(&day(0, again), 0).unwrap(),
            "Phone notifications are used up until about 22:20"
        );
        assert_eq!(
            says(&day(19, again), 3 * 3600).unwrap(),
            "Phone notifications are nearly used up until about 01:20"
        );
        assert_eq!(
            says(&day(0, None), 0).unwrap(),
            "Phone notifications are used up"
        );
        assert_eq!(says(&day(20, again), 0), None);
        assert_eq!(says(&Day::default(), 0), None);
        assert_eq!(line(&day(0, again), 1_798_323_594, 0), None, "a new day");
    }

    #[test]
    fn an_older_daemon_says_nothing_and_a_lost_one_changes_nothing() {
        let ok = |status, body: &str| {
            heard(Ok(Resp::BoardApi {
                status,
                body: body.into(),
            }))
        };
        let body = r#"{"left":0,"low":true,"again":1798323594}"#;
        assert_eq!(ok(200, body), Some(day(0, Some(1_798_323_594))));
        assert_eq!(
            ok(200, r#"{"left":null,"low":null,"again":null}"#),
            Some(Day::default())
        );
        assert_eq!(ok(404, "not found"), Some(Day::default()));
        assert_eq!(heard(Err("no link".into())), None);
    }
}
