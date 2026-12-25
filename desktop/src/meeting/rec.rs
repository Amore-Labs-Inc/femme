//! The recorder: `pw-record` once per track, its raw sound appended to files as it comes, so a crash
//! or a flat battery loses nothing that was heard. A file is `<track>-<unix ms of its first
//! sample>.pcm` (16 kHz mono s16le). When time jumps (the laptop slept) or `pw-record` ends (a sound
//! server restart) a new file starts, so every sample's time stays known.
//!
//! Tracks: `me` the microphone, `sys` what the computer plays, `voice` the microphone with what the
//! speakers play taken out (PipeWire's own echo canceller, run beside the recording). `voice` is what
//! gets transcribed; `me` is kept as it was, and stands in where `voice` has a hole.

use std::fs::File;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::cut::RATE_MS;

/// Samples that stay this far behind the clock, or ahead of it, for [`JUMP_FOR`] start a new file:
/// there was a gap (the laptop slept, a device went), and what comes after must keep its time.
const JUMP: i64 = 200;
const JUMP_FOR: i64 = 1_000;
/// A track without any data for this long has stopped.
const STOPPED: i64 = 3_000;
/// A loudest sample up to this is silence.
const SILENT: u16 = 8;
const ECHO_FREE: &str = "femme_meeting_voice";

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Where the two tracks come from: the desktop's own microphone and speakers, or for a test the
/// monitors of two sinks (`FEMME_MEETING_SINKS=<mic>,<sound>`), which never touch the microphone.
#[derive(Clone, Default)]
struct Devices(Option<(String, String)>);

impl Devices {
    fn pick() -> Self {
        let v = std::env::var("FEMME_MEETING_SINKS").ok();
        Devices(v.and_then(|v| v.split_once(',').map(|(a, b)| (a.to_owned(), b.to_owned()))))
    }

    /// Stream properties for the microphone and for the computer's sound.
    fn props(&self) -> (String, String) {
        const SINK: &str = "stream.capture.sink = true";
        match &self.0 {
            None => (String::new(), SINK.into()),
            // dont-fallback: a missing test sink must never become the real microphone
            Some((m, s)) => {
                let on = |t: &str| format!("{SINK} target.object = {t} node.dont-fallback = true");
                (on(m), on(s))
            }
        }
    }
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    children: Mutex<Vec<(&'static str, Child)>>,
    /// When data last came of the microphone and of the computer's sound, silent or not.
    flow: [AtomicI64; 2],
    /// The microphone gives no signal ([`Signal`]).
    mic_dead: AtomicBool,
    /// When the computer last played anything but silence.
    sys_heard: AtomicI64,
    /// How much sound the computer played so far, ms.
    sys_sound: AtomicI64,
    trouble: Mutex<Option<String>>,
}

/// Records into a folder until dropped.
pub struct Recorder {
    shared: Arc<Shared>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Recorder {
    pub fn start(dir: &Path) -> Self {
        let shared = Arc::new(Shared::default());
        shared.sys_heard.store(now(), Ordering::Relaxed);
        for f in &shared.flow {
            f.store(now(), Ordering::Relaxed);
        }
        let (mic, sound) = Devices::pick().props();
        let run = |track: &'static str, props: String, echo: Option<String>| {
            let (shared, dir) = (shared.clone(), dir.to_owned());
            std::thread::spawn(move || {
                keep_recording(&shared, &dir, track, &props, echo.as_deref())
            })
        };
        let threads = vec![
            run("me", mic.clone(), None),
            run("sys", sound.clone(), None),
            run(
                "voice",
                // dont-move: when a device goes, WirePlumber otherwise takes this track off the canceller
                format!(
                    "target.object = {ECHO_FREE} node.dont-fallback = true node.dont-move = true"
                ),
                Some(echo_conf(&mic, &sound)),
            ),
        ];
        Recorder { shared, threads }
    }

