//! What another device changed in a text, place by place: for the caret, and for the steps back.

use std::ops::Range;
use std::time::Instant;

use similar::{capture_diff_slices_deadline, Algorithm, DiffTag};

/// `old` of a text became `new` of the other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// What changed from `old` to `new`, first to last: by lines, and in them as little as it takes. Past
/// `until` it is less exact, and still true.
pub fn between(old: &str, new: &str, until: Instant) -> Vec<Change> {
    let (a, b): (Vec<&str>, Vec<&str>) = (
        old.split_inclusive('\n').collect(),
        new.split_inclusive('\n').collect(),
    );
    let (at_a, at_b) = (starts(&a), starts(&b));
    // What lies between the lines both have. (Of a line that is gone `similar` does not always say rightly
    // where it would be in the other text.)
    let mut parts: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    let (mut x, mut y) = (0, 0);
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &a, &b, Some(until));
    let both = ops.iter().filter(|op| op.tag() == DiffTag::Equal);
    let ends = std::iter::once((a.len()..a.len(), b.len()..b.len()));
    for (o, n) in both.map(|op| (op.old_range(), op.new_range())).chain(ends) {
        if x < o.start || y < n.start {
            parts.push((x..o.start, y..n.start));
        }
        (x, y) = (o.end, n.end);
    }
    let mut out = Vec::new();
    for (o, n) in parts {
        // as many as there were: each became the one in its place
        let step = match o.len() == n.len() {
            true => 1,
            false => o.len().max(n.len()),
        };
        for i in (0..o.len().max(n.len())).step_by(step) {
            let to = |r: &Range<usize>, at: usize| (r.start + at).min(r.end);
            let was = at_a[to(&o, i)]..at_a[to(&o, i + step)];
            let now = at_b[to(&n, i)]..at_b[to(&n, i + step)];
            let (x, y) = (&old[was.clone()], &new[now.clone()]);
            let head = same(x.chars().zip(y.chars()));
            let tail = same(x[head..].chars().rev().zip(y[head..].chars().rev()));
            if x != y {
                out.push(Change {
                    old: was.start + head..was.end - tail,
                    new: now.start + head..now.end - tail,
                });
            }
        }
    }
    out
}

/// Where each line starts, and the end.
fn starts(lines: &[&str]) -> Vec<usize> {
    let mut at = 0;
    let ends = lines.iter().map(|l| {
        at += l.len();
        at
    });
    std::iter::once(0).chain(ends).collect()
}

fn same(pairs: impl Iterator<Item = (char, char)>) -> usize {
    let same = pairs.take_while(|(x, y)| x == y);
    same.map(|(x, _)| x.len_utf8()).sum()
}

/// Where `at` is once `changes` are made: among the same words, and after those that took their place.
pub fn moved(at: usize, changes: &[Change]) -> usize {
    let before = changes.iter().take_while(|c| c.old.start < at).last();
    match before {
        None => at,
        Some(c) if at < c.old.end => c.new.end,
        Some(c) => at - c.old.end + c.new.end,
    }
}

