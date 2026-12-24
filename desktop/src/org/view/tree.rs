//! Where the select screen puts its boxes: the top person, the managers' row and the wires between
//! them, for a stage of a given size; and how the arrow keys walk over them. Pure, so every rule is
//! tested without a window.

use crate::org::head::{GRID, STAND};
use crate::org::model::Org;

/// Height of the name plate under a box's heads.
pub const PLATE: f32 = 28.;
/// Thickness of a wire.
pub const WIRE: f32 = 2.;
/// Cells above a box left free for what pokes out of it: the tallest head is 34.
const HEADROOM: f32 = 13.;
/// Room above the top head for the cursor's tag.
const TAG: f32 = 14.;
/// Between two rows, from a box to the heads of the next: at least, and with room to spare.
const DROP: f32 = 30.;
const DROP_MAX: f32 = 70.;
/// Between two boxes of a row, in cells: heads have ears.
const GAP: f32 = 7.;
/// The largest a head's cell gets, and the smallest.
const CELLS: std::ops::RangeInclusive<usize> = 2..=6;

/// A rectangle of the stage, in logical pixels from its top left corner.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    /// From the stage's left edge.
    pub x: f32,
    /// From its top.
    pub y: f32,
    /// Width.
    pub w: f32,
    /// Height.
    pub h: f32,
}

impl Rect {
    fn centre(&self) -> f32 {
        self.x + self.w / 2.
    }
}

/// The stage laid out.
#[derive(Clone, Debug, PartialEq)]
pub struct Tree {
    /// Side of a head's cell.
    pub cell: f32,
    /// How tall the stage is.
    pub high: f32,
    /// The top people's boxes, in order.
    pub top: Vec<Rect>,
    /// The managers' boxes, in order.
    pub row: Vec<Rect>,
    /// The lines between them.
    pub wires: Vec<Rect>,
}

fn width_of(seats: usize, cell: f32) -> f32 {
    (seats.max(1) * GRID) as f32 * cell
}

fn row_width(seats: &[usize], cell: f32) -> f32 {
    let boxes: f32 = seats.iter().map(|n| width_of(*n, cell)).sum();
    boxes + GAP * cell * seats.len().saturating_sub(1) as f32
}

/// Height of a row: heads, what pokes out, and the plate.
fn row_height(cell: f32) -> f32 {
    (STAND as f32 + HEADROOM) * cell + PLATE
}

fn place(seats: &[usize], cell: f32, wide: f32, y: f32) -> Vec<Rect> {
    let mut x = ((wide - row_width(seats, cell)) / 2.).max(0.).round();
    let boxes = seats.iter().map(|n| {
        let w = width_of(*n, cell);
        let rect = Rect {
            x,
            y,
            w,
            h: STAND as f32 * cell + PLATE,
        };
        x += w + GAP * cell;
        rect
    });
    boxes.collect()
}

/// The largest layout that fits `wide` by `high`; `top` and `row` say how many seats each box has.
pub fn tree(top: &[usize], row: &[usize], wide: f32, high: f32) -> Tree {
    let tall = |cell: f32| TAG + 2. * row_height(cell) + DROP;
    let fits = |cell: f32| {
        row_width(row, cell).max(row_width(top, cell)) <= wide - 24. && tall(cell) <= high
    };
    let cell = CELLS
        .rev()
        .map(|c| c as f32)
        .find(|c| fits(*c))
        .unwrap_or(*CELLS.start() as f32);
    let drop = (DROP + (high - tall(cell)) * 0.3)
        .clamp(DROP, DROP_MAX)
        .round();
    let first = TAG + HEADROOM * cell;
    let second = first + STAND as f32 * cell + PLATE + drop + HEADROOM * cell;
    let top = place(top, cell, wide, first);
    let row = place(row, cell, wide, second);
    let wires = wires(&top, &row, drop);
    Tree {
        cell,
        high: tall(cell) - DROP + drop,
        top,
        row,
        wires,
    }
}

/// From the first top box down to a bar over the row, and from the bar to every box of it.
fn wires(top: &[Rect], row: &[Rect], drop: f32) -> Vec<Rect> {
    let (Some(boss), Some(first), Some(last)) = (top.first(), row.first(), row.last()) else {
        return Vec::new();
    };
    let bar = (boss.y + boss.h + drop / 2.).round();
    let down = |x: f32, from: f32, to: f32| Rect {
        x: (x - WIRE / 2.).round(),
        y: from,
        w: WIRE,
        h: to - from,
    };
    let (left, right) = (
        first.centre().min(boss.centre()),
        last.centre().max(boss.centre()),
    );
    let mut wires = vec![
        down(boss.centre(), boss.y + boss.h, bar),
        Rect {
            x: (left - WIRE / 2.).round(),
            y: bar,
            w: right - left + WIRE,
            h: WIRE,
        },
    ];
    wires.extend(row.iter().map(|b| down(b.centre(), bar, b.y)));
    wires
}

/// Where the cursor is: on a person, or on one of that person's branches.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    /// The person's id.
    pub person: String,
    /// Which of their branches, when it is down there.
    pub branch: Option<usize>,
}

/// An arrow key.
#[allow(missing_docs)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

impl Cursor {
    /// On the person called `id`.
    pub fn on(id: &str) -> Self {
        Cursor {
            person: id.to_owned(),
            branch: None,
        }
    }

