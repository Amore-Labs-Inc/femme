//! Watches a webcam for blinks, and says when the eyes have stayed open too long.
//!
//! [`Watch::start`] starts ffmpeg on the camera and a thread that reads its frames, finds the eyes
//! and follows whether they are open. The owner gets [`Event`]s through a callback; dropping the
//! [`Watch`] ends ffmpeg, which is what turns the camera off. Frames never leave this process: no
//! picture is stored, sent or logged, only "open" and "closed" survive a frame.
//!
//! Why ten seconds ([`DRY_AFTER`]): the tear film that keeps the eye's surface wet breaks up some
//! time after each blink. The TFOS DEWS II diagnostic cut-off for a healthy film is a break-up time
//! of 10 s (Wolffsohn et al., Ocul Surf 2017, doi:10.1016/j.jtos.2017.05.001); once the gap between
//! two blinks is longer than the break-up time the surface is exposed (the Ocular Protection Index
//! falls below 1: Ousler et al., Cornea 2008, doi:10.1097/ICO.0b013e31816583f6). Reading on a screen
//! stretches the gap to about 13 s (Bentivoglio et al., Mov Disord 1997,
//! doi:10.1002/mds.870120629), and people with dry eye cannot hold their eyes open much past 12 s
//! (Inomata et al., Sci Rep 2018, doi:10.1038/s41598-018-31814-7). So a reminder that fires on gaps
//! over 10 s catches exactly the gaps that outlast a normal tear film, and stays quiet otherwise.
//!
//! What counts as a blink: one that shuts the eye. Break-up time is by definition counted from the
//! last complete blink (Dry Eye Workshop 2007, Ocul Surf 5:108-152,
//! doi:10.1016/S1542-0124(12)70083-6), and a blink that stops halfway leaves the lower part of the
//! eye's surface exposed (McMonnies, Cont Lens Anterior Eye 2007, doi:10.1016/j.clae.2006.12.002).
//! So a half blink, or a glance down at the keys that only lowers the lid, does not restart the
//! count.
//!
//! The crate also holds the rest of what the camera can do for a pair of eyes at a screen, each
//! with its numbers and the studies they are from: which dry moments are worth a nudge
//! ([`Dose`]), when an hour at the screen is owed five minutes away ([`Breaks`]), and the slow
//! blinks of a blinking exercise ([`SLOW_BLINKS`]). The watcher says what it sees; whoever shows
//! the nudges decides when.

#![warn(missing_docs)]

mod breaks;
mod dose;
mod eye;
mod face;
mod feed;
mod nn;
mod onnx;
mod track;
mod vision;

pub use breaks::{Breaks, REST_FOR, SCREEN_FOR};
pub use dose::{Dose, DRY_TIMES, DRY_WITHIN, QUIET_FOR};

use std::io::Read;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long the eyes may stay open before [`Event::Dry`]: see the crate's notes for the research.
pub const DRY_AFTER: Duration = Duration::from_secs(10);

/// A blinking exercise is this many slow blinks (close, squeeze, open), and [`EXERCISES_A_DAY`]
/// of them a day: the routine that came out best when the numbers were tried against each other
/// (Wolffsohn et al., "Optimisation of blinking exercises for dry eye disease", Cont Lens
/// Anterior Eye 2025, doi:10.1016/j.clae.2025.102453). It lessened symptoms and the share of
/// incomplete blinks; two weeks after people stopped, both were back, so it is a habit to keep.
pub const SLOW_BLINKS: u32 = 15;
/// How many blinking exercises a day.
pub const EXERCISES_A_DAY: usize = 3;
/// Eyes shut for at least this long ([`Event::Blink`] says how long) are a slow blink of the
/// exercise: closing and squeezing take seconds, a blink a few tenths of one.
pub const SLOW_BLINK: Duration = Duration::from_secs(1);

/// The camera that is watched unless `FEMME_BLINK_SOURCE` names another.
const CAMERA: &str = "/dev/video0";

/// Where the frames come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A V4L2 camera, such as `/dev/video0`.
    Camera(PathBuf),
    /// A video file, played in a loop at its own speed: for demos and tests, where there is no
    /// camera.
    File(PathBuf),
}

