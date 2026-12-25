//! The people's heads: pixel art kept as text (`assets/org/<look>.txt`, docs/org.md "Looks") and
//! painted as filled squares on whole device pixels, so it stays crisp at every size and scale.
//!
//! A head stands on the bottom of its box, which is as wide as the head and [`STAND`] cells high, so
//! every head breaks out over its top edge: a hat, a headband, at least a hairline. A look with no
//! file, or one that does not read, is a robot in the seat's colour.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{canvas, fill, point, px, Bounds, IntoElement, Pixels, Rgba, Styled as _, Window};

use super::model::{color, Seat, SeatState};
use crate::theme::{mix, panel, rgb8};

/// Cells across a head and its box.
pub const GRID: usize = 32;
/// Cells up the side of the box: lower than any head, whose top pokes out.
pub const STAND: usize = 22;
/// The highest a head may be, in cells.
pub const TALL: usize = 40;
/// How long one frame of a head's animation shows on the org's own screens...
pub const BEAT: Duration = Duration::from_millis(420);
/// ...and beside text somebody is reading.
pub const CALM: Duration = Duration::from_millis(1000);

/// The files of `assets/org`, by name (`build.rs`).
static FILES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/org_heads.rs"));

/// The robot of a look that has no file, at half the resolution: `A` is the seat's colour, `D` a
/// darker one, `H` a lighter one.
const ROBOT: [&str; 18] = [
    "......LL........",
    ".......K........",
    "...KKKKKKKKKK...",
    "..KAAAAAAAAAAK..",
    ".KAAHHAAAAAAAAK.",
    ".KAHAAAAAAAAAAK.",
    ".KAAKKKKKKKKAAK.",
    "KKAKWWWWWWWWKAKK",
    "KDAKWEEWWEEWKAKK",
    "KDAKWEEWWEEWKADK",
    "KDAKWWWWWWWWKADK",
    "KKAAKKKKKKKKAAKK",
    ".KAAAAAAAAAAAAK.",
    ".KAAKKKKKKKKAAK.",
    ".KAAKMMKMMKMAAK.",
    ".KDAAKKKKKKAADK.",
    "..KDDDDDDDDDDK..",
    "...KKKKKKKKKK...",
];

/// Cells of one colour side by side in a row.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Run {
    x: usize,
    y: usize,
    len: usize,
    color: Rgba,
}

/// A head ready to paint.
#[derive(Debug, PartialEq)]
pub struct Art {
    high: usize,
    /// Blank rows under the head: it is lowered by them, to stand on the floor.
    under: usize,
    runs: Vec<Run>,
}

impl Art {
    fn of(rows: &[Vec<char>], paint: impl Fn(char) -> Option<Rgba>) -> Self {
        let mut runs: Vec<Run> = Vec::new();
        for (y, row) in rows.iter().enumerate() {
            for (x, c) in row.iter().enumerate() {
                let Some(color) = paint(*c) else { continue };
                match runs.last_mut() {
                    Some(r) if r.y == y && r.x + r.len == x && r.color == color => r.len += 1,
                    _ => runs.push(Run {
                        x,
                        y,
                        len: 1,
                        color,
                    }),
                }
            }
        }
        let lowest = runs.last().map_or(0, |r| r.y + 1);
        Art {
            high: rows.len(),
            under: rows.len() - lowest,
            runs,
        }
    }

    /// Reads a head's file, or says what is wrong with it.
    fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text.lines().map(str::trim_end);
        let mut palette = HashMap::new();
        for line in lines.by_ref() {
            if line.is_empty() {
                break;
            }
            let mut chars = line.chars();
            let key = chars.next().unwrap_or(' ');
            let value = color(chars.as_str());
            palette.insert(key, value.ok_or(format!("no colour in {line:?}"))?);
        }
        let rows: Vec<Vec<char>> = lines
            .filter(|l| !l.is_empty())
            .map(|l| l.chars().collect())
            .collect();
        if !(GRID..=TALL).contains(&rows.len()) {
            return Err(format!("{} rows, not {GRID} to {TALL}", rows.len()));
        }
        for (y, row) in rows.iter().enumerate() {
            if row.len() != GRID {
                return Err(format!("row {} is {} wide", y + 1, row.len()));
            }
            if let Some(c) = row.iter().find(|c| **c != '.' && !palette.contains_key(c)) {
                return Err(format!("row {} uses {c:?}, not in the palette", y + 1));
            }
        }
        Ok(Art::of(&rows, |c| palette.get(&c).copied()))
    }

    /// The robot in `tint`; its other frame has the lamp out and the eyes shut.
    fn robot(tint: Rgba, second: bool) -> Self {
        let (ink, white) = (rgb8(0x1E1E1E), rgb8(0xFEFEFE));
        let twice = |c: char| [c, c];
        let rows: Vec<Vec<char>> = ROBOT
            .iter()
            .flat_map(|row| twice_row(row.chars().flat_map(twice).collect()))
            .collect();
        Art::of(&rows, |c| {
            Some(match c {
                'K' => ink,
                'A' => tint,
                'D' => mix(tint, ink, 0.3),
                'H' => mix(tint, white, 0.6),
                'L' if second => mix(tint, ink, 0.3),
                'L' => rgb8(0xFF4FB4),
                'E' if second => white,
                'E' => ink,
                'M' if second => tint,
                'W' | 'M' => white,
                _ => return None,
            })
        })
    }

    /// How far above its box the head reaches, in cells.
    fn poke(&self) -> usize {
        let top = self.runs.first().map_or(self.high, |r| r.y);
        (self.high - top).saturating_sub(self.under + STAND)
    }
}

