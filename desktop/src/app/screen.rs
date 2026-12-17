//! The shell's side of an app's own screen ([`crate::appscreen`]): opening one from the apps
//! card, giving it the centre, and doing what the app asks.

use gpui::{App, Context, Window};

use super::FemmeApp;
use crate::appscreen::ScreenEvent;
use crate::frame::Centre;

impl FemmeApp {
    /// What the centre shows now: an app's screen when one is open, else what the session on
    /// show makes of it.
    pub(super) fn centre_now(&self, cx: &App) -> Centre {
        self.shown.centre_with(self.screen.read(cx).app())
    }

    /// The apps card's `open screen`: app `id`'s own screen takes the centre.
    pub(super) fn open_screen(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        crate::usage::used("app screen", cx);
        self.screen.update(cx, |s, cx| s.open(id, window, cx));
        // The keyboard goes with it: the app's keys are no use anywhere else.
        self.focus_centre(window, cx);
        cx.notify();
    }

    pub(super) fn on_screen(
        &mut self,
        ev: &ScreenEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            // The one thing an app may ask for: that app's card, over the screen.
            ScreenEvent::OpenApp(id) => {
                let id = id.clone();
                self.apps.update(cx, |a, cx| a.show(id, window, cx));
            }
            ScreenEvent::Closed => self.land_focus(window, cx),
        }
        cx.notify();
    }
}
