//! Eye care: two opt-in helpers, each a switch in the `femme` menu, both off until turned on.
//!
//! - Eye care ([`blink`]): while FEMME is the active window the webcam is watched
//!   (`femme-blink`), and a few nudges come now and then, each at a good moment ([`care`]): a small
//!   pink winged heart ([`heart`]) whenever the eyes run dry, which stays until the person
//!   blinks; a teal one once an hour at the screen (take five away from it) and a
//!   yellow one for a blinking exercise of slow blinks, three times a day, preferably while the
//!   agent on show is working and the person waits. Those two bring a small card that says what
//!   they are, with a button to take it up and one to turn it down; unanswered, they leave by
//!   themselves. A pixel eye at the right end of the top bar says the camera is on, and turns
//!   pink while the eyes have run dry. With nobody in view for two minutes the camera goes off
//!   by itself, and comes back when the person touches the keyboard or the pointer in the window.
//! - Screen warmth ([`warmth`]): the whole screen's colour temperature follows the clock, white by
//!   day and warm in the evening.
//!
//! The choices are kept between runs by [`prefs`].

pub mod blink;
pub mod care;
pub mod eye;
pub mod heart;
pub mod prefs;
mod sprite;
pub mod warmth;

use gpui::{App, AppContext as _, Context, Div, Entity, Stateful, Subscription, Window};

use crate::menu::{FemmeMenu, Toggle};

/// The eye care features of one window, wired together: the camera's switch drives the heart, the
/// window's activation drives the camera, and the menu's rows follow both switches.
pub struct EyeCare {
    /// Eye care's camera switch.
    pub blink: Entity<blink::Blink>,
    /// The screen warmth.
    pub warmth: Entity<warmth::Warmth>,
    /// The heart's layer: the shell mounts it as the last child of its root.
    pub heart: Entity<heart::Heart>,
}

impl EyeCare {
    /// Starts what the saved choices turn on, in the view `cx` of `window`, and tells `menu` the
    /// state of both rows whenever it changes. The subscriptions belong to that view: when one of
    /// the switches changes the view redraws (the top bar's eye).
    pub fn new<T: 'static>(
        menu: &Entity<FemmeMenu>,
        window: &mut Window,
        cx: &mut Context<T>,
    ) -> (Self, Vec<Subscription>) {
        let saved = prefs::load();
        let active = window.is_window_active();
        let heart = cx.new(|_| heart::Heart::new());
        let blink = cx.new(|cx| blink::Blink::new(saved.blink, active, heart.clone(), cx));
        let warmth = cx.new(|cx| warmth::Warmth::new(saved.warmth, cx));
        let this = EyeCare {
            blink,
            warmth,
            heart,
        };
        let (b, w) = (this.blink.clone(), this.warmth.clone());
        let rows = {
            let (b, w, menu) = (b.clone(), w.clone(), menu.clone());
            move |cx: &mut App| {
                let (blink, warmth) = (b.read(cx), w.read(cx));
                let blink = Toggle {
                    on: blink.is_on(),
                    trouble: blink.trouble().map(str::to_owned),
                };
                let warmth = Toggle {
                    on: warmth.is_on(),
                    trouble: warmth.trouble().map(str::to_owned),
                };
                menu.update(cx, |m, cx| m.set_eyecare(blink, warmth, cx));
            }
        };
        rows(cx);
        let rows2 = rows.clone();
        let subs = vec![
            cx.observe(&b, move |_, _, cx| {
                rows(cx);
                cx.notify();
            }),
            cx.observe(&w, move |_, _, cx| rows2(cx)),
            cx.observe_window_activation(window, move |_, window, cx| {
                let active = window.is_window_active();
                b.update(cx, |b, cx| b.set_active(active, cx));
            }),
        ];
        (this, subs)
    }

    /// Turns eye care over, and keeps the choice.
    pub fn toggle_blink(&self, cx: &mut App) {
        self.blink.update(cx, |b, cx| b.set_on(!b.is_on(), cx));
        self.save(cx);
    }

    /// Turns the screen warmth over, and keeps the choice.
    pub fn toggle_warmth(&self, cx: &mut App) {
        self.warmth.update(cx, |w, cx| w.set_on(!w.is_on(), cx));
        self.save(cx);
    }

    fn save(&self, cx: &App) {
        prefs::save(prefs::Prefs {
            blink: self.blink.read(cx).is_on(),
            warmth: self.warmth.read(cx).is_on(),
        });
    }

    /// Whether the agent of the session on show is working: the person has sent a prompt and
    /// waits, a calm moment for an invitation. The shell says it whenever the daemon's state moves.
    pub fn set_waiting(&self, waiting: bool, cx: &mut App) {
        self.blink.update(cx, |b, cx| b.set_waiting(waiting, cx));
    }

    /// The person did something in the window (a key, the pointer moved): somebody is there. Eye
    /// care that let the camera go because nobody was in view takes it again. Cheap enough for
    /// every move of the pointer: it only looks unless that is so.
    pub fn stir(&self, cx: &mut App) {
        if self.blink.read(cx).is_away() {
            self.blink.update(cx, |b, cx| b.stir(cx));
        }
    }

    /// The top bar's camera eye, while the camera is on.
    pub fn indicator(&self, cx: &App) -> Option<Stateful<Div>> {
        let b = self.blink.read(cx);
        match b.state() {
            blink::State::Watching { face } => {
                Some(eye::indicator(*face, b.eye_closed(), b.eye_dry()))
            }
            _ => None,
        }
    }
}
