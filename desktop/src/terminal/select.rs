//! Selecting text in a terminal with the mouse: press, drag, release. The selection is kept in
//! absolute rows, so it stays on its text while the screen scrolls, and releasing copies it.
//! A row that wraps onto the next (a long URL) is copied as one line.

use femme_proto::term::RowPatch;
use unicode_width::UnicodeWidthChar;

/// A cell: its absolute row and its column.
pub type Pos = (u64, u16);

/// What is selected: from the cell the button went down on to the one the pointer is on, both
/// included, in reading order whichever way the drag went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sel {
    /// The cell the button went down on.
    pub anchor: Pos,
    /// The cell the pointer is on.
    pub head: Pos,
}

impl Sel {
    /// The first and the last cell, in reading order.
    fn ends(&self) -> (Pos, Pos) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }

    /// The columns of row `abs` that are selected, as `from..to` within `cols` columns: the first
    /// row from its cell on, the last up to its cell, the rows between whole.
    pub fn cols_of(&self, abs: u64, cols: u16) -> Option<(u16, u16)> {
        let (a, b) = self.ends();
        if abs < a.0 || abs > b.0 {
            return None;
        }
        let from = if abs == a.0 { a.1 } else { 0 };
        let to = if abs == b.0 {
            b.1.saturating_add(1)
        } else {
            cols
        };
        (from < to.min(cols)).then_some((from, to.min(cols)))
    }

    /// The selected text. Rows end in a newline unless they wrap onto the next; the blanks a row
    /// was padded with are dropped when the selection runs past its end. `row` is the cache's
    /// row of an absolute number (`None`: a blank row).
    pub fn text<'a>(&self, row: impl Fn(u64) -> Option<&'a RowPatch>) -> String {
        let (a, b) = self.ends();
        let mut out = String::new();
        for abs in a.0..=b.0 {
            let from = if abs == a.0 { a.1 } else { 0 };
            let last = abs == b.0;
            let to = if last {
                b.1.saturating_add(1)
            } else {
                u16::MAX
            };
            let row = row(abs);
            let wrapped = row.is_some_and(|r| r.wrapped);
            if let Some(row) = row {
                let piece = slice(row, from, to);
                out.push_str(if last || wrapped {
                    &piece
                } else {
                    piece.trim_end_matches(' ')
                });
            }
            if !last && !wrapped {
                out.push('\n');
            }
        }
        out
    }
}

/// The text of `row` in columns `from..to`. Columns are counted as the grid draws them
/// (`runs::batch_row`): a char takes one, two when the next column is in `wide_cols`, and a
/// zero-width char none (it goes with the char before it).
fn slice(row: &RowPatch, from: u16, to: u16) -> String {
    let mut out = String::new();
    let mut col = 0u16;
    let mut taking = false;
    for c in row.runs.iter().flat_map(|(_, t)| t.chars()) {
        if c.width() == Some(0) {
            if taking {
                out.push(c);
            }
            continue;
        }
        let w = 1 + u16::from(row.wide_cols.contains(&(col + 1)));
        // a wide char is taken when either of its halves is selected
        taking = col < to && col + w > from;
        if taking {
            out.push(c);
        }
        col += w;
        if col >= to {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(abs: u64, text: &str, wrapped: bool) -> RowPatch {
        RowPatch {
            abs,
            wrapped,
            runs: vec![(0, text.to_owned())],
            wide_cols: Vec::new(),
        }
    }

    fn text(sel: Sel, rows: &[RowPatch]) -> String {
        sel.text(|abs| rows.iter().find(|r| r.abs == abs))
    }

    #[test]
    fn a_drag_copies_its_cells_in_reading_order_whichever_way_it_went() {
        let c = [row(5, "hello world", false), row(6, "second", false)];
        let sel = Sel {
            anchor: (5, 6),
            head: (5, 10),
        };
        assert_eq!(text(sel, &c), "world");
        let back = Sel {
            anchor: (6, 2),
            head: (5, 6),
        };
        assert_eq!(text(back, &c), "world\nsec");
        assert_eq!(back.cols_of(5, 80), Some((6, 80)));
        assert_eq!(back.cols_of(6, 80), Some((0, 3)));
        assert_eq!(back.cols_of(7, 80), None);
    }

    #[test]
    fn a_wrapped_line_is_copied_as_one_and_padding_is_dropped() {
        // a URL over two rows, then a padded row, a blank row the holder never sent, and a prompt
        let c = [
            row(1, "https://a.b/?x=1&", true),
            row(2, "y=2   ", false),
            row(4, "$ ", false),
        ];
        let all = Sel {
            anchor: (1, 0),
            head: (4, 0),
        };
        assert_eq!(text(all, &c), "https://a.b/?x=1&y=2\n\n$");
    }

    #[test]
    fn wide_and_combining_chars_keep_their_columns() {
        let mut r = row(1, "a日e\u{301}z", false);
        r.wide_cols = vec![2]; // 日 is columns 1 and 2
        let c = [r];
        let of = |from, to| {
            let sel = Sel {
                anchor: (1, from),
                head: (1, to),
            };
            text(sel, &c)
        };
        assert_eq!(of(0, 0), "a");
        assert_eq!(of(2, 2), "日", "its second half selects it");
        assert_eq!(of(3, 4), "e\u{301}z");
    }
}
