//! Reads the eyes in a frame: where the face is, how open its eyes are, and from that whether
//! they are open or closed right now.
//!
//! "How open" is the eye aspect ratio (the lids' gap over the eye's width: about 0.3 for an open
//! eye, near 0.1 for a shut one), read by a small network from a 32 px square round each eye.
//! Whether that is "closed" depends on the person and on how they sit (eyes cast down at a laptop
//! read lower than eyes looking straight into the camera), so the number is judged against its own
//! recent level: closed is "clearly under what these eyes have mostly read over the last seconds".

use std::collections::VecDeque;

use crate::eye;
use crate::face::{Face, Finder};
use crate::nn::{Net, Tensor};
use crate::track::Look;

/// The eye network: see `models/README.md` for what it is and how it was made.
const MODEL: &[u8] = include_bytes!("../models/eye_openness.onnx");

/// The face is looked for again this often (seconds); in between, the eyes are read where they
/// were last found. A head at a screen moves little in a fifth of a second, and the search is
/// the dear part.
const SEARCH_EVERY: f64 = 0.2;
/// The side of the square cut round an eye, as a share of the distance between the eyes.
const EYE_SQUARE: f32 = 0.8;
/// The openness of the last this many seconds is what "these eyes, open" is measured from.
const MEMORY: f64 = 3.;
/// That level is the reading that this share of the remembered ones are under: high enough that
/// blinks and glances down do not pull it, low enough that one wide-eyed moment does not set it.
const LEVEL: f64 = 0.7;
/// Under this share of their level the eyes are closed. Only a blink that shuts the eye counts:
/// the tear film is spread anew by a complete blink (its break-up time is measured from the last
/// complete one), while a glance down at the keys only lowers the lid, to some 0.6 to 0.75 of its
/// level, and wets nothing. `training/README.md` has what this cut does on labelled videos.
const CLOSED_UNDER: f32 = 0.6;
/// Back over this share they are open again (the gap keeps a reading on the edge from flickering).
const OPEN_OVER: f32 = 0.8;
/// Eyes that read under this are shut whatever their level is. The level follows eyes that stay
/// shut for seconds (a rest, the slow blinks of an exercise) and would soon call them open. On
/// the labelled videos shut eyes read about 0.06 (three in four under this) and open ones 0.25
/// to 0.35.
const SHUT_UNDER: f32 = 0.09;
/// With fewer readings than this there is no level yet, and the eyes count as open.
const ENOUGH: usize = 15;

/// The reader of frames. It keeps what it needs from one frame to the next.
pub(crate) struct Eyes {
    finder: Finder,
    net: Net,
    /// Where the face was at the last search, and when that was.
    face: Option<Face>,
    searched: f64,
    /// When and how open, for the last [`MEMORY`] seconds.
    recent: VecDeque<(f64, f32)>,
    closed: bool,
}

impl Eyes {
    pub(crate) fn new() -> Eyes {
        Eyes {
            finder: Finder::new(),
            net: Net::load(MODEL, None).expect("the bundled eye model loads"),
            face: None,
            searched: f64::NEG_INFINITY,
            recent: VecDeque::new(),
            closed: false,
        }
    }

    /// What `frame` (640x480 BGR), taken at `t` seconds, shows.
    pub(crate) fn see(&mut self, frame: &[u8], t: f64) -> Look {
        let openness = self.openness(frame, t);
        self.look(t, openness)
    }

    /// What a frame with eyes this open (`None`: no face) shows.
    pub(crate) fn look(&mut self, t: f64, openness: Option<f32>) -> Look {
        match openness {
            Some(openness) => self.judge(t, openness),
            None => {
                self.closed = false;
                Look::Away
            }
        }
    }

    /// How open the eyes in `frame` are (the mean of the two), or `None` with no face.
    pub(crate) fn openness(&mut self, frame: &[u8], t: f64) -> Option<f32> {
        if t - self.searched >= SEARCH_EVERY {
            self.face = self.finder.find(frame);
            self.searched = t;
        }
        let [left, right] = self.face?.eyes;
        let side = EYE_SQUARE * (right.0 - left.0).hypot(right.1 - left.1);
        // The network knows one eye: the second is shown to it mirrored.
        let read = |(x, y): (f32, f32), mirror| {
            let square = Tensor {
                c: 1,
                h: eye::SIDE,
                w: eye::SIDE,
                data: eye::cut(frame, x, y, side, mirror),
            };
            self.net.run(square)[0].data[0]
        };
        Some((read(left, false) + read(right, true)) / 2.)
    }

