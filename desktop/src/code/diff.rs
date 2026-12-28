//! The rows of a file on show: its lines whole, or two versions of it against each other, one under
//! the other (unified) or side by side (split). Plain data; the view draws it.

use std::collections::HashSet;
use std::ops::Range;
use std::time::{Duration, Instant};

use similar::{Algorithm, DiffOp, TextDiff};

/// Unchanged lines kept around a change.
const CONTEXT: usize = 4;
/// Fewer hidden lines than this are not worth a fold: they are shown.
const FOLD_MIN: usize = 4;
/// After this long the comparison takes the coarse way out: two unlike files of 50,000 lines.
const PATIENCE: Duration = Duration::from_millis(1500);

/// Which version of the file a line belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Which {
    Old,
    New,
}

/// What happened to a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    Same,
    Old,
    New,
}

/// How a diff is laid out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Layout {
    /// The file as it is, its new lines marked.
    File,
    #[default]
    Unified,
    Split,
}

/// One row of the view. Line numbers count from 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RowKind {
    Line {
        old: Option<usize>,
        new: Option<usize>,
        mark: Mark,
    },
    /// Side by side; an empty side has no line there.
    Pair {
        old: Option<usize>,
        new: Option<usize>,
        same: bool,
    },
    /// Unchanged lines left out: `len` of them from `old` and `new` on. A click shows them.
    Fold { old: usize, new: usize, len: usize },
}

/// Two versions of a file against each other.
#[derive(Clone, Debug, Default)]
pub(crate) struct Diff {
    ops: Vec<DiffOp>,
}

impl Diff {
    /// Compares by lines, with or without their endings.
    pub(crate) fn of(old: &[&str], new: &[&str]) -> Diff {
        let diff = TextDiff::configure()
            .algorithm(Algorithm::Patience)
            .deadline(Instant::now() + PATIENCE)
            .diff_slices(old, new);
        Diff {
            ops: diff.ops().to_vec(),
        }
    }

    /// Lines put in and lines taken out.
    pub(crate) fn counts(&self) -> (usize, usize) {
        self.ops.iter().fold((0, 0), |(add, del), op| match *op {
            DiffOp::Equal { .. } => (add, del),
            DiffOp::Delete { old_len, .. } => (add, del + old_len),
            DiffOp::Insert { new_len, .. } => (add + new_len, del),
            DiffOp::Replace {
                old_len, new_len, ..
            } => (add + new_len, del + old_len),
        })
    }

    /// The new version's lines that the old one does not have, in stretches. Lines that were only
    /// taken out leave an empty stretch where they were.
    pub(crate) fn fresh(&self) -> Vec<Range<usize>> {
        self.ops
            .iter()
            .filter(|op| !matches!(op, DiffOp::Equal { .. }))
            .map(|op| op.new_range())
            .collect()
    }

    /// Where the old version's line `line` is in the new one; for one that is gone, the place where
    /// it was.
    pub(crate) fn carry(&self, line: usize) -> usize {
        for op in &self.ops {
            let (old, new) = (op.old_range(), op.new_range());
            if old.contains(&line) {
                return match op {
                    DiffOp::Equal { .. } => new.start + (line - old.start),
                    _ => (new.start + (line - old.start)).min(new.end.max(new.start + 1) - 1),
                };
            }
        }
        self.ops.last().map_or(line, |op| op.new_range().end)
    }

