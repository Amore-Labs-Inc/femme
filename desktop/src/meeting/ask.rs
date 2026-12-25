//! "Record this meeting?": a small window in the middle of the screen when the user is in a call that
//! is not being recorded. It never records by itself and it never has the keyboard, so nothing
//! typed can press it. [`Calls`] says when to ask: once per call joined.
//!
//! Of a call FEMME knows a random id and whether it is on, both from the add-on (`browser/meet`,
//! [`super::names::Door`]). The ids already asked about are kept in `meetings-asked` beside
//! `meetings-send` ([`super::consent`]), so a restart in the middle of a call does not ask again.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{
    div, px, size, AnyWindowHandle, App, AppContext as _, Bounds, ClickEvent, Context, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions,
};

use super::Meeting;
use crate::eyecare::heart::{plate, CARD_W};
use crate::theme::bad;
use crate::ui;

/// A call the add-on has not spoken of for this long is over: its tab or the browser is gone. It
/// speaks every 5 s; a hidden tab may be held to once a minute.
const GONE: Duration = Duration::from_secs(75);
/// An unanswered popup is taken away after this long, and the call counts as asked.
const SHOWN_FOR: Duration = Duration::from_secs(60);
/// How many ids are kept.
const KEPT: usize = 20;
/// The window: the card and its 2 px shadow, no more, so a click beside it reaches the app below.
const WINDOW: (f32, f32) = (CARD_W + 2., 114.);

/// What to do with the popup.
#[derive(Debug, PartialEq)]
pub enum Turn {
    /// It is right as it is.
    Keep,
    /// Take it away, if one is up.
    Hide,
    /// Take away the old one, if one is up, and show this one.
    Show(u64),
}

/// What an answer to a popup comes to.
#[derive(Debug, PartialEq)]
pub enum Answer {
    Record,
    /// Dismiss, or FEMME records already.
    No,
    /// Record was clicked, but the call is over.
    CallOver,
    /// Record was clicked, but the question had run out or another popup took its place.
    TooLate,
}

/// The question on screen.
struct Up {
    /// New for every popup, so a click on an old one is not taken for the one now up.
    nr: u64,
    id: String,
    since: Instant,
}

/// The calls that are on, those the user was asked about, and the question on screen.
#[derive(Default)]
pub struct Calls {
    /// When each was last heard of, and whether the user shares the screen in it.
    on: BTreeMap<String, (Instant, bool)>,
    done: VecDeque<String>,
    up: Option<Up>,
    nr: u64,
    /// Where `done` is kept; `None` in tests.
    file: Option<PathBuf>,
}

