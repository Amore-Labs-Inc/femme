//! The blink reminder's switch: owns the camera watch (`femme-blink`) and says when to send a
//! heart ([`BlinkEvent::Dry`]) and when the person blinked ([`BlinkEvent::Blinked`]).
//!
//! The camera is on only while the switch is on and the FEMME window is active, plus [`GRACE`]
//! after it stops being active so a quick alt-tab does not flap it. A webcam has one user at a time
//! on Linux: a video call in another app must be able to get it.
//!
//! When the watch stops by itself (another app has the camera, no camera at all) the switch is in
//! [`State::Trouble`] and tries again every [`RETRY`] while it is on and the window active.

use std::time::Duration;

use femme_blink::{Event, Options, Watch};
use gpui::{Context, EventEmitter, Task};
use tokio::sync::mpsc;

// ponytail: watches only while FEMME is the active window; add an "everywhere" mode if asked

/// How long the camera stays on after the window stops being active.
pub const GRACE: Duration = Duration::from_secs(20);
/// How often a watch that stopped by itself is tried again.
pub const RETRY: Duration = Duration::from_secs(30);
/// How long the top bar's eye shows its closed frame after a blink.
pub const CLOSED_FOR: Duration = Duration::from_millis(150);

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
    /// The watch stopped by itself; the words say why.
    Trouble(String),
}

/// What the blink reminder tells the shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlinkEvent {
    /// The eyes have been open too long: send a heart.
    Dry,
    /// The eyes closed and opened again.
    Blinked,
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
}

impl EventEmitter<BlinkEvent> for Blink {}

impl Blink {
    /// The switch, on when `on` (the saved choice); `active` says whether the window is active now.
    pub fn new(on: bool, active: bool, cx: &mut Context<Self>) -> Self {
        let mut this = Blink {
            on: false,
            active,
            state: State::Off,
            watch: None,
            pump: None,
            rest: None,
            retry: None,
            closed: None,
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

    /// The person blinked less than [`CLOSED_FOR`] ago: the top bar's eye is shut.
    pub fn eye_closed(&self) -> bool {
        self.closed.is_some()
    }

    /// Turns the switch.
    pub fn set_on(&mut self, on: bool, cx: &mut Context<Self>) {
        if on == self.on {
            return;
        }
        self.on = on;
        if on {
            self.state = State::Resting;
            if self.active {
                self.start(cx);
            }
        } else {
            self.release(State::Off);
            self.retry = None;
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
                State::Resting => self.start(cx),
                State::Trouble(_) if self.retry.is_none() => self.arm_retry(cx),
                _ => {}
            }
        } else if self.watch.is_some() {
            self.rest = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(GRACE).await;
                this.update(cx, |t, cx| {
                    t.release(State::Resting);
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
    fn release(&mut self, state: State) {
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
        match e {
            Event::Watching => self.state = State::Watching { face: false },
            Event::Face(face) => {
                if let State::Watching { face: f } = &mut self.state {
                    *f = face;
                }
            }
            Event::Blink(_) => {
                cx.emit(BlinkEvent::Blinked);
                self.closed = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(CLOSED_FOR).await;
                    this.update(cx, |t, cx| {
                        t.closed = None;
                        cx.notify();
                    })
                    .ok();
                }));
            }
            Event::Dry => cx.emit(BlinkEvent::Dry),
            Event::Rest(_) => {}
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
