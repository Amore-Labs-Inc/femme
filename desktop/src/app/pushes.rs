//! The line in the top bar that says the phone hears nothing more today: ntfy takes so many messages
//! a day, and when the last ones are left the user has to look here. The daemon says how the day
//! stands (`GET /api/push` through `Req::BoardApi`); one too old to know refuses, and nothing shows.
//!
//! The daemon hears from here which chat the user has in front of them (`POST /api/push/here`): their
//! phone is not told of a chat they are writing in.

use std::time::{Duration, Instant};

use femme_proto::rpc::Resp;
use femme_proto::Sid;
use gpui::{
    canvas, div, App, Context, DispatchPhase, Entity, IntoElement, MouseDownEvent, MouseMoveEvent,
    ParentElement, Pixels, Point, Render, ScrollEvent, Styled, Subscription, Task, Window,
};
use serde::Deserialize;
use serde_json::{json, Value};

use super::FemmeApp;
use crate::accounts::{api::board, clock};
use crate::frame::Centre;
use crate::net::Net;
use crate::ui;

/// How often the daemon is asked. It asks ntfy once a minute at most.
const EVERY: Duration = Duration::from_secs(120);

/// How long after the last key, click, scroll or mouse move in the window the user still counts as
/// sitting before it: many leave with the window open.
const THERE: Duration = Duration::from_secs(120);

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

/// Sends the daemon what the window shows.
type Tell = Box<dyn Fn(Value, &mut App)>;

pub struct Pushes {
    /// `None` without a daemon.
    tell: Option<Tell>,
    day: Day,
    /// The chat whose transcript the window shows.
    sid: Option<Sid>,
    /// The window has the keyboard.
    active: bool,
    /// The last sign of the user in the window.
    touched: Option<Instant>,
    /// Where the pointer was seen last: a window that moves under it is no sign.
    pointer: Option<Point<Pixels>>,
    /// Runs while the user is there, until [`THERE`] after their last sign.
    leaving: Option<Task<()>>,
    /// The chat the daemon was last told of, and whether it is in front.
    told: Option<(Option<Sid>, bool)>,
    _active: Subscription,
    _poll: Option<Task<()>>,
}

impl Pushes {
    pub fn new(net: Option<Entity<Net>>, window: &mut Window, cx: &mut Context<Self>) -> Pushes {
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
        let tell = net.map(|net| -> Tell {
            Box::new(move |said, cx| {
                let req = board("POST", "/api/push/here", Some(said));
                // an older daemon refuses it: its pushes go out as they did
                net.update(cx, |n, cx| n.try_run(req, cx)).detach();
            })
        });
        let mut t = Pushes::telling(tell, window, cx);
        t._poll = poll;
        t
    }

    fn telling(tell: Option<Tell>, window: &mut Window, cx: &mut Context<Self>) -> Pushes {
        // said from here and not as the window is drawn: a hidden one draws nothing
        let active = cx.observe_window_activation(window, |t, window, cx| {
            t.active = window.is_window_active();
            t.say(cx);
        });
        Pushes {
            tell,
            day: Day::default(),
            sid: None,
            active: window.is_window_active(),
            touched: None,
            pointer: None,
            leaving: None,
            told: None,
            _active: active,
            _poll: None,
        }
    }

    /// The window shows the transcript of `sid` (`None`: something else).
    pub fn shows(&mut self, sid: Option<Sid>, cx: &mut Context<Self>) {
        self.sid = sid;
        self.say(cx);
    }

    /// A new connection knows nothing of what the last one was told.
    pub fn connected(&mut self, cx: &mut Context<Self>) {
        self.told = None;
        self.say(cx);
    }

    /// The user pressed a key, clicked, scrolled or moved the mouse in the window.
    pub fn touched(&mut self, cx: &mut Context<Self>) {
        self.touched = Some(cx.background_executor().now());
        if self.leaving.is_some() {
            return;
        }
        self.leaving = Some(cx.spawn(async move |this, cx| loop {
            let left = this.update(cx, |t, cx| {
                let left = t.there(cx);
                if left.is_none() {
                    t.leaving = None;
                    t.say(cx);
                }
                left
            });
            let Ok(Some(left)) = left else { break };
            cx.background_executor().timer(left).await;
        }));
        self.say(cx);
    }

    /// How long the user still counts as there; `None` when they do not.
    fn there(&self, cx: &App) -> Option<Duration> {
        let gone = cx.background_executor().now() - self.touched?;
        THERE.checked_sub(gone).filter(|d| !d.is_zero())
    }

    fn moved(&mut self, to: Point<Pixels>, cx: &mut Context<Self>) {
        if self.pointer.replace(to).is_some_and(|was| was != to) {
            self.touched(cx);
        }
    }

    /// Tells the daemon what the window shows, when that changed.
    fn say(&mut self, cx: &mut Context<Self>) {
        let now = (self.sid, self.active && self.there(cx).is_some());
        if self.told == Some(now) {
            return;
        }
        let Some(tell) = &self.tell else { return };
        let (sid, front) = now;
        tell(
            json!({ "sid": sid.map(|s| s.to_string()), "front": front }),
            cx,
        );
        self.told = Some(now);
    }
}

/// Hears the pointer in the whole window, also where something else takes its events.
pub fn pointer(pushes: &Entity<Pushes>) -> impl IntoElement {
    let pushes = pushes.clone();
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            let p = pushes.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    p.update(cx, |p, cx| p.moved(ev.position, cx));
                }
            });
            let p = pushes.clone();
            window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    p.update(cx, |p, cx| p.touched(cx));
                }
            });
            window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    pushes.update(cx, |p, cx| p.touched(cx));
                }
            });
        },
    )
    .absolute()
}

