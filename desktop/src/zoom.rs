//! Zoom and pan of a picture in a box: the maths, pure and tested. The docked picture beside the chat
//! uses it; a full-screen view could use the same piece later.
//!
//! The user chooses a [`Zoom`]: fitted into the box, or a scale and the picture point that sits in
//! the middle of the box. [`view`] turns that into where the picture is drawn. A part of the picture
//! always stays in the box, and a picture smaller than the box in one direction stays centred there.
//! Every size and position here is in pixels of one unit: the caller passes device pixels or logical
//! ones consistently.

/// A point or a size.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2 {
    /// Across, to the right.
    pub x: f32,
    /// Down.
    pub y: f32,
}

impl Vec2 {
    /// The point or size `x`, `y`.
    pub const fn new(x: f32, y: f32) -> Vec2 {
        Vec2 { x, y }
    }
}

/// What the user chose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Zoom {
    /// The whole picture, as large as the box holds it.
    Fit,
    /// `scale` box pixels per picture pixel, with the picture point `centre` (in picture pixels) in
    /// the middle of the box. Kept as it is when the box is resized: the middle stays the middle.
    At {
        /// Box pixels per picture pixel.
        scale: f32,
        /// The picture point in the middle of the box, in picture pixels.
        centre: Vec2,
    },
}

/// Where the picture is drawn: its scale, and its top-left corner in the box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// Box pixels per picture pixel.
    pub scale: f32,
    /// The picture's top-left corner in the box.
    pub at: Vec2,
}

/// Tolerance for scales that are whole numbers after float arithmetic.
const EPS: f32 = 1e-4;

/// A wheel line, in pixels, for a wheel that counts lines.
pub const WHEEL_LINE: f32 = 30.;

/// How far one pixel of wheel zooms: the board's rate.
const WHEEL_PER_PIXEL: f32 = 0.002;

/// How far an arrow key moves the picture, in box pixels.
pub const NUDGE: f32 = 40.;

/// How far a press may move before it is a drag, not a click.
pub const CLICK_SLOP: f32 = 4.;

/// The scale at which the whole picture fits the box. A small picture is larger than 1 here, as
/// the box holds it (the same contain as the picture beside the chat always had).
pub fn fit_scale(boxed: Vec2, pic: Vec2) -> f32 {
    (boxed.x / pic.x.max(1.))
        .min(boxed.y / pic.y.max(1.))
        .max(1e-3)
}

/// The largest scale: eight times, or more for a small picture so that its single pixels can be
/// looked at (about 400 box pixels for its shorter side), and at least twice the fitted scale, which
/// a small picture already starts from.
pub fn max_scale(pic: Vec2, fit: f32) -> f32 {
    (400. / pic.x.min(pic.y).max(1.))
        .clamp(8., 64.)
        .max(fit * 2.)
}

/// Whether a scale draws with hard pixel edges: from 100% up, where one picture pixel is at least one
/// box pixel. Below it the picture is smoothed.
pub fn crisp(scale: f32) -> bool {
    scale >= 1. - EPS
}

/// How far a logical position `origin` must move so that it falls on a device pixel of a display of
/// scale `sf`: the screen copy then lands on the device grid and is not blended.
pub fn snap(origin: f32, sf: f32) -> f32 {
    (origin * sf).round() / sf - origin
}

/// The view on the device grid: the picture's corner on whole device pixels, so a copy drawn at 100%
/// lands on the screen's pixels exactly. The scale is kept.
pub fn on_device(v: View) -> View {
    View {
        scale: v.scale,
        at: Vec2::new(v.at.x.round(), v.at.y.round()),
    }
}

/// A logical size or position as device pixels on a display of scale `sf`.
pub fn device(p: Vec2, sf: f32) -> Vec2 {
    Vec2::new(p.x * sf, p.y * sf)
}

/// Where the middle of the box may sit along one axis. A picture smaller than the box along it sits
/// in the middle; a larger one keeps its edges out of the box no further than they reach.
fn hold(c: f32, pic: f32, boxed: f32, scale: f32) -> f32 {
    if pic * scale <= boxed {
        pic / 2.
    } else {
        let half = boxed / (2. * scale);
        c.clamp(half, pic - half)
    }
}

