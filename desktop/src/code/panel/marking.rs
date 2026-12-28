//! Text the mouse selects on the lines, and ctrl-c copies.
//!
//! Not the window's own text selection, which the transcript uses (`transcript/select.rs`): that one is
//! a band across the window, so it would take both columns of a split diff and the transcript beside
//! them, it lets go when a line at one of its ends scrolls away, and it drops blank lines. This one
//! counts in lines of the file: it stays through scrolling, a fold that opens and an edit elsewhere in
//! the file, and copies what is in the file, without the numbers and signs.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{canvas, ClipboardItem, IntoElement, Pixels, Point, Styled as _, TextLayout};

use super::*;
use crate::viewer::text::drawn_part;

/// How often the list is pushed on while the pointer is held above or below it, and how far at most.
const PUSH: Duration = Duration::from_millis(33);
const PUSH_MAX: f32 = 30.;

/// A place in the text: a line of a version, and the byte of it as it is drawn. `usize::MAX` is the
/// line's end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Spot {
    which: Which,
    line: usize,
    at: usize,
}

/// What is selected: from where the press was to where the pointer went.
#[derive(Clone, Copy, Debug)]
pub(super) struct Marking {
    from: Spot,
    to: Spot,
    /// The button is down.
    held: bool,
}

/// The texts of the lines that are on the screen, each with its place there.
type Texts = Rc<RefCell<HashMap<(Which, usize), TextLayout>>>;

/// What of a frame the selection needs: where the texts of the lines were drawn, and the rows it goes
/// over, from the first (with the byte it begins at) to the last (with the one it ends before).
#[derive(Default)]
pub(super) struct Drawn {
    texts: Texts,
    rows: Option<((usize, usize), (usize, usize))>,
}

/// The word of `line` at byte `at`: letters, digits and `_`, or the one sign that is there.
fn word(line: &str, at: usize) -> std::ops::Range<usize> {
    let of_word = |c: char| c.is_alphanumeric() || c == '_';
    let at = line
        .char_indices()
        .map(|(i, _)| i)
        .take_while(|i| *i <= at)
        .last()
        .unwrap_or(0);
    let Some(here) = line[at..].chars().next() else {
        return at..at;
    };
    if !of_word(here) {
        return at..at + here.len_utf8();
    }
    let before = line[..at].chars().rev().take_while(|c| of_word(*c));
    let after = line[at..].chars().take_while(|c| of_word(*c));
    let len = |c: char| c.len_utf8();
    at - before.map(len).sum::<usize>()..at + after.map(len).sum::<usize>()
}

impl Panel {
    /// A frame begins: the lines are drawn anew.
    pub(in crate::code) fn begin_frame(&mut self) {
        self.drawn.texts.borrow_mut().clear();
        self.drawn.rows = self.marked_rows();
    }

    /// Goes beside the text of a line and notes where it is, once it has a place. The list also makes
    /// lines that it only measures, for later: asking one of those where a byte of it is would end the
    /// app.
    pub(in crate::code) fn place_of(
        &self,
        which: Which,
        line: usize,
        text: TextLayout,
    ) -> impl IntoElement {
        let texts = self.drawn.texts.clone();
        canvas(
            move |_, _, _| {
                texts.borrow_mut().insert((which, line), text);
            },
            |_, _, _, _| (),
        )
        .absolute()
        .size_0()
    }

    fn marked_rows(&self) -> Option<((usize, usize), (usize, usize))> {
        let m = self.marking.filter(|m| m.from != m.to)?;
        let end = |s: Spot| Some((self.row_of(s.which, s.line)?, s.at));
        let (a, b) = (end(m.from)?, end(m.to)?);
        Some((a.min(b), a.max(b)))
    }

    /// The version whose column the selection is in, when the two are side by side.
    pub(in crate::code) fn column(&self) -> Option<Which> {
        let split = self.layout() == Layout::Split;
        self.marking.filter(|_| split).map(|m| m.from.which)
    }

