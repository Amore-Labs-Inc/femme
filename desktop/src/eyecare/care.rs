//! What eye care shows and when: a pure, clocked state machine. It is told what the watcher sees
//! ([`femme_blink::Event`]), when the camera goes off, whether the agent on show is working (a
//! calm moment: the person has just sent a prompt and waits), and the time at every call; it
//! answers with what the heart should do ([`Say`]). No gpui and no clock of its own, so every rule
//! below is tested without waiting an hour.
//!
//! Three nudges, each now and then, none needing a click:
//! - A blink heart when the eyes run dry again and again ([`Dose`]); between those the top bar's
//!   eye is quietly marked dry from an [`Event::Dry`] until the next blink ([`Care::dry`]).
//! - Once an hour at the screen ([`Breaks`]): the heart hovers with [`BREAK_CAPTION`] for
//!   [`BREAK_FOR`], at a calm moment (or [`CALM_WITHIN`] after it became due), then not again for
//!   [`BREAK_AGAIN`].
//! - A blinking exercise of [`SLOW_BLINKS`] slow blinks, [`EXERCISES_A_DAY`] a day, at least
//!   [`EXERCISE_GAP`] apart, never in the first [`FACE_FIRST`] of watching a face, never next to
//!   the break. Each slow blink counts one down; with none for [`SLOW_WAIT`] it floats off and is
//!   offered again no sooner than [`RE_OFFER`], and later still each time it is left undone again.
//!
//! Two clocks: the real one (an [`Instant`]: the dose, the animations' lengths, the exercise's
//! [`SLOW_WAIT`]) and the care clock, a wall time that runs `speed` times as fast as the real one
//! (`FEMME_EYECARE_SPEED`, for demos; 1 otherwise): [`Breaks`] and every wait of minutes or hours.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use femme_blink::{Breaks, Dose, Event, EXERCISES_A_DAY, SLOW_BLINK, SLOW_BLINKS};

/// The real time the break's heart hovers.
pub const BREAK_FOR: Duration = Duration::from_secs(12);
/// After the break was shown, it is not shown again for this long (care clock).
pub const BREAK_AGAIN: Duration = Duration::from_secs(20 * 60);
/// A due invitation waits this long for a calm moment, then shows anyway (care clock).
pub const CALM_WITHIN: Duration = Duration::from_secs(10 * 60);
/// Finished exercises are at least this far apart (care clock).
pub const EXERCISE_GAP: Duration = Duration::from_secs(3 * 60 * 60);
/// No exercise before the camera has watched a face this long since the start (care clock).
pub const FACE_FIRST: Duration = Duration::from_secs(20 * 60);
/// No exercise sooner than this after the break was shown (care clock).
pub const AFTER_BREAK: Duration = Duration::from_secs(5 * 60);
/// An exercise left undone is offered again no sooner than this (care clock); twice, four and at
/// most eight times as long when it is left undone again and again.
pub const RE_OFFER: Duration = Duration::from_secs(60 * 60);
/// The real time the exercise waits for a slow blink, at the offer and between two of them.
pub const SLOW_WAIT: Duration = Duration::from_secs(20);
/// Finished exercises older than this are forgotten (care clock).
const KEEP_DONE: Duration = Duration::from_secs(2 * 24 * 60 * 60);

/// The break's caption.
pub const BREAK_CAPTION: &str = "an hour at the screen · take five away from it";

/// The exercise's caption with `left` slow blinks to go.
pub fn exercise_caption(left: u32) -> String {
    if left == SLOW_BLINKS {
        format!("{SLOW_BLINKS} slow blinks · close, squeeze, open")
    } else {
        format!("{left} to go · close, squeeze, open")
    }
}

/// What the heart should do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Say {
    /// Send a blink heart.
    Heart,
    /// The person blinked: a blink heart on screen pops.
    Blinked,
    /// Show the captioned heart with these words.
    Invite(String),
    /// The captioned heart's words change.
    Caption(String),
    /// The captioned heart pops: the exercise is done.
    Done,
    /// The captioned heart floats off.
    Leave,
}