    /// Open or closed, from how open the eyes are now against their recent level.
    fn judge(&mut self, t: f64, openness: f32) -> Look {
        while self.recent.front().is_some_and(|(at, _)| t - at > MEMORY) {
            self.recent.pop_front();
        }
        self.recent.push_back((t, openness));
        if self.recent.len() < ENOUGH {
            return Look::Open;
        }
        let mut levels: Vec<f32> = self.recent.iter().map(|(_, o)| *o).collect();
        let at = ((levels.len() - 1) as f64 * LEVEL) as usize;
        let (_, level, _) = levels.select_nth_unstable_by(at, f32::total_cmp);
        let share = openness / level.max(1e-3);
        let cut = if self.closed { OPEN_OVER } else { CLOSED_UNDER };
        self.closed = share < cut || openness < SHUT_UNDER;
        if self.closed {
            Look::Closed
        } else {
            Look::Open
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What ONNX Runtime reads from the export script's check picture with the bundled model.
    const EXPORT_CHECK: f32 = 0.027_472_38;

    /// Feeds `judge` one reading every 30th of a second.
    fn judged(eyes: &mut Eyes, from: usize, readings: &[f32]) -> Vec<Look> {
        readings
            .iter()
            .enumerate()
            .map(|(i, o)| eyes.judge((from + i) as f64 / 30., *o))
            .collect()
    }

    #[test]
    fn closed_is_well_under_the_eyes_own_level_and_open_is_most_of_the_way_back() {
        let mut eyes = Eyes::new();
        // A second of open eyes that read 0.30, with a little noise.
        let open: Vec<f32> = (0..30).map(|i| 0.30 + 0.01 * (i % 3) as f32).collect();
        assert!(judged(&mut eyes, 0, &open).iter().all(|l| *l == Look::Open));
        // A blink: down to 0.12 and back. 0.20 is not closed yet; 0.24 on the way up is not open yet.
        let blink = judged(&mut eyes, 30, &[0.25, 0.20, 0.12, 0.14, 0.24, 0.29]);
        assert_eq!(
            blink,
            [
                Look::Open,
                Look::Open,
                Look::Closed,
                Look::Closed,
                Look::Closed,
                Look::Open
            ]
        );
    }

    #[test]
    fn a_glance_down_is_not_a_blink() {
        // The lid follows the gaze down to the keys: two thirds of its level, for a second.
        let mut eyes = Eyes::new();
        let open: Vec<f32> = (0..30).map(|i| 0.30 + 0.01 * (i % 3) as f32).collect();
        judged(&mut eyes, 0, &open);
        assert!(judged(&mut eyes, 30, &[0.21; 30])
            .iter()
            .all(|l| *l == Look::Open));
    }

    #[test]
    fn eyes_kept_shut_stay_shut_though_their_level_follows_them() {
        let mut eyes = Eyes::new();
        judged(&mut eyes, 0, &[0.30; 30]);
        // Ten seconds shut: after two of them the level is the shut reading itself.
        let shut = judged(&mut eyes, 30, &[0.06; 300]);
        assert!(shut.iter().all(|l| *l == Look::Closed));
        assert_eq!(judged(&mut eyes, 330, &[0.30]), [Look::Open]);
    }

    #[test]
    fn the_eye_network_reads_what_onnxruntime_reads() {
        // The picture the model's export script checks with: a ramp (pixel j is j/1023, each row
        // turned 5 to the right) times |cos(0.37 j)|. ONNX Runtime's answer for it is in
        // `models/README.md`; this engine must give the same.
        let data = (0..eye::SIDE * eye::SIDE)
            .map(|j| {
                let (row, col) = (j / eye::SIDE, j % eye::SIDE);
                let ramp = row * eye::SIDE + (col + eye::SIDE - 5) % eye::SIDE;
                ramp as f32 / 1023. * (0.37 * j as f32).cos().abs()
            })
            .collect();
        let square = Tensor {
            c: 1,
            h: eye::SIDE,
            w: eye::SIDE,
            data,
        };
        let read = Eyes::new().net.run(square)[0].data[0];
        assert!((read - EXPORT_CHECK).abs() < 1e-4, "{read}");
    }

    #[test]
    fn eyes_that_always_read_low_are_not_closed() {
        // Cast down at a laptop the same eyes read 0.18: that is their level, not a closure.
        let mut eyes = Eyes::new();
        let low: Vec<f32> = (0..90).map(|i| 0.18 + 0.005 * (i % 2) as f32).collect();
        assert!(judged(&mut eyes, 0, &low).iter().all(|l| *l == Look::Open));
    }
}