/// The zoom as it may be: a scale inside the range, the centre held, and the fitted size as `Fit`.
fn normalize(zoom: Zoom, boxed: Vec2, pic: Vec2) -> Zoom {
    let Zoom::At { scale, centre } = zoom else {
        return Zoom::Fit;
    };
    let fit = fit_scale(boxed, pic);
    let scale = scale.clamp(fit, max_scale(pic, fit));
    if scale <= fit * (1. + EPS) {
        return Zoom::Fit;
    }
    Zoom::At {
        scale,
        centre: Vec2::new(
            hold(centre.x, pic.x, boxed.x, scale),
            hold(centre.y, pic.y, boxed.y, scale),
        ),
    }
}

/// Where the picture is drawn for `zoom` in a box of `boxed` pixels.
pub fn view(zoom: Zoom, boxed: Vec2, pic: Vec2) -> View {
    match normalize(zoom, boxed, pic) {
        Zoom::Fit => {
            let scale = fit_scale(boxed, pic);
            View {
                scale,
                at: Vec2::new(
                    (boxed.x - pic.x * scale) / 2.,
                    (boxed.y - pic.y * scale) / 2.,
                ),
            }
        }
        Zoom::At { scale, centre } => View {
            scale,
            at: Vec2::new(
                boxed.x / 2. - centre.x * scale,
                boxed.y / 2. - centre.y * scale,
            ),
        },
    }
}

/// The scale `zoom` is drawn at.
pub fn scale_of(zoom: Zoom, boxed: Vec2, pic: Vec2) -> f32 {
    view(zoom, boxed, pic).scale
}

/// Zooms by `factor` keeping the picture point under `at` (box pixels) where it is. The range holds:
/// it never goes below the fitted size nor past the largest scale.
pub fn zoom_at(zoom: Zoom, boxed: Vec2, pic: Vec2, at: Vec2, factor: f32) -> Zoom {
    if !(factor.is_finite() && factor > 0.) {
        return normalize(zoom, boxed, pic);
    }
    let v = view(zoom, boxed, pic);
    let fit = fit_scale(boxed, pic);
    let scale = (v.scale * factor).clamp(fit, max_scale(pic, fit));
    // The picture point under `at` now, and where the box's middle is seen from it at the new scale.
    let p = Vec2::new((at.x - v.at.x) / v.scale, (at.y - v.at.y) / v.scale);
    let centre = Vec2::new(
        p.x + (boxed.x / 2. - at.x) / scale,
        p.y + (boxed.y / 2. - at.y) / scale,
    );
    normalize(Zoom::At { scale, centre }, boxed, pic)
}

/// The next whole step up from `s`: 100, 200, 300 ... from 100% on; below it a quarter more each time,
/// stopping at 100%.
fn next_up(s: f32) -> f32 {
    if s < 1. - EPS {
        // Within 2% of 100% counts as 100%: the label would read 99 otherwise.
        let t = s * 1.25;
        if t >= 0.98 {
            1.
        } else {
            t
        }
    } else {
        (s + EPS).floor() + 1.
    }
}

/// The next whole step down from `s`, the reverse of [`next_up`].
fn next_down(s: f32) -> f32 {
    if s > 1. + EPS {
        ((s - EPS).ceil() - 1.).max(1.)
    } else {
        s / 1.25
    }
}

/// One button press: a whole step up or down around the middle of the box. A wheel may stop between
/// steps; the buttons come back to the whole ones.
pub fn step(zoom: Zoom, boxed: Vec2, pic: Vec2, up: bool) -> Zoom {
    let s = scale_of(zoom, boxed, pic);
    let target = if up { next_up(s) } else { next_down(s) };
    zoom_at(
        zoom,
        boxed,
        pic,
        Vec2::new(boxed.x / 2., boxed.y / 2.),
        target / s,
    )
}

/// Moves the picture by `d` box pixels from `zoom`: the picture follows the pointer, and stops at the
/// edges of the box.
pub fn pan(zoom: Zoom, boxed: Vec2, pic: Vec2, d: Vec2) -> Zoom {
    let v = view(zoom, boxed, pic);
    let centre = Vec2::new(
        (boxed.x / 2. - v.at.x) / v.scale - d.x / v.scale,
        (boxed.y / 2. - v.at.y) / v.scale - d.y / v.scale,
    );
    normalize(
        Zoom::At {
            scale: v.scale,
            centre,
        },
        boxed,
        pic,
    )
}

