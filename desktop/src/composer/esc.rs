//! Who an Esc in the message box is for. Interrupting a working session (or taking its prompt
//! back) is the last thing Esc does: while anything is open or under way, Esc ends that and goes
//! no further. Only a bare Esc, with nothing to end, reaches `Composer::on_escape`'s interrupt.
//!
//! Held down, Esc repeats; the repeats are not a second press. The first press closes what was
//! open (a panel, a card, the `/` menu), the keyboard comes back to the message box, and without
//! this the repeats would interrupt the turn. Pure, so the decision is tested without gpui.

use std::time::{Duration, Instant};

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

#[cfg(test)]
mod tests {
    use super::*;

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
