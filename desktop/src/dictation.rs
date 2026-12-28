//! Dictation: speak into the message box. The "Dictation" switch of the menu loads a speech model
//! on this computer ([`SERVER`], Duyu-small: Turkish, English or both in one sentence, on the CPU)
//! and unloads it again; while it is loaded, holding Ctrl+Alt in a composer records the microphone
//! (`pw-record`) and letting go writes what was said at the caret. What is said never leaves the
//! computer.
//!
//! The model is not part of FEMME: the first switch-on downloads it with [`INSTALL`] to
//! `$XDG_DATA_HOME/femme/duyu-small` (`FEMME_DUYU_DIR`). `FEMME_DICTATION_QUANT` picks its
//! precision (`int8`, `q4`, `fp32`) and `FEMME_DICTATION_LANG` the language (`mix`, `tr`, `en`,
//! `auto`).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::{AppContext as _, Context, Task};

/// Installs the model when it is missing, then becomes [`SERVER`] in the same process.
const INSTALL: &str = include_str!("dictation/install.py");
/// The transcription server, run with the model's own Python: the engine, then the endpoint.
const SERVER: &str = concat!(
    include_str!("dictation/engine.py"),
    "\n\n",
    include_str!("dictation/server.py")
);
/// How long the model may go without a new line in its log before the switch says it is in
/// trouble. Loading takes about a second; it is a download that may be slow, and that one prints
/// as it goes.
const QUIET_FOR: Duration = Duration::from_secs(120);

/// How long one recording may take to be written: at a tenth of its length, an hour of speech.
const TAKE_FOR: Duration = Duration::from_secs(360);

/// A child process, killed when dropped.
struct Proc(Child);

