//! How a note is laid out: each line of the text shaped in its own size, with room before it for a tick, a
//! dot or a number, and the ways between a place on the page and a place in the text.
//!
//! A line that did not change is not shaped again ([`Rows`]), so a long note costs what is new in it.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    font, point, px, size, Bounds, FontStyle, FontWeight, Hsla, Pixels, Point, SharedString,
    TextRun, UnderlineStyle, Window, WrappedLine,
};

use super::doc::Doc;
use super::text::{self, Kind, Link, Shown};
use crate::theme::{accent_text, ink, muted, panel, BODY_SIZE, FONT_MONO, FONT_UI};

/// The room a list's mark has, and how far one step in is.
pub const MARK_W: Pixels = px(25.);
const STEP_W: Pixels = px(20.);

/// What a line of some kind looks like.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    size: Pixels,
    high: Pixels,
    /// Free room above it.
    above: Pixels,
    bold: bool,
}

fn look(kind: Kind) -> Look {
    let look = |size, high, above, bold| Look {
        size,
        high: px(high),
        above: px(above),
        bold,
    };
    match kind {
        Kind::Title => look(px(21.), 30., 0., true),
        Kind::Heading(1) => look(px(18.), 26., 10., true),
        Kind::Heading(2) => look(px(16.), 24., 8., true),
        Kind::Heading(_) => look(BODY_SIZE, 22., 6., true),
        Kind::Check(_) => look(BODY_SIZE, 22., 2., false),
        _ => look(BODY_SIZE, 22., 0., false),
    }
}

/// All a line's look depends on.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    text: String,
    kind: (u8, u32),
    depth: usize,
    words: usize,
    caret: Option<Range<usize>>,
    width: u32,
    dark: bool,
}

/// One line of the text, shaped.
#[derive(Debug)]
pub struct Row {
    pub kind: Kind,
    /// Where its words start, from the page's left.
    pub left: Pixels,
    /// How high each of its lines on the page is.
    pub high: Pixels,
    above: Pixels,
    pub shaped: WrappedLine,
    shown: Shown,
    /// Where each of its lines on the page ends, in the words as drawn.
    ends: Vec<usize>,
    pub links: Vec<Link>,
}

impl Row {
    fn new(key: &Key, kind: Kind, window: &Window) -> Self {
        let line = &key.text;
        let (runs, links) = text::runs(line, key.words..line.len());
        let shown = Shown::new(line, key.words..line.len(), &runs, key.caret.as_ref());
        let look = look(kind);
        let left = match kind.is_list() {
            true => STEP_W * key.depth as f32 + MARK_W,
            false => px(0.),
        };
        let words = match kind {
            Kind::Check(true) => muted(),
            _ => ink(),
        };
        let styled: Vec<TextRun> = shown
            .styles
            .iter()
            .map(|(len, style, is_mark)| {
                let mut font = font(if style.code { FONT_MONO } else { FONT_UI });
                if look.bold || style.bold {
                    font.weight = FontWeight::BOLD;
                }
                if style.italic {
                    font.style = FontStyle::Italic;
                }
                let color: Hsla = match () {
                    _ if *is_mark => muted().into(),
                    _ if style.link => accent_text().into(),
                    _ => words.into(),
                };
                TextRun {
                    len: *len,
                    font,
                    color,
                    background_color: (style.code && !is_mark).then(|| panel().into()),
                    underline: (style.link && !is_mark).then_some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(color),
                        wavy: false,
                    }),
                    strikethrough: None,
                }
            })
            .collect();
        let width = (Pixels::from(f32::from_bits(key.width)) - left).max(px(40.));
        let shaped = window
            .text_system()
            .shape_text(
                SharedString::from(shown.text.clone()),
                look.size,
                &styled,
                Some(width),
                None,
            )
            .ok()
            .and_then(|mut lines| (!lines.is_empty()).then(|| lines.remove(0)))
            .unwrap_or_default();
        let wraps = shaped.wrap_boundaries().iter();
        let ends = onward(
            wraps
                .map(|b| shaped.runs()[b.run_ix].glyphs[b.glyph_ix].index)
                .chain([shown.text.len()]),
        );
        Row {
            kind,
            left,
            high: look.high,
            above: look.above,
            shaped,
            shown,
            ends,
            links,
        }
    }

    pub fn height(&self) -> Pixels {
        self.high * self.ends.len() as f32
    }

    /// The words of its line `k` on the page.
    fn part(&self, k: usize) -> Range<usize> {
        let start = if k == 0 { 0 } else { self.ends[k - 1] };
        start..self.ends[k]
    }

    fn x(&self, at: usize) -> Pixels {
        self.shaped.unwrapped_layout.x_for_index(at)
    }

    /// The line on the page a place in the words is on. Where one ends the next one starts.
    fn part_of(&self, drawn: usize) -> usize {
        let k = self.ends.iter().position(|end| drawn < *end);
        k.unwrap_or(self.ends.len() - 1)
    }

    /// Where `at` (from the line's start) is, from the row's top left.
    fn place(&self, at: usize) -> Point<Pixels> {
        let drawn = self.shown.drawn(at);
        let k = self.part_of(drawn);
        point(
            self.left + self.x(drawn) - self.x(self.part(k).start),
            self.high * k as f32,
        )
    }

    /// The place in the line nearest to `x` on its line `k` on the page.
    fn near(&self, k: usize, x: Pixels) -> usize {
        let part = self.part(k);
        let from = self.x(part.start);
        let at = self
            .shaped
            .unwrapped_layout
            .closest_index_for_x((x - self.left).max(px(0.)) + from);
        let mut at = at.clamp(part.start, part.end);
        if k + 1 < self.ends.len() && at == part.end {
            // The end of this one is where the next starts: stay on this one.
            let last = self.shown.text[part.clone()].chars().next_back();
            at -= last.map_or(0, char::len_utf8);
        }
        self.shown.noted(at)
    }

    /// The boxes around `range` (from the line's start), from the row's top left.
    fn boxes(&self, range: &Range<usize>) -> Vec<Bounds<Pixels>> {
        let drawn = self.shown.drawn(range.start)..self.shown.drawn(range.end);
        (0..self.ends.len())
            .filter_map(|k| {
                let part = self.part(k);
                let (a, b) = (drawn.start.max(part.start), drawn.end.min(part.end));
                let from = self.x(part.start);
                (a < b).then(|| {
                    Bounds::new(
                        point(self.left + self.x(a) - from, self.high * k as f32),
                        size(self.x(b) - self.x(a), self.high),
                    )
                })
            })
            .collect()
    }
}