/// The screen image of a picture drawn at `view`, with nearest-neighbour sampling: each pixel of the
/// `out` size shows the picture pixel under its centre, so edges stay hard. `src` is the picture at
/// four bytes a pixel, `pic` its size in pixels. Outside the picture the pixels are transparent. `view` and
/// `out` are in the same pixels (device pixels, for a sharp screen).
pub fn sample(src: &[u8], pic: (u32, u32), view: View, out: (u32, u32)) -> Vec<u8> {
    let (pw, ph) = (pic.0 as f32, pic.1 as f32);
    let (ow, oh) = out;
    let mut buf = vec![0u8; (ow as usize) * (oh as usize) * 4];
    let inv = 1. / view.scale;
    for oy in 0..oh {
        let v = (oy as f32 + 0.5 - view.at.y) * inv;
        if !(0. ..ph).contains(&v) {
            continue;
        }
        let row = v as usize * pic.0 as usize;
        for ox in 0..ow {
            let u = (ox as f32 + 0.5 - view.at.x) * inv;
            if !(0. ..pw).contains(&u) {
                continue;
            }
            let from = (row + u as usize) * 4;
            let to = ((oy as usize) * (ow as usize) + ox as usize) * 4;
            if let (Some(px), Some(dst)) = (src.get(from..from + 4), buf.get_mut(to..to + 4)) {
                dst.copy_from_slice(px);
            }
        }
    }
    buf
}

/// What a press in the picture is doing: nothing, a pan, or the tile's edge being dragged to change its
/// width. One at a time: an edge drag never pans the picture.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Hold {
    #[default]
    Nothing,
    /// The picture is held from `from` (logical pixels), zoomed as `zoom` at the press; `moved` once
    /// past the click slop.
    Picture { from: Vec2, zoom: Zoom, moved: bool },
    /// The tile's edge is being dragged.
    Edge,
}

/// The pointer over the picture: one gesture at a time, and whether the last gesture ended as a click in
/// place. Only a press right after such a click is a double click, which fits the picture. A drag, or a
/// release that was no click, never starts one. Positions are logical pixels; the zoom is in device
/// pixels, so a drag is scaled by the display's scale.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pointer {
    hold: Hold,
    clicked: bool,
}

impl Pointer {
    /// A press at `at` in a series of `clicks`, over a picture zoomed as `zoom` (`None` when it cannot
    /// be zoomed: nothing is held then). True when this press is a double click that fits the picture.
    pub fn press(&mut self, at: Vec2, zoom: Option<Zoom>, clicks: usize) -> bool {
        // Something still held: that gesture never ended as a click.
        if self.hold != Hold::Nothing {
            self.hold = Hold::Nothing;
            self.clicked = false;
        }
        let double = clicks >= 2 && self.clicked;
        // A press starts afresh; only its release can make it a click again.
        self.clicked = false;
        if double {
            return true;
        }
        if let Some(zoom) = zoom {
            self.hold = Hold::Picture {
                from: at,
                zoom,
                moved: false,
            };
        }
        false
    }

    /// The edge's drag is under way: the picture is not panned, and no press is a click.
    pub fn edge(&mut self) {
        self.hold = Hold::Edge;
        self.clicked = false;
    }

    /// The button came up at `at` (logical pixels): what was held ends. It was a click only when the
    /// picture was held and the pointer is still where it was pressed.
    pub fn release(&mut self, at: Vec2) {
        self.clicked = match self.hold {
            Hold::Picture { from, moved, .. } => {
                !moved && !dragging(Vec2::new(at.x - from.x, at.y - from.y))
            }
            _ => false,
        };
        self.hold = Hold::Nothing;
    }

    /// The pointer moved with no button down. A hand is never quite still between the two clicks of
    /// a double click, so the click before stays one. Something still held was let go where this
    /// tile did not hear of it: it ends, and was no click.
    pub fn hover(&mut self) {
        if self.hold != Hold::Nothing {
            self.hold = Hold::Nothing;
            self.clicked = false;
        }
    }

