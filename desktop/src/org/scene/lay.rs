//! Where a scene lies in its stage, and painting it there: always on whole device pixels.

use std::sync::Arc;

use gpui::{
    canvas, point, px, size, Bounds, Corners, Div, IntoElement, Pixels, RenderImage, Styled as _,
};

use super::{Cut, Spot};

/// A picture and where it goes, in art pixels.
pub struct Put {
    /// The texture.
    pub image: Arc<RenderImage>,
    /// Where it goes.
    pub at: Cut,
}

/// Where the art lies in the stage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lay {
    step: u32,
    scale: f32,
    /// The art's left top corner, in device pixels from the stage's.
    corner: (f32, f32),
}

impl Lay {
    /// The art in the middle of a stage of `wide` by `high` logical pixels.
    pub fn new(art: [u32; 2], step: u32, wide: f32, high: f32, scale: f32) -> Self {
        let off = |all: f32, side: u32| ((all * scale - (side * step) as f32) / 2.).floor();
        Lay {
            step,
            scale,
            corner: (off(wide, art[0]), off(high, art[1])),
        }
    }

    /// `n` art pixels, in logical ones.
    pub fn len(&self, n: i32) -> f32 {
        n as f32 * self.step as f32 / self.scale
    }

    /// The art pixel `[x, y]` in logical pixels of the stage.
    pub fn spot(&self, [x, y]: Spot) -> (f32, f32) {
        let (left, top) = self.corner;
        (
            left / self.scale + self.len(x),
            top / self.scale + self.len(y),
        )
    }

    /// `cut` as an element of the stage.
    pub fn over(&self, el: Div, cut: Cut) -> Div {
        let (x, y) = self.spot([cut.x, cut.y]);
        el.absolute()
            .left(px(x))
            .top(px(y))
            .w(px(self.len(cut.w)))
            .h(px(self.len(cut.h)))
    }

    /// Where `cut` is painted, for a stage whose corner is at `origin`: on whole device pixels, or
    /// the art would blur.
    pub fn bounds(&self, origin: gpui::Point<Pixels>, cut: Cut) -> Bounds<Pixels> {
        let dev = |from: Pixels, corner: f32, n: i32| {
            let whole = (f32::from(from) * self.scale).round() + corner;
            px((whole + (n * self.step as i32) as f32) / self.scale)
        };
        let (left, top) = self.corner;
        Bounds::new(
            point(dev(origin.x, left, cut.x), dev(origin.y, top, cut.y)),
            size(px(self.len(cut.w)), px(self.len(cut.h))),
        )
    }
}

/// The pictures `puts`, one over the other, in a stage `lay` was made for.
pub fn painted(puts: Vec<Put>, lay: Lay) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            for p in puts {
                let to = lay.bounds(bounds.origin, p.at);
                window
                    .paint_image(to, to, Corners::default(), p.image, 0, false)
                    .ok();
            }
        },
    )
    .absolute()
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_art_lies_on_whole_device_pixels_at_any_scale() {
        for scale in [1., 1.25, 1.5, 2.] {
            let lay = Lay::new([640, 360], 3, 1333.3, 801.7, scale);
            for (x, y) in [(0, 0), (123, 77), (639, 359)] {
                let origin = point(px(290.4), px(40.7));
                let b = lay.bounds(origin, Cut { x, y, w: 5, h: 7 });
                for v in [b.left(), b.top(), b.right(), b.bottom()] {
                    let device = f32::from(v) * scale;
                    assert!(
                        (device - device.round()).abs() < 0.01,
                        "{device} at {scale}"
                    );
                }
                assert_eq!((f32::from(b.size.width) * scale).round(), 15.);
            }
        }
    }
}
