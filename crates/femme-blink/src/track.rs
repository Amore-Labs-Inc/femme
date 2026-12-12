//! From "what this frame shows" to events: when a face comes and goes, when a blink ends, when
//! the eyes have been open for the limit, and when they are off the screen altogether.

use std::time::Duration;

use crate::Event;

/// A face that has not been seen for this long (seconds) is gone. Shorter gaps (a hand over the
/// face, one missed detection) keep the count running.
const LOST_AFTER: f64 = 1.0;
/// Eyes shut for this long (seconds) are resting, not blinking: no blink lasts a second.
const SHUT_AFTER: f64 = 1.0;
/// Frames further apart than this (seconds) can hide a blink, which is over in a fifth of a
/// second: a camera in a dim room slows to a few frames a second. After such a gap the count
/// starts again, so a slow camera makes the watcher quiet, not wrong. The labelled videos thinned
/// to 10 frames a second still give 98 in 100 complete blinks; at 7.5, one dry moment in ten
/// would be false (`training/README.md`).
const BLIND_AFTER: f64 = 0.12;

/// What the eyes do in one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    /// No face, or no eyes to read.
    Away,
    /// Eyes open.
    Open,
    /// Eyes closed: in a blink, or shut.
    Closed,
}

/// The count of how long the eyes have been open.
pub(crate) struct Tracker {
    /// Seconds the eyes may stay open before [`Event::Dry`].
    limit: f64,
    face: bool,
    closed: bool,
    /// When the last frame came, with a face or not.
    last: f64,
    /// When a face was last seen.
    seen: f64,
    /// When the open stretch began: the last blink's end, the face's arrival, or the last `Dry`.
    open_since: f64,
    /// When the eyes closed, while they are.
    closed_since: f64,
    /// What was last said about the eyes being off the screen; nothing before the first frame.
    resting: Option<bool>,
}

impl Tracker {
    pub(crate) fn new(limit: f64) -> Tracker {
        Tracker {
            limit,
            face: false,
            closed: false,
            last: 0.,
            seen: 0.,
            open_since: 0.,
            closed_since: 0.,
            resting: None,
        }
    }

    /// One frame at `t` seconds (any clock that only moves forward).
    pub(crate) fn feed(&mut self, t: f64, look: Look, say: &mut dyn FnMut(Event)) {
        if t - self.last > BLIND_AFTER {
            // A blink may have gone unseen.
            self.open_since = t;
        }
        self.last = t;
        if look == Look::Away {
            if self.face && t - self.seen >= LOST_AFTER {
                self.face = false;
                self.closed = false;
                say(Event::Face(false));
            }
            self.rest(!self.face, say);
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
            (false, Look::Closed) => {
                self.closed = true;
                self.closed_since = t;
            }
            (true, Look::Open) => {
                self.closed = false;
                self.open_since = t;
                let shut = Duration::from_secs_f64((t - self.closed_since).max(0.));
                say(Event::Blink(shut));
            }
            _ => {}
        }
        self.rest(self.closed && t - self.closed_since >= SHUT_AFTER, say);
        // Closed eyes are not drying: the count only runs while they are open.
        if !self.closed && t - self.open_since >= self.limit {
            self.open_since = t;
            say(Event::Dry);
        }
    }

    /// Says so when the eyes go off the screen (nobody there, or shut) and when they are back.
    /// The first frame always says which it is.
    fn rest(&mut self, off: bool, say: &mut dyn FnMut(Event)) {
        if self.resting != Some(off) {
            self.resting = Some(off);
            say(Event::Rest(off));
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

    /// What every run with a face from the first frame begins with.
    const ARRIVES: [(u32, Event); 2] = [(0, Event::Face(true)), (0, Event::Rest(false))];

    #[test]
    fn open_eyes_are_dry_at_the_limit_and_again_after_each_further_limit() {
        let said = run(&[(25., Look::Open)]);
        assert_eq!(said[..2], ARRIVES);
        assert_eq!(said[2..], [(10, Event::Dry), (20, Event::Dry)]);
    }

    #[test]
    fn a_blink_starts_the_count_again() {
        let said = run(&[(7., Look::Open), (0.2, Look::Closed), (12., Look::Open)]);
        assert_eq!(said[2], (7, Event::Blink(Duration::from_millis(200))));
        assert_eq!(said[3..], [(17, Event::Dry)]);
    }

    #[test]
    fn shut_eyes_never_count_as_dry_and_are_a_rest_after_a_second() {
        let said = run(&[(2., Look::Open), (30., Look::Closed), (3., Look::Open)]);
        assert_eq!(
            said[2..],
            [
                (3, Event::Rest(true)),
                (32, Event::Blink(Duration::from_secs(30))),
                (32, Event::Rest(false))
            ]
        );
    }

    #[test]
    fn a_face_that_leaves_is_a_rest_and_takes_its_count_with_it() {
        let said = run(&[
            (8., Look::Open),
            (3., Look::Away),
            (9., Look::Open),
            (2., Look::Open),
        ]);
        assert_eq!(
            said[2..],
            [
                (8, Event::Face(false)),
                (8, Event::Rest(true)),
                (11, Event::Face(true)),
                (11, Event::Rest(false)),
                (21, Event::Dry)
            ]
        );
    }

    #[test]
    fn a_short_gap_keeps_the_count() {
        let said = run(&[(6., Look::Open), (0.5, Look::Away), (5., Look::Open)]);
        assert_eq!(said[2..], [(10, Event::Dry)]);
    }

    #[test]
    fn frames_far_apart_start_the_count_again() {
        // Nine seconds, a stall of a quarter of a second, eleven more: a blink may hide in it.
        let before = (0..270).map(|f| f64::from(f) / 30.);
        let after = (0..330).map(|f| 9.2 + f64::from(f) / 30.);
        let mut tracker = Tracker::new(10.);
        let mut said = Vec::new();
        for t in before.chain(after) {
            tracker.feed(t, Look::Open, &mut |e| said.push((t as u32, e)));
        }
        assert_eq!(said[2..], [(19, Event::Dry)]);
    }

    #[test]
    fn a_camera_too_slow_to_see_every_blink_says_no_dry_moment() {
        /// What fifteen seconds of open eyes at `fps` frames a second say after the arrival.
        fn open_eyes_at(fps: f64) -> Vec<Event> {
            let mut tracker = Tracker::new(10.);
            let mut said = Vec::new();
            for f in 0..(15. * fps) as u32 {
                tracker.feed(f64::from(f) / fps, Look::Open, &mut |e| said.push(e));
            }
            said.split_off(2)
        }
        // A webcam in a dark room.
        assert_eq!(open_eyes_at(5.), []);
        assert_eq!(open_eyes_at(7.5), []);
        assert_eq!(open_eyes_at(10.), [Event::Dry]);
        assert_eq!(open_eyes_at(30.), [Event::Dry]);
    }

    #[test]
    fn an_empty_chair_is_a_rest_from_the_first_frame() {
        assert_eq!(
            run(&[(5., Look::Away), (1., Look::Open)]),
            [
                (0, Event::Rest(true)),
                (5, Event::Face(true)),
                (5, Event::Rest(false))
            ]
        );
    }
}
