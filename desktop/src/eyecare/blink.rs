//! The eye care switch: owns the camera watch (`femme-blink`) and the deciding ([`Care`]), and
//! drives the winged heart ([`Heart`]) with what the deciding says; a press of a button on the
//! heart's card ([`Answer`]) goes back to the deciding. The deciding lives as long as
//! the app, so the count of time at the screen survives the camera being released and started
//! again; a slow clock ([`LOOK_EVERY`]) asks it what is due while the switch is on.
//!
//! `FEMME_EYECARE_SPEED=<n>` runs the care clock (the hour at the screen and every wait of minutes
//! or hours) `n` times as fast, for demos; with it, finished exercises are not written to disk.
//!
//! What becomes of the two invitations goes to the usage log ([`crate::usage`]): that one was
//! offered, which button answered it, and an exercise done, so offers and answers can be
//! compared. The blink heart is not written: it can come several times a minute.
//!
//! The camera is on only while the switch is on and the FEMME window is active, plus [`GRACE`]
//! after it stops being active so a quick alt-tab does not flap it. A webcam has one user at a time
//! on Linux: a video call in another app must be able to get it.
//!
//! It also goes off by itself when nobody is there: with no face in view for
//! [`AWAY_AFTER`](super::care::AWAY_AFTER) the camera is let go ([`State::Away`]) and comes back at
//! the next sign of the person, a key or a move of the pointer in the window ([`Blink::stir`]) or
//! the window becoming active again. The switch itself stays on: nobody has to turn it back.
//!
//! When the watch stops by itself (another app has the camera, no camera at all) the switch is in
//! [`State::Trouble`] and tries again every [`RETRY`] while it is on and the window active.

use std::time::{Duration, Instant, SystemTime};

use femme_blink::{Event, Options, Watch};
use gpui::{Context, Entity, Subscription, Task};
use tokio::sync::mpsc;

use super::care::{Care, Kind, Say};
use super::heart::{Answer, Heart};
use super::prefs;

// ponytail: watches only while FEMME is the active window; add an "everywhere" mode if asked

/// How long the camera stays on after the window stops being active.
pub const GRACE: Duration = Duration::from_secs(20);
/// How often a watch that stopped by itself is tried again.
pub const RETRY: Duration = Duration::from_secs(30);
/// How long the top bar's eye shows its closed frame after a blink.
pub const CLOSED_FOR: Duration = Duration::from_millis(150);
/// How often the care clock is looked at while the switch is on and nothing is up.
pub const LOOK_EVERY: Duration = Duration::from_secs(10);
/// How often while an invitation is up (it has seconds-long waits of its own).
const LOOK_UP: Duration = Duration::from_secs(1);

/// `FEMME_EYECARE_SPEED`, when it is a number from 1 to 100000; else 1.
fn speed() -> f64 {
    std::env::var("FEMME_EYECARE_SPEED")
        .ok()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|s| (1. ..=100_000.).contains(s))
        .unwrap_or(1.)
}

/// Where the blink reminder is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// The switch is off; the camera is off.
    Off,
    /// The watch is starting; the camera may be coming on.
    Starting,
    /// Frames are arriving: the camera is on. `face` says whether a face with eyes is in view.
    Watching {
        /// A face with eyes is in view (nothing is counted without one).
        face: bool,
    },
    /// The window has not been active for [`GRACE`]: the camera is released until it is again.
    Resting,
    /// Nobody was in view for [`AWAY_AFTER`](super::care::AWAY_AFTER): the camera is released
    /// until the person does something in the window.
    Away,
    /// The watch stopped by itself; the words say why.
    Trouble(String),
}

/// The blink reminder.
pub struct Blink {
    on: bool,
    /// The FEMME window is the active one.
    active: bool,
    state: State,
    /// Alive exactly while the camera may be on; dropping it turns the camera off.
    watch: Option<Watch>,
    /// Hands the watch's events to this entity.
    pump: Option<Task<()>>,
    /// The end of the grace after the window stopped being active.
    rest: Option<Task<()>>,
    /// The next try after trouble.
    retry: Option<Task<()>>,
    /// The eye shows its closed frame while this runs.
    closed: Option<Task<()>>,
    /// What to show and when.
    care: Care,
    /// Finished exercises are written to disk (the care clock runs at the real speed).
    keep: bool,
    /// The heart it sends.
    heart: Entity<Heart>,
    /// The care clock's look, while the switch is on.
    clock: Option<Task<()>>,
    /// The card's buttons.
    _answers: Subscription,
}