    /// The zoom for the pointer at `to` (logical pixels) while the picture is held, in a box of `boxed`
    /// device pixels on a display of scale `sf`. None while the press is still a click.
    pub fn moved_to(&mut self, to: Vec2, boxed: Vec2, size: Vec2, sf: f32) -> Option<Zoom> {
        let Hold::Picture { from, zoom, moved } = &mut self.hold else {
            return None;
        };
        let d = Vec2::new(to.x - from.x, to.y - from.y);
        if !*moved {
            if !dragging(d) {
                return None;
            }
            *moved = true;
        }
        Some(pan(*zoom, boxed, size, Vec2::new(d.x * sf, d.y * sf)))
    }
}

/// Whether a pointer moved `d` from its press: past [`CLICK_SLOP`], it is a drag and not a click.
pub fn dragging(d: Vec2) -> bool {
    d.x.hypot(d.y) >= CLICK_SLOP
}

/// What a button or a key does to the picture's zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
/// What a button or a key does to the picture's zoom.
pub enum Act {
    /// One whole step in.
    In,
    /// One whole step out.
    Out,
    /// Back to the fitted picture.
    Fit,
    /// Moves the picture by this many box pixels.
    Move(f32, f32),
}

/// The zoom after `act`, from `zoom` in a box of `boxed` pixels for a picture of `size`.
pub fn apply(act: Act, zoom: Zoom, boxed: Vec2, size: Vec2) -> Zoom {
    match act {
        Act::In => step(zoom, boxed, size, true),
        Act::Out => step(zoom, boxed, size, false),
        Act::Fit => Zoom::Fit,
        Act::Move(x, y) => pan(zoom, boxed, size, Vec2::new(x, y)),
    }
}

/// The action of a key that the picture has the keyboard for. `plain` is false with Ctrl, Alt or
/// Cmd held: those keys stay the app's.
/// The action of a key that the picture has the keyboard for. `plain` is false with Ctrl, Alt or
/// Cmd held: those keys stay the app's.
pub fn act_of_key(key: &str, plain: bool) -> Option<Act> {
    if !plain {
        return None;
    }
    Some(match key {
        "=" | "+" => Act::In,
        "-" => Act::Out,
        "0" => Act::Fit,
        // The arrow looks that way, as a scroll does: right shows more of the right side, so the
        // picture moves left under it.
        "left" => Act::Move(NUDGE, 0.),
        "right" => Act::Move(-NUDGE, 0.),
        "up" => Act::Move(0., NUDGE),
        "down" => Act::Move(0., -NUDGE),
        _ => return None,
    })
}

