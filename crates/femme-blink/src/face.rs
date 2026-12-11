//! Finds the face in a frame and says where its eyes are: YuNet (Wu et al. 2023, the detector
//! OpenCV ships), run on the frame shrunk four times.

use crate::feed::{H, W};
use crate::nn::{Net, Tensor};

/// The model, as OpenCV Zoo publishes it (MIT licence): see `models/README.md`.
const MODEL: &[u8] = include_bytes!("../models/face_detection_yunet_2023mar.onnx");

/// The frame is shrunk by this before the detector sees it: a face at a laptop's distance is
/// still 35 px wide, which YuNet finds, and the run costs a sixteenth.
const SHRINK: usize = 4;
/// The detector's input: the shrunk frame, padded down to a multiple of 32 rows (the network
/// halves its picture five times).
const IN_W: usize = W / SHRINK;
const IN_H: usize = (H / SHRINK).div_ceil(32) * 32;
/// A face scoring under this is not one.
const MIN_SCORE: f32 = 0.6;
/// The network answers on three grids, with cells this many input pixels wide.
const STRIDES: [usize; 3] = [8, 16, 32];
/// Two answers whose boxes share more than this of their joint area are the same face.
const SAME_FACE: f32 = 0.3;

/// A face in a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Face {
    /// 0 to 1: how sure the detector is.
    pub(crate) score: f32,
    /// The two eyes' centres in frame pixels, the one on the picture's left first.
    pub(crate) eyes: [(f32, f32); 2],
}

/// The detector and the picture it is fed, kept between frames.
pub(crate) struct Finder {
    net: Net,
}

impl Finder {
    pub(crate) fn new() -> Finder {
        Finder {
            net: Net::load(MODEL, None).expect("the bundled face model loads"),
        }
    }

    /// The biggest face in `frame` (640x480 BGR): the person at the keyboard, not one behind.
    pub(crate) fn find(&self, frame: &[u8]) -> Option<Face> {
        let out = self.net.run(shrink(frame));
        let grids = STRIDES.len();
        // Every cell that says "a face", with its box (x, y, width, height, in input pixels).
        let mut found: Vec<([f32; 4], Face)> = Vec::new();
        for (i, stride) in STRIDES.iter().enumerate() {
            let (cls, obj) = (&out[i], &out[i + grids]);
            let (bbox, kps) = (&out[i + 2 * grids], &out[i + 3 * grids]);
            let (rows, cols) = (cls.h, cls.w);
            let cell = *stride as f32;
            for r in 0..rows {
                for c in 0..cols {
                    let at = r * cols + c;
                    let score = (cls.data[at].clamp(0., 1.) * obj.data[at].clamp(0., 1.)).sqrt();
                    if score < MIN_SCORE {
                        continue;
                    }
                    // Channel k of a grid is its own plane: plane, then row, then column.
                    let plane = |t: &Tensor, k: usize| t.data[k * rows * cols + at];
                    let (w, h) = (plane(bbox, 2).exp() * cell, plane(bbox, 3).exp() * cell);
                    let x = (c as f32 + plane(bbox, 0)) * cell - w / 2.;
                    let y = (r as f32 + plane(bbox, 1)) * cell - h / 2.;
                    let point = |n: usize| {
                        let x = (plane(kps, 2 * n) + c as f32) * cell;
                        let y = (plane(kps, 2 * n + 1) + r as f32) * cell;
                        (x * SHRINK as f32, y * SHRINK as f32)
                    };
                    // The model's first two points are the eyes, the person's right one first.
                    let (a, b) = (point(0), point(1));
                    let eyes = if a.0 <= b.0 { [a, b] } else { [b, a] };
                    found.push(([x, y, w, h], Face { score, eyes }));
                }
            }
        }
        // Neighbouring cells answer for the same face: the surest answer stands for it, and the
        // ones overlapping it go.
        found.sort_by(|a, b| b.1.score.total_cmp(&a.1.score));
        let mut faces: Vec<([f32; 4], Face)> = Vec::new();
        for candidate in found {
            if faces
                .iter()
                .all(|kept| overlap(&kept.0, &candidate.0) <= SAME_FACE)
            {
                faces.push(candidate);
            }
        }
        faces
            .into_iter()
            .max_by(|a, b| (a.0[2] * a.0[3]).total_cmp(&(b.0[2] * b.0[3])))
            .map(|(_, face)| face)
    }
}

