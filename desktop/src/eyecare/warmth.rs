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
    fn the_test_clock_reads_hours_and_minutes() {
        assert_eq!(parse_hhmm("21:15"), Some(21 * 60 + 15));
        assert_eq!(parse_hhmm(" 7:05 "), Some(7 * 60 + 5));
        for bad in ["", "21", "24:00", "12:60", "a:b", "-1:00"] {
            assert_eq!(parse_hhmm(bad), None, "{bad:?}");
        }
    }
}
