//! Who an Esc in the message box is for. Interrupting a working session (or taking its prompt
//! back) is the last thing Esc does: while anything is open or under way, Esc ends that and goes
//! no further. Only a bare Esc, with nothing to end, reaches `Composer::on_escape`'s interrupt.
//!
//! Held down, Esc repeats; the repeats are not a second press. The first press closes what was
//! open (a panel, a card, the `/` menu), the keyboard comes back to the message box, and without
//! this the repeats would interrupt the turn. Pure, so the decision is tested without gpui.
//!
//! A stop ends only the turn. What runs in the background goes on: shells and Monitors always
//! did, and background agents do since the daemon tells Claude Code that each task can be
//! stopped on its own. So one Esc stops at once, whatever runs, and each background agent is
//! stopped by the `✕` of its chip under the transcript. When agents go on after a stop, a line
//! under the input says so for a moment ([`kept_line`], [`Kept`]).

use std::time::{Duration, Instant};

use femme_proto::rpc::Req;
use femme_proto::state::BgTask;

/// Esc presses closer together than this are one held key (or a double tap): only the first
/// counts. Longer than the usual key repeat delay (600 ms in Omarchy's Hyprland).
pub const REPEAT: Duration = Duration::from_millis(1000);

/// What is open or under way in the message box when Esc goes down, in the order Esc ends them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Open {
    /// A recording for dictation.
    pub dictating: bool,
    /// The `/model` picker.
    pub picker: bool,
    /// The `/` menu, with rows in it.
    pub menu: bool,
    /// Up/Down history browsing.
    pub browsing: bool,
    /// The router's suggestion line under the input.
    pub suggestion: bool,
    /// Text being composed in an input method, not yet written.
    pub composing: bool,
}

/// What an Esc does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Esc {
    /// Drops the dictation.
    Dictation,
    /// Closes the `/model` picker.
    Picker,
    /// Closes the `/` menu.
    Menu,
    /// Ends history browsing; the prompt shown stays in the input.
    Browse,
    /// Hides the suggestion line (the message goes out as it is).
    Suggestion,
    /// The input method drops what was being composed.
    Composing,
    /// A held Esc: nothing.
    Repeat,
    /// Interrupts the session, or takes its prompt back (`takeback::esc`), when it is working.
    Interrupt,
}

/// What Esc does with `open` showing; `repeat`: it came within [`REPEAT`] of the last Esc.
pub fn owner(open: Open, repeat: bool) -> Esc {
    if open.dictating {
        Esc::Dictation
    } else if open.picker {
        Esc::Picker
    } else if open.menu {
        Esc::Menu
    } else if open.browsing {
        Esc::Browse
    } else if open.suggestion {
        Esc::Suggestion
    } else if open.composing {
        Esc::Composing
    } else if repeat {
        Esc::Repeat
    } else {
        Esc::Interrupt
    }
}

/// The last Esc seen in the window, wherever the keyboard was, to tell a held Esc from a press.
#[derive(Debug, Default)]
pub struct Repeats {
    last: Option<Instant>,
}

impl Repeats {
    /// A key went down at `now` (`esc`: it was a bare Esc). Whether it is an Esc that follows
    /// another within [`REPEAT`], with no other key between. A held key keeps it going: each
    /// repeat moves the mark.
    pub fn key(&mut self, esc: bool, now: Instant) -> bool {
        if !esc {
            self.last = None;
            return false;
        }
        let repeat = self
            .last
            .is_some_and(|t| now.saturating_duration_since(t) < REPEAT);
        self.last = Some(now);
        repeat
    }
}

/// How long the line that says what a stop left running shows under the input.
pub const SHOWN: Duration = Duration::from_millis(4000);

/// The line under the input after a stop, with `tasks` in the background at that moment:
/// `stopped · 2 background agents keep running`. Only agents count: `None` when nothing runs or
/// only shells and Monitors do (those never stopped with a turn, so there is nothing to say).
pub fn kept_line(tasks: &[BgTask]) -> Option<String> {
    let n = tasks
        .iter()
        .filter(|t| t.task_type == "local_agent")
        .count();
    match n {
        0 => None,
        1 => Some("stopped · 1 background agent keeps running".to_owned()),
        n => Some(format!("stopped · {n} background agents keep running")),
    }
}

/// What a bare Esc that reached the turn does, with `req` what Esc means now (`takeback::esc`)
/// and `tasks` in the background: the request goes out on this first press, whatever runs
/// (nothing waits for a second Esc), along with the line to show once the turn is stopped.
/// `None`: the session is not working, Esc is not for it.
pub fn stop(req: Option<Req>, tasks: &[BgTask]) -> Option<(Req, Option<String>)> {
    req.map(|req| (req, kept_line(tasks)))
}

/// The line a stop left under the input, for [`SHOWN`]. Its text is the one of the moment of
/// the stop: an agent that ends meanwhile does not change it.
#[derive(Clone, Debug, Default)]
pub struct Kept {
    line: Option<(Instant, String)>,
}

impl Kept {
    /// A turn was stopped at `now` and `line` says what goes on.
    pub fn set(&mut self, line: String, now: Instant) {
        self.line = Some((now, line));
    }

    /// The line, while it shows.
    pub fn line(&self, now: Instant) -> Option<&str> {
        self.line
            .as_ref()
            .filter(|(at, _)| now.saturating_duration_since(*at) < SHOWN)
            .map(|(_, line)| line.as_str())
    }