impl Blink {
    /// The switch, on when `on` (the saved choice); `active` says whether the window is active now.
    /// It sends `heart`.
    pub fn new(on: bool, active: bool, heart: Entity<Heart>, cx: &mut Context<Self>) -> Self {
        let wall = SystemTime::now();
        let unix = wall
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let offset = crate::accounts::clock::local_offset(unix);
        let speed = speed();
        let answers = cx.subscribe(&heart, |t, _, answer: &Answer, cx| {
            let pressed = match (t.care.invited(), answer.0) {
                (Some(Kind::Break), true) => "eye care: rest, ok",
                (Some(Kind::Break), false) => "eye care: rest, not now",
                (Some(Kind::Exercise), true) => "eye care: exercise, start",
                (Some(Kind::Exercise), false) => "eye care: exercise, not now or stop",
                // The card was already on its way out.
                (None, _) => return,
            };
            t.used(pressed, cx);
            let says = t.care.answer(Instant::now(), answer.0);
            t.apply(says, cx);
        });
        let mut this = Blink {
            on: false,
            active,
            state: State::Off,
            watch: None,
            pump: None,
            rest: None,
            retry: None,
            closed: None,
            care: Care::new(Instant::now(), wall, speed, offset, prefs::load_exercises()),
            keep: speed == 1.,
            heart,
            clock: None,
            _answers: answers,
        };
        this.set_on(on, cx);
        this
    }

    /// Whether the switch is on.
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Where it is.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// Why it cannot watch, while it cannot.
    pub fn trouble(&self) -> Option<&str> {
        match &self.state {
            State::Trouble(why) => Some(why),
            _ => None,
        }
    }

    /// The camera was let go because nobody was in view.
    pub fn is_away(&self) -> bool {
        self.state == State::Away
    }

    /// A sign of the person (a key, the pointer moved in the window): when the camera was let go
    /// because nobody was in view, it is taken again.
    // ponytail: a face the camera cannot find (a dark room, a covered lens) is let go again
    // after two minutes and taken again at the next key: the camera is then on about as much
    // as it was before this existed, never more. Back off if that flapping is ever seen.
    pub fn stir(&mut self, cx: &mut Context<Self>) {
        if self.on && self.active && self.is_away() {
            self.start(cx);
        }
    }

    /// The person blinked less than [`CLOSED_FOR`] ago, or is keeping their eyes shut: the top
    /// bar's eye is shut.
    pub fn eye_closed(&self) -> bool {
        self.closed.is_some() || self.care.shut()
    }

    /// The eyes ran dry and have not blinked since: the top bar's eye is marked.
    pub fn eye_dry(&self) -> bool {
        self.care.dry()
    }

    /// The agent of the session on show is working (`true`): a calm moment for an invitation.
    pub fn set_waiting(&mut self, waiting: bool, cx: &mut Context<Self>) {
        let busy = self.heart.read(cx).is_flying();
        let says = self.care.set_calm(Instant::now(), waiting, busy);
        self.apply(says, cx);
    }

    /// Writes `feature` to the usage log, unless the care clock runs fast (a demo is no use).
    fn used(&self, feature: &'static str, cx: &mut Context<Self>) {
        if self.keep {
            crate::usage::used(feature, cx);
        }
    }

    /// Hands what the deciding said to the heart.
    fn apply(&mut self, says: Vec<Say>, cx: &mut Context<Self>) {
        if says.is_empty() {
            return;
        }
        if self.keep && says.contains(&Say::Done) {
            prefs::save_exercises(self.care.done());
        }
        if says.contains(&Say::Away) {
            // Letting the camera go tells the deciding, which takes any heart away.
            self.release(State::Away, cx);
            cx.notify();
            return;
        }
        for say in &says {
            match say {
                Say::Invite(card) if card.kind == Kind::Break => {
                    self.used("eye care: rest offered", cx)
                }
                Say::Invite(_) => self.used("eye care: exercise offered", cx),
                Say::Done => self.used("eye care: exercise done", cx),
                _ => {}
            }
        }
        self.heart.update(cx, |h, cx| {
            for say in says {
                match say {
                    Say::Heart => h.send(cx),
                    Say::Blinked => h.blinked(cx),
                    Say::Invite(card) => h.invite(card, cx),
                    Say::Caption(card) => h.set_card(card, cx),
                    Say::Pop | Say::Done => h.pop(cx),
                    // Taken before the heart is asked anything.
                    Say::Away => {}
                    Say::Leave => h.leave(cx),
                }
            }
        });
    }