/// The zoom factor of a wheel scroll of `dy` pixels: up zooms in, as on the board.
pub fn wheel_factor(dy: f32) -> f32 {
    (dy * WHEEL_PER_PIXEL).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f32, y: f32) -> Vec2 {
        Vec2::new(x, y)
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    const BOX: fn() -> Vec2 = || v(800., 600.);
    const BIG: fn() -> Vec2 = || v(1600., 1000.);

    #[test]
    fn a_picture_is_fitted_and_centred_in_the_box() {
        // Wide enough to touch both sides of the box: the scale is the narrower fit.
        let fit = view(Zoom::Fit, BOX(), BIG());
        assert!(close(fit.scale, 0.5));
        assert!(close(fit.at.x, 0.));
        assert!(close(fit.at.y, 50.), "letterboxed top and bottom");
    }

    #[test]
    fn a_small_picture_is_fitted_larger_as_the_box_holds_it() {
        // The contain of the picture beside the chat: a 100 px picture fills an 800 px box at 8.
        let fit = view(Zoom::Fit, BOX(), v(100., 50.));
        assert!(close(fit.scale, 8.));
    }

    #[test]
    fn the_range_is_fitted_to_eight_times_and_more_for_small_pictures() {
        let fit = fit_scale(BOX(), BIG());
        assert!(close(max_scale(BIG(), fit), 8.));
        // A 40 px picture may be looked at up to 10 box pixels for each of its pixels.
        assert!(close(max_scale(v(40., 40.), 1.), 10.));
        // Never more than 64, and never below the fitted size.
        assert!(close(max_scale(v(1., 1.), 1.), 64.));
        assert!(close(max_scale(v(2000., 2000.), 0.5), 8.));
        // A small picture is already fitted at 8: it may be looked at twice as close again.
        assert!(close(max_scale(v(100., 50.), 8.), 16.));
        assert!(max_scale(v(1., 1.), 100.) >= 100.);
    }

    #[test]
    fn a_hundred_percent_and_more_is_drawn_hard() {
        assert!(!crisp(0.99));
        assert!(crisp(1.));
        assert!(crisp(8.));
    }

    #[test]
    fn the_buttons_stop_at_whole_steps_from_a_hundred_percent() {
        let mut z = Zoom::Fit;
        let mut seen = Vec::new();
        for _ in 0..4 {
            z = step(z, BOX(), BIG(), true);
            seen.push(scale_of(z, BOX(), BIG()));
        }
        assert!(close(seen[0], 0.625));
        assert!(close(seen[1], 0.78125));
        assert!(close(seen[2], 0.9765625));
        assert!(close(seen[3], 1.), "the whole step at 100%");
        z = step(z, BOX(), BIG(), true);
        assert!(close(scale_of(z, BOX(), BIG()), 2.));
        z = step(z, BOX(), BIG(), true);
        assert!(close(scale_of(z, BOX(), BIG()), 3.));
        z = step(z, BOX(), BIG(), false);
        assert!(close(scale_of(z, BOX(), BIG()), 2.));
        z = step(z, BOX(), BIG(), false);
        assert!(close(scale_of(z, BOX(), BIG()), 1.));
        z = step(z, BOX(), BIG(), false);
        assert!(close(scale_of(z, BOX(), BIG()), 0.8));
        z = step(z, BOX(), BIG(), false);
        assert!(
            close(scale_of(z, BOX(), BIG()), 0.64),
            "a quarter less each time"
        );
        z = step(z, BOX(), BIG(), false);
        assert!(close(scale_of(z, BOX(), BIG()), 0.512));
        z = step(z, BOX(), BIG(), false);
        assert_eq!(z, Zoom::Fit, "down to the fitted size is fitted");
    }

    #[test]
    fn a_step_up_from_just_under_a_hundred_lands_on_a_hundred() {
        // 79.45% times 1.25 is 99.3%: the step lands on 100%, not on a label of 99.
        let (boxed, size) = (v(800., 600.), v(1600., 1000.));
        let z = Zoom::At {
            scale: 0.7945,
            centre: v(800., 500.),
        };
        assert!(close(scale_of(step(z, boxed, size, true), boxed, size), 1.));
    }

    #[test]
    fn a_step_from_a_wheel_that_stopped_between_steps_lands_on_a_whole_one() {
        // 230%: the plus goes to 300, the minus to 200.
        let z = Zoom::At {
            scale: 2.3,
            centre: v(800., 500.),
        };
        let up = step(z, BOX(), BIG(), true);
        assert!(close(scale_of(up, BOX(), BIG()), 3.));
        let down = step(z, BOX(), BIG(), false);
        assert!(close(scale_of(down, BOX(), BIG()), 2.));
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer() {
        // Fitted at 0.5: the point (200, 150) of the box is picture (400, 200). Twice that size, it
        // is still there.
        let at = v(200., 150.);
        let z = zoom_at(Zoom::Fit, BOX(), BIG(), at, 2.);
        let now = view(z, BOX(), BIG());
        assert!(close(now.scale, 1.));
        let under = (at.x - now.at.x) / now.scale;
        let under_y = (at.y - now.at.y) / now.scale;
        assert!(close(under, 400.), "x {under}");
        assert!(close(under_y, 200.), "y {under_y}");
    }

    #[test]
    fn zooming_out_to_the_fitted_size_is_fitted_again() {
        let z = Zoom::At {
            scale: 0.6,
            centre: v(800., 500.),
        };
        assert!(matches!(z, Zoom::At { .. }));
        let back = zoom_at(z, BOX(), BIG(), v(400., 300.), 0.5);
        assert_eq!(back, Zoom::Fit);
    }

    #[test]
    fn the_range_holds_at_both_ends() {
        let far = zoom_at(Zoom::Fit, BOX(), BIG(), v(0., 0.), 1000.);
        assert!(
            close(scale_of(far, BOX(), BIG()), 8.),
            "eight times at most"
        );
        let near = zoom_at(far, BOX(), BIG(), v(0., 0.), 0.001);
        assert_eq!(near, Zoom::Fit, "never past the fitted size");
    }

    #[test]
    fn a_zoomed_picture_never_leaves_the_box() {
        let z = Zoom::At {
            scale: 4.,
            centre: v(800., 500.),
        };
        // Dragged far left and up: the picture's right and bottom edges stay at the box's edges.
        let far = pan(z, BOX(), BIG(), v(10_000., 10_000.));
        let vw = view(far, BOX(), BIG());
        assert!(
            close(vw.at.x, 0.),
            "left edge of the picture at the box's left"
        );
        assert!(close(vw.at.y, 0.));
        // Dragged the other way: the right and bottom edges stay at the box's edges.
        let other = pan(z, BOX(), BIG(), v(-10_000., -10_000.));
        let vo = view(other, BOX(), BIG());
        assert!(close(vo.at.x + BIG().x * 4., 800.));
        assert!(close(vo.at.y + BIG().y * 4., 600.));
    }

    #[test]
    fn a_picture_smaller_than_the_box_stays_centred_in_that_direction() {
        // 100 x 50 fitted into 800 x 600 is 800 x 400: it fills the width, and stays centred up and
        // down. At 9x it is 900 x 450: the width moves, the height stays centred.
        let z = Zoom::At {
            scale: 9.,
            centre: v(50., 25.),
        };
        let moved = pan(z, BOX(), v(100., 50.), v(300., 300.));
        let vm = view(moved, BOX(), v(100., 50.));
        assert!(close(vm.at.y, 75.), "centred up and down: {}", vm.at.y);
        assert!(
            close(vm.at.x, 0.),
            "the width moved to the left edge: {}",
            vm.at.x
        );
    }

    #[test]
    fn a_drag_moves_the_picture_with_the_pointer() {
        let z = Zoom::At {
            scale: 2.,
            centre: v(500., 300.),
        };
        let before = view(z, BOX(), BIG());
        let after = view(pan(z, BOX(), BIG(), v(100., 0.)), BOX(), BIG());
        assert!(
            close(after.at.x - before.at.x, 100.),
            "moves right with the pointer"
        );
        assert!(close(after.at.y, before.at.y));
    }

    #[test]
    fn a_resized_box_keeps_the_middle_and_a_fitted_picture_stays_fitted() {
        let z = Zoom::At {
            scale: 2.,
            centre: v(500., 300.),
        };
        let small = view(z, BOX(), BIG());
        let wide = view(z, v(1000., 800.), BIG());
        assert!(close(small.at.x, 400. - 1000.));
        assert!(
            close(wide.at.x, 500. - 1000.),
            "the same picture point in the middle"
        );
        let fitted = view(Zoom::Fit, v(1000., 800.), BIG());
        assert!(close(fitted.scale, 0.625), "fitted is still fitted");
    }

    #[test]
    fn sampling_repeats_each_picture_pixel_and_leaves_the_outside_clear() {
        // A 2 x 2 picture: four RGBA pixels, one value each.
        let src: Vec<u8> = [
            [1u8, 1, 1, 255],
            [2, 2, 2, 255],
            [3, 3, 3, 255],
            [4, 4, 4, 255],
        ]
        .concat();
        let out = sample(
            &src,
            (2, 2),
            View {
                scale: 2.,
                at: v(0., 0.),
            },
            (4, 4),
        );
        let px = |x: usize, y: usize| out[(y * 4 + x) * 4];
        assert_eq!(px(0, 0), 1);
        assert_eq!(px(1, 1), 1, "the 2 x 2 block of the first pixel");
        assert_eq!(px(2, 0), 2);
        assert_eq!(px(0, 2), 3);
        assert_eq!(px(3, 3), 4);
    }

    #[test]
    fn sampling_outside_the_picture_is_transparent() {
        let src = [9u8, 9, 9, 255];
        let out = sample(
            &src,
            (1, 1),
            View {
                scale: 1.,
                at: v(1., 0.),
            },
            (3, 1),
        );
        assert_eq!(out[3], 0, "left of the picture");
        assert_eq!(out[4], 9, "the picture's pixel");
        assert_eq!(out[8], 0, "right of it");
    }

    #[test]
    fn the_keys_that_zoom_and_move_the_picture() {
        assert_eq!(act_of_key("+", true), Some(Act::In));
        assert_eq!(act_of_key("=", true), Some(Act::In));
        assert_eq!(act_of_key("-", true), Some(Act::Out));
        assert_eq!(act_of_key("0", true), Some(Act::Fit));
        assert_eq!(act_of_key("left", true), Some(Act::Move(NUDGE, 0.)));
        assert_eq!(act_of_key("right", true), Some(Act::Move(-NUDGE, 0.)));
        assert_eq!(act_of_key("up", true), Some(Act::Move(0., NUDGE)));
        assert_eq!(act_of_key("down", true), Some(Act::Move(0., -NUDGE)));
        assert_eq!(
            act_of_key("+", false),
            None,
            "with Ctrl, Alt or Cmd: the app's"
        );
        assert_eq!(act_of_key("enter", true), None);
    }

    #[test]
    fn the_wheel_up_zooms_in_and_no_wheel_does_nothing() {
        assert!(wheel_factor(30.) > 1.);
        assert!(wheel_factor(-30.) < 1.);
        assert_eq!(wheel_factor(0.), 1.);
    }

    #[test]
    fn a_press_that_does_not_move_is_a_click_and_a_drag_pans() {
        let (boxed, size) = (v(800., 600.), v(1600., 1000.));
        let zoom = Zoom::At {
            scale: 2.,
            centre: v(500., 300.),
        };
        let mut p = Pointer::default();
        assert!(!p.press(v(100., 100.), Some(zoom), 1));
        assert_eq!(
            p.moved_to(v(102., 101.), boxed, size, 1.),
            None,
            "under 4 px: a click, the picture stays"
        );
        let panned = p
            .moved_to(v(160., 100.), boxed, size, 1.)
            .expect("a drag pans");
        assert_eq!(panned, pan(zoom, boxed, size, v(60., 0.)));
        p.release(v(160., 100.));
    }

    #[test]
    fn a_drag_is_measured_in_device_pixels_on_a_scaled_screen() {
        let (boxed, size) = (v(800., 600.), v(1600., 1000.));
        let zoom = Zoom::At {
            scale: 2.,
            centre: v(500., 300.),
        };
        let mut p = Pointer::default();
        p.press(v(100., 100.), Some(zoom), 1);
        // 30 logical pixels on a 2x screen are 60 device pixels.
        let panned = p
            .moved_to(v(130., 100.), boxed, size, 2.)
            .expect("a drag pans");
        assert_eq!(panned, pan(zoom, boxed, size, v(60., 0.)));
    }

    #[test]
    fn an_edge_drag_never_pans_the_picture() {
        let (boxed, size) = (v(800., 600.), v(1600., 1000.));
        let zoom = Zoom::At {
            scale: 2.,
            centre: v(500., 300.),
        };
        let mut p = Pointer::default();
        p.edge();
        assert_eq!(
            p.moved_to(v(200., 10.), boxed, size, 1.),
            None,
            "while the edge is held the picture is not panned"
        );
        p.release(v(200., 10.));
        p.press(v(10., 10.), Some(zoom), 1);
        assert!(
            p.moved_to(v(200., 10.), boxed, size, 1.).is_some(),
            "after the edge is let go, a press pans again"
        );
        p.release(v(200., 10.));
    }

    #[test]
    fn the_view_on_the_device_grid_keeps_its_scale_and_rounds_the_corner() {
        let on = on_device(View {
            scale: 1.5,
            at: v(10.4, -3.6),
        });
        assert_eq!(on.scale, 1.5);
        assert!(close(on.at.x, 10.) && close(on.at.y, -4.));
    }

    #[test]
    fn a_screen_copy_is_moved_onto_the_device_grid() {
        // Logical 0.25 on a 2x screen is device 0.5: it moves by 0.25 to device 1.
        assert!((snap(0.25, 2.) - 0.25).abs() < 1e-6);
        // Already on the grid: no move.
        assert!(snap(3.5, 2.).abs() < 1e-6);
        assert!(snap(10., 1.).abs() < 1e-6);
    }

    #[test]
    fn a_double_click_on_the_picture_fits_it() {
        let zoom = Zoom::At {
            scale: 2.,
            centre: v(500., 300.),
        };
        let mut p = Pointer::default();
        assert!(!p.press(v(100., 100.), Some(zoom), 1));
        p.release(v(100., 100.));
        assert!(
            p.press(v(100., 100.), Some(zoom), 2),
            "the second of a clean pair fits"
        );
        p.release(v(100., 100.));
        assert!(
            !p.press(v(100., 100.), Some(zoom), 3),
            "a third click does not fit again"
        );
    }

    #[test]
    fn a_drag_and_its_release_never_make_a_double_click() {
        let (boxed, size) = (v(800., 600.), v(1600., 1000.));
        let zoom = Zoom::At {
            scale: 2.,
            centre: v(500., 300.),
        };
        let mut p = Pointer::default();
        p.press(v(100., 100.), Some(zoom), 1);
        assert!(p.moved_to(v(160., 100.), boxed, size, 1.).is_some());
        p.release(v(160., 100.));
        assert!(
            !p.press(v(160., 100.), Some(zoom), 2),
            "a quick press after a drag is not a double click"
        );
        p.release(v(160., 100.));
        // A drag that moves a little and ends at once is no click either.
        p.press(v(100., 100.), Some(zoom), 1);
        assert!(p.moved_to(v(120., 100.), boxed, size, 1.).is_some());
        p.release(v(120., 100.));
        assert!(!p.press(v(100., 100.), Some(zoom), 2));
    }

    #[test]
    fn a_hand_that_moves_a_little_between_the_clicks_still_double_clicks() {
        let zoom = Zoom::At {
            scale: 2.,
            centre: v(500., 300.),
        };
        let mut p = Pointer::default();
        p.press(v(100., 100.), Some(zoom), 1);
        p.release(v(101., 100.));
        // The pointer wanders with no button down, as many times as the mouse says so.
        p.hover();
        p.hover();
        assert!(p.press(v(102., 101.), Some(zoom), 2));
    }

    #[test]
    fn a_drag_the_mouse_told_only_at_its_end_is_no_click() {
        let zoom = Zoom::At {
            scale: 2.,
            centre: v(500., 300.),
        };
        let mut p = Pointer::default();
        p.press(v(100., 100.), Some(zoom), 1);
        // No move came between the press and the release, but they are 60 px apart.
        p.release(v(160., 100.));
        assert!(!p.press(v(160., 100.), Some(zoom), 2));
    }

    #[test]
    fn a_hold_let_go_outside_the_tile_is_no_click() {
        let zoom = Zoom::At {
            scale: 2.,
            centre: v(500., 300.),
        };
        let mut p = Pointer::default();
        p.press(v(100., 100.), Some(zoom), 1);
        p.hover();
        assert!(!p.press(v(100., 100.), Some(zoom), 2));
    }

    #[test]
    fn a_press_that_never_ended_is_no_click() {
        let zoom = Zoom::At {
            scale: 2.,
            centre: v(500., 300.),
        };
        let mut p = Pointer::default();
        p.press(v(10., 10.), Some(zoom), 1);
        // Its release never came (it ended outside the tile): the next press starts afresh.
        assert!(!p.press(v(10., 10.), Some(zoom), 2));
    }

    #[test]
    fn on_a_scaled_screen_a_hundred_percent_is_one_device_pixel() {
        // A 400 x 400 picture in a 100 x 100 logical box on a 2x screen: the box is 200 device pixels.
        let boxed = device(v(100., 100.), 2.);
        let pic = v(400., 400.);
        assert!(close(scale_of(Zoom::Fit, boxed, pic), 0.5), "fitted at 50%");
        let mut z = Zoom::Fit;
        for _ in 0..4 {
            z = step(z, boxed, pic, true);
        }
        assert!(
            close(scale_of(z, boxed, pic), 1.),
            "the whole step at 100%: one device pixel each"
        );
        assert!(crisp(scale_of(z, boxed, pic)));
    }

    #[test]
    fn a_fitted_picture_steps_in_and_fit_brings_it_back() {
        let (boxed, size) = (Vec2::new(800., 600.), Vec2::new(1600., 1000.));
        let up = apply(Act::In, Zoom::Fit, boxed, size);
        assert!(matches!(up, Zoom::At { .. }));
        assert_eq!(apply(Act::Fit, up, boxed, size), Zoom::Fit);
    }
}
