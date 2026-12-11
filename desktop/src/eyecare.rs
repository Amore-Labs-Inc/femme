//! Eye care: two opt-in helpers, each a switch in the `femme` menu, both off until turned on.
//!
//! - The blink reminder ([`blink`]): while FEMME is the active window the webcam is watched
//!   (`femme-blink`); when the eyes stay open past the limit with no blink, a small winged heart
//!   ([`heart`]) flies in, and it leaves the moment the person blinks. A pixel eye at the right
//!   end of the top bar says the camera is on.
//! - Screen warmth ([`warmth`]): the whole screen's colour temperature follows the clock, white by
//!   day and warm in the evening.
//!
//! The choices are kept between runs by [`prefs`].

pub mod blink;
pub mod eye;
pub mod heart;
pub mod prefs;
mod sprite;
pub mod warmth;

use gpui::{App, AppContext as _, Context, Div, Entity, Stateful, Subscription, Window};

use crate::menu::{FemmeMenu, Toggle};

/// The eye care features of one window, wired together: blinks drive the heart, the window's
/// activation drives the camera, and the menu's rows follow both switches.
pub struct EyeCare {
    /// The blink reminder.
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
        let blink = cx.new(|cx| blink::Blink::new(saved.blink, active, cx));
        let warmth = cx.new(|cx| warmth::Warmth::new(saved.warmth, cx));
        let heart = cx.new(|_| heart::Heart::new());
        let this = EyeCare {
            blink,
            warmth,
            heart,
        };
        let (b, w, h) = (this.blink.clone(), this.warmth.clone(), this.heart.clone());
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
            cx.subscribe(&b, move |_, _, ev: &blink::BlinkEvent, cx| {
                h.update(cx, |h, cx| match ev {
                    blink::BlinkEvent::Dry => h.send(cx),
                    blink::BlinkEvent::Blinked => h.blinked(cx),
                })
            }),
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

    /// Turns the blink reminder over, and keeps the choice.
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

    /// The top bar's camera eye, while the camera is on.
    pub fn indicator(&self, cx: &App) -> Option<Stateful<Div>> {
        let b = self.blink.read(cx);
        match b.state() {
            blink::State::Watching { face } => Some(eye::indicator(*face, b.eye_closed())),
            _ => None,
        }
    }
}
