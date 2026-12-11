//! Screen warmth: the whole screen's colour temperature follows the clock, 6500 K (no tint) by
//! day, ramping down to 2700 K in the evening and back up in the morning.
//!
//! Why these numbers. Melatonin suppression by light is most sensitive to short wavelengths
//! (446-477 nm: Brainard et al., J Neurosci 2001, doi:10.1523/JNEUROSCI.21-16-06405.2001). The
//! expert consensus is to keep evening light low in melanopic terms from at least 3 hours before
//! bed (Brown et al., PLoS Biol 2022, doi:10.1371/journal.pbio.3001571); with a bedtime of
//! 23:00-24:00 that window opens at 20:00-21:00, so the ramp is done by 20:30. 2700 K cuts a
//! display's melanopic output by about half at equal brightness (computed from the CIE S 026
//! toolbox) and is what GNOME Night Light uses. Colour alone is not enough to reach the consensus
//! limit (Nagare et al., Light Res Technol 2019, doi:10.1177/1477153517748189; Duraccio et al.,
//! Sleep Health 2021, doi:10.1016/j.sleh.2021.03.005), so dimming the screen in the evening still
//! matters. The 90-minute evening ramp (and the hour in the morning) is a comfort choice, not
//! from a study.
//!
//! `FEMME_WARMTH_NOW=21:15` pretends the local time is 21:15, to see (and test) the evening at
//! any hour.
//!
//! [`Warmth`] is the switch. While it is on it looks at the clock every [`LOOK_EVERY`] and sets the
//! screen through [`hypr`] when the value changed (a tint is said again at every look, so that it
//! survives a restart of hyprsunset); a jump of more than [`FADE_OVER`] (switching on or off,
//! starting FEMME in the evening) fades in steps of [`FADE_STEP`] every [`FADE_EVERY`].
//! Switching off fades back to no tint and then leaves the screen alone; quitting with it on sets
//! no tint at once, so a closed FEMME never leaves the screen orange. While it is off the screen is
//! never touched.

use std::time::Duration;

use gpui::{AppContext as _, AsyncApp, Context, Subscription, Task, WeakEntity};

pub mod hypr;

/// How often the clock is looked at while the switch is on.
pub const LOOK_EVERY: Duration = Duration::from_secs(60);
/// A change bigger than this (in kelvin) fades instead of jumping.
pub const FADE_OVER: u32 = 150;
/// The biggest step of a fade, in kelvin.
pub const FADE_STEP: u32 = 100;
/// The time between two steps of a fade: 6500 K to 2700 K takes about two seconds.
pub const FADE_EVERY: Duration = Duration::from_millis(50);

/// No tint: at or above this the screen is left as it is.
pub const DAY_K: u32 = 6500;
/// The evening's warmth.
pub const NIGHT_K: u32 = 2700;

/// The schedule: (minute of the day, kelvin), joined by straight lines.
const SCHEDULE: [(u32, u32); 6] = [
    (0, NIGHT_K),
    (6 * 60, NIGHT_K),
    (7 * 60, DAY_K),
    (19 * 60, DAY_K),
    (20 * 60 + 30, NIGHT_K),
    (24 * 60, NIGHT_K),
];

/// The colour temperature for `minute` of the local day (0 is midnight; past 1439 wraps round).
pub fn kelvin_at(minute: u32) -> u32 {
    let m = minute % (24 * 60);
    for pair in SCHEDULE.windows(2) {
        let ((m0, k0), (m1, k1)) = (pair[0], pair[1]);
        if m < m1 {
            let t = f64::from(m - m0) / f64::from(m1 - m0);
            return (f64::from(k0) + (f64::from(k1) - f64::from(k0)) * t).round() as u32;
        }
    }
    NIGHT_K
}