impl Proc {
    /// Ends a recorder: SIGINT first, for pw-record writes the length into the header as it ends;
    /// killed when that does nothing, for the microphone must not stay on.
    fn stop(&mut self) {
        let pid = self.0.id().to_string();
        Command::new("kill").args(["-INT", &pid]).status().ok();
        for _ in 0..100 {
            if !matches!(self.0.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

/// Where our own server answers, on this computer only.
#[derive(Clone, Copy, Debug)]
struct At {
    /// Its process: /health must name it.
    pid: u32,
    /// Any free port, as its log says.
    port: u16,
}

/// What the switch and the composer see.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// The switch is off.
    Off,
    /// The model is loading.
    Loading,
    /// Ctrl+Alt records, or says why it cannot ([`Dictation::trouble`]).
    Ready,
    /// The microphone is being recorded.
    Recording,
}

/// The dictation switch and what it runs.
pub struct Dictation {
    on: bool,
    server: Option<Proc>,
    /// Set once the model is ready.
    at: Option<At>,
    trouble: Option<String>,
    /// What the scripts are doing until the model is ready.
    now: Option<String>,
    /// The recorder and the file it writes.
    rec: Option<(Proc, PathBuf)>,
    loading: Option<Task<()>>,
    /// What records the microphone into a file.
    recorder: fn(&Path) -> Command,
}

/// `pw-record`, which ends with FEMME however FEMME ends: nothing may go on listening to the
/// microphone.
fn microphone(wav: &Path) -> Command {
    let mut c = Command::new("setpriv");
    c.args(["--pdeathsig", "KILL", "pw-record"])
        .args(["--rate", "16000", "--channels", "1", "--format", "s16"])
        .arg(wav);
    c
}

impl Dictation {
    /// The switch, on when it was on at the last quit: then the model loads at once.
    pub fn new(cx: &mut Context<Self>) -> Self {
        // the model must not keep its memory after FEMME is closed
        cx.on_app_quit(|t: &mut Dictation, _| {
            t.release();
            std::fs::remove_file(log_path()).ok();
            async {}
        })
        .detach();
        let mut this = Dictation {
            on: false,
            server: None,
            at: None,
            trouble: None,
            now: None,
            rec: None,
            loading: None,
            recorder: microphone,
        };
        if saved() {
            this.set_on(true, cx);
        }
        this
    }

    /// Whether the switch is on.
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Why dictation cannot work, while it cannot.
    pub fn trouble(&self) -> Option<&str> {
        self.trouble.as_deref()
    }

    /// What is being downloaded or loaded, until the model is ready.
    pub fn now(&self) -> Option<&str> {
        self.now.as_deref()
    }

    /// What Ctrl+Alt says while the model is not ready.
    pub fn not_yet(&self) -> String {
        let now = self.now().unwrap_or("loading the speech model");
        format!("dictation is not ready yet: {now}")
    }

    /// What Ctrl+Alt would do now.
    pub fn state(&self) -> State {
        match (self.on, self.at.is_some(), self.rec.is_some()) {
            (false, _, _) => State::Off,
            (true, false, _) if self.trouble.is_none() => State::Loading,
            (true, false, _) => State::Ready,
            (true, true, true) => State::Recording,
            (true, true, false) => State::Ready,
        }
    }

    /// Loads the model, or unloads it. The choice is kept for the next start.
    pub fn set_on(&mut self, on: bool, cx: &mut Context<Self>) {
        self.on = on;
        save(on);
        self.release();
        self.trouble = None;
        if on {
            match serve() {
                Ok(child) => {
                    self.server = Some(Proc(child));
                    self.loading = Some(self.wait_ready(cx));
                }
                Err(why) => self.trouble = Some(why),
            }
        }
        cx.notify();
    }

    fn release(&mut self) {
        self.loading = None;
        self.drop_recording();
        self.server = None;
        self.at = None;
        self.now = None;
    }

    /// Asks the server until it answers or its process ends. A log that stands still for
    /// [`QUIET_FOR`] is said, and the asking goes on: a slow line may still get there.
    fn wait_ready(&self, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let step = Duration::from_secs(1);
            let (mut quiet, mut written) = (Duration::ZERO, 0);
            loop {
                cx.background_executor().timer(step).await;
                let pid = this.read_with(cx, |t, _| t.server.as_ref().map(|p| p.0.id()));
                let log = std::fs::read_to_string(log_path()).unwrap_or_default();
                let port = last(&log, "port: ").and_then(|p| p.parse().ok());
                let at = match (pid, port) {
                    (Ok(Some(pid)), Some(port)) => Some(At { pid, port }),
                    _ => None,
                };
                let up = cx.background_spawn(async move { ours(at) }).await;
                quiet = if log.len() == written {
                    quiet + step
                } else {
                    step
                };
                written = log.len();
                let over = this.update(cx, |t, cx| {
                    let exited = t.ended();
                    if exited {
                        t.now = None;
                    } else if up {
                        t.at = at;
                        t.now = None;
                        t.trouble = None;
                    } else if quiet >= QUIET_FOR && t.trouble.is_none() {
                        t.trouble = Some(
                            "The speech model has not moved for two minutes. It goes on trying; \
                             switch Dictation off and on to start again."
                                .into(),
                        );
                    } else if t.now.as_deref() != last(&log, "now: ") {
                        t.now = last(&log, "now: ").map(str::to_owned);
                    } else {
                        return false;
                    }
                    cx.notify();
                    exited || up
                });
                if over.unwrap_or(true) {
                    return;
                }
            }
        })
    }

    /// Whether the server's process is gone; then the switch says why.
    fn ended(&mut self) -> bool {
        let code = match self.server.as_mut().map(|p| p.0.try_wait()) {
            Some(Ok(None)) => return false,
            Some(Ok(Some(status))) => status.code(),
            _ => None,
        };
        let log = std::fs::read_to_string(log_path()).unwrap_or_default();
        self.server = None;
        self.at = None;
        self.trouble = Some(why_not(&log, code));
        true
    }

    /// Starts recording the microphone.
    pub fn record(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        // a server that died since is said before anything is spoken
        if self.at.is_some() && self.ended() {
            cx.notify();
        }
        if let (None, Some(why)) = (self.at, &self.trouble) {
            return Err(why.clone());
        }
        if self.state() != State::Ready {
            return Err("dictation is not ready".into());
        }
        // a file for each take: the one before may still be read
        static TAKE: AtomicU64 = AtomicU64::new(1);
        let n = TAKE.fetch_add(1, Ordering::Relaxed);
        let wav = own_file(&format!("-{n}.wav"));
        let child = (self.recorder)(&wav)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("pw-record: {e}"))?;
        self.rec = Some((Proc(child), wav));
        crate::usage::used("dictation", cx);
        cx.notify();
        Ok(())
    }