fn twice_row(row: Vec<char>) -> [Vec<char>; 2] {
    [row.clone(), row]
}

fn file(name: &str) -> Option<&'static str> {
    FILES.iter().find(|(n, _)| *n == name).map(|(_, t)| *t)
}

/// A frame of `look`, and whether it was drawn as that frame: a look with one file stands in for
/// its own second frame.
fn frame(look: &str, tint: Rgba, second: bool) -> (Arc<Art>, bool) {
    type Kept = HashMap<(String, u32, bool), (Arc<Art>, bool)>;
    static KEPT: OnceLock<Mutex<Kept>> = OnceLock::new();
    let byte = |v: f32| (v * 255.).round() as u32;
    let rgb = byte(tint.r) << 16 | byte(tint.g) << 8 | byte(tint.b);
    let mut kept = KEPT
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let art = kept.entry((look.to_owned(), rgb, second));
    art.or_insert_with(|| {
        let first = file(look).and_then(|t| Art::parse(t).ok());
        let Some(first) = first else {
            return (Arc::new(Art::robot(tint, second)), true);
        };
        let other = second
            .then(|| file(&format!("{look}-b")))
            .flatten()
            .and_then(|t| Art::parse(t).ok());
        match other {
            // Lowered as much as the first frame, or a head that nods would stand still.
            Some(art) => {
                let under = first.under;
                (Arc::new(Art { under, ..art }), true)
            }
            None => (Arc::new(first), !second),
        }
    })
    .clone()
}

fn since_epoch() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

/// Which frame every head that moves at `pace` shows now: they all move together.
pub fn beat(pace: Duration) -> bool {
    (since_epoch().as_millis() / pace.as_millis()) % 2 == 1
}

/// How long until that frame changes.
pub fn next_beat(pace: Duration) -> Duration {
    let into = (since_epoch().as_millis() % pace.as_millis()) as u64;
    pace - Duration::from_millis(into) + Duration::from_millis(4)
}

/// How far `seat`'s head reaches above its box, in cells.
pub fn poke(seat: &Seat) -> usize {
    frame(&seat.look, seat.tint(), false).0.poke()
}

/// `seat`'s head with square cells of `cell` px: [`GRID`] cells wide, [`TALL`] high, standing on the
/// element's bottom edge. `second` is the frame; a seat that is out is dimmed unless it is `lit`.
pub fn head(seat: &Seat, cell: f32, second: bool, lit: bool) -> impl IntoElement {
    let (art, drawn) = frame(&seat.look, seat.tint(), second);
    // No second frame of its own: the head bobs instead, down by one cell into its box.
    let dip = usize::from(second && !drawn);
    let out = seat.state.is_out() && !lit;
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| paint(&art, bounds, cell, dip, out, window),
    )
    .w(px(GRID as f32 * cell))
    .h(px(TALL as f32 * cell))
}

/// Two crossed swords, drawn like the heads: the fonts have none.
const SWORDS: [&str; 15] = [
    "KK...........KK",
    "KWK.........KWK",
    ".KWK.......KWK.",
    "..KWK.....KWK..",
    "...KWK...KWK...",
    "....KWK.KWK....",
    ".....KWKWK.....",
    "......KWK......",
    ".....KWKWK.....",
    ".GG.KWK.KWK.GG.",
    "..GGWK...KWGG..",
    "...GG.....GG...",
    "..BGGG...GGGB..",
    ".BB..G...G..BB.",
    "BB...........BB",
];

