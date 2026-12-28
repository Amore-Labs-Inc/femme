//! One version of a file, cut into lines and coloured. Made off the window's thread.

use std::sync::Arc;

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

#[cfg(test)]
mod tests {
    use super::*;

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