    /// Why the recording is not whole, when it is not.
    pub fn trouble(&self) -> Option<String> {
        let said = self.shared.trouble.lock().ok().and_then(|t| t.clone());
        let stopped = |i: usize| now() - self.shared.flow[i].load(Ordering::Relaxed) > STOPPED;
        said.or_else(|| match (stopped(0), stopped(1)) {
            (true, true) => Some("Nothing is being recorded: no sound device answers".into()),
            (true, false) => {
                Some("Your microphone is not being recorded: is it plugged in?".into())
            }
            (false, true) => {
                Some("The others are not being recorded: no speakers or headphones".into())
            }
            _ => None,
        })
    }

    /// Whether the microphone gives no signal, how long the computer has been silent, and how much
    /// sound it played in all, ms.
    pub fn heard(&self) -> (bool, i64, i64) {
        let s = &self.shared;
        (
            s.mic_dead.load(Ordering::Relaxed),
            now() - s.sys_heard.load(Ordering::Relaxed),
            s.sys_sound.load(Ordering::Relaxed),
        )
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Ok(mut c) = self.shared.children.lock() {
            for (_, child) in c.iter_mut() {
                child.kill().ok();
            }
        }
        for t in self.threads.drain(..) {
            t.join().ok();
        }
    }
}

/// One track, started again whenever it ends before the recording does.
fn keep_recording(s: &Shared, dir: &Path, track: &'static str, props: &str, echo: Option<&str>) {
    while !s.stop.load(Ordering::Relaxed) {
        if let Some(conf) = echo {
            // without it the raw microphone is transcribed: nothing is lost, so no trouble is said
            if !start_echo(s, dir, conf) {
                wait(s, 30_000);
                continue;
            }
        }
        let began = now();
        if let Err(why) = record(s, dir, track, props) {
            if let Ok(mut t) = s.trouble.lock() {
                *t = Some(why);
            }
        }
        if let Some((_, mut c)) = take(s, "echo") {
            c.kill().ok();
            c.wait().ok();
        }
        // a canceller that ends at once would, started again and again, disturb the tracks that
        // matter; the raw microphone stands in meanwhile
        let failing = echo.is_some() && now() - began < 10_000;
        wait(s, if failing { 20_000 } else { 500 });
    }
}

fn wait(s: &Shared, ms: u64) {
    for _ in 0..ms / 100 {
        if s.stop.load(Ordering::Relaxed) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn take(s: &Shared, name: &str) -> Option<(&'static str, Child)> {
    let mut c = s.children.lock().ok()?;
    let i = c.iter().position(|(n, _)| *n == name)?;
    Some(c.remove(i))
}

/// Puts `child` where a stop finds it; a stop that already came ends it here.
fn hold(s: &Shared, name: &'static str, mut child: Child) {
    if let Ok(mut c) = s.children.lock() {
        if s.stop.load(Ordering::Relaxed) {
            child.kill().ok();
        }
        c.push((name, child));
    }
}

/// A command that is killed when FEMME ends, however it ends: nothing may go on listening to the
/// microphone with no window that says so.
fn tied(program: &str) -> Command {
    let mut c = Command::new("setpriv");
    c.args(["--pdeathsig", "KILL", program]);
    c
}

fn record(s: &Shared, dir: &Path, track: &'static str, props: &str) -> Result<(), String> {
    let mut child = tied("pw-record")
        .args([
            "--raw",
            "--rate",
            "16000",
            "--channels",
            "1",
            "--format",
            "s16",
        ])
        .args(["--latency", "20ms", "-P"])
        .arg(format!("{{ node.name = femme-meeting-{track} {props} }}"))
        .arg("-")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("The recorder (pw-record) did not start: {e}"))?;
    let mut out = child.stdout.take().ok_or("pw-record has no output")?;
    hold(s, track, child);
    let mut buf = [0u8; 32_768];
    let mut odd: Option<u8> = None;
    let mut signal = Signal::new(now());
    let mut file: Option<(File, i64, i64)> = None; // file, its start, samples in it
    let mut off: Option<i64> = None; // since when the samples and the clock disagree
    let result = loop {
        let n = match out.read(&mut buf[usize::from(odd.is_some())..]) {
            Ok(0) | Err(_) => break Ok(()),
            Ok(n) => n + usize::from(odd.is_some()),
        };
        let at = now();
        if let Some(b) = odd.take() {
            buf[0] = b;
        }
        if n % 2 == 1 {
            odd = Some(buf[n - 1]);
        }
        let bytes = &buf[..n - n % 2];
        let samples = bytes.len() as i64 / 2;
        let peak = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b).unsigned_abs())
            .max();
        let sounds = peak > Some(SILENT);
        if track == "me" {
            let dead = signal.dead(sounds, at, microphone);
            s.mic_dead.store(dead, Ordering::Relaxed);
        } else if track == "sys" && sounds {
            s.sys_heard.store(at, Ordering::Relaxed);
            s.sys_sound.fetch_add(samples / RATE_MS, Ordering::Relaxed);
        }
        if let Some(f) = ["me", "sys"].iter().position(|t| *t == track) {
            s.flow[f].store(at, Ordering::Relaxed);
        }
        let apart = file
            .as_ref()
            .is_some_and(|(_, start, len)| (at - start - (len + samples) / RATE_MS).abs() > JUMP);
        // a busy computer hands over late what it then catches up with: only a lasting gap is one
        off = if apart { off.or(Some(at)) } else { None };
        let jumped = off.is_some_and(|since| at - since >= JUMP_FOR);
        if jumped || file.is_none() {
            off = None;
            let start = at - samples / RATE_MS;
            match File::create_new(dir.join(format!("{track}-{start}.pcm"))) {
                Ok(f) => file = Some((f, start, 0)),
                Err(e) => break Err(format!("The recording cannot be written: {e}")),
            }
        }
        if let Some((f, _, len)) = &mut file {
            if let Err(e) = f.write_all(bytes) {
                break Err(format!("The recording cannot be written: {e}"));
            }
            *len += samples;
        }
    };
    if let Some((_, mut c)) = take(s, track) {
        c.kill().ok();
        c.wait().ok();
    }
    result
}