    /// Where the old version's line `line` is in the new one, when it is there as it was.
    pub(crate) fn same_line(&self, line: usize) -> Option<usize> {
        self.ops.iter().find_map(|op| match *op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => (old_index..old_index + len)
                .contains(&line)
                .then(|| new_index + (line - old_index)),
            _ => None,
        })
    }

    /// Where the old version's lines `from..=to` are in the new one: from the first of them that is
    /// still there to the last. `None` when they are gone. A line that was only edited is there; one
    /// that another took the place of is not, and a bracket or an empty line says nothing by itself.
    pub(crate) fn follow(
        &self,
        old: &[&str],
        new: &[&str],
        from: usize,
        to: usize,
    ) -> Option<(usize, usize)> {
        let says = |line: &&str| line.chars().any(char::is_alphanumeric);
        let mut told = !old.get(from..=to)?.iter().any(says);
        let mut found = None;
        for op in &self.ops {
            let (was, is) = (op.old_range(), op.new_range());
            let (first, end) = (was.start.max(from), was.end.min(to + 1));
            for (line, text) in old.iter().enumerate().take(end).skip(first) {
                let across = is.start + (line - was.start);
                let at = match op {
                    // compared by their marks, two lines may only look the same (`saved::marks`)
                    DiffOp::Equal { .. } => Some(across).filter(|at| new[*at] == *text),
                    // the line it stands against first, then any that came with it
                    DiffOp::Replace { .. } => std::iter::once(across)
                        .chain(is.clone())
                        .find(|at| is.contains(at) && akin(text, new[*at])),
                    _ => None,
                };
                if let Some(at) = at {
                    told |= says(text);
                    found = Some(found.map_or((at, at), |(first, last): (usize, usize)| {
                        (first.min(at), last.max(at))
                    }));
                }
            }
        }
        found.filter(|_| told)
    }

    /// The rows for `layout`. `open` holds the folds the user opened, by the new version's line they
    /// begin at.
    pub(crate) fn rows(&self, layout: Layout, open: &HashSet<usize>) -> Vec<RowKind> {
        let mut out = Vec::new();
        let last = self.ops.len().saturating_sub(1);
        for (i, op) in self.ops.iter().enumerate() {
            let (old, new) = (op.old_range(), op.new_range());
            match op {
                DiffOp::Equal { len, .. } => {
                    let line = |k: usize| same(layout, old.start + k, new.start + k);
                    // Nothing changed at all: the whole file is shown, not one fold.
                    let (head, tail) = match (i == 0, i == last) {
                        (true, true) => (*len, 0),
                        (true, false) => (0, CONTEXT),
                        (false, true) => (CONTEXT, 0),
                        (false, false) => (CONTEXT, CONTEXT),
                    };
                    let hidden = len.saturating_sub(head + tail);
                    let shown = layout == Layout::File
                        || hidden < FOLD_MIN
                        || open.contains(&(new.start + head));
                    if shown {
                        out.extend((0..*len).map(line));
                    } else {
                        out.extend((0..head).map(line));
                        out.push(RowKind::Fold {
                            old: old.start + head,
                            new: new.start + head,
                            len: hidden,
                        });
                        out.extend((len - tail..*len).map(line));
                    }
                }
                _ => match layout {
                    Layout::File => out.extend(new.map(|n| RowKind::Line {
                        old: None,
                        new: Some(n),
                        mark: Mark::New,
                    })),
                    Layout::Unified => {
                        out.extend(old.map(|n| RowKind::Line {
                            old: Some(n),
                            new: None,
                            mark: Mark::Old,
                        }));
                        out.extend(new.map(|n| RowKind::Line {
                            old: None,
                            new: Some(n),
                            mark: Mark::New,
                        }));
                    }
                    Layout::Split => {
                        let n = old.len().max(new.len());
                        out.extend((0..n).map(|k| RowKind::Pair {
                            old: (k < old.len()).then(|| old.start + k),
                            new: (k < new.len()).then(|| new.start + k),
                            same: false,
                        }));
                    }
                },
            }
        }
        out
    }

    /// The line each changed line stands against, when a stretch was replaced: the k-th old line
    /// against the k-th new one, as the split layout shows them.
    pub(crate) fn partner(&self, which: Which, line: usize) -> Option<usize> {
        self.ops.iter().find_map(|op| {
            let DiffOp::Replace { .. } = op else {
                return None;
            };
            let (mine, other) = match which {
                Which::Old => (op.old_range(), op.new_range()),
                Which::New => (op.new_range(), op.old_range()),
            };
            let k = line
                .checked_sub(mine.start)
                .filter(|_| mine.contains(&line))?;
            (k < other.len()).then(|| other.start + k)
        })
    }
}

fn same(layout: Layout, old: usize, new: usize) -> RowKind {
    match layout {
        Layout::Split => RowKind::Pair {
            old: Some(old),
            new: Some(new),
            same: true,
        },
        Layout::File | Layout::Unified => RowKind::Line {
            old: Some(old),
            new: Some(new),
            mark: Mark::Same,
        },
    }
}