/// `ends` with none before the one it follows. The glyphs of Arabic or Hebrew run backwards through the
/// words, so where such a line wraps can be before where the last one did.
fn onward(ends: impl Iterator<Item = usize>) -> Vec<usize> {
    let mut far = 0;
    ends.map(|end| {
        far = end.max(far);
        far
    })
    .collect()
}

/// A row and where it is on the page.
#[derive(Clone, Debug)]
pub struct Placed {
    pub row: Rc<Row>,
    pub top: Pixels,
    /// Where its line starts in the text.
    pub start: usize,
    end: usize,
}

/// The rows shaped last time.
#[derive(Default)]
pub struct Rows {
    kept: HashMap<Key, Rc<Row>>,
    /// How many were shaped, for the tests.
    pub shaped: usize,
}

/// A note laid out for a width.
#[derive(Clone, Debug, Default)]
pub struct Page {
    pub rows: Vec<Placed>,
    pub height: Pixels,
}

impl Page {
    /// `doc` at `width`; with `typing` the marks around the caret show.
    pub fn new(doc: &Doc, width: Pixels, typing: bool, rows: &mut Rows, window: &Window) -> Self {
        let sel = doc.selection();
        let dark = crate::theme::is_dark();
        let mut kept = HashMap::with_capacity(doc.lines().len());
        let mut page = Page::default();
        for l in doc.lines() {
            let near = typing && sel.start <= l.range.end && sel.end >= l.range.start;
            let from = |at: usize| at.clamp(l.range.start, l.range.end) - l.range.start;
            let kind = match l.kind {
                Kind::Title => (0, 0),
                Kind::Heading(n) => (1, n.into()),
                Kind::Check(done) => (2, done.into()),
                Kind::Bullet => (3, 0),
                Kind::Number(n) => (4, n),
                Kind::Plain => (5, 0),
            };
            let key = Key {
                text: doc.text()[l.range.clone()].to_owned(),
                kind,
                depth: l.depth,
                words: l.words - l.range.start,
                caret: near.then(|| from(sel.start)..from(sel.end)),
                width: f32::from(width).to_bits(),
                dark,
            };
            let row = match rows.kept.get(&key).or_else(|| kept.get(&key)) {
                Some(row) => row.clone(),
                None => {
                    rows.shaped += 1;
                    Rc::new(Row::new(&key, l.kind, window))
                }
            };
            if !page.rows.is_empty() {
                page.height += row.above;
            }
            page.rows.push(Placed {
                top: page.height,
                start: l.range.start,
                end: l.range.end,
                row: row.clone(),
            });
            page.height += row.height();
            kept.insert(key, row);
        }
        rows.kept = kept;
        page
    }

    fn row_of(&self, at: usize) -> usize {
        self.rows
            .partition_point(|r| r.start <= at)
            .saturating_sub(1)
    }

    /// The caret's box for a place in the text.
    pub fn caret(&self, at: usize) -> Bounds<Pixels> {
        let Some(r) = self.rows.get(self.row_of(at)) else {
            return Bounds::default();
        };
        let p = r.row.place(at - r.start);
        Bounds::new(point(p.x, r.top + p.y), size(px(2.), r.row.high))
    }