/// How much of two boxes' joint area they share, 0 to 1.
fn overlap(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let w = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
    let h = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
    if w <= 0. || h <= 0. {
        return 0.;
    }
    w * h / (a[2] * a[3] + b[2] * b[3] - w * h)
}

/// The frame shrunk [`SHRINK`] times (each pixel the mean of a block), as the three planes blue,
/// green, red of numbers 0 to 255 that the model was trained on; the padding rows are zero.
fn shrink(frame: &[u8]) -> Tensor {
    let mut t = Tensor::zeros(3, IN_H, IN_W);
    let scale = 1. / (SHRINK * SHRINK) as f32;
    for y in 0..H / SHRINK {
        for x in 0..IN_W {
            let mut sum = [0u32; 3];
            for dy in 0..SHRINK {
                let row = &frame[((y * SHRINK + dy) * W + x * SHRINK) * 3..][..SHRINK * 3];
                for px in row.as_chunks::<3>().0 {
                    sum[0] += u32::from(px[0]);
                    sum[1] += u32::from(px[1]);
                    sum[2] += u32::from(px[2]);
                }
            }
            for (c, s) in sum.iter().enumerate() {
                t.data[(c * IN_H + y) * IN_W + x] = *s as f32 * scale;
            }
        }
    }
    t
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::feed::FRAME;

    /// A NASA portrait (public domain: Eileen Collins, 1998), 160x120 BGR, the head about as big
    /// as a face is in a laptop's camera.
    const ASTRONAUT: &[u8] = include_bytes!("../fixtures/astronaut-160x120.bgr");

    /// The test picture as a 640x480 frame: every pixel four times in both directions, so the
    /// detector's shrinking gives the picture back exactly.
    pub(crate) fn astronaut() -> Vec<u8> {
        let mut frame = vec![0u8; FRAME];
        for y in 0..H {
            for x in 0..W {
                let from = ((y / SHRINK) * IN_W + x / SHRINK) * 3;
                frame[(y * W + x) * 3..][..3].copy_from_slice(&ASTRONAUT[from..from + 3]);
            }
        }
        frame
    }

    #[test]
    fn the_astronauts_eyes_are_where_opencv_finds_them() {
        // OpenCV 5.1's FaceDetectorYN on the same 160x128 picture: eyes at (64.606, 62.829) and
        // (93.879, 63.116), score 0.94081.
        let face = Finder::new().find(&astronaut()).expect("a face");
        assert!((face.score - 0.94081).abs() < 0.001, "{face:?}");
        let want = [(64.606 * 4., 62.829 * 4.), (93.879 * 4., 63.116 * 4.)];
        for (got, want) in face.eyes.iter().zip(want) {
            assert!(
                (got.0 - want.0).abs() < 0.1 && (got.1 - want.1).abs() < 0.1,
                "{face:?}"
            );
        }
    }

    /// `cargo test --release -p femme-blink -- --ignored --nocapture how_long`
    #[test]
    #[ignore = "a measurement, not a check"]
    fn how_long_a_look_takes() {
        let (finder, frame) = (Finder::new(), astronaut());
        let started = std::time::Instant::now();
        for _ in 0..50 {
            assert!(finder.find(&frame).is_some());
        }
        println!(
            "one face search: {:.2} ms",
            started.elapsed().as_secs_f64() * 20.
        );
    }

    #[test]
    fn an_empty_picture_has_no_face() {
        assert_eq!(Finder::new().find(&vec![90u8; FRAME]), None);
    }
}
