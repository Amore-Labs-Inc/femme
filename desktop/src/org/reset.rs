//! When a usage limit resets, on the user's own clock. A lead's agent runs on the box and names the
//! time there (`resets 6:50pm (UTC)`, `resets Dec 28, 5am (UTC)`); the app knows the user's zone. The
//! day is named when it is not today.

use super::model::{Org, Side, SideState};
use crate::accounts::clock::{civil_from_days, local_offset, now, parse_iso};

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const DAY: i64 = 86_400;

/// Puts the resets named in `org` on this machine's clock: why a lead could not answer, in a talk
/// and in a round.
pub(super) fn on_our_clock(org: &mut Org) {
    let now = now();
    let ours = |text: &str, at_ms: i64| local(text, at_ms / 1000, now, local_offset);
    for t in org.talks.values_mut().flatten() {
        if let Some(new) = t.why.as_deref().and_then(|w| ours(w, t.at)) {
            t.why = Some(new);
        }
    }
    for r in org.rounds.values_mut().flatten() {
        let failed = |s: &&mut Side| s.state == SideState::Failed;
        for line in r
            .sides
            .values_mut()
            .filter(failed)
            .flat_map(|s| &mut s.pitch)
        {
            if let Some(new) = ours(line, r.at) {
                *line = new;
            }
        }
    }
}

/// `text`, said at `at` and read at `now` (seconds since the epoch), with its reset time in the zone
/// `offset` knows.
/// `None` when it names none in a form that is surely understood: then it stays as it is.
fn local(text: &str, at: i64, now: i64, offset: impl Fn(i64) -> i64) -> Option<String> {
    let start = text.find("resets ")? + "resets ".len();
    let len = text[start..].find(" (UTC)")?;
    let named = &text[start..start + len];
    let (year, month, day) = civil_from_days(at.div_euclid(DAY));
    let (date, clock) = match named.split_once(", ") {
        Some((date, clock)) => (Some(date), clock),
        None => (None, named),
    };
    let (hour, min) = hour_of(clock)?;
    let when =
        |y: i64, m: u32, d: u32| parse_iso(&format!("{y:04}-{m:02}-{d:02}T{hour:02}:{min:02}:00Z"));
    let reset = match date {
        Some(date) => {
            let (name, d) = date.split_once(' ')?;
            let m = MONTHS.iter().position(|x| *x == name)? as u32 + 1;
            // said in December of a day in January
            when(year + i64::from(m < month), m, d.parse().ok()?)?
        }
        // the next time the clock shows it
        None => match when(year, month, day)? {
            t if t < at => t + DAY,
            t => t,
        },
    };
    let ours = reset + offset(reset);
    let (day, in_day) = (ours.div_euclid(DAY), ours.rem_euclid(DAY));
    let named = match day == (now + offset(now)).div_euclid(DAY) {
        true => String::new(),
        false => {
            let (_, m, d) = civil_from_days(day);
            format!("{d} {}, ", MONTHS[m as usize - 1])
        }
    };
    let (h, min) = (in_day / 3600, in_day % 3600 / 60);
    let rest = &text[start + len + " (UTC)".len()..];
    Some(format!("{}{named}{h:02}:{min:02}{rest}", &text[..start]))
}

/// `6:50pm` or `5am` as hours and minutes of the day.
fn hour_of(s: &str) -> Option<(u32, u32)> {
    let (digits, noon) = match s.strip_suffix("pm") {
        Some(d) => (d, 12),
        None => (s.strip_suffix("am")?, 0),
    };
    let (h, m) = digits.split_once(':').unwrap_or((digits, "0"));
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    ((1..=12).contains(&h) && m < 60).then_some((h % 12 + noon, m))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(iso: &str) -> i64 {
        parse_iso(iso).unwrap()
    }

    /// Said on 25 December at 09:00 UTC, read then, three hours east of it.
    fn ours(text: &str) -> Option<String> {
        let at = secs("2026-12-25T09:00:00Z");
        local(text, at, at, |_| 3 * 3600)
    }

    #[test]
    fn a_reset_reads_on_the_users_own_clock() {
        for (said, reads) in [
            (
                "5-hour limit · resets 6:50pm (UTC)",
                "5-hour limit · resets 21:50",
            ),
            ("resets 12:30pm (UTC). Wait.", "resets 15:30. Wait."),
            ("resets Dec 25, 5pm (UTC)", "resets 20:00"),
            // the day when it is not today: over midnight here, or the next time the clock shows it
            ("resets 10:50pm (UTC)", "resets 26 Dec, 01:50"),
            ("resets 5am (UTC)", "resets 26 Dec, 08:00"),
            ("resets 12am (UTC)", "resets 26 Dec, 03:00"),
            ("resets Dec 28, 5am (UTC)", "resets 28 Dec, 08:00"),
            ("resets Dec 31, 11pm (UTC)", "resets 1 Jan, 02:00"),
            ("resets Jan 2, 5:30am (UTC)", "resets 2 Jan, 08:30"),
        ] {
            assert_eq!(ours(said).as_deref(), Some(reads), "{said}");
        }
    }

    #[test]
    fn yesterdays_message_names_its_day() {
        let (said, read) = (secs("2026-12-24T15:00:00Z"), secs("2026-12-25T09:00:00Z"));
        let reads = local("resets 6:50pm (UTC)", said, read, |_| 3 * 3600);
        assert_eq!(reads.as_deref(), Some("resets 24 Dec, 21:50"));
    }

    #[test]
    fn what_is_not_surely_understood_stays_as_it_was_said() {
        for said in [
            "its process is gone",
            "resets soon (UTC)",
            "resets 25pm (UTC)",
            "resets 6:50pm",
            "resets 6:50pm (Europe/Istanbul)",
            "resets Foo 3, 5am (UTC)",
            "resets Dec 45, 5am (UTC)",
        ] {
            assert_eq!(ours(said), None, "{said}");
        }
    }

    #[test]
    fn the_zone_is_asked_for_the_reset_itself() {
        // clocks change between the message and the reset
        let (at, change) = (secs("2026-10-24T09:00:00Z"), secs("2026-10-25T01:00:00Z"));
        let zone = |t: i64| if t < change { 7200 } else { 3600 };
        let reads = local("resets Oct 26, 5am (UTC)", at, at, zone);
        assert_eq!(reads.as_deref(), Some("resets 26 Oct, 06:00"));
    }
}