    /// The row at `y`, and the line of it: the nearest one.
    fn row_at(&self, y: Pixels) -> (usize, usize) {
        let i = self
            .rows
            .iter()
            .position(|r| y < r.top + r.row.height())
            .unwrap_or(self.rows.len().saturating_sub(1));
        let r = &self.rows[i];
        let k = (f32::from(y - r.top) / f32::from(r.row.high)).max(0.) as usize;
        (i, k.min(r.row.ends.len() - 1))
    }

    /// The place in the text nearest to `p`.
    pub fn near(&self, p: Point<Pixels>) -> usize {
        if self.rows.is_empty() {
            return 0;
        }
        let (i, k) = self.row_at(p.y);
        self.rows[i].start + self.rows[i].row.near(k, p.x)
    }

    /// The place `lines` lines on the page below (above) `at`, at `x`; past the first or last line, its end.
    pub fn below(&self, at: usize, lines: isize, x: Pixels) -> usize {
        let i = self.row_of(at);
        let r = &self.rows[i];
        let mut k = r.row.part_of(r.row.shown.drawn(at - r.start));
        let mut i = i;
        for _ in 0..lines.unsigned_abs() {
            if lines < 0 {
                match (k, i) {
                    (0, 0) => return 0,
                    (0, _) => {
                        i -= 1;
                        k = self.rows[i].row.ends.len() - 1;
                    }
                    _ => k -= 1,
                }
            } else if k + 1 < self.rows[i].row.ends.len() {
                k += 1;
            } else if i + 1 < self.rows.len() {
                i += 1;
                k = 0;
            } else {
                return self.rows[i].end;
            }
        }
        self.rows[i].start + self.rows[i].row.near(k, x)
    }

    /// The boxes a selection fills. A line's end that is in it shows as a little more.
    pub fn boxes(&self, range: &Range<usize>) -> Vec<Bounds<Pixels>> {
        let mut out = Vec::new();
        for r in &self.rows {
            if r.start > range.end || r.end < range.start || range.is_empty() {
                continue;
            }
            let part = range.start.max(r.start) - r.start..range.end.min(r.end) - r.start;
            let mut boxes = r.row.boxes(&part);
            if range.end > r.end {
                let p = r.row.place(r.end - r.start);
                match boxes.last_mut().filter(|b| b.origin.y == p.y) {
                    Some(b) => b.size.width += px(5.),
                    None => boxes.push(Bounds::new(p, size(px(5.), r.row.high))),
                }
            }
            for b in &mut boxes {
                b.origin.y += r.top;
            }
            out.append(&mut boxes);
        }
        out
    }

    /// The box of row `i`'s tick, dot or number.
    pub fn mark(&self, i: usize) -> Option<Bounds<Pixels>> {
        let r = self.rows.get(i).filter(|r| r.row.kind.is_list())?;
        Some(Bounds::new(
            point(r.row.left - MARK_W, r.top),
            size(MARK_W, r.row.high),
        ))
    }

    /// The tick at `p`, by its line.
    pub fn tick_at(&self, p: Point<Pixels>) -> Option<usize> {
        let i = self.rows.iter().position(|r| {
            let own = r.top..r.top + r.row.high;
            own.contains(&p.y)
        })?;
        let tick = matches!(self.rows[i].row.kind, Kind::Check(_));
        (tick && self.mark(i)?.contains(&p)).then_some(i)
    }

    /// The links of row `i`: the boxes of their words, and where they go.
    pub fn links(&self, i: usize) -> Vec<(Vec<Bounds<Pixels>>, String)> {
        let r = &self.rows[i];
        let all = r.row.links.iter().map(|l| {
            let mut boxes = r.row.boxes(&l.range);
            for b in &mut boxes {
                b.origin.y += r.top;
            }
            (boxes, l.url.clone())
        });
        all.collect()
    }

    pub fn link_at(&self, p: Point<Pixels>) -> Option<String> {
        let i = self
            .rows
            .iter()
            .position(|r| (r.top..r.top + r.row.height()).contains(&p.y))?;
        let hit = |boxes: &[Bounds<Pixels>]| boxes.iter().any(|b| b.contains(&p));
        self.links(i)
            .into_iter()
            .find(|(boxes, _)| hit(boxes))
            .map(|(_, url)| url)
    }
}

#[cfg(test)]
mod tests {
    use super::onward;

    #[test]
    fn a_line_never_ends_before_it_starts() {
        assert_eq!(onward([5, 9, 14].into_iter()), [5, 9, 14]);
        assert_eq!(onward([12, 4, 20].into_iter()), [12, 12, 20]);
        assert_eq!(onward([0].into_iter()), [0]);
    }
}