/// Makes `changes`, which another text `was` went through to become `now`, in `kept`, an older state of
/// `was`. `None` where one of them is in words that `kept` has otherwise.
pub fn carry(
    kept: &str,
    was: &str,
    now: &str,
    changes: &[Change],
    until: Instant,
) -> Option<(String, Vec<Change>)> {
    let own = between(was, kept, until);
    let (mut text, mut made, mut done) = (String::new(), Vec::new(), 0);
    for c in changes {
        let before = |o: &&Change| o.old.end <= c.old.start && c.old.end > o.old.start;
        // side by side only as lines: words put after a word go with it
        let lines = |at: usize| {
            let (line, next) = (&was[..at], &now[c.new.clone()]);
            line.is_empty() || line.ends_with('\n') || next.starts_with('\n')
        };
        let apart = |o: &Change| {
            let (after, before) = (o.old.end <= c.old.start, c.old.end <= o.old.start);
            let beside = o.old.end == c.old.start || c.old.end == o.old.start;
            (after || before) && (!beside || lines(c.old.start))
        };
        if !own.iter().all(apart) {
            return None;
        }
        // where it is in `kept`: past what is different there before it
        let shift = own.iter().rfind(before);
        let to = |at: usize| shift.map_or(at, |o| at - o.old.end + o.new.end);
        let old = to(c.old.start)..to(c.old.end);
        text.push_str(kept.get(done..old.start)?);
        let start = text.len();
        text.push_str(&now[c.new.clone()]);
        done = old.end;
        made.push(Change {
            old,
            new: start..text.len(),
        });
    }
    text.push_str(kept.get(done..)?);
    Some((text, made))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    fn all(old: &str, new: &str) -> Vec<(String, String)> {
        let changes = between(old, new, soon());
        let words = |c: &Change| (old[c.old.clone()].into(), new[c.new.clone()].into());
        changes.iter().map(words).collect()
    }

    #[test]
    fn each_change_is_on_its_own() {
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(all("a\nb\nc", "a\nb\nc"), []);
        assert_eq!(
            all("T\nmilk\neggs\ntea", "T\noat milk\neggs\nteas"),
            [pair("", "oat "), pair("", "s")]
        );
        assert_eq!(all("a\nb", "a\nb\nc"), [pair("", "\nc")]);
        assert_eq!(all("", "ğ"), [pair("", "ğ")]);
        assert_eq!(all("ağ", "aş"), [pair("ğ", "ş")]);
    }

    #[test]
    fn a_place_stays_among_its_words() {
        let (old, new) = ("T\nmilk\neggs\ntea", "T\noat milk\neggs\nteas");
        let changes = between(old, new, soon());
        for word in ["T", "milk", "eggs", "tea"] {
            let (was, now) = (old.find(word).unwrap() + 1, new.find(word).unwrap() + 1);
            assert_eq!(moved(was, &changes), now, "{word}");
        }
        let gone = between("one two three", "one three", soon());
        assert_eq!(moved(6, &gone), 5);
    }

    #[test]
    fn a_change_is_made_in_an_older_state_too() {
        let carry = |kept: &str, was: &str, now: &str| {
            let changes = between(was, now, soon());
            carry(kept, was, now, &changes, soon()).map(|(text, _)| text)
        };
        let some = |s: &str| Some(s.to_owned());
        // typed since: `milk`; from the phone: `bread` over it, `!` after the last line
        assert_eq!(
            carry("T\n\nend", "T\nmilk\nend", "T\nbread\nmilk\nend!"),
            some("T\nbread\n\nend!")
        );
        assert_eq!(carry("a\nb\nc", "a\nc", "A\nc!"), some("A\nb\nc!"));
        // in words that were not there then
        assert_eq!(carry("T\n", "T\nmilk", "T\nmi-lk"), None);
        assert_eq!(carry("T\n", "T\nmilk", "T\nmilk and tea"), None);
        assert_eq!(carry("T", "T\nmilk", "T\nmilk\ntea"), some("T\ntea"));
    }

    /// Whatever the texts: the changes make the one from the other, and places stay in it.
    #[test]
    fn the_changes_are_the_whole_difference() {
        let mut rng = 11u64;
        let mut roll = |n: usize| {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng % n as u64) as usize
        };
        let words = ["a", "ğ", "ab", "\n", "\n", "👩‍👧", " "];
        for round in 0..3000 {
            let mut text = || -> String { (0..roll(14)).map(|_| words[roll(7)]).collect() };
            let (kept, was, now) = (text(), text(), text());
            // out of time is less exact, never wrong
            let until = match round % 5 {
                0 => Instant::now(),
                _ => soon(),
            };
            let changes = between(&was, &now, until);
            let made = carry(&was, &was, &now, &changes, until).unwrap();
            assert_eq!(made.0, now, "{was:?}");
            for (at, _) in was.char_indices() {
                assert!(now.is_char_boundary(moved(at, &changes)));
            }
            if let Some((text, made)) = carry(&kept, &was, &now, &changes, until) {
                for (at, _) in kept.char_indices() {
                    assert!(text.is_char_boundary(moved(at, &made)));
                }
            }
        }
    }
}
