//! Cuts an eye out of the frame: the small grey square the eye network reads.

use crate::feed::{H, W};

/// The side of the square the eye network reads, in pixels.
pub(crate) const SIDE: usize = 32;

/// The square of `side` frame pixels centred on (`cx`, `cy`), as [`SIDE`] x [`SIDE`] grey values
/// 0 to 1, rows top to bottom. Sampled between pixels (bilinear); what falls outside the frame
/// repeats the frame's edge. With `mirror` the square is flipped left to right, so that the
/// second eye looks like the first.
///
/// The sample points start at the square's corner and are `side / 32` apart, exactly as the
/// network's training crops were cut: a crop cut differently is a picture it never saw.
pub(crate) fn cut(frame: &[u8], cx: f32, cy: f32, side: f32, mirror: bool) -> Vec<f32> {
    let step = side / SIDE as f32;
    let grey = |x: usize, y: usize| {
        let p = &frame[(y * W + x) * 3..][..3];
        // Blue, green, red: the weights every camera standard uses for brightness.
        0.114 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.299 * f32::from(p[2])
    };
    // A sample position along one axis: the pixel before it, the one after, and how far between.
    let split = |v: f32, size: usize| {
        let v = v.clamp(0., (size - 1) as f32);
        let low = v.floor();
        (low as usize, (low as usize + 1).min(size - 1), v - low)
    };
    let mut out = Vec::with_capacity(SIDE * SIDE);
    for j in 0..SIDE {
        let (y0, y1, fy) = split(cy - side / 2. + j as f32 * step, H);
        for i in 0..SIDE {
            let i = if mirror { SIDE - 1 - i } else { i };
            let (x0, x1, fx) = split(cx - side / 2. + i as f32 * step, W);
            let top = grey(x0, y0) * (1. - fx) + grey(x1, y0) * fx;
            let bottom = grey(x0, y1) * (1. - fx) + grey(x1, y1) * fx;
            out.push((top * (1. - fy) + bottom * fy) / 255.);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::FRAME;

    /// A frame whose grey value is its column number (0 to 255, then held).
    fn ramp() -> Vec<u8> {
        let mut frame = vec![0u8; FRAME];
        for (i, px) in frame.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            px.fill((i % W).min(255) as u8);
        }
        frame
    }

    #[test]
    fn a_cut_samples_from_the_squares_corner_in_even_steps() {
        // A 64 px square centred on column 100: samples at columns 68, 70, ... 130.
        let cut = cut(&ramp(), 100., 200., 64., false);
        assert_eq!(cut.len(), SIDE * SIDE);
        assert!((cut[0] - 68. / 255.).abs() < 1e-4, "{}", cut[0]);
        assert!((cut[31] - 130. / 255.).abs() < 1e-4, "{}", cut[31]);
        // A 16 px square: half-pixel steps, so every second sample is between two columns.
        let fine = super::cut(&ramp(), 100., 200., 16., false);
        assert!((fine[1] - 92.5 / 255.).abs() < 1e-4, "{}", fine[1]);
    }

    #[test]
    fn mirrored_and_outside_the_frame() {
        let plain = cut(&ramp(), 100., 200., 64., false);
        let mirrored = cut(&ramp(), 100., 200., 64., true);
        assert_eq!(plain[0], mirrored[31]);
        // Hanging over the left edge: the edge column (0) repeats.
        let edge = cut(&ramp(), 4., 200., 64., false);
        assert_eq!(edge[0], 0.);
        assert!(edge[31] > 0.);
    }
}