impl Render for Pushes {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let now = clock::now();
        let line = line(&self.day, now, clock::local_offset(now));
        div().children(line.map(ui::meta))
    }
}

impl FemmeApp {
    /// Called as the window is drawn: the daemon hears which chat is open in it.
    pub(super) fn say_what_shows(&mut self, cx: &mut Context<Self>) {
        let covered = self.board.read(cx).is_open();
        let sid = match self.centre_now(cx) {
            Centre::Transcript(sid) if !covered => Some(sid),
            _ => None,
        };
        self.pushes.update(cx, |p, cx| p.shows(sid, cx));
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use femme_proto::Id;
    use gpui::{
        point, px, size, AppContext, InteractiveElement, Modifiers, MouseButton, TestAppContext,
        VisualTestContext,
    };

    use super::*;

    type Said = Rc<RefCell<Vec<Value>>>;

    /// The window: all of it takes the mouse for itself, as a menu does.
    struct Stage(Entity<Pushes>);

    impl Render for Stage {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(pointer(&self.0)).child(
                div()
                    .size_full()
                    .occlude()
                    .on_mouse_move(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                    .on_any_mouse_down(cx.listener(|_, _, _, cx| cx.stop_propagation())),
            )
        }
    }

    /// A window in front with the user before it, and what the daemon hears of it.
    fn window(cx: &mut TestAppContext) -> (Entity<Pushes>, Said, &mut VisualTestContext) {
        let said = Said::default();
        let to = said.clone();
        let (stage, cx) = cx.add_window_view(|window, cx| {
            let tell: Tell = Box::new(move |v, _| to.borrow_mut().push(v));
            Stage(cx.new(|cx| Pushes::telling(Some(tell), window, cx)))
        });
        let pushes = stage.read_with(cx, |s, _| s.0.clone());
        cx.simulate_resize(size(px(400.), px(300.)));
        cx.update(|window, _| window.activate_window());
        pushes.update(cx, |p, cx| p.touched(cx));
        cx.run_until_parked();
        (pushes, said, cx)
    }

    fn here(sid: Sid, front: bool) -> Value {
        json!({ "sid": sid.to_string(), "front": front })
    }

    #[gpui::test]
    fn the_daemon_hears_what_is_in_front_of_the_user_when_it_changes(cx: &mut TestAppContext) {
        let (pushes, said, cx) = window(cx);
        let show = |sid, cx: &mut VisualTestContext| {
            pushes.update(cx, |p, cx| p.shows(Some(sid), cx));
            said.take()
        };
        said.take();
        assert_eq!(show(Id(1), cx), [here(Id(1), true)]);
        assert!(show(Id(1), cx).is_empty(), "nothing changed");
        assert_eq!(show(Id(2), cx), [here(Id(2), true)]);

        // nothing is drawn between these: a hidden window has no frames
        cx.deactivate_window();
        assert_eq!(
            said.take(),
            [here(Id(2), false)],
            "another window has the focus"
        );
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert_eq!(said.take(), [here(Id(2), true)]);

        pushes.update(cx, |p, cx| p.connected(cx));
        assert_eq!(said.take(), [here(Id(2), true)], "a new connection");
    }

    fn day(left: u64, again: Option<i64>) -> Day {
        Day {
            left: Some(left),
            low: Some(left < 20),
            again,
        }
    }

    #[gpui::test]
    fn a_user_who_does_nothing_in_the_window_for_two_minutes_has_left(cx: &mut TestAppContext) {
        let (pushes, said, cx) = window(cx);
        pushes.update(cx, |p, cx| p.shows(Some(Id(1)), cx));
        said.take();
        let pass = |secs, cx: &mut VisualTestContext| {
            cx.executor().advance_clock(Duration::from_secs(secs));
            cx.run_until_parked();
            said.take()
        };
        assert!(pass(119, cx).is_empty());
        assert_eq!(pass(2, cx), [here(Id(1), false)]);
        assert!(pass(600, cx).is_empty(), "said once");

        // the first place of the pointer is no move
        let at = |x| point(px(x), px(20.));
        cx.simulate_mouse_move(at(20.), None, Modifiers::default());
        cx.simulate_mouse_move(at(20.), None, Modifiers::default());
        assert!(said.take().is_empty(), "it lies still");
        cx.simulate_mouse_move(at(30.), None, Modifiers::default());
        assert_eq!(said.take(), [here(Id(1), true)]);

        // signs that come in time are not said one by one
        for x in 0..5 {
            assert!(pass(100, cx).is_empty());
            cx.simulate_mouse_move(at(40. + x as f32), None, Modifiers::default());
        }
        assert!(pass(119, cx).is_empty());
        assert_eq!(pass(2, cx), [here(Id(1), false)]);

        cx.simulate_mouse_down(at(30.), MouseButton::Left, Modifiers::default());
        assert_eq!(said.take(), [here(Id(1), true)], "a click");
        assert_eq!(pass(121, cx).len(), 1);
        cx.simulate_event(ScrollEvent {
            position: at(30.),
            ..Default::default()
        });
        assert_eq!(said.take(), [here(Id(1), true)], "a scroll");

        // a sign in a window that is not in front changes nothing
        cx.deactivate_window();
        assert_eq!(said.take(), [here(Id(1), false)]);
        cx.simulate_mouse_move(at(90.), None, Modifiers::default());
        assert!(said.take().is_empty());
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
