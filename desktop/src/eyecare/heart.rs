//! The winged heart: the blink reminder's nudge. It rises from the bottom of the window, hovers,
//! and leaves the moment the person blinks (it pops), or gives up after [`GIVE_UP`] and floats
//! away.
//!
//! It is a layer as big as the window, mounted last in the shell's root so it paints over
//! everything, and it never takes input: no hitbox, no listeners, so clicks, drags and text
//! selection under it work as if it were not there. It asks for frames only while it is on screen.
//!
//! Where it is at a moment is a pure function of the time since it was sent ([`pose`]); motion
//! stretches with `FEMME_MOTION_SCALE`. With motion off (scale 0, low power, reduce motion) it
//! neither flies nor flaps: it appears at the hover point and goes on a blink or after
//! [`GIVE_UP`].

use std::f32::consts::TAU;
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, point, Context, IntoElement, ParentElement as _, Render, Styled as _, Task, Window,
};

use super::sprite;
use crate::theme::{accent, rgb8};

/// Wings up. `#` the outline, `p` the heart (the theme's pink), `w` its highlight, `o` the feathers,
/// `g` the shade between them.
pub const WINGS_UP: [&str; 11] = [
    "..##.........##...##.........##..",
    ".#oo#.......#pp#.#pp#.......#oo#.",
    "#ooo#.#....#pwpp#pppp#....#.#ooo#",
    "#oooo#o#...#pwppppppp#...#o#oooo#",
    "#ooooooo##.#ppppppppp#.##ooooooo#",
    ".#oooooooo##ppppppppp##oooooooo#.",
    ".#ooogoooo#.#ppppppp#.#oooogooo#.",
    "..#oogoog#...#ppppp#...#googoo#..",
    "...#o#o##.....#ppp#.....##o#o#...",
    "....#.#........#p#........#.#....",
    "................#................",
];

/// Wings level, between the two; the heart stays where it is in every frame.
pub const WINGS_LEVEL: [&str; 11] = [
    ".............##...##.............",
    "............#pp#.#pp#............",
    ".###.......#pwpp#pppp#.......###.",
    "#ooo###....#pwppppppp#....###ooo#",
    "#oooooo##..#ppppppppp#..##oooooo#",
    ".#oooooooo##ppppppppp##oooooooo#.",
    ".#oogooooo#.#ppppppp#.#ooooogoo#.",
    "..#ogoogo#...#ppppp#...#ogoogo#..",
    "...#o#o##.....#ppp#.....##o#o#...",
    "....#.#........#p#........#.#....",
    "................#................",
];

/// Wings down.
pub const WINGS_DOWN: [&str; 11] = [
    ".............##...##.............",
    "............#pp#.#pp#............",
    "...........#pwpp#pppp#...........",
    "......###..#pwppppppp#..###......",
    "..####ooo#.#ppppppppp#.#ooo####..",
    ".#oooooooo##ppppppppp##oooooooo#.",
    "#ooooogooo#.#ppppppp#.#ooogooooo#",
    "#ooogogoo#...#ppppp#...#oogogooo#",
    "#oo#o#o##.....#ppp#.....##o#o#oo#",
    ".##.#.#........#p#........#.#.##.",
    "................#................",
];

/// One beat of the wings: up, level, down, level.
pub const FRAMES: [&[&str]; 4] = [&WINGS_UP, &WINGS_LEVEL, &WINGS_DOWN, &WINGS_LEVEL];

/// The outline: near black in both themes. White wings need a dark edge on paper, and on the dark
/// theme the edge simply is not seen.
const OUTLINE: u32 = 0x1A1714;
/// The feathers and the shade between them: white in both themes, as wings are.
const FEATHER: u32 = 0xFFFCF6;
const SHADE: u32 = 0xD8D2C8;

/// Size of a cell, px.
pub const CELL: f32 = 3.;
/// Where it appears: this far above the window's bottom edge (its centre).
const START_ABOVE_BOTTOM: f32 = 80.;
/// Where it hovers: this fraction of the window's height from the top (its centre).
const HOVER_AT: f32 = 0.38;
/// How long the rise takes.
const RISE: f32 = 0.9;
/// The sideways sway while it rises: amplitude (px) and period (s).
const SWAY: (f32, f32) = (14., 1.6);
/// The bob while it hovers: amplitude (px) and period (s).
const BOB: (f32, f32) = (3., 1.2);
/// How long each wing frame shows: a beat of the wings is four of them.
const FLAP: f32 = 0.09;
/// A blink pops it: it grows to [`POP_GROW`] times and fades over this long.
const POP: f32 = 0.25;
/// How big it grows as it pops.
const POP_GROW: f32 = 1.6;
/// With no blink for this long it gives up.
pub const GIVE_UP: Duration = Duration::from_secs(8);
/// Giving up, it keeps rising this far while it fades over [`LEAVE`].
const LEAVE_RISE: f32 = 90.;
/// How long it takes to fade when it gives up.
const LEAVE: f32 = 0.6;

