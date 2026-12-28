//! Two texts made from one: a note saved on two devices at once, brought together by lines.
//!
//! What only one side changed is taken. Where both changed the same lines:
//!
//! 1. the same change is taken once;
//! 2. when one side's lines are the other's with one stretch put in, the longer one is taken:
//!    somebody typed on after a save whose answer was lost;
//! 3. else both stay, theirs and then mine, with what both wrote there once.
//!
//! So a line either side typed is never dropped, only what the other side took away.

use std::collections::HashMap;
use std::ops::Range;

/// How many lines may differ before two texts count as different altogether. It bounds the time
/// (the lines of both, times this) and the memory (its square).
const DIFFER_MAX: usize = 1000;

/// Some lines of the base, and the lines one side has in their place.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Hunk {
    base: Range<usize>,
    new: Range<usize>,
}

/// One side of a merge: its lines and where they differ from the base's.
struct Side<'a> {
    lines: Vec<&'a str>,
    hunks: Vec<Hunk>,
    /// The first hunk not yet taken.
    next: usize,
}

/// A line one side has in a stretch both changed, and whether it is the base's own.
#[derive(Clone, Copy)]
struct Line<'a> {
    text: &'a str,
    kept: bool,
}

/// `mine` and `theirs`, both made from `base`, as one text.
pub(super) fn merge(base: &str, mine: &str, theirs: &str) -> String {
    if mine == theirs || base == mine {
        return theirs.to_owned();
    }
    if base == theirs {
        return mine.to_owned();
    }
    let base = lines(base);
    let (mut mine, mut theirs) = (Side::new(&base, mine), Side::new(&base, theirs));
    let mut out = Vec::with_capacity(mine.lines.len().max(theirs.lines.len()));
    let mut at = 0;
    while let Some(first) = [theirs.peek(), mine.peek()]
        .into_iter()
        .flatten()
        .min_by_key(|r| (r.start, r.end))
    {
        // the stretch grows for as long as a change of either side reaches into it
        let mut span = first;
        let (from_t, from_m) = (theirs.next, mine.next);
        while theirs.take(&mut span, from_t) | mine.take(&mut span, from_m) {}
        out.extend(&base[at..span.start]);
        let t = theirs.stretch(&base, from_t, &span);
        let m = mine.stretch(&base, from_m, &span);
        match (theirs.next > from_t, mine.next > from_m) {
            (true, true) => both(t, m, &mut out),
            (true, false) => out.extend(t.iter().map(|l| l.text)),
            _ => out.extend(m.iter().map(|l| l.text)),
        }
        at = span.end;
    }
    out.extend(&base[at..]);
    out.join("\n")
}

/// `split`, not `lines`: what follows the last line break is a line too, if an empty one, so
/// joining them gives back the text as it was.
fn lines(text: &str) -> Vec<&str> {
    text.split('\n').collect()
}