    /// What of the drawn text of `which` in row `ix` is selected; to the end is `usize::MAX`.
    pub(in crate::code) fn marked(
        &self,
        ix: usize,
        which: Which,
    ) -> Option<std::ops::Range<usize>> {
        let (first, last) = self.drawn.rows?;
        if self.column().is_some_and(|c| c != which) || !(first.0..=last.0).contains(&ix) {
            return None;
        }
        let from = if ix == first.0 { first.1 } else { 0 };
        let to = if ix == last.0 { last.1 } else { usize::MAX };
        Some(from..to)
    }

    /// The selected text as it is in the file. A fold in it counts with the lines it hides.
    pub(in crate::code) fn marked_text(&self) -> Option<String> {
        let (first, last) = self.marked_rows()?;
        let mut out: Vec<&str> = Vec::new();
        for ix in first.0..=last.0 {
            let (which, lines) = match (self.rows.get(ix)?, self.column()) {
                (Row::Code(RowKind::Fold { new, len, .. }), _) => (Which::New, *new..new + len),
                (Row::Code(row), column) => {
                    let sides = [Which::New, Which::Old].into_iter();
                    let mut sides = sides.filter(|w| column.is_none_or(|c| c == *w));
                    match sides.find_map(|w| Some((w, line_of(row, w)?))) {
                        Some((which, line)) => (which, line..line + 1),
                        None => continue,
                    }
                }
                _ => continue,
            };
            let from = if ix == first.0 { first.1 } else { 0 };
            let to = if ix == last.0 { last.1 } else { usize::MAX };
            let whole = lines.len() > 1;
            for line in lines {
                let line = self.side(which)?.line(line);
                let part = if whole {
                    0..line.len()
                } else {
                    drawn_part(line, from..to)
                };
                out.push(&line[part]);
            }
        }
        Some(out.join("\n")).filter(|t| !t.is_empty())
    }

    /// Copies the selected text. False when there is none.
    pub(in crate::code) fn copy_marked(&self, cx: &mut App) -> bool {
        let text = self.marked_text();
        text.map(|t| cx.write_to_clipboard(ClipboardItem::new_string(t)))
            .is_some()
    }

    /// Lets the selected text go. False when there was none.
    pub(in crate::code) fn unmark(&mut self, cx: &mut Context<Self>) -> bool {
        self.pushing = None;
        let had = self.marking.take().is_some_and(|m| m.from != m.to);
        if had {
            cx.notify();
        }
        had
    }

    /// The place in the text of `which` nearest to the pointer; above or below the list the first or
    /// last line that shows. With both versions in one column it is in whichever is there.
    fn spot(&self, which: Which, at: Point<Pixels>) -> Option<Spot> {
        let view = self.list.viewport_bounds();
        let y =
            at.y.clamp(view.top(), (view.bottom() - px(1.)).max(view.top()));
        let split = self.layout() == Layout::Split;
        let texts = self.drawn.texts.borrow();
        let top = self.list.logical_scroll_top().item_ix;
        let mut best = None;
        for ix in top..self.rows.len() {
            let Some(b) = self.list.bounds_for_item(ix).filter(|b| b.top() <= y) else {
                break;
            };
            let Row::Code(row) = &self.rows[ix] else {
                continue;
            };
            let sides = [Which::New, Which::Old].into_iter();
            let line = sides
                .filter(|w| !split || *w == which)
                .find_map(|w| Some((w, line_of(row, w)?)));
            let drawn = line.and_then(|(w, l)| Some((w, l, texts.get(&(w, l))?)));
            if let Some((which, line, text)) = drawn {
                best = Some(Spot {
                    which,
                    line,
                    at: if b.bottom() <= y {
                        // under it, on a line of the other side or a comment
                        usize::MAX
                    } else {
                        let at = Point::new(at.x, y);
                        text.index_for_position(at).unwrap_or_else(|near| near)
                    },
                });
            }
        }
        best
    }