/// `HH:MM` as a minute of the day, for `FEMME_WARMTH_NOW`.
fn parse_hhmm(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// The minute of the local day now, or the one `FEMME_WARMTH_NOW` names.
pub fn minute_now() -> u32 {
    if let Some(m) = std::env::var("FEMME_WARMTH_NOW")
        .ok()
        .as_deref()
        .and_then(parse_hhmm)
    {
        return m;
    }
    use crate::accounts::clock;
    let now = clock::now();
    let local = now + clock::local_offset(now);
    (local.rem_euclid(86_400) / 60) as u32
}

/// The values a change from `from` to `to` goes through, `to` last: one step when the change is
/// small, else even steps of at most [`FADE_STEP`].
pub fn fade_steps(from: u32, to: u32) -> Vec<u32> {
    let diff = from.abs_diff(to);
    if diff <= FADE_OVER {
        return vec![to];
    }
    let n = diff.div_ceil(FADE_STEP);
    let (from, to) = (i64::from(from), i64::from(to));
    (1..=i64::from(n))
        .map(|i| (from + (to - from) * i / i64::from(n)) as u32)
        .collect()
}

/// The screen warmth switch.
pub struct Warmth {
    on: bool,
    /// Why the screen cannot be tinted; the switch does nothing more until it is turned again.
    trouble: Option<String>,
    /// What this switch last set the screen to; `None` while it has not touched it.
    applied: Option<u32>,
    /// The hyprsunset daemon was started once since the switch was turned on.
    started: bool,
    /// The clock loop, or the fade back to no tint; dropping it stops it.
    work: Option<Task<()>>,
    _quit: Subscription,
}

impl Warmth {
    /// The switch, on when `on` (the saved choice): then it sets the screen at once.
    pub fn new(on: bool, cx: &mut Context<Self>) -> Self {
        // A closed FEMME must not leave the screen orange: one fast process, before the app ends.
        // Also when it is off but still fading back.
        let quit = cx.on_app_quit(|t: &mut Warmth, _| {
            if t.applied.is_some_and(|k| k < DAY_K) {
                let mut started = true;
                let _ = hypr::set(&mut hypr::System, DAY_K, &mut started);
            }
            async {}
        });
        let mut this = Warmth {
            on: false,
            trouble: None,
            applied: None,
            started: false,
            work: None,
            _quit: quit,
        };
        if on {
            this.set_on(true, cx);
        }
        this
    }

    /// Whether the switch is on.
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Why it cannot do its work, while it cannot.
    pub fn trouble(&self) -> Option<&str> {
        self.trouble.as_deref()
    }

    /// Turns the switch. On: the screen follows the clock from now. Off: it fades back to no tint
    /// (if this switch had tinted it) and is left alone.
    pub fn set_on(&mut self, on: bool, cx: &mut Context<Self>) {
        if on == self.on {
            return;
        }
        self.on = on;
        self.trouble = None;
        self.started = false;
        self.work = Some(if on {
            cx.spawn(async move |this, cx| loop {
                let target = kelvin_at(minute_now());
                if fade(&this, target, cx).await.is_err() {
                    break;
                }
                cx.background_executor().timer(LOOK_EVERY).await;
            })
        } else {
            cx.spawn(async move |this, cx| {
                if this
                    .read_with(cx, |t, _| t.applied)
                    .ok()
                    .flatten()
                    .is_some()
                {
                    let _ = fade(&this, DAY_K, cx).await;
                }
                this.update(cx, |t, _| t.applied = None).ok();
            })
        });
        cx.notify();
    }
}

/// Whether the screen must be told `target` when the last thing it was told is `applied`. A tint
/// is said again at every look: hyprsunset forgets it when it restarts and when one of its own
/// profiles comes due (seen with hyprsunset 0.4.0), and the screen would then stay white until the
/// schedule next moves. No tint is said once: after that the screen is left alone.
fn must_say(applied: Option<u32>, target: u32) -> bool {
    applied != Some(target) || target < DAY_K
}

/// Takes the screen from what it was last set to towards `target`, step by step, each command on
/// a background thread. A failure while the switch is on becomes its trouble.
async fn fade(this: &WeakEntity<Warmth>, target: u32, cx: &mut AsyncApp) -> Result<(), ()> {
    let (from, mut started) = this
        .read_with(cx, |t, _| (t.applied, t.started))
        .map_err(|_| ())?;
    if !must_say(from, target) {
        return Ok(());
    }
    let steps = fade_steps(from.unwrap_or(DAY_K), target);
    let last = steps.len() - 1;
    for (i, k) in steps.into_iter().enumerate() {
        let (done, s) = cx
            .background_spawn(async move {
                let mut s = started;
                (hypr::set(&mut hypr::System, k, &mut s), s)
            })
            .await;
        started = s;
        this.update(cx, |t, cx| {
            t.started = s;
            match done {
                Ok(()) => {
                    t.applied = Some(k);
                    Ok(())
                }
                Err(why) => {
                    if t.on {
                        t.trouble = Some(why);
                        cx.notify();
                    }
                    Err(())
                }
            }
        })
        .map_err(|_| ())??;
        if i < last {
            cx.background_executor().timer(FADE_EVERY).await;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(h: u32, m: u32) -> u32 {
        kelvin_at(h * 60 + m)
    }

    #[test]
    fn the_day_is_white_and_the_night_warm() {
        assert_eq!(at(12, 0), 6500);
        assert_eq!(at(23, 0), 2700);
        assert_eq!(at(3, 0), 2700);
    }

    #[test]
    fn the_ramps_are_straight_lines() {
        assert_eq!(at(19, 45), 4600);
        assert_eq!(at(6, 30), 4600);
        // Never outside the two ends, and never rising in the evening.
        let mut last = DAY_K;
        for m in 19 * 60..=21 * 60 {
            let k = kelvin_at(m);
            assert!((NIGHT_K..=DAY_K).contains(&k));
            assert!(k <= last, "{m}: {k} after {last}");
            last = k;
        }
    }

    #[test]
    fn the_corners_land_exactly() {
        assert_eq!(at(0, 0), 2700);
        assert_eq!(at(6, 0), 2700);
        assert_eq!(at(7, 0), 6500);
        assert_eq!(at(19, 0), 6500);
        assert_eq!(at(20, 30), 2700);
        assert_eq!(at(23, 59), 2700);
        assert_eq!(kelvin_at(24 * 60), 2700, "midnight again");
        // One minute into a ramp it has moved, but only a little.
        assert!((6400..6500).contains(&at(19, 1)));
        assert!((2700..2800).contains(&at(6, 1)));
    }

    #[test]
    fn a_big_change_fades_in_small_even_steps() {
        let down = fade_steps(6500, 2700);
        assert_eq!(down.len(), 38, "about two seconds at 50 ms a step");
        assert_eq!(down.first(), Some(&6400));
        assert_eq!(down.last(), Some(&2700));
        let mut last = 6500;
        for k in &down {
            assert!(last - k <= FADE_STEP && *k < last, "{last} to {k}");
            last = *k;
        }
        let up = fade_steps(2700, 6500);
        assert_eq!(up.last(), Some(&6500));
        assert!(up
            .windows(2)
            .all(|w| w[0] < w[1] && w[1] - w[0] <= FADE_STEP));
        // An uneven change still ends exactly where it should.
        assert_eq!(fade_steps(4600, 4321).last(), Some(&4321));
    }

    #[test]
    fn a_small_change_jumps() {
        assert_eq!(fade_steps(4600, 4558), [4558]);
        assert_eq!(fade_steps(4600, 4750), [4750]);
        assert_eq!(fade_steps(6500, 6500), [6500]);
        assert_eq!(fade_steps(4600, 4751).len(), 2);
    }

    #[test]
    fn a_fade_back_ends_with_no_tint_at_all() {
        let mut sh = hypr::tests::Fake::default();
        let mut started = false;
        for k in fade_steps(3000, DAY_K) {
            hypr::set(&mut sh, k, &mut started).unwrap();
        }
        assert_eq!(sh.log.first().unwrap(), "hyprsunset temperature 3100");
        assert_eq!(sh.log.last().unwrap(), "hyprsunset identity");
        assert_eq!(sh.log.len(), 35);
        assert_eq!(sh.log.iter().filter(|l| l.ends_with("identity")).count(), 1);
    }

    #[test]
    fn a_tint_is_said_again_and_no_tint_only_once() {
        assert!(must_say(None, DAY_K), "the first look");
        assert!(must_say(Some(2800), NIGHT_K), "the schedule moved");
        assert!(
            must_say(Some(NIGHT_K), NIGHT_K),
            "hyprsunset may have forgotten"
        );
        assert!(
            !must_say(Some(DAY_K), DAY_K),
            "by day the screen is left alone"
        );
    }

    #[test]
    fn the_test_clock_reads_hours_and_minutes() {
        assert_eq!(parse_hhmm("21:15"), Some(21 * 60 + 15));
        assert_eq!(parse_hhmm(" 7:05 "), Some(7 * 60 + 5));
        for bad in ["", "21", "24:00", "12:60", "a:b", "-1:00"] {
            assert_eq!(parse_hhmm(bad), None, "{bad:?}");
        }
    }
}
