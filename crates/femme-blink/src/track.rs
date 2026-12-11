//! From "what the eyes do in this frame" to events: when a face comes and goes, when a blink ends,
//! and when the eyes have been open for the limit.

use crate::Event;

/// A face that has not been seen for this long (seconds) is gone. Shorter gaps (a hand over the
/// face, one missed detection) keep the count running.
const LOST_AFTER: f64 = 1.0;

/// What one frame shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// Until the reading of the eyes lands (next commit) only the tests make the last two.
#[allow(dead_code)]
pub(crate) enum Look {
    /// No face, or no eyes to read.
    Away,
    /// Eyes open.
    Open,
    /// Eyes closed: in a blink, or shut, or lowered to the keyboard.
    Closed,
}

/// The count of how long the eyes have been open.
pub(crate) struct Tracker {
    /// Seconds the eyes may stay open before [`Event::Dry`].
    limit: f64,
    face: bool,
    closed: bool,
    /// When a face was last seen.
    seen: f64,
    /// When the open stretch began: the last blink's end, the face's arrival, or the last `Dry`.
    open_since: f64,
}

impl Tracker {
    pub(crate) fn new(limit: f64) -> Tracker {
        Tracker {
            limit,
            face: false,
            closed: false,
            seen: 0.,
            open_since: 0.,
        }
    }

    /// One frame at `t` seconds (any clock that only moves forward).
    pub(crate) fn feed(&mut self, t: f64, look: Look, say: &mut dyn FnMut(Event)) {
        if look == Look::Away {
            if self.face && t - self.seen >= LOST_AFTER {
                self.face = false;
                self.closed = false;
                say(Event::Face(false));
            }
            return;
        }
        self.seen = t;
        if !self.face {
            self.face = true;
            self.closed = false;
            self.open_since = t;
            say(Event::Face(true));
        }
        match (self.closed, look) {
            (false, Look::Closed) => self.closed = true,
            (true, Look::Open) => {
                self.closed = false;
                self.open_since = t;
                say(Event::Blink);
            }
            _ => {}
        }
        // Closed eyes are not drying: the count only runs while they are open.
        if !self.closed && t - self.open_since >= self.limit {
            self.open_since = t;
            say(Event::Dry);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds `(seconds, look)` spans at 30 frames a second and returns `(second, event)`.
    fn run(spans: &[(f64, Look)]) -> Vec<(u32, Event)> {
        let mut tracker = Tracker::new(10.);
        let mut out = Vec::new();
        let mut frame = 0u32;
        for (seconds, look) in spans {
            for _ in 0..(seconds * 30.) as u32 {
                let t = f64::from(frame) / 30.;
                tracker.feed(t, *look, &mut |e| out.push((t as u32, e)));
                frame += 1;
            }
        }
        out
    }

    #[test]
    fn open_eyes_are_dry_at_the_limit_and_again_after_each_further_limit() {
        assert_eq!(
            run(&[(25., Look::Open)]),
            [(0, Event::Face(true)), (10, Event::Dry), (20, Event::Dry)]
        );
    }

    #[test]
    fn a_blink_starts_the_count_again() {
        assert_eq!(
            run(&[(7., Look::Open), (0.2, Look::Closed), (12., Look::Open)]),
            [(0, Event::Face(true)), (7, Event::Blink), (17, Event::Dry)]
        );
    }

    #[test]
    fn closed_eyes_never_count_as_dry() {
        assert_eq!(
            run(&[(2., Look::Open), (30., Look::Closed), (3., Look::Open)]),
            [(0, Event::Face(true)), (32, Event::Blink)]
        );
    }

    #[test]
    fn a_face_that_leaves_takes_its_count_with_it() {
        assert_eq!(
            run(&[
                (8., Look::Open),
                (3., Look::Away),
                (9., Look::Open),
                (2., Look::Open)
            ]),
            [
                (0, Event::Face(true)),
                (8, Event::Face(false)),
                (11, Event::Face(true)),
                (21, Event::Dry)
            ]
        );
    }

    #[test]
    fn a_short_gap_keeps_the_count() {
        assert_eq!(
            run(&[(6., Look::Open), (0.5, Look::Away), (5., Look::Open)]),
            [(0, Event::Face(true)), (10, Event::Dry)]
        );
    }
}