impl Calls {
    pub fn load() -> Self {
        let file = super::consent::beside("meetings-asked");
        let kept = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok());
        Calls {
            done: kept
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect(),
            file,
            ..Calls::default()
        }
    }

    /// The add-on said that call `id` is on, or over.
    pub fn say(&mut self, id: String, on: bool, shares: bool, now: Instant) {
        if on {
            self.on.insert(id, (now, shares));
        } else {
            self.on.remove(&id);
        }
    }

    pub fn any(&self) -> bool {
        !self.on.is_empty()
    }

    fn is_on(&self, id: &str, now: Instant) -> bool {
        let at = self.on.get(id);
        at.is_some_and(|(at, _)| now.saturating_duration_since(*at) < GONE)
    }

    /// Whether to ask, and about which call. A question on screen stays until it is answered, has
    /// run out, or its call is over; another call waits for that. Whatever is on while FEMME
    /// records is dealt with: neither now nor after the recording is it asked about. While the user
    /// shares the screen in any call nothing is asked, the others would see it: it comes afterwards.
    pub fn turn(&mut self, recording: bool, now: Instant) -> Turn {
        self.on
            .retain(|_, (at, _)| now.saturating_duration_since(*at) < GONE);
        if recording {
            for id in self.on.keys().cloned().collect::<Vec<_>>() {
                self.done(&id);
            }
        }
        if self.on.values().any(|(_, shares)| *shares) {
            self.up = None;
            return Turn::Hide;
        }
        if let Some(up) = &self.up {
            let ran_out = now.saturating_duration_since(up.since) >= SHOWN_FOR;
            if !recording && !ran_out && self.on.contains_key(&up.id) {
                return Turn::Keep;
            }
            let id = up.id.clone();
            self.up = None;
            self.done(&id);
        }
        let Some(id) = self.on.keys().find(|id| !self.done.contains(id)).cloned() else {
            return Turn::Hide;
        };
        self.nr += 1;
        let (nr, since) = (self.nr, now);
        self.up = Some(Up { nr, id, since });
        Turn::Show(nr)
    }

    /// Popup `nr` was answered. An answer to a popup that is not the one on screen changes nothing.
    pub fn answer(&mut self, nr: u64, yes: bool, recording: bool, now: Instant) -> Answer {
        let late = if yes { Answer::TooLate } else { Answer::No };
        let Some(up) = self.up.take_if(|up| up.nr == nr) else {
            return late;
        };
        self.done(&up.id);
        if !yes || recording {
            Answer::No
        } else if !self.is_on(&up.id, now) {
            Answer::CallOver
        } else if now.saturating_duration_since(up.since) >= SHOWN_FOR {
            Answer::TooLate
        } else {
            Answer::Record
        }
    }

    /// The popup could not be shown: this desktop has no window for it.
    pub fn unshown(&mut self) {
        if let Some(up) = self.up.take() {
            self.done(&up.id);
        }
    }

    /// Never again for this call.
    fn done(&mut self, id: &str) {
        if self.done.iter().any(|d| d == id) {
            return;
        }
        self.done.push_back(id.to_owned());
        while self.done.len() > KEPT {
            self.done.pop_front();
        }
        if let Some(f) = &self.file {
            // not kept: it is asked once more after a restart, no harm
            let all: String = self.done.iter().map(|d| format!("{d}\n")).collect();
            std::fs::create_dir_all(f.parent().unwrap_or(f)).ok();
            std::fs::write(f, all).ok();
        }
    }
}

struct Popup {
    meeting: WeakEntity<Meeting>,
    nr: u64,
}

impl Popup {
    fn answer(&mut self, yes: bool, by: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        // a key never answers, whatever window has the keyboard
        if !matches!(by, ClickEvent::Mouse(_)) {
            return;
        }
        window.remove_window();
        let nr = self.nr;
        self.meeting.update(cx, |m, cx| m.asked(nr, yes, cx)).ok();
    }
}

impl Render for Popup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let buttons = div()
            .flex()
            .justify_end()
            .gap(px(8.))
            .child(
                ui::button("record-no", "Dismiss")
                    .h(px(26.))
                    .on_click(cx.listener(|t, e, w, cx| t.answer(false, e, w, cx))),
            )
            .child(
                ui::button_dark("record-yes", "Record")
                    .h(px(26.))
                    .on_click(cx.listener(|t, e, w, cx| t.answer(true, e, w, cx))),
            );
        div().size_full().child(div().w(px(CARD_W)).child(plate(
            "record-card",
            "RECORD THIS MEETING?",
            bad(),
            "Click Record to capture your mic and computer audio.",
            buttons,
        )))
    }
}