/// Whether one line is the other one edited: half of the longer one is the same at the two ends.
fn akin(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    let head: usize = a
        .chars()
        .zip(b.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let ends = a[head..].chars().rev().zip(b[head..].chars().rev());
    let tail: usize = ends
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    (head + tail) * 2 >= a.len().max(b.len())
}

/// The bytes of `line` that differ from `other`: what is between their common start and end. `None`
/// when they have next to nothing in common, where marking the whole line again says nothing.
pub(crate) fn changed_part(line: &str, other: &str) -> Option<Range<usize>> {
    let head: usize = line
        .chars()
        .zip(other.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let tail: usize = line[head..]
        .chars()
        .rev()
        .zip(other[head..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let part = head..line.len() - tail;
    let common = line[..head].trim().len() + line[line.len() - tail..].trim().len();
    (!part.is_empty() && common * 3 >= line.trim().len()).then_some(part)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff(old: &str, new: &str) -> Diff {
        Diff::of(
            &old.lines().collect::<Vec<_>>(),
            &new.lines().collect::<Vec<_>>(),
        )
    }

    fn numbered(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("line {i}")).collect()
    }

    /// Thirty lines, the 11th changed and one put in after the 21st.
    fn long() -> Diff {
        let old = numbered(30);
        let mut new = old.clone();
        new[10] = "line ten".into();
        new.insert(21, "more".into());
        diff(&old.join("\n"), &new.join("\n"))
    }

    #[test]
    fn a_unified_diff_puts_what_went_before_what_came() {
        let d = diff("a\nb\nc", "a\nB\nc");
        let rows = d.rows(Layout::Unified, &HashSet::new());
        let marks: Vec<_> = rows
            .iter()
            .map(|r| match r {
                RowKind::Line { old, new, mark } => (*old, *new, *mark),
                _ => panic!("{r:?}"),
            })
            .collect();
        assert_eq!(
            marks,
            [
                (Some(0), Some(0), Mark::Same),
                (Some(1), None, Mark::Old),
                (None, Some(1), Mark::New),
                (Some(2), Some(2), Mark::Same),
            ]
        );
        assert_eq!(d.counts(), (1, 1));
    }

    #[test]
    fn a_split_diff_puts_them_side_by_side() {
        let d = diff("a\nb\nc", "a\nB\nB2\nc");
        let rows = d.rows(Layout::Split, &HashSet::new());
        assert_eq!(
            rows[1..3],
            [
                RowKind::Pair {
                    old: Some(1),
                    new: Some(1),
                    same: false
                },
                RowKind::Pair {
                    old: None,
                    new: Some(2),
                    same: false
                },
            ]
        );
        assert_eq!(
            rows[3],
            RowKind::Pair {
                old: Some(2),
                new: Some(3),
                same: true
            }
        );
        assert_eq!(d.partner(Which::New, 1), Some(1));
        assert_eq!(d.partner(Which::New, 2), None);
        assert_eq!(d.partner(Which::Old, 0), None);
    }

    #[test]
    fn far_from_a_change_the_lines_fold_and_a_click_opens_them() {
        let d = long();
        let folds = |rows: &[RowKind]| -> Vec<(usize, usize)> {
            rows.iter()
                .filter_map(|r| match r {
                    RowKind::Fold { new, len, .. } => Some((*new, *len)),
                    _ => None,
                })
                .collect()
        };
        let rows = d.rows(Layout::Unified, &HashSet::new());
        // 10 lines before the first change: 4 stay. 10 between the two: 2 would be hidden, too few.
        assert_eq!(folds(&rows), [(0, 6), (26, 5)]);
        let rows = d.rows(Layout::Unified, &HashSet::from([0]));
        assert_eq!(folds(&rows), [(26, 5)]);
    }

    #[test]
    fn the_whole_file_has_every_line_once_and_no_fold() {
        let rows = long().rows(Layout::File, &HashSet::new());
        let lines: Vec<_> = rows
            .iter()
            .map(|r| match r {
                RowKind::Line { new, .. } => new.unwrap(),
                _ => panic!("{r:?}"),
            })
            .collect();
        assert_eq!(lines, (0..31).collect::<Vec<_>>());
    }

    #[test]
    fn a_file_without_a_change_is_shown_whole() {
        let text = numbered(40).join("\n");
        let rows = diff(&text, &text).rows(Layout::Unified, &HashSet::new());
        assert_eq!(rows.len(), 40);
        assert!(diff("", "").rows(Layout::Split, &HashSet::new()).is_empty());
    }

    #[test]
    fn a_line_is_found_again_after_an_edit_above_it() {
        let d = diff("a\nb\nc\nd", "new\na\nb\nd");
        assert_eq!(d.carry(0), 1);
        assert_eq!(d.carry(1), 2);
        // `c` is gone: the place where it was
        assert_eq!(d.carry(2), 3);
        assert_eq!(d.carry(3), 3);
        assert_eq!(d.fresh(), [0..1, 3..3]);
    }

    #[test]
    fn lines_are_followed_while_they_are_there_and_no_further() {
        let follow = |old: &str, new: &str, from, to| {
            let (old, new): (Vec<_>, Vec<_>) = (old.lines().collect(), new.lines().collect());
            Diff::of(&old, &new).follow(&old, &new, from, to)
        };
        let old = "fn one() {\n    first();\n}\n\nfn two() {\n    second();\n}";
        // moved down
        assert_eq!(follow(old, &format!("new\n{old}"), 4, 6), Some((5, 7)));
        // edited, not replaced
        let edited = old.replace("second()", "second(now)");
        assert_eq!(follow(old, &edited, 5, 5), Some((5, 5)));
        // taken out: neither the neighbour's code nor its bracket is it
        assert_eq!(
            follow(old, "fn two() {\n    second();\n}", 0, 2),
            None,
            "its lines are gone"
        );
        assert_eq!(follow(old, "fn one() {\n    first();\n}", 5, 5), None);
        // something else in its place
        let other = old.replace("    first();", "    let sum = a + b;");
        assert_eq!(follow(old, &other, 1, 1), None);
        // part of it is left
        let part = old.replace("    second();\n", "");
        assert_eq!(follow(old, &part, 4, 6), Some((4, 5)));
        // a comment on a bracket is about the bracket
        assert_eq!(follow(old, &format!("new\n{old}"), 6, 6), Some((7, 7)));
        assert_eq!(follow(old, old, 6, 9), None, "past the end");
    }

    #[test]
    fn only_the_part_that_changed_is_marked() {
        let part = changed_part("let a = one();", "let a = two();").unwrap();
        assert_eq!(&"let a = one();"[part], "one");
        assert_eq!(changed_part("alpha beta", "gamma"), None);
        // not inside a character
        let part = changed_part("name = “é”", "name = “è”").unwrap();
        assert_eq!(&"name = “é”"[part], "é");
        assert_eq!(changed_part("same", "same"), None);
    }
}
