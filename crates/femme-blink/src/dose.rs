//! How often a heart is worth sending.
//!
//! One gap of ten seconds between blinks is ordinary: people reading blink about 4.5 times a
//! minute (Bentivoglio et al., Mov Disord 1997, doi:10.1002/mds.870120629), so their gaps are
//! often longer than the limit, and prompting more blinks by itself did not change how their eyes
//! felt (Portello et al., Optom Vis Sci 2013, doi:10.1097/OPX.0b013e31828f09a7). A heart at every
//! such gap would come several times a minute and soon mean nothing. What the trials that did help
//! have in common is that the prompt came now and then (Nosch et al., Optom Vis Sci 2015,
//! doi:10.1097/OPX.0000000000000654). So a heart is kept for when the eyes run dry again and
//! again, and then it is quiet for a while. The three numbers below are a choice for comfort, not
//! from a study.

use std::time::{Duration, Instant};

/// A heart is sent when the eyes have run dry this many times
pub const DRY_TIMES: usize = 3;
/// within this long (a stare counts once for every limit it lasts),
pub const DRY_WITHIN: Duration = Duration::from_secs(120);
/// and after one, none is sent for this long.
pub const QUIET_FOR: Duration = Duration::from_secs(120);

/// Decides which [`crate::Event::Dry`] is worth a heart.
#[derive(Clone, Debug, Default)]
pub struct Dose {
    /// The dry moments of the last [`DRY_WITHIN`].
    dries: Vec<Instant>,
    /// No heart before this.
    quiet_until: Option<Instant>,
}

impl Dose {
    /// A dose with nothing counted yet.
    pub fn new() -> Dose {
        Dose::default()
    }

    /// The watcher said [`crate::Event::Dry`] at `now`: whether this one is worth a heart.
    pub fn dry(&mut self, now: Instant) -> bool {
        self.dries
            .retain(|at| now.saturating_duration_since(*at) < DRY_WITHIN);
        self.dries.push(now);
        if self.dries.len() < DRY_TIMES || self.quiet_until.is_some_and(|until| now < until) {
            return false;
        }
        self.quiet_until = Some(now + QUIET_FOR);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Which of the dry moments at these seconds send a heart.
    fn hearts(seconds: &[u64]) -> Vec<u64> {
        let (start, mut dose) = (Instant::now(), Dose::new());
        seconds
            .iter()
            .copied()
            .filter(|s| dose.dry(start + Duration::from_secs(*s)))
            .collect()
    }

    #[test]
    fn the_third_dry_moment_in_two_minutes_sends_a_heart() {
        // Someone reading: a blink every thirteen seconds or so.
        assert_eq!(hearts(&[10, 23, 36]), [36]);
        // One long stare counts once for every ten seconds of it.
        assert_eq!(hearts(&[10, 20, 30]), [30]);
    }

    #[test]
    fn a_long_gap_now_and_then_sends_none() {
        assert_eq!(hearts(&[10, 100, 190, 280, 370]), [] as [u64; 0]);
    }

    #[test]
    fn after_a_heart_it_is_quiet_for_two_minutes_and_then_the_next_dry_moment_counts() {
        let reading: Vec<u64> = (1..=24).map(|i| i * 13).collect();
        // 39 s, then the first dry moment two minutes later, and so on.
        assert_eq!(hearts(&reading), [39, 169, 299]);
    }
}