    /// Drops the recording that runs.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.drop_recording() {
            cx.notify();
        }
    }

    fn drop_recording(&mut self) -> bool {
        let Some((proc, wav)) = self.rec.take() else {
            return false;
        };
        drop(proc);
        std::fs::remove_file(wav).ok();
        true
    }

    /// Ends the recording and resolves to what was said, never to nothing: the user is told.
    pub fn finish(&mut self, cx: &mut Context<Self>) -> Task<Result<String, String>> {
        let rec = self.rec.take();
        let at = self.at;
        cx.notify();
        cx.background_spawn(async move {
            let (mut proc, wav) = rec.ok_or("nothing is being recorded")?;
            proc.stop();
            written(&wav, at, pref_path().as_deref().and_then(Path::parent))
        })
    }
}

/// What was said in `wav`, by the server `at`. The recording is deleted when it was read, and moved
/// to `keep_in` when it was not: it may be minutes of speech.
fn written(wav: &Path, at: Option<At>, keep_in: Option<&Path>) -> Result<String, String> {
    if !wav.exists() {
        return Err("nothing was recorded (pw-record)".into());
    }
    let said = match at.filter(|at| ours(Some(*at))) {
        Some(at) => {
            let file = format!("@{}", wav.display());
            curl(at.port, TAKE_FOR, &["--data-binary", &file, "/transcribe"])
                .and_then(|body| text_of(&body))
        }
        None => Err("the speech model did not answer".into()),
    };
    match said {
        Ok(text) => {
            std::fs::remove_file(wav).ok();
            if text.is_empty() {
                return Err("nothing was heard".into());
            }
            Ok(text)
        }
        Err(why) => {
            let Some(kept) = keep_in.and_then(|dir| keep(wav, dir)) else {
                return Err(why);
            };
            Err(format!(
                "{why}. The recording is kept in {}",
                kept.display()
            ))
        }
    }
}

/// Moves a recording to `dir`, where a log-out does not delete it, readable for the user alone.
fn keep(wav: &Path, dir: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt as _;
    let now = std::time::SystemTime::UNIX_EPOCH.elapsed().ok()?.as_secs();
    let kept = dir.join(format!("{now}-{}", wav.file_name()?.to_str()?));
    std::fs::create_dir_all(dir).ok()?;
    std::fs::set_permissions(wav, std::fs::Permissions::from_mode(0o600)).ok()?;
    // another file system: a rename would not do
    std::fs::copy(wav, &kept).ok()?;
    std::fs::remove_file(wav).ok();
    Some(kept)
}

/// Whether it is our process that answers at `at` (python replaces itself, so the pid stays):
/// another program must not be taken for the model, nor be sent a recording.
fn ours(at: Option<At>) -> bool {
    at.is_some_and(|at| {
        curl(at.port, Duration::from_secs(5), &["-f", "/health"])
            .is_ok_and(|answer| pid_of(&answer) == Some(at.pid))
    })
}

fn pid_of(health: &str) -> Option<u32> {
    let v: serde_json::Value = serde_json::from_str(health).ok()?;
    v["pid"].as_u64()?.try_into().ok()
}

/// One request to the server; the last argument is the path. Its body when the server answered.
/// Without the user's curl settings and proxies: what is said stays on this computer.
fn curl(port: u16, limit: Duration, args: &[&str]) -> Result<String, String> {
    let (path, rest) = args.split_last().ok_or("no path")?;
    let out = Command::new("curl")
        .args(["-q", "--noproxy", "*", "-s", "-m"])
        .arg(limit.as_secs().to_string())
        .args(rest)
        .arg(format!("http://127.0.0.1:{port}{path}"))
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        return Err("the speech model did not answer".into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The text of the server's answer.
fn text_of(body: &str) -> Result<String, String> {
    let v: serde_json::Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    match (v["text"].as_str(), v["error"].as_str()) {
        (Some(t), _) => Ok(t.trim().to_owned()),
        (None, Some(e)) => Err(e.to_owned()),
        (None, None) => Err("the speech model answered nothing".into()),
    }
}

/// Starts the server, installing the model first when it is missing; its output in [`log_path`].
/// `setpriv` ends it with FEMME however FEMME ends: one left behind would keep its memory.
fn serve() -> Result<Child, String> {
    let log = std::fs::File::create(log_path()).map_err(|e| e.to_string())?;
    let err = log.try_clone().map_err(|e| e.to_string())?;
    Command::new("setpriv")
        .args(["--pdeathsig", "KILL", "python3", "-I", "-c", INSTALL])
        .arg(model_dir().ok_or("no home directory")?)
        .arg(env_or("FEMME_DICTATION_QUANT", "int8"))
        .arg(env_or("FEMME_DICTATION_LANG", "mix"))
        .arg(SERVER)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(err)
        .spawn()
        .map_err(|e| format!("The speech model did not start (setpriv): {e}"))
}

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.into())
}