/// The captioned heart on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Up {
    /// The hourly break, shown at this real time.
    Break { since: Instant },
    /// The exercise with `left` slow blinks to go; the last slow blink (or the offer) was at `since`.
    Exercise { left: u32, since: Instant },
}

/// The state machine.
pub struct Care {
    /// The real and the care clock agree here.
    start: (Instant, SystemTime),
    /// How fast the care clock runs.
    speed: f64,
    /// The machine's time zone, seconds east of UTC (the local day of an exercise).
    utc_offset: i64,
    dose: Dose,
    breaks: Breaks,
    watching: bool,
    face: bool,
    resting: bool,
    dry: bool,
    calm: bool,
    /// Care-clock time a face was in view, before `seen_since`.
    seen: Duration,
    seen_since: Option<SystemTime>,
    break_due: Option<SystemTime>,
    break_quiet: Option<SystemTime>,
    exercise_due: Option<SystemTime>,
    exercise_wait: Option<SystemTime>,
    /// Exercises left undone in a row.
    undone: u32,
    /// Finished exercises, unix seconds (care clock).
    done: Vec<u64>,
    up: Option<Up>,
}

fn unix(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn since(t: SystemTime, earlier: SystemTime) -> Duration {
    t.duration_since(earlier).unwrap_or_default()
}

impl Care {
    /// A machine started at `now` (wall time `wall`), its care clock `speed` times as fast, in a
    /// zone `utc_offset` seconds east of UTC, with the exercises finished at `done` (unix seconds).
    pub fn new(
        now: Instant,
        wall: SystemTime,
        speed: f64,
        utc_offset: i64,
        done: Vec<u64>,
    ) -> Care {
        let mut care = Care {
            start: (now, wall),
            speed: if speed.is_finite() && speed > 0. {
                speed
            } else {
                1.
            },
            utc_offset,
            dose: Dose::new(),
            breaks: Breaks::new(wall),
            watching: false,
            face: false,
            resting: false,
            dry: false,
            calm: false,
            seen: Duration::ZERO,
            seen_since: None,
            break_due: None,
            break_quiet: None,
            exercise_due: None,
            exercise_wait: None,
            undone: 0,
            done,
            up: None,
        };
        care.prune(wall);
        care
    }

    /// The care clock at the real time `now`.
    pub fn clock(&self, now: Instant) -> SystemTime {
        self.start.1
            + now
                .saturating_duration_since(self.start.0)
                .mul_f64(self.speed)
    }

    /// The eyes ran dry and have not blinked since: the top bar's eye is marked.
    pub fn dry(&self) -> bool {
        self.dry
    }

    /// A captioned heart is on screen (its clock wants a look every second).
    pub fn busy(&self) -> bool {
        self.up.is_some()
    }

    /// The finished exercises, unix seconds of the care clock.
    pub fn done(&self) -> &[u64] {
        &self.done
    }

    /// A face is in view now.
    fn present(&self) -> bool {
        self.watching && self.face && !self.resting
    }

    /// Care-clock time a face has been in view, as of `t`.
    fn seen(&self, t: SystemTime) -> Duration {
        self.seen + self.seen_since.map_or(Duration::ZERO, |s| since(t, s))
    }

    /// Follows whether a face is in view, after a change.
    fn follow_seen(&mut self, t: SystemTime) {
        let face = self.watching && self.face;
        match (face, self.seen_since) {
            (true, None) => self.seen_since = Some(t),
            (false, Some(s)) => {
                self.seen += since(t, s);
                self.seen_since = None;
            }
            _ => {}
        }
    }

    fn prune(&mut self, t: SystemTime) {
        let oldest = unix(t).saturating_sub(KEEP_DONE.as_secs());
        self.done.retain(|d| *d >= oldest);
    }

    fn day(&self, unix: u64) -> i64 {
        (unix as i64 + self.utc_offset).div_euclid(86_400)
    }

    /// The watcher said `e` at `now`.
    pub fn event(&mut self, now: Instant, e: &Event) -> Vec<Say> {
        let t = self.clock(now);
        let mut out = Vec::new();
        match e {
            Event::Watching => self.watching = true,
            Event::Face(face) => {
                self.face = *face;
                if !face {
                    self.dry = false;
                }
            }
            Event::Blink(shut) => {
                self.dry = false;
                out.push(Say::Blinked);
                if let Some(Up::Exercise { left, since }) = &mut self.up {
                    if *shut >= SLOW_BLINK {
                        *left -= 1;
                        *since = now;
                        if *left == 0 {
                            self.up = None;
                            self.undone = 0;
                            self.done.push(unix(t));
                            self.prune(t);
                            out.push(Say::Done);
                        } else {
                            out.push(Say::Caption(exercise_caption(*left)));
                        }
                    }
                }
            }
            Event::Dry => {
                self.dry = true;
                if self.dose.dry(now) && self.up.is_none() {
                    out.push(Say::Heart);
                }
            }
            Event::Rest(resting) => {
                self.breaks.eyes(t, *resting);
                self.resting = *resting;
                if *resting {
                    self.dry = false;
                    if matches!(self.up, Some(Up::Break { .. })) {
                        self.up = None;
                        out.push(Say::Leave);
                    }
                }
            }
            Event::Stopped(_) => return self.unwatched(now),
        }
        self.follow_seen(t);
        out
    }

    /// An exercise was left undone at `t`: the next offer waits [`RE_OFFER`], and twice as long
    /// for each further one left undone in a row (one, two, four, eight hours). An invitation
    /// that is not taken should come less often, not as often.
    fn put_off(&mut self, t: SystemTime) {
        self.exercise_wait = Some(t + RE_OFFER * (1 << self.undone.min(3)));
        self.undone += 1;
    }

    /// The camera went off at `now` (the watch was dropped, or stopped by itself).
    pub fn unwatched(&mut self, now: Instant) -> Vec<Say> {
        let t = self.clock(now);
        self.breaks.unwatched(t);
        self.watching = false;
        self.face = false;
        self.resting = false;
        self.dry = false;
        self.follow_seen(t);
        match self.up.take() {
            Some(Up::Exercise { .. }) => {
                self.put_off(t);
                vec![Say::Leave]
            }
            Some(Up::Break { .. }) => vec![Say::Leave],
            None => Vec::new(),
        }
    }

    /// The agent on show started (`true`) or stopped working: a calm moment begins or ends.
    /// `heart_busy`: a heart is on screen.
    pub fn set_calm(&mut self, now: Instant, calm: bool, heart_busy: bool) -> Vec<Say> {
        self.calm = calm;
        if calm {
            self.tick(now, heart_busy)
        } else {
            Vec::new()
        }
    }

    /// Whether an exercise may be offered at `t`, all but the face in view and the calm moment.
    fn exercise_ready(&self, t: SystemTime) -> bool {
        let today = self.day(unix(t));
        let done_today = self.done.iter().filter(|d| self.day(**d) == today).count();
        let last_long_ago = self
            .done
            .iter()
            .max()
            .is_none_or(|last| unix(t) >= last + EXERCISE_GAP.as_secs());
        done_today < EXERCISES_A_DAY
            && last_long_ago
            && self.seen(t) >= FACE_FIRST
            && self.exercise_wait.is_none_or(|w| t >= w)
            && self.break_due.is_none()
    }

    /// A look at the clocks at `now`: what is due, and whether to show it. `heart_busy`: a heart
    /// is on screen (an invitation waits until it is gone).
    pub fn tick(&mut self, now: Instant, heart_busy: bool) -> Vec<Say> {
        let t = self.clock(now);
        match self.up {
            Some(Up::Break { since }) if now.saturating_duration_since(since) >= BREAK_FOR => {
                self.up = None;
                return vec![Say::Leave];
            }
            Some(Up::Exercise { since, .. })
                if now.saturating_duration_since(since) >= SLOW_WAIT =>
            {
                self.up = None;
                self.put_off(t);
                return vec![Say::Leave];
            }
            Some(_) => return Vec::new(),
            None => {}
        }
        let break_due = self.breaks.due(t) && self.break_quiet.is_none_or(|q| t >= q);
        self.break_due = match (break_due, self.break_due) {
            (false, _) => None,
            (true, None) => Some(t),
            (true, due) => due,
        };
        self.exercise_due = match (self.exercise_ready(t), self.exercise_due) {
            (false, _) => None,
            (true, None) => Some(t),
            (true, due) => due,
        };
        if heart_busy || !self.present() {
            return Vec::new();
        }
        let ripe = |due: SystemTime| self.calm || since(t, due) >= CALM_WITHIN;
        if self.break_due.is_some_and(ripe) {
            self.up = Some(Up::Break { since: now });
            self.break_due = None;
            self.break_quiet = Some(t + BREAK_AGAIN);
            let after = t + AFTER_BREAK;
            self.exercise_wait = Some(self.exercise_wait.map_or(after, |w| w.max(after)));
            self.exercise_due = None;
            return vec![Say::Invite(BREAK_CAPTION.into())];
        }
        if self.exercise_due.is_some_and(ripe) {
            self.up = Some(Up::Exercise {
                left: SLOW_BLINKS,
                since: now,
            });
            self.exercise_due = None;
            return vec![Say::Invite(exercise_caption(SLOW_BLINKS))];
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: u64 = 60;

    /// A test's machine and its real clock.
    struct T {
        care: Care,
        t0: Instant,
        now: Instant,
    }

    impl T {
        /// Speed 1, UTC, nothing done; the wall clock starts at 08:00 of a day.
        fn new() -> T {
            T::with(1., Vec::new())
        }

        /// Three exercises already done today: only the break is left to come.
        fn no_exercise() -> T {
            let wall = unix(T::new().care.clock(Instant::now()));
            T::with(1., vec![wall - 300, wall - 200, wall - 100])
        }

        fn with(speed: f64, done: Vec<u64>) -> T {
            let t0 = Instant::now();
            let wall = UNIX_EPOCH + Duration::from_secs(1_800_000_000 / 86_400 * 86_400 + 8 * 3600);
            T {
                care: Care::new(t0, wall, speed, 0, done),
                t0,
                now: t0,
            }
        }

        fn at(&mut self, secs: u64) -> &mut Self {
            self.now = self.t0 + Duration::from_secs(secs);
            self
        }

        fn ev(&mut self, e: Event) -> Vec<Say> {
            self.care.event(self.now, &e)
        }

        fn tick(&mut self) -> Vec<Say> {
            self.care.tick(self.now, false)
        }

        fn calm(&mut self, calm: bool) -> Vec<Say> {
            self.care.set_calm(self.now, calm, false)
        }

        /// The camera sees a face at the screen.
        fn face(&mut self) {
            self.ev(Event::Watching);
            self.ev(Event::Face(true));
            self.ev(Event::Rest(false));
        }

        fn unix_now(&self) -> u64 {
            unix(self.care.clock(self.now))
        }

        /// Ticks every ten seconds from `from` up to `to` (seconds), and returns the first
        /// non-empty answer with its time.
        fn ticks(&mut self, from: u64, to: u64) -> Option<(u64, Vec<Say>)> {
            let mut s = from;
            while s <= to {
                let out = self.at(s).tick();
                if !out.is_empty() {
                    return Some((s, out));
                }
                s += 10;
            }
            None
        }
    }

    fn invite_break() -> Vec<Say> {
        vec![Say::Invite(BREAK_CAPTION.into())]
    }

    fn invite_exercise() -> Vec<Say> {
        vec![Say::Invite(exercise_caption(SLOW_BLINKS))]
    }

    #[test]
    fn the_third_dry_moment_sends_a_heart_and_each_one_marks_the_eye() {
        let mut t = T::new();
        t.face();
        assert_eq!(t.at(10).ev(Event::Dry), []);
        assert!(t.care.dry());
        t.at(12).ev(Event::Blink(Duration::from_millis(200)));
        assert!(!t.care.dry(), "a blink ends the mark");
        assert_eq!(t.at(22).ev(Event::Dry), []);
        assert_eq!(t.at(32).ev(Event::Dry), [Say::Heart]);
        // Then quiet for two minutes, while the mark still follows every dry moment.
        assert_eq!(t.at(42).ev(Event::Dry), []);
        assert!(t.care.dry());
        assert_eq!(
            t.at(43).ev(Event::Blink(Duration::from_millis(200))),
            [Say::Blinked]
        );
    }

    #[test]
    fn the_dry_mark_ends_when_the_face_goes_or_the_eyes_rest_or_the_camera_stops() {
        let mut t = T::new();
        t.face();
        for end in [
            Event::Face(false),
            Event::Rest(true),
            Event::Stopped("gone".into()),
        ] {
            t.face();
            t.ev(Event::Dry);
            assert!(t.care.dry());
            t.ev(end.clone());
            assert!(!t.care.dry(), "{end:?}");
        }
        t.face();
        t.ev(Event::Dry);
        t.care.unwatched(t.now);
        assert!(!t.care.dry());
    }

    #[test]
    fn the_break_waits_for_a_calm_moment_then_shows_and_not_again_for_twenty_minutes() {
        let mut t = T::no_exercise();
        t.face();
        assert_eq!(t.ticks(0, 60 * MIN - 10), None, "not before the hour");
        // Due at the hour, held: nobody is waiting on the agent.
        assert_eq!(t.at(60 * MIN).tick(), []);
        assert_eq!(t.at(63 * MIN).tick(), []);
        // The agent starts working: the break shows at once.
        assert_eq!(t.at(64 * MIN).calm(true), invite_break());
        assert!(t.care.busy());
        // It hovers twelve seconds, then floats off.
        assert_eq!(t.at(64 * MIN + 11).tick(), []);
        assert_eq!(t.at(64 * MIN + 12).tick(), [Say::Leave]);
        // Still at the screen, still calm: nothing for twenty minutes, then the same again.
        assert_eq!(t.ticks(64 * MIN + 20, 84 * MIN - 10), None);
        assert_eq!(t.at(84 * MIN).tick(), invite_break());
    }

    #[test]
    fn with_no_calm_moment_the_break_shows_ten_minutes_after_it_became_due() {
        let mut t = T::no_exercise();
        t.face();
        let (at, out) = t.ticks(0, 80 * MIN).unwrap();
        assert_eq!((at, out), (70 * MIN, invite_break()));
    }

    #[test]
    fn the_break_goes_at_once_when_the_person_leaves_and_needs_them_there_to_show() {
        let mut t = T::no_exercise();
        t.face();
        t.at(60 * MIN).tick();
        t.at(60 * MIN + 5).ev(Event::Rest(true));
        assert_eq!(t.at(60 * MIN + 10).calm(true), [], "nobody there");
        t.at(61 * MIN).ev(Event::Rest(false));
        assert_eq!(t.at(61 * MIN).tick(), invite_break());
        assert_eq!(t.at(61 * MIN + 3).ev(Event::Rest(true)), [Say::Leave]);
        assert!(!t.care.busy());
        // Five minutes away: the count starts again, nothing is due.
        t.at(66 * MIN + 5).ev(Event::Rest(false));
        assert_eq!(t.ticks(66 * MIN + 10, 100 * MIN), None);
    }

    #[test]
    fn no_blink_heart_during_an_invitation_and_none_shows_over_a_flying_heart() {
        let mut t = T::no_exercise();
        t.face();
        // A heart is on screen: the break waits.
        let now = t.at(60 * MIN).now;
        assert_eq!(t.care.set_calm(now, true, true), []);
        assert_eq!(t.care.tick(t.now, true), []);
        assert_eq!(t.at(60 * MIN + 10).tick(), invite_break());
        for s in [11, 12, 13] {
            assert_eq!(t.at(60 * MIN + s).ev(Event::Dry), [], "dry {s}");
        }
        assert!(t.care.dry(), "the eye is still marked");
    }

    /// A machine that has watched a face for twenty minutes, at 08:20.
    fn warmed_up() -> T {
        let mut t = T::new();
        t.face();
        assert_eq!(
            t.ticks(0, 20 * MIN - 10),
            None,
            "no exercise to greet people"
        );
        t
    }

    #[test]
    fn the_exercise_comes_after_twenty_minutes_of_a_face_at_a_calm_moment() {
        let mut t = warmed_up();
        assert_eq!(t.at(20 * MIN).tick(), []);
        assert_eq!(t.at(21 * MIN).calm(true), invite_exercise());
    }

    #[test]
    fn time_without_a_face_does_not_count_towards_the_first_twenty_minutes() {
        let mut t = T::new();
        t.face();
        t.at(10 * MIN).ev(Event::Face(false));
        t.at(15 * MIN).ev(Event::Face(true));
        t.at(24 * MIN).calm(true);
        assert_eq!(t.at(24 * MIN + 50).tick(), []);
        assert_eq!(t.at(25 * MIN).tick(), invite_exercise());
    }

    #[test]
    fn with_no_calm_moment_the_exercise_shows_ten_minutes_after_it_became_due() {
        let mut t = warmed_up();
        assert_eq!(
            t.ticks(20 * MIN, 40 * MIN),
            Some((30 * MIN, invite_exercise()))
        );
    }

    #[test]
    fn slow_blinks_count_it_down_and_quick_ones_do_nothing() {
        let mut t = warmed_up();
        t.at(20 * MIN).calm(true);
        let mut s = 20 * MIN;
        assert_eq!(
            t.at(s + 1).ev(Event::Blink(Duration::from_millis(250))),
            [Say::Blinked]
        );
        for left in (1..SLOW_BLINKS).rev() {
            s += 15;
            assert_eq!(
                t.at(s).ev(Event::Blink(Duration::from_millis(1500))),
                [Say::Blinked, Say::Caption(exercise_caption(left))]
            );
            assert_eq!(t.at(s + 10).tick(), []);
        }
        assert_eq!(exercise_caption(12), "12 to go · close, squeeze, open");
        // Its eyes shut a second: rest, as far as the watcher knows, but it stays.
        assert_eq!(t.at(s + 16).ev(Event::Rest(true)), []);
        t.at(s + 17).ev(Event::Rest(false));
        assert_eq!(
            t.at(s + 18).ev(Event::Blink(SLOW_BLINK)),
            [Say::Blinked, Say::Done]
        );
        assert!(!t.care.busy());
        assert_eq!(t.care.done(), [t.unix_now()]);
    }

    #[test]
    fn with_no_slow_blink_for_twenty_seconds_it_leaves_and_comes_back_an_hour_later() {
        let mut t = warmed_up();
        t.at(20 * MIN).calm(true);
        assert_eq!(t.at(20 * MIN + 19).tick(), []);
        assert_eq!(t.at(20 * MIN + 20).tick(), [Say::Leave]);
        assert_eq!(t.care.done(), [] as [u64; 0]);
        let back = t.care.clock(t.now) + RE_OFFER;
        assert_eq!(t.care.exercise_wait, Some(back));
        assert_eq!(t.ticks(20 * MIN + 30, 60 * MIN - 10), None);
        assert!(!t.care.exercise_ready(back - Duration::from_secs(1)));
        // Begun, then abandoned: twenty seconds after the last slow blink.
        let mut t = warmed_up();
        t.at(20 * MIN).calm(true);
        t.at(20 * MIN + 15).ev(Event::Blink(Duration::from_secs(2)));
        assert_eq!(t.at(20 * MIN + 30).tick(), []);
        assert_eq!(t.at(20 * MIN + 35).tick(), [Say::Leave]);
    }

    #[test]
    fn an_exercise_left_undone_again_and_again_is_offered_less_and_less_often() {
        let mut t = warmed_up();
        t.at(20 * MIN).calm(true);
        t.at(20 * MIN + 20).tick();
        let now = t.care.clock(t.now);
        assert_eq!(t.care.exercise_wait, Some(now + RE_OFFER));
        // Left again: two hours, four, eight, and never longer.
        for hours in [2, 4, 8, 8] {
            t.care.put_off(now);
            assert_eq!(t.care.exercise_wait, Some(now + RE_OFFER * hours));
        }
        // One that is done starts the waits again at an hour.
        t.care.exercise_wait = None;
        assert_eq!(t.at(21 * MIN).calm(true), invite_exercise());
        for i in 0..u64::from(SLOW_BLINKS) {
            t.at(21 * MIN + 2 * i + 2).ev(Event::Blink(SLOW_BLINK));
        }
        assert_eq!(t.care.done().len(), 1);
        assert_eq!(t.care.undone, 0);
    }

    #[test]
    fn the_break_goes_first_and_the_exercise_waits_five_minutes_after_it() {
        let mut t = T::new();
        t.face();
        // The exercise is due from 08:20, shows by its ten-minute limit at 08:30, and is left
        // undone: it may come back at 09:30:20.
        assert_eq!(t.ticks(0, 40 * MIN), Some((30 * MIN, invite_exercise())));
        t.at(30 * MIN + 20).tick();
        // An hour later both are due: the break shows, the exercise waits.
        t.at(60 * MIN).tick();
        assert_eq!(t.at(90 * MIN + 20).calm(true), invite_break());
        assert_eq!(t.at(90 * MIN + 40).tick(), [Say::Leave]);
        assert_eq!(t.ticks(90 * MIN + 50, 95 * MIN + 10), None);
        assert_eq!(t.at(95 * MIN + 30).tick(), invite_exercise());
    }

    #[test]
    fn three_a_day_three_hours_apart() {
        let mut t = warmed_up();
        let now = t.at(20 * MIN).unix_now();
        // One done two hours ago: not yet.
        let mut t = T::with(1., vec![now - 2 * 3600]);
        t.face();
        t.at(20 * MIN).calm(true);
        assert_eq!(t.ticks(20 * MIN, 59 * MIN), None);
        assert_eq!(t.at(60 * MIN).tick(), invite_break());
        // Three done today: no more.
        let mut t = T::with(
            1.,
            vec![now - 8 * 3600 + 60, now - 7 * 3600, now - 4 * 3600],
        );
        t.face();
        t.at(20 * MIN).calm(true);
        assert_eq!(t.ticks(20 * MIN, 59 * MIN), None);
        // Three done, but one of them yesterday: offered.
        let mut t = T::with(1., vec![now - 9 * 3600, now - 7 * 3600, now - 4 * 3600]);
        t.face();
        assert_eq!(t.at(20 * MIN).calm(true), invite_exercise());
    }

    #[test]
    fn the_speed_runs_the_care_clock_but_not_the_dose_or_the_slow_wait() {
        let mut t = T::with(120., Vec::new());
        t.face();
        // An hour of the care clock in thirty seconds.
        let (at, out) = t.ticks(0, 60).unwrap();
        assert_eq!(
            out,
            invite_exercise(),
            "20 min of face in 10 s, 10 min more in 5"
        );
        assert_eq!(at, 20);
        assert_eq!(t.at(39).tick(), []);
        assert_eq!(
            t.at(40).tick(),
            [Say::Leave],
            "the slow wait is twenty real seconds"
        );
    }

    #[test]
    fn camera_off_counts_as_unwatched_and_takes_the_heart_away() {
        let mut t = warmed_up();
        t.at(20 * MIN).calm(true);
        assert!(t.care.busy());
        assert_eq!(t.care.unwatched(t.now), [Say::Leave]);
        assert!(!t.care.busy());
        // Not offered again at once.
        t.face();
        assert_eq!(t.at(25 * MIN).tick(), []);
    }

    #[test]
    fn old_exercises_are_forgotten() {
        let t = T::with(1., vec![1, 2]);
        assert_eq!(t.care.done(), [] as [u64; 0]);
    }
}