/// What is watched, and for how long the eyes may stay open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// Where the frames come from.
    pub source: Source,
    /// How long the eyes may stay open before [`Event::Dry`].
    pub limit: Duration,
}

impl Options {
    /// The first camera and [`DRY_AFTER`], unless the environment says otherwise:
    /// `FEMME_BLINK_SOURCE` is a camera (`/dev/video2`) or a video file, `FEMME_BLINK_SECONDS` the
    /// limit (people whose eyes dry fast want 6).
    pub fn from_env() -> Options {
        Options::from(
            std::env::var("FEMME_BLINK_SOURCE").ok().as_deref(),
            std::env::var("FEMME_BLINK_SECONDS").ok().as_deref(),
        )
    }

    /// [`Options::from_env`], given the two variables' values.
    fn from(source: Option<&str>, seconds: Option<&str>) -> Options {
        let source = match source.map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) if s.starts_with("/dev/") => Source::Camera(s.into()),
            Some(s) => Source::File(s.into()),
            None => Source::Camera(CAMERA.into()),
        };
        let limit = seconds
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|s| (1. ..=600.).contains(s))
            .map_or(DRY_AFTER, Duration::from_secs_f64);
        Options { source, limit }
    }
}

/// What a [`Watch`] tells its owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Frames are arriving: the camera is on.
    Watching,
    /// A face with eyes came into view (`true`) or has gone (`false`). Nothing is counted while
    /// there is none.
    Face(bool),
    /// The eyes closed and opened again; they were shut for this long (a blink: a few tenths of
    /// a second; a deliberate slow one: seconds).
    Blink(Duration),
    /// The eyes have been open for the limit with no blink. Said again after every further limit.
    Dry,
    /// The eyes are off the screen (`true`: nobody is there, or they have been shut for a second)
    /// or back on it (`false`). Said for the first frame, and whenever it changes.
    Rest(bool),
    /// The watch ended by itself and the camera is released; the text says why, in words for the
    /// person ("another app is using the camera").
    Stopped(String),
}

