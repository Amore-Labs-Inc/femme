//! Dates as the mail and calendar panels write them. Times are ms since the epoch; `offset` is the
//! local zone's distance east of UTC in seconds (`accounts::clock::local_offset`).

use femme_proto::rpc::CalEvent;

const DAY_MS: i64 = 86_400_000;
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// Now, in ms since the epoch.
pub fn now_ms() -> i64 {
    crate::accounts::clock::now() * 1000
}

/// The local zone's offset at `ms`, in seconds.
pub fn offset_at(ms: i64) -> i64 {
    crate::accounts::clock::local_offset(ms.div_euclid(1000))
}

/// The local day `ms` falls on, as days since 1970-01-01.
pub fn day_of(ms: i64, offset: i64) -> i64 {
    (ms + offset * 1000).div_euclid(DAY_MS)
}

/// The instant local day `day` starts.
pub fn day_start(day: i64, offset: i64) -> i64 {
    day * DAY_MS - offset * 1000
}

/// (year, month 1-12, day 1-31) of a day number (Howard Hinnant's `civil_from_days`).
fn civil(days: i64) -> (i64, usize, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as usize;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn weekday(day: i64) -> &'static str {
    // 1970-01-01 was a Thursday.
    WEEKDAYS[(day + 4).rem_euclid(7) as usize]
}

/// `09:05`, local.
pub fn clock(ms: i64, offset: i64) -> String {
    let in_day = (ms + offset * 1000).rem_euclid(DAY_MS) / 60_000;
    format!("{:02}:{:02}", in_day / 60, in_day % 60)
}

/// A mail's date in its list row: `5m` within the hour, `14:05` today, `yesterday`, the weekday in
/// the last week, `Dec 3` this year, `Dec 3 2025` before.
pub fn mail_date(ms: i64, now: i64, offset: i64) -> String {
    let age = now - ms;
    if (0..3_600_000).contains(&age) {
        return format!("{}m", (age / 60_000).max(1));
    }
    let (day, today) = (day_of(ms, offset), day_of(now, offset));
    let (y, m, d) = civil(day);
    match today - day {
        0 => clock(ms, offset),
        1 => "yesterday".into(),
        2..=6 => weekday(day).into(),
        _ if civil(today).0 == y => format!("{} {d}", MONTHS[m - 1]),
        _ => format!("{} {d} {y}", MONTHS[m - 1]),
    }
}

/// An agenda day's heading: `today · Wed Dec 16`, `tomorrow · Thu Dec 17`, `Fri Dec 18`.
pub fn day_heading(day: i64, today: i64) -> String {
    let (_, m, d) = civil(day);
    let date = format!("{} {} {d}", weekday(day), MONTHS[m - 1]);
    match day - today {
        0 => format!("today · {date}"),
        1 => format!("tomorrow · {date}"),
        _ => date,
    }
}

/// The days `[first, last]` an event touches. An all-day event's bounds are midnights (UTC or
/// local, whichever the daemon used): half a day added before flooring lands on the right date for
/// either, in any zone. Its end, like a timed event's, is exclusive.
pub fn days_of(ev: &CalEvent, offset: i64) -> (i64, i64) {
    if ev.all_day {
        let half = DAY_MS / 2;
        let first = (ev.start + half).div_euclid(DAY_MS);
        let end = (ev.end + half).div_euclid(DAY_MS);
        (first, (end - 1).max(first))
    } else {
        let first = day_of(ev.start, offset);
        let last = day_of((ev.end - 1).max(ev.start), offset);
        (first, last)
    }
}

/// An event's time on `day`: `all day`, `09:30–10:00`, or for one that runs over midnight its
/// part of that day (`from 22:00`, `until 02:00`, `all day`).
pub fn span(ev: &CalEvent, day: i64, offset: i64) -> String {
    if ev.all_day {
        return "all day".into();
    }
    let (first, last) = days_of(ev, offset);
    match (day == first, day == last) {
        (true, true) => format!("{}–{}", clock(ev.start, offset), clock(ev.end, offset)),
        (true, false) => format!("from {}", clock(ev.start, offset)),
        (false, true) => format!("until {}", clock(ev.end, offset)),
        (false, false) => "all day".into(),
    }
}

