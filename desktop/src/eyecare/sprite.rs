//! Pixel sprites kept as rows of characters and painted as one filled square per cell, so they
//! stay crisp at any size (a font glyph would be smoothed) and their art is plain data.

use gpui::{fill, point, px, size, Bounds, Point, Rgba, Window};

/// Width and height of `rows`, in cells (the width of the first row).
pub fn dims(rows: &[&str]) -> (usize, usize) {
    (rows.first().map_or(0, |r| r.len()), rows.len())
}

/// Paints `rows` with its top-left corner at `origin`, each cell a `cell` px square in the colour
/// `color` gives its character (`None`: nothing), at opacity `alpha`.
pub fn paint(
    rows: &[&str],
    origin: Point<f32>,
    cell: f32,
    alpha: f32,
    color: impl Fn(u8) -> Option<Rgba>,
    window: &mut Window,
) {
    // Whole pixels: a sprite on a half pixel is a blurred sprite.
    let (ox, oy) = (origin.x.round(), origin.y.round());
    for (y, row) in rows.iter().enumerate() {
        for (x, c) in row.bytes().enumerate() {
            let Some(mut rgba) = color(c) else { continue };
            rgba.a *= alpha;
            let at = point(px(ox + x as f32 * cell), px(oy + y as f32 * cell));
            window.paint_quad(fill(Bounds::new(at, size(px(cell), px(cell))), rgba));
        }
    }
}