/// The swords of the switch, on something the colour of `on`.
pub fn swords(cell: f32, on: Rgba) -> impl IntoElement {
    let side = SWORDS.len() as f32 * cell;
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let rows: Vec<Vec<char>> = SWORDS.iter().map(|r| r.chars().collect()).collect();
            let edge = crate::theme::text_on(on);
            let art = Art::of(&rows, |c| {
                Some(match c {
                    'K' => edge,
                    'W' => mix(on, edge, 0.35),
                    'G' => rgb8(0xF4B41A),
                    'B' => rgb8(0x8A4B2A),
                    _ => return None,
                })
            });
            paint(&art, bounds, cell, 0, false, window);
        },
    )
    .w(px(side))
    .h(px(side))
}

/// Whether `seat`'s head moves: it is working (or `lively`: the one under the cursor).
pub fn moves(seat: &Seat, lively: bool) -> bool {
    lively || seat.state == SeatState::Working
}

fn paint(art: &Art, bounds: Bounds<Pixels>, cell: f32, dip: usize, out: bool, window: &mut Window) {
    let scale = window.scale_factor();
    // Every edge lands on a device pixel: no seams between runs and no blurred sides.
    let snap = |v: f32| px((v * scale).round() / scale);
    let left = f32::from(bounds.origin.x);
    let floor = f32::from(bounds.bottom());
    let rows = art.high.saturating_sub(dip + art.under);
    for run in art.runs.iter().filter(|r| r.y < rows) {
        let top = floor - (rows - run.y) as f32 * cell;
        let at = left + run.x as f32 * cell;
        let color = if out { dimmed(run.color) } else { run.color };
        let square = Bounds::from_corners(
            point(snap(at), snap(top)),
            point(snap(at + run.len as f32 * cell), snap(top + cell)),
        );
        window.paint_quad(fill(square, color));
    }
}

/// A colour of a head nobody is behind: most of its hue and half its contrast gone.
fn dimmed(c: Rgba) -> Rgba {
    let grey = 0.3 * c.r + 0.59 * c.g + 0.11 * c.b;
    let grey = Rgba {
        r: grey,
        g: grey,
        b: grey,
        a: 1.,
    };
    mix(mix(c, grey, 0.75), panel(), 0.5)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(rows: usize, cols: usize) -> String {
        format!(
            "# #000000\no #d97757\n\n{}",
            format!("{}\n", "#".repeat(cols)).repeat(rows)
        )
    }

    #[test]
    fn a_file_reads_and_its_cells_are_joined_into_runs() {
        let art = Art::parse(&grid(36, 32)).unwrap();
        assert_eq!((art.high, art.poke(), art.runs.len()), (36, 14, 36));
        assert_eq!(art.runs[0].len, 32);
    }

    #[test]
    fn a_file_that_is_not_a_head_says_why() {
        for (text, why) in [
            (grid(31, 32), "31 rows"),
            (grid(41, 32), "41 rows"),
            (grid(32, 30), "30 wide"),
            (
                grid(32, 32).replace("# #000000\n", ""),
                "not in the palette",
            ),
            ("# black\n\n".into(), "no colour"),
            (String::new(), "0 rows"),
        ] {
            let e = Art::parse(&text).unwrap_err();
            assert!(e.contains(why), "{e} does not say {why}");
        }
    }

    #[test]
    fn a_head_stands_on_the_floor_whatever_is_blank_around_it() {
        let blank = format!("{}\n", ".".repeat(32));
        let row = format!("{}\n", "#".repeat(32));
        let text = format!(
            "# #000000\n\n{}{}{}",
            blank.repeat(3),
            row.repeat(27),
            blank.repeat(2)
        );
        let art = Art::parse(&text).unwrap();
        assert_eq!((art.high, art.under, art.poke()), (32, 2, 27 - STAND));
    }

    /// The heads that ship are whole (a broken one would quietly show the robot), and each of them
    /// clearly breaks out of its box.
    #[test]
    fn every_head_in_the_folder_reads_and_pokes_out() {
        for (name, text) in FILES {
            match Art::parse(text) {
                Ok(art) => assert!(art.poke() >= 3, "{name} pokes out by {}", art.poke()),
                Err(e) => panic!("assets/org/{name}.txt: {e}"),
            }
        }
    }

    #[test]
    fn a_look_without_a_file_is_the_robot_in_both_frames() {
        let tint = rgb8(0xD97757);
        let (first, _) = frame("nobody-drew-this", tint, false);
        let (second, own) = frame("nobody-drew-this", tint, true);
        assert_eq!((first.high, first.poke()), (36, 14));
        assert!(own && first != second);
        assert!(first.runs.iter().all(|r| r.x + r.len <= GRID));
    }
}