/// `days` agenda days from `today`, each with the events that touch it: all-day ones first, then by
/// start. Days with nothing on them are left out.
pub fn agenda(
    events: &[CalEvent],
    today: i64,
    days: i64,
    offset: i64,
) -> Vec<(i64, Vec<&CalEvent>)> {
    (today..today + days)
        .filter_map(|day| {
            let mut on: Vec<&CalEvent> = events
                .iter()
                .filter(|ev| {
                    let (first, last) = days_of(ev, offset);
                    first <= day && day <= last
                })
                .collect();
            on.sort_by_key(|ev| (!ev.all_day, ev.start, ev.title.clone()));
            (!on.is_empty()).then_some((day, on))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-16 00:00 UTC, a Wednesday.
    const DEC16: i64 = 1_797_379_200_000;
    const H: i64 = 3_600_000;

    fn ev(start: i64, end: i64, all_day: bool) -> CalEvent {
        CalEvent {
            account: "a@x".into(),
            calendar: "c".into(),
            calendar_name: "c".into(),
            color: "#ff0000".into(),
            id: format!("{start}"),
            title: "t".into(),
            start,
            end,
            all_day,
            location: String::new(),
            call: None,
            rsvp: None,
            organizer: String::new(),
        }
    }

    #[test]
    fn days_have_names() {
        let day = day_of(DEC16, 0);
        assert_eq!(civil(day), (2026, 12, 16));
        assert_eq!(day_heading(day, day), "today · Wed Dec 16");
        assert_eq!(day_heading(day + 1, day), "tomorrow · Thu Dec 17");
        assert_eq!(day_heading(day + 16, day), "Fri Jan 1");
        assert_eq!(day_start(day, 3 * 3600), DEC16 - 3 * H);
    }

    #[test]
    fn a_mail_date_says_as_little_as_it_needs() {
        let now = DEC16 + 15 * H;
        assert_eq!(mail_date(now - 5 * 60_000, now, 0), "5m");
        assert_eq!(mail_date(now - 10_000, now, 0), "1m");
        assert_eq!(mail_date(DEC16 + 9 * H + 5 * 60_000, now, 0), "09:05");
        // three hours east it is past midnight there: the same instant is "yesterday"'s evening
        assert_eq!(mail_date(DEC16 - 2 * H, now, 0), "yesterday");
        assert_eq!(mail_date(DEC16 - 2 * H, now, 3 * 3600), "01:00");
        assert_eq!(mail_date(DEC16 - 3 * 24 * H, now, 0), "Sun");
        assert_eq!(mail_date(DEC16 - 13 * 24 * H, now, 0), "Dec 3");
        assert_eq!(mail_date(DEC16 - 365 * 24 * H, now, 0), "Dec 16 2025");
    }

    #[test]
    fn an_all_day_event_keeps_its_date_whichever_midnight_it_came_as() {
        let day = day_of(DEC16, 0);
        // UTC midnights
        assert_eq!(days_of(&ev(DEC16, DEC16 + 24 * H, true), 0), (day, day));
        // local midnights three hours east (21:00 UTC the day before) and eight hours west
        let east = ev(DEC16 - 3 * H, DEC16 + 21 * H, true);
        assert_eq!(days_of(&east, 3 * 3600), (day, day));
        let west = ev(DEC16 + 8 * H, DEC16 + 56 * H, true);
        assert_eq!(days_of(&west, -8 * 3600), (day, day + 1));
    }

    #[test]
    fn a_timed_event_over_midnight_is_on_both_days() {
        let day = day_of(DEC16, 0);
        let late = ev(DEC16 + 22 * H, DEC16 + 26 * H, false);
        assert_eq!(days_of(&late, 0), (day, day + 1));
        assert_eq!(span(&late, day, 0), "from 22:00");
        assert_eq!(span(&late, day + 1, 0), "until 02:00");
        // ending at midnight does not spill into the next day
        let to_midnight = ev(DEC16 + 23 * H, DEC16 + 24 * H, false);
        assert_eq!(days_of(&to_midnight, 0), (day, day));
        assert_eq!(span(&to_midnight, day, 0), "23:00–00:00");
    }

    #[test]
    fn the_agenda_groups_by_day_all_day_first_and_skips_empty_days() {
        let day = day_of(DEC16, 0);
        let events = vec![
            ev(DEC16 + 10 * H, DEC16 + 11 * H, false),
            ev(DEC16 + 9 * H, DEC16 + 10 * H, false),
            ev(DEC16, DEC16 + 24 * H, true),
            ev(DEC16 + 72 * H + 9 * H, DEC16 + 72 * H + 10 * H, false),
            ev(DEC16 + 30 * 24 * H, DEC16 + 30 * 24 * H + H, false),
        ];
        let a = agenda(&events, day, 8, 0);
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].0, day);
        let starts: Vec<_> = a[0].1.iter().map(|e| e.start).collect();
        assert_eq!(starts, vec![DEC16, DEC16 + 9 * H, DEC16 + 10 * H]);
        assert_eq!(a[1].0, day + 3);
    }
}