/// Where the model is installed: `$FEMME_DUYU_DIR`, else `$XDG_DATA_HOME/femme/duyu-small`.
fn model_dir() -> Option<PathBuf> {
    let set = |name| std::env::var_os(name).filter(|v| !v.is_empty());
    if let Some(dir) = set("FEMME_DUYU_DIR") {
        return Some(dir.into());
    }
    let data = set("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(set("HOME")?).join(".local/share")))?;
    Some(data.join("femme/duyu-small"))
}

/// Why the server's process ended with `code`, in the words of its log when it said so.
fn why_not(log: &str, code: Option<i32>) -> String {
    let why = match last(log, "femme: ") {
        Some(why) => why,
        // setpriv found nothing to run
        None if code == Some(127) => "Python 3 is not on this computer",
        None => {
            return format!(
                "The speech model stopped. Switch Dictation off and on to try again; the log is {}",
                log_path().display()
            )
        }
    };
    format!("The speech model did not start: {why}. Switch Dictation off and on to try again.")
}

/// The last line the scripts wrote for the user after `mark`.
fn last<'a>(log: &'a str, mark: &str) -> Option<&'a str> {
    log.lines().rev().find_map(|l| l.strip_prefix(mark))
}

fn log_path() -> PathBuf {
    own_file(".log")
}

/// A file of this FEMME alone, in the folder only this user can read.
fn own_file(rest: &str) -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|d| d.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    dir.join(format!("femme-dictation-{}{rest}", std::process::id()))
}

/// The file whose presence says the switch was on: `$XDG_STATE_HOME/femme/dictation`.
fn pref_path() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state")))?;
    Some(state.join("femme/dictation"))
}

fn saved() -> bool {
    pref_path().is_some_and(|p| p.exists())
}

/// Best effort: a disk that refuses leaves the switch off at the next start.
fn save(on: bool) {
    let Some(p) = pref_path() else { return };
    if on {
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).ok();
        }
        std::fs::write(p, "on\n").ok();
    } else {
        std::fs::remove_file(p).ok();
    }
}