/// A running watch. Dropping it turns the camera off.
pub struct Watch {
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Watch {
    /// Starts watching. `on_event` is called on the watch's own thread; it must not block. One
    /// more event may still arrive just after the watch is dropped.
    pub fn start(opts: Options, mut on_event: impl FnMut(Event) + Send + 'static) -> Watch {
        let stop = Arc::new(AtomicBool::new(false));
        let child = Arc::new(Mutex::new(None));
        let (stop2, child2) = (stop.clone(), child.clone());
        let body = move || {
            // A bug in the reading of a frame must not leave the camera on with nobody looking.
            let crashed = catch_unwind(AssertUnwindSafe(|| {
                run(&opts, &stop2, &child2, &mut on_event);
            }))
            .is_err();
            end(&child2);
            if crashed {
                on_event(Event::Stopped("the blink watcher crashed".to_owned()));
            }
        };
        if let Err(e) = std::thread::Builder::new()
            .name("femme-blink".to_owned())
            .spawn(body)
        {
            // The closure (and `on_event` in it) went with the failed spawn: nothing to tell it to.
            eprintln!("femme-blink: no thread: {e}");
        }
        Watch { stop, child }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(child) = lock(&self.child).as_mut() {
            // The thread sees the pipe close and reaps the process.
            let _ = child.kill();
        }
    }
}

/// Reads a video file once, as fast as it decodes, and reports every frame of it as a watch would
/// have seen it: its time in the video (seconds), how open the eyes read (the eye aspect ratio,
/// `None` with no face), and what the watch would have said at that frame. For measuring the
/// watcher against labelled videos; nothing is paced and no camera is involved.
pub fn scan(
    path: &std::path::Path,
    limit: Duration,
    mut on_frame: impl FnMut(f64, Option<f32>, &[Event]),
) {
    let source = Source::File(path.to_owned());
    let (mut process, mut out) = match feed::open(&source, false) {
        Ok(started) => started,
        Err(e) => return on_frame(0., None, &[Event::Stopped(feed::why_not_started(&e))]),
    };
    let mut frame = vec![0u8; feed::FRAME];
    let mut eyes = vision::Eyes::new();
    let mut tracker = track::Tracker::new(limit.as_secs_f64());
    let mut said = Vec::new();
    let mut frames = 0u64;
    while feed::next(&mut out, &mut frame) {
        let t = frames as f64 / feed::FILE_FPS;
        let openness = eyes.openness(&frame, t);
        said.clear();
        tracker.feed(t, eyes.look(t, openness), &mut |e| said.push(e));
        on_frame(t, openness, &said);
        frames += 1;
    }
    let _ = process.wait();
}

/// The lock, also after a panic that held it: the process handle is still good.
fn lock(child: &Mutex<Option<Child>>) -> std::sync::MutexGuard<'_, Option<Child>> {
    child.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Ends ffmpeg if it is still there, and waits for it.
fn end(child: &Mutex<Option<Child>>) {
    if let Some(mut child) = lock(child).take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// The watch's thread: frames in, events out, until ffmpeg ends or the watch is dropped.
fn run(
    opts: &Options,
    stop: &AtomicBool,
    child: &Mutex<Option<Child>>,
    say: &mut dyn FnMut(Event),
) {
    let (mut process, mut out) = match feed::open(&opts.source, true) {
        Ok(started) => started,
        Err(e) => return say(Event::Stopped(feed::why_not_started(&e))),
    };
    // What ffmpeg complains about is read as it comes, so a full pipe never stalls it.
    let complaints = process.stderr.take().map(|mut err| {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = err.read_to_string(&mut text);
            text
        })
    });
    *lock(child) = Some(process);
    if stop.load(Ordering::SeqCst) {
        // Dropped before ffmpeg was there to kill.
        return;
    }
    let mut frame = vec![0u8; feed::FRAME];
    let mut eyes = vision::Eyes::new();
    let mut tracker = track::Tracker::new(opts.limit.as_secs_f64());
    let started = Instant::now();
    let mut frames = 0u64;
    while feed::next(&mut out, &mut frame) {
        if frames == 0 {
            say(Event::Watching);
        }
        // A camera's frames come when its exposure lets them; a file's are 30 a second.
        let t = match opts.source {
            Source::Camera(_) => started.elapsed().as_secs_f64(),
            Source::File(_) => frames as f64 / feed::FILE_FPS,
        };
        tracker.feed(t, eyes.see(&frame, t), say);
        frames += 1;
    }
    end(child);
    if !stop.load(Ordering::SeqCst) {
        let text = complaints.and_then(|t| t.join().ok()).unwrap_or_default();
        say(Event::Stopped(feed::why(&opts.source, &text)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_picks_the_source_and_the_limit() {
        let plain = Options::from(None, None);
        assert_eq!(plain.source, Source::Camera("/dev/video0".into()));
        assert_eq!(plain.limit, Duration::from_secs(10));
        assert_eq!(
            Options::from(Some("/dev/video2"), Some("6")),
            Options {
                source: Source::Camera("/dev/video2".into()),
                limit: Duration::from_secs(6)
            }
        );
        assert_eq!(
            Options::from(Some("/tmp/face.mp4"), Some("soon")),
            Options {
                source: Source::File("/tmp/face.mp4".into()),
                limit: DRY_AFTER
            }
        );
        // A limit of nothing would send a heart every frame.
        assert_eq!(Options::from(Some(" "), Some("0")).limit, DRY_AFTER);
    }

    #[test]
    fn a_source_that_cannot_be_opened_says_why_and_stops() {
        let (tx, rx) = std::sync::mpsc::channel();
        let opts = Options {
            source: Source::File("/nonexistent/femme-blink-test.mp4".into()),
            limit: DRY_AFTER,
        };
        let _watch = Watch::start(opts, move |e| {
            let _ = tx.send(e);
        });
        let said = rx.recv_timeout(Duration::from_secs(20)).expect("an event");
        let Event::Stopped(why) = said else {
            panic!("expected Stopped, got {said:?}")
        };
        // With ffmpeg: the file is missing. Without it: ffmpeg is. Either way, words.
        assert!(
            why.contains("no file at") || why.contains("ffmpeg"),
            "{why}"
        );
    }
}