/// Whether a microphone gives a signal. A person who only listens is not a dead microphone: a room
/// has a noise of its own, and a headset that sends pure silence while nobody speaks was heard
/// before. So one that was heard counts as dead only when the system says it is muted, or that there
/// is none: with the last one unplugged, PipeWire goes on handing over silence.
struct Signal {
    heard: bool,
    /// The last sound, or the start.
    since: i64,
    looked: i64,
    dead: bool,
}

impl Signal {
    fn new(at: i64) -> Self {
        Signal {
            heard: false,
            since: at,
            looked: at,
            dead: false,
        }
    }

    /// Takes in one moment; asks `microphone` every 3 s of silence at most.
    fn dead(&mut self, sounds: bool, at: i64, microphone: impl Fn() -> Mic) -> bool {
        if sounds {
            (self.heard, self.since, self.dead) = (true, at, false);
        } else if at - self.since >= 3_000 && at - self.looked >= 3_000 {
            self.looked = at;
            let mic = microphone();
            let long = at - self.since > 20_000;
            self.dead = mic == Mic::None || long && (!self.heard || mic == Mic::Muted);
        }
        self.dead
    }
}

/// The system's default microphone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mic {
    On,
    Muted,
    None,
}

/// What the system says of its microphone; when it cannot be asked, that it is there.
fn microphone() -> Mic {
    let o = Command::new("wpctl")
        .args(["get-volume", "@DEFAULT_AUDIO_SOURCE@"])
        .output();
    o.map_or(Mic::On, |o| {
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        said(&(text(&o.stdout) + &text(&o.stderr)))
    })
}

fn said(wpctl: &str) -> Mic {
    if wpctl.contains("[MUTED]") {
        Mic::Muted
    } else if wpctl.contains("is not a valid ID") {
        Mic::None
    } else {
        Mic::On
    }
}