/// The window that never takes the keyboard from the app the user is in. `None`: this desktop has
/// none that is known not to, and nothing is shown there.
fn kind(cx: &App) -> Option<WindowKind> {
    #[cfg(target_os = "linux")]
    {
        use gpui::layer_shell::{KeyboardInteractivity, Layer, LayerShellOptions};
        match cx.compositor_name() {
            // without layer-shell (GNOME) this fails to open: an ordinary window would take the keyboard
            "Wayland" => Some(WindowKind::LayerShell(LayerShellOptions {
                namespace: "femme-ask".into(),
                layer: Layer::Overlay,
                keyboard_interactivity: KeyboardInteractivity::None,
                ..Default::default()
            })),
            // unmanaged: the window manager never gives it the focus
            "X11" => Some(WindowKind::PopUp),
            _ => None,
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cx;
        None
    }
}

/// Opens the window above everything else, on the one screen the compositor picks (the one the
/// user is at). `None`: it could not be.
pub fn open(nr: u64, meeting: WeakEntity<Meeting>, cx: &mut App) -> Option<AnyWindowHandle> {
    let kind = kind(cx)?;
    let bounds = Bounds::centered(None, size(px(WINDOW.0), px(WINDOW.1)), cx);
    let opts = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: false,
        show: true,
        kind,
        is_movable: false,
        is_resizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("femme-ask".into()),
        ..Default::default()
    };
    let opened = cx.open_window(opts, |_, cx| cx.new(|_| Popup { meeting, nr }));
    opened.map(Into::into).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    /// The call the popup on screen asks about.
    fn up(c: &Calls) -> Option<&str> {
        c.up.as_ref().map(|u| u.id.as_str())
    }

    #[test]
    fn a_call_is_asked_about_once_and_the_next_one_anew() {
        let (mut c, t) = (Calls::default(), Instant::now());
        assert_eq!(c.turn(false, t), Turn::Hide, "no call");
        c.say("b".into(), true, false, t);
        assert_eq!(c.turn(false, t), Turn::Show(1));
        c.say("b".into(), true, false, t + at(5));
        assert_eq!(c.turn(false, t + at(5)), Turn::Keep, "not answered yet");
        assert_eq!(c.answer(1, false, false, t + at(6)), Answer::No);
        c.say("b".into(), true, false, t + at(10));
        assert_eq!(c.turn(false, t + at(10)), Turn::Hide);
        c.say("b".into(), false, false, t + at(20));
        c.say("a".into(), true, false, t + at(21)); // left, and joined again
        assert_eq!(c.turn(false, t + at(21)), Turn::Show(2));
    }

    #[test]
    fn a_call_that_ends_or_falls_silent_is_not_asked_about() {
        let (mut c, t) = (Calls::default(), Instant::now());
        c.say("a".into(), true, false, t);
        c.say("a".into(), false, false, t + at(3));
        assert_eq!(c.turn(false, t + at(3)), Turn::Hide);
        c.say("b".into(), true, false, t);
        let hidden = c.turn(false, t + at(62));
        assert_eq!(hidden, Turn::Show(1), "a hidden tab speaks once a minute");
        assert_eq!(c.turn(false, t + at(76)), Turn::Hide, "the browser is gone");
        assert!(!c.any());
    }

    #[test]
    fn what_is_recorded_is_not_asked_about_afterwards_either() {
        let (mut c, t) = (Calls::default(), Instant::now());
        c.say("a".into(), true, false, t);
        assert_eq!(c.turn(true, t), Turn::Hide);
        assert_eq!(c.turn(false, t + at(1)), Turn::Hide, "after Stop");
        c.say("b".into(), true, false, t + at(2));
        assert_eq!(c.turn(false, t + at(2)), Turn::Show(1));
        // Record in the top bar with the popup up
        assert_eq!(c.turn(true, t + at(3)), Turn::Hide);
        assert_eq!(c.turn(false, t + at(4)), Turn::Hide);
    }

    #[test]
    fn a_click_on_record_after_the_call_records_nothing() {
        let (mut c, t) = (Calls::default(), Instant::now());
        c.say("a".into(), true, false, t);
        assert_eq!(c.turn(false, t), Turn::Show(1));
        c.say("a".into(), false, false, t + at(9));
        // the click comes before the popup is taken away
        assert_eq!(c.answer(1, true, false, t + at(9)), Answer::CallOver);
        c.say("b".into(), true, false, t + at(10));
        assert_eq!(c.turn(false, t + at(10)), Turn::Show(2));
        assert_eq!(c.answer(2, true, false, t + at(12)), Answer::Record);
        assert_eq!(
            c.answer(2, true, false, t + at(12)),
            Answer::TooLate,
            "twice"
        );
    }

    #[test]
    fn a_click_on_the_old_popup_leaves_the_new_one_alone() {
        let (mut c, t) = (Calls::default(), Instant::now());
        c.say("a".into(), true, false, t);
        assert_eq!(c.turn(false, t), Turn::Show(1));
        c.say("a".into(), false, false, t + at(5));
        c.say("b".into(), true, false, t + at(5));
        assert_eq!(c.turn(false, t + at(5)), Turn::Show(2));
        assert_eq!(c.answer(1, true, false, t + at(6)), Answer::TooLate);
        assert_eq!(c.answer(1, false, false, t + at(6)), Answer::No);
        assert_eq!(up(&c), Some("b"));
        assert_eq!(c.turn(false, t + at(7)), Turn::Keep);
        assert_eq!(c.answer(2, true, false, t + at(8)), Answer::Record);
    }

    #[test]
    fn a_click_after_a_minute_records_nothing_though_the_popup_is_still_there() {
        let (mut c, t) = (Calls::default(), Instant::now());
        c.say("a".into(), true, false, t);
        assert_eq!(c.turn(false, t), Turn::Show(1));
        c.say("a".into(), true, false, t + at(59));
        assert_eq!(c.turn(false, t + at(59)), Turn::Keep);
        // the next look at the clock would be at 62 s
        assert_eq!(c.answer(1, true, false, t + at(61)), Answer::TooLate);
        assert_eq!(
            c.turn(false, t + at(62)),
            Turn::Hide,
            "and it counts as asked"
        );
    }

    #[test]
    fn an_unanswered_popup_goes_after_a_minute_and_a_second_call_waits_for_it() {
        let (mut c, t) = (Calls::default(), Instant::now());
        let both = |c: &mut Calls, s| {
            c.say("a".into(), true, false, t + at(s));
            c.say("b".into(), true, false, t + at(s));
        };
        c.say("b".into(), true, false, t);
        assert_eq!(c.turn(false, t), Turn::Show(1));
        both(&mut c, 30); // "a" sorts first, and does not push "b" aside
        assert_eq!(c.turn(false, t + at(30)), Turn::Keep);
        assert_eq!(up(&c), Some("b"));
        both(&mut c, 60); // nor did it start the minute anew
        assert_eq!(c.turn(false, t + at(60)), Turn::Show(2));
        assert_eq!(up(&c), Some("a"));
        both(&mut c, 120);
        assert_eq!(c.turn(false, t + at(120)), Turn::Hide);
    }

    #[test]
    fn nothing_is_asked_while_the_user_shares_the_screen_in_any_call() {
        let (mut c, t) = (Calls::default(), Instant::now());
        c.say("b".into(), true, true, t);
        assert_eq!(c.turn(false, t), Turn::Hide);
        c.say("a".into(), true, false, t + at(1)); // another call, joined meanwhile
        assert_eq!(c.turn(false, t + at(1)), Turn::Hide);
        c.say("b".into(), true, false, t + at(9));
        assert_eq!(c.turn(false, t + at(9)), Turn::Show(1));
        assert_eq!(up(&c), Some("a"));
        // sharing begins with the popup up: it goes at once, and a click on it is too late
        c.say("b".into(), true, true, t + at(10));
        assert_eq!(c.turn(false, t + at(10)), Turn::Hide);
        assert_eq!(c.answer(1, true, false, t + at(10)), Answer::TooLate);
        c.say("b".into(), false, false, t + at(20));
        assert_eq!(c.turn(false, t + at(20)), Turn::Show(2));
        assert_eq!(up(&c), Some("a"));
        // what was recorded while sharing is not asked about after Stop
        c.say("a".into(), true, true, t + at(21));
        assert_eq!(c.turn(true, t + at(21)), Turn::Hide);
        c.say("a".into(), true, false, t + at(30));
        assert_eq!(c.turn(false, t + at(30)), Turn::Hide);
    }

    #[test]
    fn the_answer_outlives_a_restart() {
        let dir = std::env::temp_dir().join(format!("femme-asked-{}", std::process::id()));
        let file = Some(dir.join("meetings-asked"));
        let mut c = Calls {
            file: file.clone(),
            ..Calls::default()
        };
        (0..30).for_each(|i| c.done(&format!("id{i}")));
        let kept = std::fs::read_to_string(dir.join("meetings-asked")).unwrap();
        assert_eq!(kept.lines().count(), KEPT);
        assert!(kept.ends_with("id29\n"));
        std::fs::remove_dir_all(dir).ok();
    }
}