/// Dictation without a microphone or a model, for tests here and in the composer.
#[cfg(test)]
mod rehearsal {
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};

    use super::*;

    /// Answers every request on a free port of this computer with what `say` makes of its body.
    pub(super) fn answering(say: impl Fn(String) -> String + Send + 'static) -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut from = BufReader::new(&s);
                let (mut line, mut size) = (String::new(), 0);
                while from.read_line(&mut line).is_ok_and(|n| n > 2) {
                    if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                        size = n.trim().parse().unwrap();
                    }
                    line.clear();
                }
                let mut body = vec![0; size];
                from.read_exact(&mut body).unwrap();
                let body = say(String::from_utf8(body).unwrap());
                let n = body.len();
                write!(s, "HTTP/1.0 200 OK\r\nContent-Length: {n}\r\n\r\n{body}").ok();
            }
        });
        port
    }

    impl Dictation {
        /// Switched on and ready. A take "records" the name of its file, and those are the words
        /// that are heard in it.
        pub(crate) fn rehearsal() -> Self {
            let sleep = Command::new("sleep").arg("60").spawn().unwrap();
            let pid = sleep.id();
            let port = answering(move |body| match body.as_str() {
                "" => format!(r#"{{"ok": true, "pid": {pid}}}"#),
                words => format!(r#"{{"text": "{words}"}}"#),
            });
            Dictation {
                on: true,
                server: Some(Proc(sleep)),
                at: Some(At { pid, port }),
                trouble: None,
                now: None,
                rec: None,
                loading: None,
                recorder: |wav| {
                    let mut c = Command::new("sh");
                    c.args([
                        "-c",
                        r#"basename "$0" .wav | tr -d '\n' > "$0"; exec env --default-signal=INT sleep 60"#,
                    ])
                    .arg(wav);
                    c
                },
            }
        }

        /// The file that is recorded into, once its words are in it.
        pub(crate) fn take(&self) -> Option<PathBuf> {
            let (_, wav) = self.rec.as_ref()?;
            while std::fs::read(wav).map_or(true, |b| b.is_empty()) {
                std::thread::sleep(Duration::from_millis(5));
            }
            Some(wav.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_is_its_text_or_says_why_not() {
        assert_eq!(
            text_of(r#"{"text": " hello there. "}"#).unwrap(),
            "hello there."
        );
        assert_eq!(text_of(r#"{"error": "bad wav"}"#).unwrap_err(), "bad wav");
        assert!(text_of("{}").is_err());
        assert!(text_of("not json").is_err());
    }

    #[test]
    fn the_scripts_last_word_reaches_the_user() {
        let log = "now: downloading, 2 of 56 MB\nnow: downloading, 4 of 56 MB\nUsing CPython\n";
        assert_eq!(last(log, "now: "), Some("downloading, 4 of 56 MB"));
        assert_eq!(last(log, "femme: "), None);
        assert!(why_not(log, Some(1)).contains("the log is"));
        let why = why_not("now: loading\nfemme: the disk is full\n", Some(1));
        assert!(
            why.contains("did not start: the disk is full. Switch"),
            "{why}"
        );
    }

    #[test]
    fn a_failed_start_is_said_and_not_called_loading() {
        let mut d = Dictation {
            on: true,
            server: None,
            at: None,
            trouble: None,
            now: None,
            rec: None,
            loading: None,
            recorder: microphone,
        };
        assert_eq!(d.state(), State::Loading);
        assert!(d.not_yet().ends_with("yet: loading the speech model"));
        d.now = Some("downloading the speech model, 34 of 56 MB".into());
        assert!(d
            .not_yet()
            .ends_with("yet: downloading the speech model, 34 of 56 MB"));
        // the composer then asks `record`, which answers with the trouble
        d.trouble = Some("no internet".into());
        assert_eq!(d.state(), State::Ready);
        d.on = false;
        assert_eq!(d.state(), State::Off);
    }

    #[test]
    fn only_our_own_process_is_the_server() {
        assert_eq!(pid_of(r#"{"ok": true, "pid": 4711}"#), Some(4711));
        // Odesa's server, left behind by an older FEMME
        assert_eq!(pid_of(r#"{"ok": true}"#), None);
        assert_eq!(pid_of("<html>"), None);
        assert!(!ours(None));
    }

    /// Something on a port of this computer that answers every request with `body`.
    fn answering(body: &'static str) -> u16 {
        super::rehearsal::answering(move |_| body.into())
    }

    #[test]
    fn a_stranger_on_the_port_is_not_the_model_and_gets_no_recording() {
        let pid = 4711;
        let at = |body| {
            Some(At {
                pid,
                port: answering(body),
            })
        };
        assert!(ours(at(r#"{"ok": true, "pid": 4711}"#)));
        assert!(!ours(at(r#"{"ok": true, "pid": 4712}"#)), "a second FEMME");
        // it would answer a recording too: that it is not asked is seen by the kept file
        let odesa = at(r#"{"ok": true, "text": "nonsense"}"#);
        assert!(!ours(odesa));
        let wav = std::env::temp_dir().join(format!("femme-stranger-{}.wav", std::process::id()));
        std::fs::write(&wav, "sound").unwrap();
        let why = written(&wav, odesa, Some(&std::env::temp_dir())).unwrap_err();
        let kept = why.split("kept in ").nth(1).expect("its name is said");
        std::fs::remove_file(kept).unwrap();
    }

    #[test]
    fn a_recorder_that_does_not_listen_is_ended_all_the_same() {
        let mut c = Command::new("env");
        let mut p = Proc(
            c.args(["--ignore-signal=INT", "sleep", "60"])
                .spawn()
                .unwrap(),
        );
        let t = std::time::Instant::now();
        p.stop();
        assert!(t.elapsed() < Duration::from_secs(20));
        assert!(matches!(p.0.try_wait(), Ok(Some(_))));
    }

    #[test]
    fn no_python_is_said() {
        let why = why_not(
            "setpriv: failed to execute python3: No such file\n",
            Some(127),
        );
        assert!(why.contains("Python 3 is not on this computer"), "{why}");
    }

    #[test]
    fn a_recording_nobody_could_read_is_kept() {
        let wav = std::env::temp_dir().join(format!("femme-test-{}.wav", std::process::id()));
        std::fs::write(&wav, "sound").unwrap();
        let why = written(&wav, None, Some(&std::env::temp_dir())).unwrap_err();
        let kept = why.split("kept in ").nth(1).expect("its name is said");
        assert_eq!(std::fs::read_to_string(kept).unwrap(), "sound");
        assert!(!wav.exists());
        std::fs::remove_file(kept).unwrap();
    }
}