impl<'a> Side<'a> {
    fn new(base: &[&'a str], text: &'a str) -> Self {
        let lines = lines(text);
        let hunks = hunks(base, &lines).into_iter();
        let hunks = hunks.flat_map(|h| by_line(h, base, &lines)).collect();
        Side {
            lines,
            hunks,
            next: 0,
        }
    }

    fn peek(&self) -> Option<Range<usize>> {
        self.hunks.get(self.next).map(|h| h.base.clone())
    }

    /// Takes the next hunk into the stretch `span` if it reaches into it; `from` is the first one
    /// this side has there.
    fn take(&mut self, span: &mut Range<usize>, from: usize) -> bool {
        let Some(h) = self.peek() else { return false };
        // two lines put in at one place, or the hunk the stretch began with
        let same = self.next == from && h == *span;
        let reaches = h.start < span.end && span.start < h.end;
        if same || reaches {
            *span = span.start.min(h.start)..span.end.max(h.end);
            self.next += 1;
        }
        same || reaches
    }

    /// What this side has for the base's lines `span`, its hunks from `from` on being in there.
    fn stretch(&self, base: &[&'a str], from: usize, span: &Range<usize>) -> Vec<Line<'a>> {
        let mut out = Vec::new();
        let mut at = span.start;
        let kept = |r: Range<usize>| base[r].iter().map(|text| Line { text, kept: true });
        for h in &self.hunks[from..self.next] {
            out.extend(kept(at..h.base.start));
            let new = &self.lines[h.new.clone()];
            out.extend(new.iter().map(|text| Line { text, kept: false }));
            at = h.base.end;
        }
        out.extend(kept(at..span.end));
        out
    }
}

/// Both sides of a stretch both changed.
fn both<'a>(theirs: Vec<Line<'a>>, mine: Vec<Line<'a>>, out: &mut Vec<&'a str>) {
    let text = |all: &[Line<'a>]| all.iter().map(|l| l.text).collect::<Vec<_>>();
    let (t, m) = (text(&theirs), text(&mine));
    // a line of the base that one side left alone and the other has no more was taken away there
    let (mut shared, mut left_t, mut left_m) = (Vec::new(), Vec::new(), Vec::new());
    let (mut at_t, mut at_m) = (0, 0);
    let end = Hunk {
        base: t.len()..t.len(),
        new: m.len()..m.len(),
    };
    for h in hunks(&t, &m).into_iter().chain([end]) {
        let same = &t[at_t..h.base.start];
        for all in [&mut shared, &mut left_t, &mut left_m] {
            all.extend(same);
        }
        let typed = |all: &[Line<'a>]| -> Vec<&'a str> {
            let new = all.iter().filter(|l| !l.kept);
            new.map(|l| l.text).collect()
        };
        let its = typed(&theirs[h.base.clone()]);
        let my = typed(&mine[h.new.clone()]);
        shared.extend(its.iter().chain(&my));
        left_t.extend(its);
        left_m.extend(my);
        (at_t, at_m) = (h.base.end, h.new.end);
    }
    debug_assert_eq!((at_t, at_m), (t.len(), m.len()));
    out.extend(if left_t.is_empty() || grew(&left_t, &left_m) {
        left_m
    } else if left_m.is_empty() || grew(&left_m, &left_t) {
        left_t
    } else {
        shared
    });
}

/// Whether `long` is `short` with one stretch put in, at either end or inside.
fn grew(short: &[&str], long: &[&str]) -> bool {
    let (short, long) = (short.join("\n"), long.join("\n"));
    let (short, long) = (short.as_bytes(), long.as_bytes());
    if short.len() > long.len() {
        return false;
    }
    let (from, to) = ends(short, long);
    from + to >= short.len()
}

/// How many elements two slices share at the start, and how many more at the end.
fn ends<T: PartialEq>(a: &[T], b: &[T]) -> (usize, usize) {
    let from = a.iter().zip(b).take_while(|(a, b)| a == b).count();
    let (a, b) = (&a[from..], &b[from..]);
    let to = a.iter().rev().zip(b.iter().rev());
    (from, to.take_while(|(a, b)| a == b).count())
}

/// Where `new` differs from `base`, in order.
fn hunks<'a>(base: &[&'a str], new: &[&'a str]) -> Vec<Hunk> {
    let (from, to) = ends(base, new);
    let mut ids: HashMap<&'a str, u32> = HashMap::new();
    let mut numbered = |all: &[&'a str]| -> Vec<u32> {
        let all = &all[from..all.len() - to];
        all.iter()
            .map(|line| {
                let next = ids.len() as u32;
                *ids.entry(line).or_insert(next)
            })
            .collect()
    };
    let (a, b) = (numbered(base), numbered(new));
    let mut same = matches(&a, &b).unwrap_or_default();
    same.push((a.len(), b.len()));
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    for (x, y) in same {
        if i < x || j < y {
            out.push(Hunk {
                base: from + i..from + x,
                new: from + j..from + y,
            });
        }
        (i, j) = (x + 1, y + 1);
    }
    out
}

/// A change that keeps the number of lines as one hunk a line: two ticks next to each other are two
/// changes.
fn by_line(h: Hunk, base: &[&str], new: &[&str]) -> Vec<Hunk> {
    if h.base.len() != h.new.len() {
        return vec![h];
    }
    let pairs = h.base.zip(h.new);
    pairs
        .filter(|(o, n)| base[*o] != new[*n])
        .map(|(o, n)| Hunk {
            base: o..o + 1,
            new: n..n + 1,
        })
        .collect()
}

/// The longest run of pairs that `a` and `b` have in common, in order (Myers' algorithm), or nothing
/// when more than [`DIFFER_MAX`] elements differ.
fn matches(a: &[u32], b: &[u32]) -> Option<Vec<(usize, usize)>> {
    if a.is_empty() || b.is_empty() {
        return Some(Vec::new());
    }
    let (n, m) = (a.len() as i32, b.len() as i32);
    let most = (a.len() + b.len()).min(DIFFER_MAX) as i32;
    let mid = most + 1;
    // how far down `a` the best path on each diagonal has come, and that before each round
    let mut far = vec![0i32; 2 * most as usize + 3];
    let mut rounds: Vec<Vec<i32>> = Vec::new();
    for d in 0..=most {
        rounds.push(far[(mid - d - 1) as usize..=(mid + d + 1) as usize].to_vec());
        for k in (-d..=d).step_by(2) {
            let (_, mut x) = step(|k| far[(mid + k) as usize], k, d);
            while x < n && x - k < m && a[x as usize] == b[(x - k) as usize] {
                x += 1;
            }
            far[(mid + k) as usize] = x;
            if x >= n && x - k >= m {
                return Some(walk_back(&rounds, n, m));
            }
        }
    }
    None
}

/// The diagonal the best path to `k` comes from in round `d`, and where in `a` it arrives there.
fn step(far: impl Fn(i32) -> i32, k: i32, d: i32) -> (i32, i32) {
    if k == -d || (k != d && far(k - 1) < far(k + 1)) {
        (k + 1, far(k + 1))
    } else {
        (k - 1, far(k - 1) + 1)
    }
}

/// The pairs on the path [`matches`] found, from the end of it.
fn walk_back(rounds: &[Vec<i32>], n: i32, m: i32) -> Vec<(usize, usize)> {
    let (mut x, mut k) = (n, n - m);
    let mut out = Vec::new();
    for (d, far) in rounds.iter().enumerate().rev() {
        let d = d as i32;
        let far = |k: i32| far[(k + d + 1) as usize];
        let (came, arrived) = step(far, k, d);
        // what follows the step is in both; the first round has none, and begins at the start
        while x > arrived && x > k.max(0) {
            x -= 1;
            out.push((x as usize, (x - k) as usize));
        }
        if d > 0 {
            (x, k) = (far(came), came);
        }
    }
    out.reverse();
    out
}

#[cfg(test)]
#[path = "merge_tests.rs"]
mod tests;