/// Where and how the heart is drawn at a moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// Its centre, px from the window's left.
    pub x: f32,
    /// Its centre, px from the window's top.
    pub y: f32,
    /// 1 normally, up to [`POP_GROW`] while it pops.
    pub scale: f32,
    /// 1 normally, down to 0 as it goes.
    pub alpha: f32,
    /// Which of [`FRAMES`].
    pub frame: usize,
}

fn ease_out(t: f32) -> f32 {
    1. - (1. - t.clamp(0., 1.)).powi(3)
}

/// Where it is `t` seconds (of motion time) after it was sent, in a `w` by `h` window, while
/// nothing has ended its flight.
fn flying(t: f32, w: f32, h: f32) -> Pose {
    let (start, hover) = (h - START_ABOVE_BOTTOM, h * HOVER_AT);
    let e = ease_out(t / RISE);
    let y = if t < RISE {
        start + (hover - start) * e
    } else {
        hover + BOB.0 * (TAU * (t - RISE) / BOB.1).sin()
    };
    // The sway swells and dies over the rise, so the hover starts where the rise ended.
    let envelope = (std::f32::consts::PI * (t / RISE).clamp(0., 1.)).sin();
    let x = w / 2. + SWAY.0 * (TAU * t / SWAY.1).sin() * envelope;
    Pose {
        x,
        y,
        scale: 1.,
        alpha: 1.,
        frame: (t / FLAP) as usize % FRAMES.len(),
    }
}

/// Where the heart is `t` seconds (of motion time) after it was sent, in a `w` by `h` window;
/// `popped` is when a blink came, if one did. `None`: it is gone.
pub fn pose(t: f32, popped: Option<f32>, w: f32, h: f32) -> Option<Pose> {
    let give_up = GIVE_UP.as_secs_f32();
    if let Some(at) = popped.filter(|at| *at <= t) {
        let u = (t - at) / POP;
        if u >= 1. {
            return None;
        }
        // It pops where the blink found it.
        let there = pose(at, None, w, h)?;
        return Some(Pose {
            scale: 1. + (POP_GROW - 1.) * ease_out(u),
            alpha: (1. - u) * there.alpha,
            ..there
        });
    }
    if t < give_up {
        return Some(flying(t, w, h));
    }
    let u = (t - give_up) / LEAVE;
    if u >= 1. {
        return None;
    }
    let at = flying(give_up, w, h);
    Some(Pose {
        y: at.y - LEAVE_RISE * u * u,
        alpha: 1. - u,
        frame: (t / FLAP) as usize % FRAMES.len(),
        ..at
    })
}

/// Where it is with motion off: at the hover point, wings up, until a blink or [`GIVE_UP`].
pub fn still_pose(t: f32, popped: bool, w: f32, h: f32) -> Option<Pose> {
    (!popped && t < GIVE_UP.as_secs_f32()).then_some(Pose {
        x: w / 2.,
        y: h * HOVER_AT,
        scale: 1.,
        alpha: 1.,
        frame: 0,
    })
}

/// One heart on its way.
struct Flight {
    sent: Instant,
    popped: Option<Instant>,
    /// Motion is off: no flight and no flapping.
    still: bool,
    /// Seconds of real time per second of motion (`FEMME_MOTION_SCALE`).
    scale: f32,
}

/// The heart's layer.
#[derive(Default)]
pub struct Heart {
    flight: Option<Flight>,
    /// With motion off nothing asks for frames: this ends a still heart after [`GIVE_UP`].
    timer: Option<Task<()>>,
}

impl Heart {
    /// An empty layer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a heart is on screen.
    pub fn is_flying(&self) -> bool {
        self.flight.is_some()
    }

    /// Sends a heart, unless one is already on screen.
    pub fn send(&mut self, cx: &mut Context<Self>) {
        if self.flight.is_some() {
            return;
        }
        let scale = crate::motion::scaled(Duration::from_secs(1)).as_secs_f32();
        let still = scale <= 0. || crate::power::low() || cx.reduce_motion();
        self.flight = Some(Flight {
            sent: Instant::now(),
            popped: None,
            still,
            scale,
        });
        if still {
            self.timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(GIVE_UP).await;
                this.update(cx, |t, cx| {
                    t.flight = None;
                    cx.notify();
                })
                .ok();
            }));
        }
        cx.notify();
    }

    /// The person blinked: a heart on screen pops (or, with motion off, goes).
    pub fn blinked(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &mut self.flight else { return };
        if f.popped.is_some() {
            return;
        }
        if f.still {
            self.flight = None;
            self.timer = None;
        } else {
            f.popped = Some(Instant::now());
        }
        cx.notify();
    }
}

