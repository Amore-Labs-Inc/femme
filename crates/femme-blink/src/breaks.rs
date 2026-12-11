//! The count of time at the screen, and when the eyes are owed a rest from it.
//!
//! Why an hour and five minutes: data-entry workers given a five-minute break in every hour that
//! had none ended their days with less eyestrain, and typed no less (Galinsky et al., Ergonomics
//! 2000, doi:10.1080/001401300184297; again in Am J Ind Med 2007, doi:10.1002/ajim.20472). The
//! better-known rule of twenty seconds every twenty minutes has not held up as well: twenty-second
//! breaks made no difference in a controlled test (Johnson and Rosenfield, Optom Vis Sci 2023,
//! doi:10.1097/OPX.0000000000001971), and the eye's focus needs half a minute or more to let go
//! of near work (Lin et al., Optom Vis Sci 2012, doi:10.1097/OPX.0b013e3182775e05).
//!
//! [`Breaks`] has no clock and no camera of its own: its owner tells it what the watcher says
//! ([`crate::Event::Rest`]), when the camera goes off, and what time it is at every call. So it
//! outlives a [`crate::Watch`] (the camera is released whenever the window is left) and is
//! tested without waiting an hour.

use std::time::{Duration, SystemTime};

/// Time at the screen after which the eyes are owed a rest.
pub const SCREEN_FOR: Duration = Duration::from_secs(60 * 60);
/// A rest: the eyes off the screen for this long in one piece. With the camera off nothing is
/// seen: a stretch shorter than this then counts as time at the screen (another window had the
/// keyboard), a longer one as a rest.
pub const REST_FOR: Duration = Duration::from_secs(5 * 60);

/// Where the eyes are, as far as is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Eyes {
    /// On the screen.
    Screen,
    /// Off it since then: nobody there, or shut.
    Resting(SystemTime),
    /// Not watched since then: the camera is off.
    Unwatched(SystemTime),
}

/// How long the eyes have been at the screen since their last rest.
#[derive(Clone, Debug)]
pub struct Breaks {
    /// Time at the screen since the last rest, up to `at`.
    screen: Duration,
    eyes: Eyes,
    at: SystemTime,
}

impl Breaks {
    /// At `now` nothing is known yet: the camera is off.
    pub fn new(now: SystemTime) -> Breaks {
        Breaks {
            screen: Duration::ZERO,
            eyes: Eyes::Unwatched(now),
            at: now,
        }
    }

    /// The watcher says the eyes are off the screen (`resting`) or on it: [`crate::Event::Rest`].
    pub fn eyes(&mut self, now: SystemTime, resting: bool) {
        self.screen = self.screen(now);
        self.at = now;
        self.eyes = match (self.eyes, resting) {
            (Eyes::Resting(since), true) => Eyes::Resting(since),
            (_, true) => Eyes::Resting(now),
            (_, false) => Eyes::Screen,
        };
    }

    /// The camera went off: from `now` nothing is seen.
    pub fn unwatched(&mut self, now: SystemTime) {
        if !matches!(self.eyes, Eyes::Unwatched(_)) {
            self.screen = self.screen(now);
            self.at = now;
            self.eyes = Eyes::Unwatched(now);
        }
    }

    /// Time at the screen since the last rest, as of `now`.
    pub fn screen(&self, now: SystemTime) -> Duration {
        let passed = |since: SystemTime| now.duration_since(since).unwrap_or_default();
        match self.eyes {
            Eyes::Screen => self.screen + passed(self.at),
            Eyes::Resting(since) if passed(since) >= REST_FOR => Duration::ZERO,
            Eyes::Resting(_) => self.screen,
            Eyes::Unwatched(since) if passed(since) >= REST_FOR => Duration::ZERO,
            Eyes::Unwatched(since) => self.screen + passed(since),
        }
    }

    /// Whether the eyes are owed a rest at `now`.
    pub fn due(&self, now: SystemTime) -> bool {
        self.screen(now) >= SCREEN_FOR
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `seconds` after the start of the test's day.
    fn at(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + seconds)
    }

    /// Minutes as seconds.
    const MIN: u64 = 60;

    /// A count that has been at the screen from second 0.
    fn at_the_screen() -> Breaks {
        let mut b = Breaks::new(at(0));
        b.eyes(at(0), false);
        b
    }

    #[test]
    fn an_hour_at_the_screen_and_a_rest_is_due() {
        let b = at_the_screen();
        assert!(!b.due(at(60 * MIN - 1)));
        assert!(b.due(at(60 * MIN)));
        assert_eq!(b.screen(at(90)), Duration::from_secs(90));
    }

    #[test]
    fn five_minutes_off_the_screen_start_the_count_again_and_two_do_not() {
        let mut b = at_the_screen();
        // Two minutes away, then back: the count goes on (the time away is not screen time).
        b.eyes(at(10 * MIN), true);
        b.eyes(at(12 * MIN), false);
        assert_eq!(b.screen(at(20 * MIN)), Duration::from_secs(18 * MIN));
        // Five: it starts again, the moment the five are over.
        b.eyes(at(20 * MIN), true);
        assert_eq!(b.screen(at(25 * MIN - 1)), Duration::from_secs(18 * MIN));
        assert_eq!(b.screen(at(25 * MIN)), Duration::ZERO);
        b.eyes(at(30 * MIN), false);
        assert_eq!(b.screen(at(31 * MIN)), Duration::from_secs(MIN));
        // Being told twice that the eyes rest does not start the rest again.
        b.eyes(at(40 * MIN), true);
        b.eyes(at(43 * MIN), true);
        assert_eq!(b.screen(at(45 * MIN)), Duration::ZERO);
    }

    #[test]
    fn a_short_time_unwatched_is_screen_time_and_a_long_one_a_rest() {
        let mut b = at_the_screen();
        b.unwatched(at(100));
        // Two minutes in another window.
        assert_eq!(b.screen(at(220)), Duration::from_secs(220));
        b.eyes(at(220), false);
        assert_eq!(b.screen(at(300)), Duration::from_secs(300));
        // Ten minutes with the camera off: gone for coffee.
        b.unwatched(at(300));
        b.unwatched(at(400));
        assert_eq!(b.screen(at(900)), Duration::ZERO);
        b.eyes(at(900), false);
        assert_eq!(b.screen(at(960)), Duration::from_secs(60));
    }

    #[test]
    fn a_clock_set_back_does_no_harm() {
        let mut b = at_the_screen();
        b.eyes(at(500), true);
        assert_eq!(b.screen(at(400)), Duration::from_secs(500));
    }
}
