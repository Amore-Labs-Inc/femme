//! The frames: ffmpeg opens the camera (or a video file) and writes raw 640x480 BGR pictures to a
//! pipe. Killing that process is what turns the camera off.
//!
// ponytail: ffmpeg does the capture and the scaling; own V4L2 code if needing the program ever hurts.

use std::io::{self, Read};
use std::process::{Child, ChildStdout, Command, Stdio};

use crate::Source;

/// Every frame is this wide, whatever the camera gives: ffmpeg scales and pads.
pub(crate) const W: usize = 640;
/// And this high.
pub(crate) const H: usize = 480;
/// Bytes of one frame: blue, green, red for every pixel, rows top to bottom.
pub(crate) const FRAME: usize = W * H * 3;
/// Frames a second of a file source (a camera gives what its exposure allows).
pub(crate) const FILE_FPS: f64 = 30.;

/// The ffmpeg command for `source`. A file is played in a loop at its own speed when `paced`, once
/// and as fast as it decodes otherwise (for measuring).
pub(crate) fn command(source: &Source, paced: bool) -> Command {
    let mut c = Command::new("ffmpeg");
    c.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    let fit = format!(
        "scale={W}:{H}:force_original_aspect_ratio=decrease,pad={W}:{H}:(ow-iw)/2:(oh-ih)/2"
    );
    let filter = match source {
        Source::Camera(device) => {
            c.args(["-f", "v4l2", "-framerate", "30"]);
            c.args(["-video_size", &format!("{W}x{H}"), "-i"])
                .arg(device);
            fit
        }
        Source::File(path) => {
            if paced {
                c.args(["-re", "-stream_loop", "-1"]);
            }
            c.arg("-i").arg(path);
            format!("fps={FILE_FPS},{fit}")
        }
    };
    c.args([
        "-an", "-vf", &filter, "-pix_fmt", "bgr24", "-f", "rawvideo", "-",
    ]);
    c.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

/// Starts ffmpeg and hands back the process and the pipe its frames come through.
pub(crate) fn open(source: &Source, paced: bool) -> io::Result<(Child, ChildStdout)> {
    let mut child = command(source, paced).spawn()?;
    let out = child.stdout.take().expect("stdout was piped");
    Ok((child, out))
}

/// Reads the next frame into `frame` ([`FRAME`] bytes). `false` when ffmpeg has ended.
pub(crate) fn next(out: &mut ChildStdout, frame: &mut [u8]) -> bool {
    out.read_exact(frame).is_ok()
}

/// Why ffmpeg ended, in words for the person: from what it wrote before it went.
pub(crate) fn why(source: &Source, stderr: &str) -> String {
    let name = match source {
        Source::Camera(p) | Source::File(p) => p.display(),
    };
    if stderr.contains("Device or resource busy") {
        "another app is using the camera".to_owned()
    } else if stderr.contains("Permission denied") {
        format!("not allowed to open {name}")
    } else if stderr.contains("No such file or directory") || stderr.contains("No such device") {
        match source {
            Source::Camera(_) => format!("no camera at {name}"),
            Source::File(_) => format!("no file at {name}"),
        }
    } else {
        match stderr.lines().rev().find(|l| !l.trim().is_empty()) {
            Some(line) => line.trim().chars().take(120).collect(),
            None => "the camera stopped".to_owned(),
        }
    }
}

/// Why ffmpeg could not be started at all.
pub(crate) fn why_not_started(err: &io::Error) -> String {
    if err.kind() == io::ErrorKind::NotFound {
        "ffmpeg is not installed".to_owned()
    } else {
        format!("ffmpeg did not start: {err}")
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::path::PathBuf;

    use super::*;

    fn args(source: &Source, paced: bool) -> Vec<String> {
        command(source, paced)
            .get_args()
            .map(|a: &OsStr| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_camera_is_opened_as_v4l2_and_a_file_is_looped_only_when_paced() {
        let cam = args(&Source::Camera(PathBuf::from("/dev/video0")), true);
        assert!(cam.windows(2).any(|w| w == ["-f", "v4l2"]), "{cam:?}");
        assert!(
            cam.windows(2).any(|w| w == ["-i", "/dev/video0"]),
            "{cam:?}"
        );
        let file = Source::File(PathBuf::from("a.mp4"));
        assert!(args(&file, true).contains(&"-stream_loop".to_owned()));
        assert!(!args(&file, false).contains(&"-re".to_owned()));
    }

    #[test]
    fn the_reason_is_said_in_plain_words() {
        let cam = Source::Camera(PathBuf::from("/dev/video0"));
        assert_eq!(
            why(
                &cam,
                "[video4linux2] ioctl(VIDIOC_STREAMON): Device or resource busy\n"
            ),
            "another app is using the camera"
        );
        assert_eq!(
            why(&cam, "/dev/video0: No such file or directory\n"),
            "no camera at /dev/video0"
        );
        assert_eq!(why(&cam, ""), "the camera stopped");
        assert_eq!(
            why_not_started(&io::Error::from(io::ErrorKind::NotFound)),
            "ffmpeg is not installed"
        );
    }
}
