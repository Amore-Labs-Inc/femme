//! Who an Esc in the message box is for. Interrupting a working session (or taking its prompt
//! back) is the last thing Esc does: while anything is open or under way, Esc ends that and goes
//! no further. Only a bare Esc, with nothing to end, reaches `Composer::on_escape`'s interrupt.
//!
//! Held down, Esc repeats; the repeats are not a second press. The first press closes what was
//! open (a panel, a card, the `/` menu), the keyboard comes back to the message box, and without
//! this the repeats would interrupt the turn. Pure, so the decision is tested without gpui.
//!
//! A stop ends the session's background work too (Claude Code stops every background agent and
//! shell when an app interrupts it), so while there is any, the first Esc only says so
//! ([`Arm`]) and a second one, within [`CONFIRM`], stops.

use std::time::{Duration, Instant};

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

/// How long after the first Esc a second one stops a turn that has background work. The second
/// must also come after [`REPEAT`], or it is read as the first one held.
pub const CONFIRM: Duration = Duration::from_millis(4000);

/// What a stop would end besides the turn: `2 background agents`, `1 background shell`,
/// `3 background tasks` (mixed); `None` when there is nothing in the background.
pub fn stops_too(tasks: &[BgTask]) -> Option<String> {
    let n = tasks.len();
    if n == 0 {
        return None;
    }
    let all = |ty: &str| tasks.iter().all(|t| t.task_type == ty);
    let what = if all("local_agent") {
        "agent"
    } else if all("local_bash") {
        "shell"
    } else {
        "task"
    };
    let s = if n == 1 { "" } else { "s" };
    Some(format!("{n} background {what}{s}"))
}

/// The line under the input after a first Esc: what a second one does.
pub fn arm_line(what: &str) -> String {
    format!("esc again to stop: {what} stop too")
}

/// A stop waiting for its second Esc.
#[derive(Clone, Copy, Debug, Default)]
pub struct Arm {
    at: Option<Instant>,
}

impl Arm {
    /// An Esc that would stop a turn, at `now`, with `tasks` in the background. True: stop now
    /// (nothing in the background, or this is the second Esc within [`CONFIRM`]). False: this one
    /// only arms; the caller shows [`arm_line`].
    pub fn esc(&mut self, tasks: &[BgTask], now: Instant) -> bool {
        if tasks.is_empty() {
            self.at = None;
            return true;
        }
        if self.armed(now) {
            self.at = None;
            return true;
        }
        self.at = Some(now);
        false
    }

    /// Whether a first Esc is waiting (its line shows).
    pub fn armed(&self, now: Instant) -> bool {
        self.at
            .is_some_and(|t| now.saturating_duration_since(t) < CONFIRM)
    }

    /// Any other key, a send, another chat, the turn's end: the stop is off.
    pub fn clear(&mut self) {
        self.at = None;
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

    #[test]
    fn without_background_work_the_first_esc_stops() {
        let mut a = Arm::default();
        assert!(a.esc(&[], Instant::now()));
    }

    #[test]
    fn with_background_agents_the_first_esc_only_asks() {
        let tasks = [bg("local_agent"), bg("local_agent")];
        let mut a = Arm::default();
        let t = Instant::now();
        assert!(!a.esc(&tasks, t));
        assert!(a.armed(t));
        assert_eq!(
            arm_line(&stops_too(&tasks).unwrap()),
            "esc again to stop: 2 background agents stop too"
        );
        // a second press after the held-key window and within CONFIRM stops
        let second = t + REPEAT + Duration::from_millis(200);
        assert!(!Repeats { last: Some(t) }.key(true, second));
        assert!(a.esc(&tasks, second));
        assert!(!a.armed(second));
    }

    #[test]
    fn a_second_esc_too_late_asks_again() {
        let tasks = [bg("local_agent")];
        let mut a = Arm::default();
        let t = Instant::now();
        assert!(!a.esc(&tasks, t));
        assert!(!a.armed(t + CONFIRM));
        assert!(!a.esc(&tasks, t + CONFIRM));
        assert!(a.esc(&tasks, t + CONFIRM + REPEAT));
    }

    #[test]
    fn anything_else_clears_the_ask() {
        let tasks = [bg("local_bash")];
        let mut a = Arm::default();
        let t = Instant::now();
        assert!(!a.esc(&tasks, t));
        a.clear();
        assert!(!a.armed(t));
        assert!(!a.esc(&tasks, t + REPEAT + REPEAT));
    }

    #[test]
    fn the_line_names_what_stops() {
        assert_eq!(stops_too(&[]), None);
        assert_eq!(
            stops_too(&[bg("local_agent")]).as_deref(),
            Some("1 background agent")
        );
        assert_eq!(
            stops_too(&[bg("local_bash"), bg("local_bash")]).as_deref(),
            Some("2 background shells")
        );
        assert_eq!(
            stops_too(&[bg("local_agent"), bg("monitor_mcp"), bg("local_bash")]).as_deref(),
            Some("3 background tasks")
        );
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