    /// Looks at the care clock now and again while the switch is on: every [`LOOK_EVERY`], or
    /// every [`LOOK_UP`] while an invitation is up.
    fn run_clock(&mut self, cx: &mut Context<Self>) {
        self.clock = Some(cx.spawn(async move |this, cx| loop {
            let Ok(every) =
                this.update(cx, |t, _| if t.care.busy() { LOOK_UP } else { LOOK_EVERY })
            else {
                break;
            };
            cx.background_executor().timer(every).await;
            let looked = this.update(cx, |t, cx| {
                let busy = t.heart.read(cx).is_flying();
                let says = t.care.tick(Instant::now(), busy);
                t.apply(says, cx);
            });
            if looked.is_err() {
                break;
            }
        }));
    }

    /// Turns the switch.
    pub fn set_on(&mut self, on: bool, cx: &mut Context<Self>) {
        if on == self.on {
            return;
        }
        self.on = on;
        if on {
            self.state = State::Resting;
            self.run_clock(cx);
            if self.active {
                self.start(cx);
            }
        } else {
            self.release(State::Off, cx);
            self.retry = None;
            self.clock = None;
        }
        cx.notify();
    }

    /// The window became active, or stopped being active.
    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if active == self.active {
            return;
        }
        self.active = active;
        if !self.on {
            return;
        }
        if active {
            self.rest = None;
            match self.state {
                State::Resting | State::Away => self.start(cx),
                State::Trouble(_) if self.retry.is_none() => self.arm_retry(cx),
                _ => {}
            }
        } else if self.watch.is_some() {
            self.rest = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(GRACE).await;
                this.update(cx, |t, cx| {
                    t.release(State::Resting, cx);
                    cx.notify();
                })
                .ok();
            }));
        } else {
            // Trouble: nothing to retry for until the window is back.
            self.retry = None;
        }
    }

    /// Starts a watch. Its callback runs on the watch's own thread and must not block, so it only
    /// puts the event in a channel that a task here drains.
    fn start(&mut self, cx: &mut Context<Self>) {
        self.rest = None;
        self.retry = None;
        self.state = State::Starting;
        let (tx, mut rx) = mpsc::unbounded_channel();
        self.watch = Some(Watch::start(Options::from_env(), move |e| {
            let _ = tx.send(e);
        }));
        self.pump = Some(cx.spawn(async move |this, cx| {
            while let Some(e) = rx.recv().await {
                if this.update(cx, |t, cx| t.on_event(e, cx)).is_err() {
                    break;
                }
            }
        }));
        cx.notify();
    }

    /// Drops the watch (the camera goes off) and moves to `state`.
    fn release(&mut self, state: State, cx: &mut Context<Self>) {
        if self.watch.is_some() {
            let says = self.care.unwatched(Instant::now());
            self.apply(says, cx);
        }
        self.watch = None;
        self.pump = None;
        self.rest = None;
        self.closed = None;
        self.state = state;
    }

    /// Tries again after [`RETRY`], if it is still on, active and in trouble then.
    fn arm_retry(&mut self, cx: &mut Context<Self>) {
        self.retry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RETRY).await;
            this.update(cx, |t, cx| {
                t.retry = None;
                if t.on && t.active && matches!(t.state, State::Trouble(_)) {
                    t.start(cx);
                }
            })
            .ok();
        }));
    }

    fn on_event(&mut self, e: Event, cx: &mut Context<Self>) {
        if self.watch.is_none() {
            // The one event that may still come after the watch was dropped.
            return;
        }
        let says = self.care.event(Instant::now(), &e);
        self.apply(says, cx);
        match e {
            Event::Watching => self.state = State::Watching { face: false },
            Event::Face(face) => {
                if let State::Watching { face: f } = &mut self.state {
                    *f = face;
                }
            }
            Event::Blink(_) => {
                self.closed = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(CLOSED_FOR).await;
                    this.update(cx, |t, cx| {
                        t.closed = None;
                        cx.notify();
                    })
                    .ok();
                }));
            }
            Event::Dry | Event::Rest(_) => {}
            Event::Stopped(why) => {
                // The watch's thread is done and the camera released: the pump ends by itself
                // when the channel closes.
                self.watch = None;
                self.closed = None;
                self.state = State::Trouble(why);
                if self.active {
                    self.arm_retry(cx);
                }
            }
        }
        cx.notify();
    }
}
