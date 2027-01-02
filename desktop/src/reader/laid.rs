//! Where the blocks of a document are on a page, without laying all of them out: the height of a block
//! is guessed from its words until it was drawn once, and is what it was drawn as from then on.

use std::ops::Range;

use crate::transcript::markdown::{Block, Inline};

/// The space around a document, and the one between two of its blocks.
pub(super) const EDGE: f32 = 16.;
pub(super) const GAP: f32 = 8.;

/// A letter's width and the height of its line, in the text of a page and in code.
const TEXT: (f32, f32) = (7.4, 21.);
const CODE: (f32, f32) = (7.8, 18.2);

/// What is kept for a picture that has not come.
const PICTURE: f32 = 32.;

pub(super) struct Laid {
    /// The width of the page it was made for.
    pub width: f32,
    heights: Vec<f32>,
    tops: Vec<f32>,
}

impl Laid {
    pub(super) fn guess(blocks: &[Block], width: f32) -> Laid {
        let room = (width - 2. * EDGE).max(80.);
        let mut laid = Laid {
            width,
            heights: blocks.iter().map(|b| height(b, room)).collect(),
            tops: Vec::new(),
        };
        laid.place();
        laid
    }

    fn place(&mut self) {
        let mut at = EDGE;
        let next = |h: &f32| {
            let top = at;
            at += h + GAP;
            top
        };
        self.tops = self.heights.iter().map(next).collect();
    }

    pub(super) fn is_empty(&self) -> bool {
        self.heights.is_empty()
    }

    pub(super) fn top(&self, at: usize) -> f32 {
        self.tops[at]
    }

    pub(super) fn bottom(&self, at: usize) -> f32 {
        self.tops[at] + self.heights[at]
    }

    /// How tall the page is, with the space around it.
    pub(super) fn whole(&self) -> f32 {
        let last = self.heights.len().checked_sub(1);
        last.map_or(0., |last| self.bottom(last) + EDGE)
    }

    /// The blocks that show between `from` and `to`, at least one.
    pub(super) fn between(&self, from: f32, to: f32) -> Range<usize> {
        let last = self.heights.len().saturating_sub(1);
        let first = (0..last).find(|i| self.bottom(*i) >= from).unwrap_or(last);
        let end = self.tops.partition_point(|top| *top <= to);
        first..end.clamp(first + 1, last + 1)
    }

    /// The blocks from `first` on were drawn this tall; whether one was not as tall as thought.
    pub(super) fn drawn(&mut self, first: usize, tall: impl Iterator<Item = f32>) -> bool {
        let mut other = false;
        for (h, tall) in self.heights[first..].iter_mut().zip(tall) {
            // The layout rounds to whole pixels, this way or that with where a block is.
            if (*h - tall).abs() > 1.1 {
                *h = tall;
                other = true;
            }
        }
        if other {
            self.place();
        }
        other
    }
}

/// How tall a text is in `room`, by the number of its letters.
fn lines(text: &str, room: f32, (letter, line): (f32, f32)) -> f32 {
    let in_line = (room / letter).max(1.);
    let of = |l: &str| (l.len() as f32 / in_line).ceil().max(1.);
    text.split('\n').map(of).sum::<f32>() * line
}

fn height(block: &Block, room: f32) -> f32 {
    let words = |t: &Inline, room: f32| lines(&t.text, room, TEXT);
    let stack = |blocks: &[Block], room: f32, gap: f32| {
        let sum: f32 = blocks.iter().map(|b| height(b, room)).sum();
        sum + gap * blocks.len().saturating_sub(1) as f32
    };
    match block {
        Block::Paragraph(text) => words(text, room),
        Block::Heading { text, .. } => 4. + words(text, room) * 1.2,
        Block::Code { lang, code } => {
            let head = if lang.is_some() { 20. } else { 8. };
            head + lines(code, room - 22., CODE) + 10.
        }
        Block::List { items, .. } => {
            let item = |i: &_| {
                let crate::transcript::markdown::ListItem { blocks, .. } = i;
                stack(blocks, room - 30., 4.)
            };
            items.iter().map(item).sum::<f32>() + 3. * items.len().saturating_sub(1) as f32
        }
        Block::Quote(inner) => stack(inner, room - 13., 6.),
        Block::Rule => 9.,
        Block::Table { head, rows, .. } => {
            let row = |cells: &Vec<Inline>| {
                let room = room / cells.len().max(1) as f32 - 16.;
                let tall = cells.iter().map(|c| words(c, room));
                tall.fold(TEXT.1, f32::max) + 6.
            };
            row(head) + rows.iter().map(row).sum::<f32>() + 3.
        }
        Block::Image { .. } => PICTURE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::markdown::parse_page;

    fn laid(src: &str) -> Laid {
        Laid::guess(&parse_page(src).blocks, 600.)
    }

    #[test]
    fn blocks_follow_each_other_and_are_found_by_where_they_are() {
        let mut l = laid("a\n\nb\n\nc\n\nd");
        assert_eq!((l.top(0), l.top(1)), (16., 16. + 21. + 8.));
        assert_eq!(l.whole(), 16. + 4. * 21. + 3. * 8. + 16.);
        assert_eq!(l.between(0., 1000.), 0..4);
        assert_eq!(l.between(l.top(2), l.top(2) + 1.), 2..3);
        assert_eq!(l.between(-500., -400.), 0..1, "at least one");
        assert_eq!(l.between(5000., 6000.), 3..4);

        // Two of them are taller than thought: what follows moves.
        assert!(l.drawn(1, [50., 60.].into_iter()));
        assert_eq!(l.top(3), 16. + 21. + 50. + 60. + 3. * 8.);
        assert!(!l.drawn(1, [50., 61.].into_iter()), "only rounded");
    }

    #[test]
    fn a_guess_grows_with_what_is_there() {
        let tall = |src: &str| laid(src).whole();
        assert!(tall(&"word ".repeat(200)) > tall("word") + 200.);
        assert!(tall("```\na\nb\nc\nd\n```") > tall("```\na\n```") + 50.);
        assert!(tall("|a|\n|-|\n|b|\n|c|") > tall("|a|\n|-|\n|b|") + 20.);
        assert!(tall("- a\n- b\n\n  c") > tall("- a") + 40.);
        assert!(laid("").is_empty());
        assert_eq!(laid("").whole(), 0.);
    }
}