/// The echo canceller's own small PipeWire process: it hears the microphone and what the speakers
/// play, and offers the difference as an internal source: with every microphone gone it would
/// otherwise become the system's default, and the recording would hear itself with no warning.
fn echo_conf(mic: &str, sound: &str) -> String {
    format!(
        "context.properties = {{ log.level = 1 }}
context.spa-libs = {{
  audio.convert.* = audioconvert/libspa-audioconvert
  support.* = support/libspa-support
}}
context.modules = [
  {{ name = libpipewire-module-protocol-native }}
  {{ name = libpipewire-module-client-node }}
  {{ name = libpipewire-module-adapter }}
  {{ name = libpipewire-module-echo-cancel
    args = {{
      monitor.mode = true
      library.name = aec/libspa-aec-webrtc
      audio.rate = 48000
      audio.channels = 1
      audio.position = [ MONO ]
      capture.props = {{ node.name = femme_meeting_mic {mic} }}
      source.props = {{ node.name = {ECHO_FREE} node.description = \"FEMME meeting\" media.class = Audio/Source/Internal }}
      sink.props = {{ node.name = femme_meeting_speakers {sound} }}
    }}
  }}
]
"
    )
}

/// Starts the canceller and waits for its source to be there.
fn start_echo(s: &Shared, dir: &Path, conf: &str) -> bool {
    let path = dir.join("echo.conf");
    if std::fs::write(&path, conf).is_err() {
        return false;
    }
    let Ok(child) = tied("pipewire")
        .arg("-c")
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    hold(s, "echo", child);
    for _ in 0..20 {
        wait(s, 200);
        let seen = Command::new("pw-cli").args(["ls", "Node"]).output();
        if seen.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(ECHO_FREE)) {
            return true;
        }
        if s.stop.load(Ordering::Relaxed) {
            break;
        }
    }
    if let Some((_, mut c)) = take(s, "echo") {
        c.kill().ok();
        c.wait().ok();
    }
    false
}

/// One recorded file: when it starts and ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub start: i64,
    pub end: i64,
    pub file: PathBuf,
    /// Where in the file `start` is, in samples.
    pub skip: i64,
}

fn parts_of(dir: &Path, track: &str) -> Vec<Part> {
    let mut out: Vec<Part> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let start: i64 = name
                .strip_prefix(track)?
                .strip_prefix('-')?
                .strip_suffix(".pcm")?
                .parse()
                .ok()?;
            let len = e.metadata().ok()?.len() as i64 / 2;
            Some(Part {
                start,
                end: start + len / RATE_MS,
                file: e.path(),
                skip: 0,
            })
        })
        .collect();
    out.sort_by_key(|p| p.start);
    out
}

/// What there is to transcribe of a side: the computer's sound, or my voice without the echo and,
/// where that has a hole of more than 3 s (it lags a little), the raw microphone.
pub fn parts(dir: &Path, me: bool) -> Vec<Part> {
    if !me {
        return parts_of(dir, "sys");
    }
    fill(parts_of(dir, "voice"), &parts_of(dir, "me"))
}

fn fill(voice: Vec<Part>, raw: &[Part]) -> Vec<Part> {
    let mut out = voice.clone();
    for r in raw {
        let mut at = r.start;
        let inside = voice.iter().filter(|v| v.end > r.start && v.start < r.end);
        let ends = inside.map(|v| (v.start, v.end)).chain([(r.end, r.end)]);
        for (a, b) in ends {
            // the hole at the front (the canceller takes a second to start) is filled however short
            if a - at > 3_000 || (at == r.start && a > at && a < r.end) {
                out.push(Part {
                    start: at,
                    end: a,
                    file: r.file.clone(),
                    skip: (at - r.start) * RATE_MS,
                });
            }
            at = at.max(b);
        }
    }
    out.sort_by_key(|p| p.start);
    out
}

/// The sound of `part` from `from` to `to` (unix ms).
pub fn sound(part: &Part, from: i64, to: i64) -> std::io::Result<Vec<i16>> {
    use std::io::{Seek as _, SeekFrom};
    let (from, to) = (from.max(part.start), to.min(part.end));
    if to <= from {
        return Ok(Vec::new());
    }
    let mut f = File::open(&part.file)?;
    let at = part.skip + (from - part.start) * RATE_MS;
    f.seek(SeekFrom::Start(at as u64 * 2))?;
    let mut bytes = Vec::new();
    f.take(((to - from) * RATE_MS) as u64 * 2)
        .read_to_end(&mut bytes)?;
    Ok(bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b))
        .collect())
}