impl Render for Heart {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let Some(f) = &self.flight else {
            return div();
        };
        let still = f.still;
        let view = window.viewport_size();
        let (w, h) = (f32::from(view.width), f32::from(view.height));
        let motion = |at: Instant| at.duration_since(f.sent).as_secs_f32() / f.scale;
        let now = if f.still {
            still_pose(f.sent.elapsed().as_secs_f32(), f.popped.is_some(), w, h)
        } else {
            pose(motion(Instant::now()), f.popped.map(motion), w, h)
        };
        let Some(p) = now else {
            self.flight = None;
            self.timer = None;
            return div();
        };
        if !still {
            window.request_animation_frame();
        }
        let (outline, pink, white) = (rgb8(OUTLINE), accent(), rgb8(0xFFFFFF));
        let (feather, shade) = (rgb8(FEATHER), rgb8(SHADE));
        let rows = FRAMES[p.frame];
        let (cw, ch) = sprite::dims(rows);
        let cell = CELL * p.scale;
        let origin = point(p.x - cw as f32 * cell / 2., p.y - ch as f32 * cell / 2.);
        // A plain box and a canvas: neither has a hitbox, so the pointer goes straight through.
        div().absolute().top_0().left_0().size_full().child(
            canvas(
                |_, _, _| (),
                move |_, (), window, _| {
                    sprite::paint(
                        rows,
                        origin,
                        cell,
                        p.alpha,
                        |c| match c {
                            b'#' => Some(outline),
                            b'p' => Some(pink),
                            b'w' => Some(white),
                            b'o' => Some(feather),
                            b'g' => Some(shade),
                            _ => None,
                        },
                        window,
                    )
                },
            )
            .size_full(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: f32 = 1400.;
    const H: f32 = 900.;

    #[test]
    fn every_frame_is_a_rectangle_of_one_size() {
        let (w, h) = sprite::dims(FRAMES[0]);
        for (i, f) in FRAMES.iter().enumerate() {
            assert_eq!(f.len(), h, "frame {i}");
            for (y, row) in f.iter().enumerate() {
                assert_eq!(row.len(), w, "frame {i}, row {y}");
                assert!(row.bytes().all(|c| b".#pwog".contains(&c)), "{row}");
            }
        }
    }

    #[test]
    fn it_rises_from_the_bottom_to_hover_and_bobs() {
        let first = pose(0., None, W, H).unwrap();
        assert_eq!((first.x, first.y), (W / 2., H - 80.));
        let hover = pose(0.9, None, W, H).unwrap();
        assert!((hover.y - H * 0.38).abs() < 0.01, "{}", hover.y);
        assert!((hover.x - W / 2.).abs() < 0.01, "no sway left at the hover");
        // It only rises, never past the hover point, and sways on the way.
        let mut last = first.y;
        let mut swayed = 0f32;
        for i in 1..=90 {
            let p = pose(i as f32 / 100., None, W, H).unwrap();
            assert!(p.y <= last + 0.001 && p.y >= H * 0.38 - 0.01);
            swayed = swayed.max((p.x - W / 2.).abs());
            last = p.y;
        }
        assert!(swayed > 10. && swayed <= 14.);
        // Hovering, it stays within 3 px of the point.
        for i in 0..70 {
            let p = pose(1. + i as f32 / 10., None, W, H).unwrap();
            assert!((p.y - H * 0.38).abs() <= 3.001 && p.alpha == 1.);
        }
    }

    #[test]
    fn the_wings_beat_up_level_down_level() {
        let frames: Vec<usize> = (0..5)
            .map(|i| pose(0.01 + 0.09 * i as f32, None, W, H).unwrap().frame)
            .collect();
        assert_eq!(frames, [0, 1, 2, 3, 0]);
        assert_eq!(FRAMES[1], FRAMES[3], "level both ways");
    }

    #[test]
    fn a_blink_pops_it_in_a_quarter_second() {
        let at = 3.;
        let before = pose(at, None, W, H).unwrap();
        let mid = pose(at + 0.125, Some(at), W, H).unwrap();
        assert!(mid.scale > 1.3 && mid.scale < 1.6, "{}", mid.scale);
        assert!((mid.alpha - 0.5).abs() < 0.01);
        assert_eq!((mid.x, mid.y), (before.x, before.y), "it pops where it was");
        assert_eq!(pose(at + 0.25, Some(at), W, H), None);
        // A pop mid-rise freezes it there too.
        assert!(pose(0.4 + 0.1, Some(0.4), W, H).unwrap().y > H * 0.38 + 10.);
    }

    #[test]
    fn with_no_blink_it_gives_up_after_eight_seconds() {
        assert_eq!(pose(7.99, None, W, H).unwrap().alpha, 1.);
        let leaving = pose(8.3, None, W, H).unwrap();
        assert!((leaving.alpha - 0.5).abs() < 0.01);
        assert!(
            leaving.y < pose(8., None, W, H).unwrap().y,
            "it keeps rising"
        );
        assert_eq!(pose(8.6, None, W, H), None);
    }

    #[test]
    fn with_motion_off_it_just_appears_and_goes() {
        let p = still_pose(0., false, W, H).unwrap();
        assert_eq!((p.x, p.y, p.frame, p.scale), (W / 2., H * 0.38, 0, 1.));
        assert_eq!(still_pose(7.9, false, W, H), Some(p));
        assert_eq!(still_pose(8., false, W, H), None);
        assert_eq!(still_pose(1., true, W, H), None);
    }
}
