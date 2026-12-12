//! The winged heart: eye care's one messenger. It rises from the bottom of the window to hover
//! in the right part of it, away from the text being read ([`HOVER_X`]). As a blink heart
//! ([`Heart::send`]) it leaves the moment the person blinks (it pops), or gives up after
//! [`GIVE_UP`] and floats away. As an invitation ([`Heart::invite`]) it carries a short caption
//! under it on a paper plate, and stays until it is told to pop or to leave.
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
    canvas, div, point, px, relative, Context, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Task, Window,
};

use super::sprite;
use crate::theme::{accent, ink, paper, rgb8, FONT_UI};
use crate::ui::ruled;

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
/// Where it hovers across: this fraction of the window's width (its centre), right of the text.
pub const HOVER_X: f32 = 0.78;
/// What is kept between it (or its caption) and the window's edges, px.
const MARGIN: f32 = 12.;
/// The caption's widest, px; it wraps inside.
pub const CAPTION_W: f32 = 300.;
/// The gap between the heart and its caption, px.
const CAPTION_GAP: f32 = 6.;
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

/// The centre line it hovers on in a window `w` wide: [`HOVER_X`] of it, moved in so the heart and
/// its sway stay inside (the middle when the window is too narrow for that).
pub fn hover_x(w: f32) -> f32 {
    let half = sprite::dims(FRAMES[0]).0 as f32 * CELL / 2. + SWAY.0 + MARGIN;
    if w < 2. * half {
        return w / 2.;
    }
    (w * HOVER_X).clamp(half, w - half)
}

/// The caption's box under a heart centred on `x`, in a window `w` wide: its left edge and width.
/// Centred on the heart, as wide as [`CAPTION_W`] at most, and inside the window's margins.
pub fn caption_box(x: f32, w: f32) -> (f32, f32) {
    let width = CAPTION_W.min(w - 2. * MARGIN).max(0.);
    let left = (x - width / 2.).clamp(MARGIN.min(w / 2.), (w - MARGIN - width).max(0.));
    (left, width)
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
    let x = hover_x(w) + SWAY.0 * (TAU * t / SWAY.1).sin() * envelope;
    Pose {
        x,
        y,
        scale: 1.,
        alpha: 1.,
        frame: (t / FLAP) as usize % FRAMES.len(),
    }
}

/// Where a blink heart is `t` seconds (of motion time) after it was sent, in a `w` by `h` window;
/// `popped` is when a blink came, if one did. `None`: it is gone.
pub fn pose(t: f32, popped: Option<f32>, w: f32, h: f32) -> Option<Pose> {
    pose_until(t, popped, Some(GIVE_UP.as_secs_f32()), w, h)
}