    /// Where an arrow key takes it. Branches stand in rows of `per_row`; the ends stop it.
    pub fn step(&self, org: &Org, dir: Dir, per_row: usize) -> Cursor {
        let (top, row) = org.ranks();
        let up_top = top.iter().any(|p| p.id == self.person);
        let rank = if up_top { &top } else { &row };
        let Some(at) = rank.iter().position(|p| p.id == self.person) else {
            // Gone from the org: start over on the first manager.
            let first = row.first().or(top.first());
            return first.map_or_else(Cursor::default, |p| Cursor::on(&p.id));
        };
        let count = rank[at].branches.len();
        let per_row = per_row.max(1);
        if let Some(b) = self.branch {
            let to = match dir {
                Dir::Left => b.checked_sub(1),
                Dir::Right => Some(b + 1),
                Dir::Up if b < per_row => return Cursor::on(&self.person),
                Dir::Up => Some(b - per_row),
                Dir::Down if b / per_row < count.saturating_sub(1) / per_row => {
                    Some((b + per_row).min(count - 1))
                }
                Dir::Down => None,
            };
            let to = to.filter(|b| *b < count).unwrap_or(b);
            return Cursor {
                person: self.person.clone(),
                branch: Some(to),
            };
        }
        let beside = |i: Option<usize>| {
            let there = i.and_then(|i| rank.get(i));
            there.map_or_else(|| self.clone(), |p| Cursor::on(&p.id))
        };
        match dir {
            Dir::Left => beside(at.checked_sub(1)),
            Dir::Right => beside(Some(at + 1)),
            Dir::Up if up_top => self.clone(),
            Dir::Up => top.first().map_or(self.clone(), |p| Cursor::on(&p.id)),
            Dir::Down if up_top => row
                .get(row.len() / 2)
                .map_or(self.clone(), |p| Cursor::on(&p.id)),
            Dir::Down => Cursor {
                person: self.person.clone(),
                branch: (count > 0).then_some(0),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::org::fixture::Fixture;
    use std::time::Instant;

    const ROW: [usize; 6] = [1, 2, 2, 1, 1, 1];

    #[test]
    fn heads_grow_with_the_stage_and_never_leave_it() {
        let cell = |w: f32, h: f32| tree(&[1], &ROW, w, h).cell;
        assert_eq!(cell(1150., 560.), 3., "eight heads in a row");
        assert_eq!(cell(1200., 640.), 4.);
        assert_eq!(cell(2240., 900.), 6.);
        assert_eq!(cell(2240., 350.), 3., "the height holds it back");
        assert_eq!(cell(300., 200.), 2., "never smaller than two");
        for (w, h) in [(700., 400.), (1150., 560.), (2240., 900.)] {
            let t = tree(&[1], &ROW, w, h);
            assert!(t.high <= h, "{w}x{h}");
            for b in t.top.iter().chain(&t.row).chain(&t.wires) {
                assert!(b.x >= 0. && b.x + b.w <= w && b.y + b.h <= t.high + 0.1);
            }
        }
    }

    #[test]
    fn a_pair_has_a_box_twice_as_wide_and_every_box_has_a_wire() {
        let t = tree(&[1], &ROW, 1150., 560.);
        assert_eq!(t.row[1].w, 2. * t.row[0].w);
        assert_eq!(t.wires.len(), 2 + ROW.len());
        for (wire, b) in t.wires[2..].iter().zip(&t.row) {
            assert_eq!(wire.y + wire.h, b.y);
            assert!((wire.x + 1. - (b.x + b.w / 2.)).abs() <= 1.);
        }
        assert!(tree(&[], &ROW, 1150., 560.).wires.is_empty());
    }

    #[test]
    fn the_arrows_walk_the_tree() {
        let org = Fixture::new("start", Instant::now()).look(Instant::now());
        let go = |from: &Cursor, dir| from.step(&org, dir, 3);
        let femme = Cursor::on("femme");
        let accountant = go(&femme, Dir::Left);
        assert_eq!(accountant.person, "accountant");
        assert_eq!(go(&accountant, Dir::Left), accountant, "the row's end");
        assert_eq!(go(&femme, Dir::Right).person, "inference");
        let desk = go(&femme, Dir::Up);
        assert_eq!(desk.person, "desk");
        assert_eq!(go(&desk, Dir::Up), desk);
        assert_eq!(go(&desk, Dir::Down).person, "academy", "the middle");
        // femme has seven branches: rows of three, three and one.
        let first = go(&femme, Dir::Down);
        assert_eq!(first.branch, Some(0));
        assert_eq!(go(&first, Dir::Left), first);
        assert_eq!(go(&first, Dir::Up), femme);
        let below = go(&go(&first, Dir::Right), Dir::Down);
        assert_eq!(below.branch, Some(4));
        assert_eq!(
            go(&below, Dir::Down).branch,
            Some(6),
            "the last row is short"
        );
        assert_eq!(go(&go(&below, Dir::Down), Dir::Down).branch, Some(6));
        assert_eq!(go(&below, Dir::Up).branch, Some(1));
    }

    #[test]
    fn a_cursor_on_somebody_who_left_starts_over() {
        let org = Fixture::new("start", Instant::now()).look(Instant::now());
        let gone = Cursor::on("nobody");
        assert_eq!(gone.step(&org, Dir::Down, 3).person, "accountant");
        assert_eq!(gone.step(&Org::default(), Dir::Down, 3), Cursor::default());
    }
}