/// `sound` as a WAV file, a quiet one made louder (up to 20 times).
pub fn wav(sound: &[i16]) -> Vec<u8> {
    let peak = sound
        .iter()
        .map(|s| s.unsigned_abs())
        .max()
        .unwrap_or(0)
        .max(1);
    let gain = (23_000. / f32::from(peak)).clamp(1., 20.);
    let len = sound.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + len as usize);
    out.extend(b"RIFF");
    out.extend((36 + len).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes()); // PCM
    out.extend(1u16.to_le_bytes()); // mono
    out.extend(16_000u32.to_le_bytes());
    out.extend(32_000u32.to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(len.to_le_bytes());
    out.extend(
        sound
            .iter()
            .flat_map(|&s| ((f32::from(s) * gain) as i16).to_le_bytes()),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(name: &str, start: i64, end: i64, skip_ms: i64) -> Part {
        Part {
            start,
            end,
            file: name.into(),
            skip: skip_ms * RATE_MS,
        }
    }

    #[test]
    fn the_raw_microphone_fills_the_holes_of_the_clean_one() {
        let raw = [part("me", 0, 100_000, 0)];
        assert_eq!(fill(vec![], &raw), raw);
        // late start, a hole while the canceller restarted, and the usual lag at the end
        let voice = vec![part("v1", 1500, 40_000, 0), part("v2", 50_000, 99_900, 0)];
        assert_eq!(
            fill(voice.clone(), &raw),
            [
                part("me", 0, 1500, 0),
                voice[0].clone(),
                part("me", 40_000, 50_000, 40_000),
                voice[1].clone()
            ]
        );
    }

    #[test]
    fn a_microphone_without_a_signal_is_not_a_person_who_listens() {
        // 40 s of one kind of moment, and what is said at their end
        let run = |s: &mut Signal, from: i64, sounds: bool, mic: Mic| {
            (from..from + 40_000)
                .step_by(100)
                .map(|at| s.dead(sounds, at, || mic))
                .last()
                .unwrap()
        };
        let mut s = Signal::new(0);
        assert!(
            !run(&mut s, 0, true, Mic::On),
            "a quiet room has a low noise"
        );
        assert!(!run(&mut s, 40_000, false, Mic::On), "a headset's silence");
        assert!(run(&mut s, 80_000, false, Mic::Muted), "muted");
        assert!(!run(&mut s, 120_000, true, Mic::On), "and on again");
        assert!(
            run(&mut Signal::new(0), 0, false, Mic::On),
            "never a signal"
        );
        // unplugged, with none left: said within seconds
        let mut s = Signal::new(0);
        s.dead(true, 1_000, || Mic::On);
        assert!(!s.dead(false, 3_900, || Mic::None));
        assert!(s.dead(false, 4_000, || Mic::None));
        let gone = "Translate ID error: '-1' is not a valid ID (returned by default-nodes-api)";
        let said = [gone, "Volume: 0.40 [MUTED]", "Volume: 0.40", ""].map(said);
        assert_eq!(said, [Mic::None, Mic::Muted, Mic::On, Mic::On]);
    }

    #[test]
    fn sound_is_read_by_the_time_in_the_file_name() {
        let dir = std::env::temp_dir().join(format!("femme-rec-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bytes: Vec<u8> = (0..16_000i16).flat_map(i16::to_le_bytes).collect();
        std::fs::write(dir.join("sys-5000.pcm"), bytes).unwrap();
        std::fs::write(dir.join("names.jsonl"), "").unwrap();
        let parts = parts(&dir, false);
        assert_eq!((parts.len(), parts[0].start, parts[0].end), (1, 5000, 6000));
        let s = sound(&parts[0], 5010, 5020).unwrap();
        assert_eq!((s.len(), s[0]), (160, 160));
        assert_eq!(wav(&s).len(), 44 + 320);
        std::fs::remove_dir_all(dir).ok();
    }
}