/// [`pose`] for a heart that leaves at `leave` (motion time), or hovers on while that is `None`.
pub fn pose_until(t: f32, popped: Option<f32>, leave: Option<f32>, w: f32, h: f32) -> Option<Pose> {
    if let Some(at) = popped.filter(|at| *at <= t) {
        let u = (t - at) / POP;
        if u >= 1. {
            return None;
        }
        // It pops where the blink found it.
        let there = pose_until(at, None, leave, w, h)?;
        return Some(Pose {
            scale: 1. + (POP_GROW - 1.) * ease_out(u),
            alpha: (1. - u) * there.alpha,
            ..there
        });
    }
    let give_up = match leave {
        Some(at) if t >= at => at,
        _ => return Some(flying(t, w, h)),
    };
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
        x: hover_x(w),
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
    /// An invitation's words; `None` for a blink heart.
    caption: Option<SharedString>,
    /// When an invitation was told to leave.
    leave: Option<Instant>,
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

    /// Whether a heart is on screen. Asked of the clock, not of the last frame, so a window that
    /// is not drawing does not keep a finished flight alive.
    pub fn is_flying(&self) -> bool {
        self.flight.as_ref().is_some_and(|f| {
            if f.still {
                return f.caption.is_some() || f.sent.elapsed() < GIVE_UP;
            }
            let motion = |at: Instant| at.duration_since(f.sent).as_secs_f32() / f.scale;
            let leave = match &f.caption {
                Some(_) => f.leave.map(motion),
                None => Some(GIVE_UP.as_secs_f32()),
            };
            pose_until(
                motion(Instant::now()),
                f.popped.map(motion),
                leave,
                1000.,
                1000.,
            )
            .is_some()
        })
    }

    /// A new flight from now.
    fn start(caption: Option<SharedString>, cx: &Context<Self>) -> Flight {
        let scale = crate::motion::scaled(Duration::from_secs(1)).as_secs_f32();
        Flight {
            sent: Instant::now(),
            popped: None,
            still: scale <= 0. || crate::power::low() || cx.reduce_motion(),
            scale,
            caption,
            leave: None,
        }
    }

    /// Sends a blink heart, unless one is already on screen.
    pub fn send(&mut self, cx: &mut Context<Self>) {
        if self.flight.is_some() {
            return;
        }
        let flight = Heart::start(None, cx);
        let still = flight.still;
        self.flight = Some(flight);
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

    /// Sends a heart with `caption` under it, which hovers until [`Heart::pop`] or
    /// [`Heart::leave`]. It takes the place of a heart on screen.
    pub fn invite(&mut self, caption: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.timer = None;
        self.flight = Some(Heart::start(Some(caption.into()), cx));
        cx.notify();
    }

    /// The words under an invitation change.
    pub fn set_caption(&mut self, caption: impl Into<SharedString>, cx: &mut Context<Self>) {
        if let Some(f) = self.flight.as_mut().filter(|f| f.caption.is_some()) {
            f.caption = Some(caption.into());
            cx.notify();
        }
    }

    /// An invitation floats off now (with motion off, it goes).
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.flight.as_mut().filter(|f| f.caption.is_some()) else {
            return;
        };
        if f.still {
            self.flight = None;
        } else if f.leave.is_none() && f.popped.is_none() {
            f.leave = Some(Instant::now());
        }
        cx.notify();
    }

    /// The person blinked: a blink heart on screen pops (or, with motion off, goes). An
    /// invitation is not a blink heart: it stays.
    pub fn blinked(&mut self, cx: &mut Context<Self>) {
        if self.flight.as_ref().is_some_and(|f| f.caption.is_none()) {
            self.pop(cx);
        }
    }

    /// The heart on screen pops (or, with motion off, goes).
    pub fn pop(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &mut self.flight else { return };
        if f.popped.is_some() || f.leave.is_some() {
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
        let now = match (f.still, &f.caption) {
            // A still invitation stays until it is told to go, which drops the flight.
            (true, Some(_)) => still_pose(0., false, w, h),
            (true, None) => still_pose(f.sent.elapsed().as_secs_f32(), f.popped.is_some(), w, h),
            (false, Some(_)) => pose_until(
                motion(Instant::now()),
                f.popped.map(motion),
                f.leave.map(motion),
                w,
                h,
            ),
            (false, None) => pose(motion(Instant::now()), f.popped.map(motion), w, h),
        };
        let caption = f.caption.clone();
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
        // The caption stays where the heart's hover puts it, under the unscaled heart, and fades
        // with it.
        let plate = caption.map(|text| {
            let (left, width) = caption_box(p.x, w);
            let top = p.y + ch as f32 * CELL / 2. + CAPTION_GAP;
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(width))
                .flex()
                .justify_center()
                .opacity(p.alpha)
                .child(
                    ruled(div())
                        .bg(paper())
                        .text_color(ink())
                        .font_family(FONT_UI)
                        .text_size(px(13.))
                        .line_height(relative(1.3))
                        .px(px(8.))
                        .py(px(3.))
                        .child(text),
                )
        });
        // Plain boxes, text and a canvas: none has a hitbox, so the pointer goes straight through,
        // and the text under them can still be selected.
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .children(plate)
            .child(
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
        assert_eq!((first.x, first.y), (W * 0.78, H - 80.));
        let hover = pose(0.9, None, W, H).unwrap();
        assert!((hover.y - H * 0.38).abs() < 0.01, "{}", hover.y);
        assert!(
            (hover.x - W * 0.78).abs() < 0.01,
            "no sway left at the hover"
        );
        // It only rises, never past the hover point, and sways on the way.
        let mut last = first.y;
        let mut swayed = 0f32;
        for i in 1..=90 {
            let p = pose(i as f32 / 100., None, W, H).unwrap();
            assert!(p.y <= last + 0.001 && p.y >= H * 0.38 - 0.01);
            swayed = swayed.max((p.x - W * 0.78).abs());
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
        assert_eq!((p.x, p.y, p.frame, p.scale), (W * 0.78, H * 0.38, 0, 1.));
        assert_eq!(still_pose(7.9, false, W, H), Some(p));
        assert_eq!(still_pose(8., false, W, H), None);
        assert_eq!(still_pose(1., true, W, H), None);
    }

    #[test]
    fn an_invitation_hovers_until_it_is_told_to_leave_then_floats_off() {
        let p = pose_until(60., None, None, W, H).unwrap();
        assert!((p.y - H * 0.38).abs() <= 3.001 && p.alpha == 1.);
        let leaving = pose_until(20.3, None, Some(20.), W, H).unwrap();
        assert!((leaving.alpha - 0.5).abs() < 0.01);
        assert_eq!(pose_until(20.6, None, Some(20.), W, H), None);
        // Popped, it grows and fades where it was.
        let mid = pose_until(30.125, Some(30.), None, W, H).unwrap();
        assert!(mid.scale > 1.3 && (mid.alpha - 0.5).abs() < 0.01);
    }

    #[test]
    fn it_and_its_caption_stay_inside_the_window_at_any_width() {
        let half = sprite::dims(FRAMES[0]).0 as f32 * CELL / 2.;
        for w in [200., 320., 420., 640., 900., 1400., 2560.] {
            for i in 0..200 {
                let t = i as f32 / 20.;
                let p = pose_until(t, None, None, w, H).unwrap();
                assert!(
                    p.x - half >= 0. && p.x + half <= w,
                    "w {w}, t {t}: x {}",
                    p.x
                );
                let (left, width) = caption_box(p.x, w);
                assert!(
                    left >= 0. && left + width <= w + 0.001,
                    "w {w}: {left} + {width}"
                );
            }
            // The caption is centred under the heart when there is room.
            let x = hover_x(w);
            let (left, width) = caption_box(x, w);
            if w >= 900. {
                assert!((left + width / 2. - x).abs() < 0.01 || left + width + MARGIN >= w - 0.01);
                assert_eq!(width, CAPTION_W);
            }
        }
        // Right of the middle, where the text is not.
        assert!(hover_x(1400.) > 1000.);
    }
}
