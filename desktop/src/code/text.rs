//! One version of a file, cut into lines and coloured. Made off the window's thread.

use std::ops::Range;
use std::sync::Arc;

use gpui::HighlightStyle;

use crate::viewer::highlight::{Highlighter, Span, Spans};

/// Files bigger than this stay plain: colouring would hold the diff up.
const MAX_HIGHLIGHT: usize = 768 << 10;

pub(crate) struct Text {
    text: Arc<str>,
    /// Start and end byte of every line, without its line ending.
    lines: Vec<(u32, u32)>,
    spans: Spans,
}

impl Text {
    /// `text` of the file `name`.
    pub(crate) fn of(name: &str, text: Arc<str>) -> Text {
        let bytes = text.as_bytes();
        let mut lines = Vec::new();
        let mut start = 0;
        while start < bytes.len() {
            let end = bytes[start..]
                .iter()
                .position(|b| *b == b'\n')
                .map_or(bytes.len(), |n| start + n);
            let cut = end > start && bytes[end - 1] == b'\r';
            lines.push((start as u32, (end - usize::from(cut)) as u32));
            start = end + 1;
        }
        let mut out = Text {
            text,
            lines,
            spans: Spans::default(),
        };
        if out.text.len() <= MAX_HIGHLIGHT && !out.lines.is_empty() {
            let first = format!("{}\n", out.line(0));
            if let Some(mut hl) = Highlighter::for_file(name, &first) {
                out.spans = hl.run((0..out.len()).map(|i| out.line(i)));
            }
        }
        out
    }

    pub(crate) fn text(&self) -> &Arc<str> {
        &self.text
    }

    pub(crate) fn len(&self) -> usize {
        self.lines.len()
    }

    /// Line `i` without its line ending; empty past the end.
    pub(crate) fn line(&self, i: usize) -> &str {
        self.lines
            .get(i)
            .map_or("", |&(s, e)| &self.text[s as usize..e as usize])
    }

    pub(crate) fn all(&self) -> Vec<&str> {
        (0..self.len()).map(|i| self.line(i)).collect()
    }

    /// The coloured stretches of line `i`.
    pub(crate) fn spans(&self, i: usize) -> &[Span] {
        self.spans.line(i)
    }
}

/// `runs` with `on` laid over `part`: the runs are cut at its edges, and the gaps in it filled.
pub(crate) fn over(
    runs: &[(Range<usize>, HighlightStyle)],
    part: Range<usize>,
    on: impl Fn(HighlightStyle) -> HighlightStyle,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut out = Vec::with_capacity(runs.len() + 4);
    let mut at = part.start;
    for (r, style) in runs {
        let inside = r.start.max(part.start)..r.end.min(part.end);
        if inside.is_empty() {
            if r.start >= part.end && at < part.end {
                out.push((at..part.end, on(HighlightStyle::default())));
                at = part.end;
            }
            out.push((r.clone(), *style));
            continue;
        }
        if r.start < inside.start {
            out.push((r.start..inside.start, *style));
        }
        if at < inside.start {
            out.push((at..inside.start, on(HighlightStyle::default())));
        }
        out.push((inside.clone(), on(*style)));
        at = inside.end;
        if inside.end < r.end {
            out.push((inside.end..r.end, *style));
        }
    }
    if at < part.end {
        out.push((at..part.end, on(HighlightStyle::default())));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marked_part_cuts_the_colours_and_fills_the_gaps() {
        let red = HighlightStyle {
            color: Some(gpui::red()),
            ..HighlightStyle::default()
        };
        let on = |s| HighlightStyle {
            background_color: Some(gpui::blue()),
            ..s
        };
        let runs = [(0..4, red), (8..12, red), (14..16, red)];
        let out = over(&runs, 2..10, on);
        let seen: Vec<_> = out
            .iter()
            .map(|(r, s)| (r.clone(), s.color.is_some(), s.background_color.is_some()))
            .collect();
        assert_eq!(
            seen,
            [
                (0..2, true, false),
                (2..4, true, true),
                (4..8, false, true),
                (8..10, true, true),
                (10..12, true, false),
                (14..16, true, false),
            ]
        );
        // no colours at all, and a part between two of them
        assert_eq!(over(&[], 1..3, on).len(), 1);
        let between = over(&runs, 5..7, on);
        assert_eq!(between[1].0, 5..7);
        assert!(between.windows(2).all(|w| w[0].0.end <= w[1].0.start));
    }

    #[test]
    fn a_text_is_cut_into_its_lines_and_coloured() {
        let t = Text::of("a.rs", "fn a() {}\r\n\n// ü\nlet".into());
        assert_eq!(t.all(), ["fn a() {}", "", "// ü", "let"]);
        assert!(!t.spans(0).is_empty() && !t.spans(2).is_empty());
        assert_eq!(t.line(9), "");
        assert_eq!(Text::of("a.rs", "".into()).len(), 0);
        assert_eq!(Text::of("a", "x\n".into()).all(), ["x"]);
    }
}