    /// A send, another chat: the line goes. Whether there was one.
    pub fn clear(&mut self) -> bool {
        self.line.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bg(ty: &str) -> BgTask {
        BgTask {
            task_id: "t".into(),
            task_type: ty.into(),
            description: String::new(),
            since: 0,
        }
    }

    const SID: femme_proto::Sid = femme_proto::Id(7);

    #[test]
    fn the_line_counts_the_agents_that_keep_running() {
        assert_eq!(
            kept_line(&[bg("local_agent")]).as_deref(),
            Some("stopped · 1 background agent keeps running")
        );
        assert_eq!(
            kept_line(&[bg("local_agent"), bg("local_bash"), bg("local_agent")]).as_deref(),
            Some("stopped · 2 background agents keep running")
        );
    }

    #[test]
    fn nothing_is_said_about_shells_monitors_or_nothing() {
        assert_eq!(kept_line(&[]), None);
        assert_eq!(kept_line(&[bg("local_bash"), bg("monitor_mcp")]), None);
    }

    #[test]
    fn the_first_esc_stops_whatever_runs_in_the_background() {
        let interrupt = Req::Interrupt { sid: SID };
        let agents = [bg("local_agent"), bg("local_agent")];
        let shells = [bg("local_bash"), bg("monitor_mcp")];
        // a press, nothing open, the session working: the stop goes out on this one
        assert_eq!(owner(Open::default(), false), Esc::Interrupt);
        for tasks in [&agents[..], &shells[..], &[]] {
            let (req, _) = stop(Some(interrupt.clone()), tasks).expect("stops at once");
            assert_eq!(req, interrupt);
        }
        // only the line differs
        assert_eq!(
            stop(Some(interrupt.clone()), &agents).unwrap().1.as_deref(),
            Some("stopped · 2 background agents keep running")
        );
        assert_eq!(stop(Some(interrupt.clone()), &shells).unwrap().1, None);
        assert_eq!(stop(Some(interrupt), &[]).unwrap().1, None);
        // a take-back goes out the same way
        let back = Req::TakeBack { sid: SID };
        assert_eq!(stop(Some(back.clone()), &agents).unwrap().0, back);
        // not working: Esc is not the turn's
        assert_eq!(stop(None, &agents), None);
    }

    #[test]
    fn the_line_shows_for_a_while_and_then_goes() {
        let mut k = Kept::default();
        let t = Instant::now();
        assert_eq!(k.line(t), None);
        k.set(kept_line(&[bg("local_agent")]).unwrap(), t);
        let line = Some("stopped · 1 background agent keeps running");
        assert_eq!(k.line(t), line);
        assert_eq!(k.line(t + SHOWN - Duration::from_millis(1)), line);
        assert_eq!(k.line(t + SHOWN), None);
    }

    #[test]
    fn a_send_or_another_chat_takes_the_line_away() {
        let mut k = Kept::default();
        let t = Instant::now();
        k.set("stopped · 1 background agent keeps running".into(), t);
        assert!(k.clear());
        assert_eq!(k.line(t), None);
        assert!(!k.clear());
    }

    fn only(set: impl FnOnce(&mut Open)) -> Open {
        let mut o = Open::default();
        set(&mut o);
        o
    }

    #[test]
    fn a_bare_esc_interrupts() {
        assert_eq!(owner(Open::default(), false), Esc::Interrupt);
    }

    // One test per thing Esc closes in the message box: none of them interrupts.

    #[test]
    fn esc_drops_dictation_only() {
        assert_eq!(owner(only(|o| o.dictating = true), false), Esc::Dictation);
    }

    #[test]
    fn esc_closes_the_model_picker_only() {
        assert_eq!(owner(only(|o| o.picker = true), false), Esc::Picker);
    }

    #[test]
    fn esc_closes_the_slash_menu_only() {
        assert_eq!(owner(only(|o| o.menu = true), false), Esc::Menu);
    }

    #[test]
    fn esc_ends_history_browsing_only() {
        assert_eq!(owner(only(|o| o.browsing = true), false), Esc::Browse);
    }

    #[test]
    fn esc_hides_the_suggestion_only() {
        assert_eq!(owner(only(|o| o.suggestion = true), false), Esc::Suggestion);
    }

    #[test]
    fn esc_ends_input_method_composing_only() {
        assert_eq!(owner(only(|o| o.composing = true), false), Esc::Composing);
    }

    #[test]
    fn the_first_open_thing_goes_first() {
        let all = Open {
            dictating: true,
            picker: true,
            menu: true,
            browsing: true,
            suggestion: true,
            composing: true,
        };
        assert_eq!(owner(all, true), Esc::Dictation);
        let o = Open {
            menu: true,
            suggestion: true,
            ..Open::default()
        };
        assert_eq!(owner(o, false), Esc::Menu);
    }

    #[test]
    fn a_held_esc_does_not_interrupt() {
        assert_eq!(owner(Open::default(), true), Esc::Repeat);
    }

    #[test]
    fn held_esc_after_a_card_closed_is_all_repeats() {
        // Esc goes down on a card (which closes it), then the key repeats in the message box.
        let mut r = Repeats::default();
        let t = Instant::now();
        assert!(!r.key(true, t));
        let mut at = t + Duration::from_millis(600);
        for _ in 0..20 {
            assert!(r.key(true, at));
            assert_eq!(owner(Open::default(), true), Esc::Repeat);
            at += Duration::from_millis(25);
        }
    }

    #[test]
    fn a_second_press_later_is_a_press() {
        let mut r = Repeats::default();
        let t = Instant::now();
        assert!(!r.key(true, t));
        assert!(!r.key(true, t + REPEAT));
    }

    #[test]
    fn another_key_between_makes_a_new_press() {
        let mut r = Repeats::default();
        let t = Instant::now();
        assert!(!r.key(true, t));
        assert!(!r.key(false, t + Duration::from_millis(50)));
        assert!(!r.key(true, t + Duration::from_millis(100)));
    }
}