    /// A press on the text of a line: a selection begins there. With shift the one that is there goes
    /// on to it; twice takes the word, three times the line.
    pub(in crate::code) fn press_text(
        &mut self,
        which: Which,
        at: Point<Pixels>,
        clicks: usize,
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        self.pushing = None;
        let Some(spot) = self.spot(which, at) else {
            self.unmark(cx);
            return;
        };
        let (from, to) = match (clicks, self.marking) {
            (1, Some(m)) if shift => (m.from, spot),
            (0 | 1, _) => (spot, spot),
            (2, _) => {
                let line = self.side(spot.which).map_or("", |t| t.line(spot.line));
                let (drawn, _) = crate::viewer::text::layout_line(line, &[]);
                let word = word(&drawn, spot.at);
                let to = |at| Spot { at, ..spot };
                (to(word.start), to(word.end))
            }
            _ => (
                Spot { at: 0, ..spot },
                Spot {
                    at: usize::MAX,
                    ..spot
                },
            ),
        };
        self.marking = Some(Marking {
            from,
            to,
            held: true,
        });
        cx.notify();
    }

    /// The pointer moved with the button down.
    pub(in crate::code) fn drag_text(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(m) = self.marking.filter(|m| m.held) else {
            return;
        };
        if let Some(to) = self.spot(m.from.which, at).filter(|to| *to != m.to) {
            self.marking = Some(Marking { to, ..m });
            cx.notify();
        }
        let view = self.list.viewport_bounds();
        let over = if at.y < view.top() {
            at.y - view.top()
        } else {
            (at.y - view.bottom()).max(px(0.))
        };
        self.pushing = (over != px(0.)).then(|| {
            // Above or below the list it scrolls on until the pointer comes back or the button goes up.
            let by = (over / 2.).clamp(px(-PUSH_MAX), px(PUSH_MAX));
            cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(PUSH).await;
                let on = this.update(cx, |p, cx| {
                    p.list.scroll_by(by);
                    let to = p.marking.and_then(|m| p.spot(m.from.which, at));
                    if let (Some(m), Some(to)) = (&mut p.marking, to) {
                        m.to = to;
                    }
                    cx.notify();
                });
                if on.is_err() {
                    return;
                }
            })
        });
    }

    /// The button was let go. True when a selection was being made.
    pub(in crate::code) fn drop_text(&mut self) -> bool {
        self.pushing = None;
        let held = self.marking.is_some_and(|m| m.held);
        self.marking = self
            .marking
            .filter(|m| m.from != m.to)
            .map(|m| Marking { held: false, ..m });
        held
    }

    /// The file was read again: the selection stays on its lines, and goes when one of the two it ends
    /// in is another line now. `before` is what was on show.
    pub(super) fn follow_marking(&mut self, before: Option<&Shown>) {
        let Some(m) = self.marking.take() else {
            return;
        };
        let follow = |s: Spot| {
            let was = before.and_then(|b| match s.which {
                Which::Old => b.old.as_ref(),
                Which::New => b.new.as_ref(),
            })?;
            let is = self.side(s.which)?;
            if was.text() == is.text() {
                return Some(s);
            }
            let line = Diff::of(&was.all(), &is.all()).same_line(s.line)?;
            Some(Spot { line, ..s })
        };
        self.marking = follow(m.from)
            .zip(follow(m.to))
            .map(|(from, to)| Marking { from, to, ..m });
    }
}

#[cfg(test)]
mod tests {
    use super::word;

    #[test]
    fn a_double_click_takes_the_word_or_the_sign() {
        let line = "let größe_1 = a.b;";
        let of = |at| &line[word(line, at)];
        assert_eq!(of(0), "let");
        assert_eq!(of(6), "größe_1");
        assert_eq!(of(line.find('=').unwrap()), "=");
        assert_eq!(of(line.find('b').unwrap()), "b");
        assert_eq!(of(99), ";");
        assert_eq!(word("", 0), 0..0);
    }
}
