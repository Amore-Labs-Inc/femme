//! Dictation: speak into the message box. The "Dictation" switch of the menu loads a speech model
//! on this computer ([`SERVER`], Duyu-small: Turkish, English or both in one sentence, on the CPU)
//! and unloads it again; while it is loaded, holding Ctrl+Alt in a composer records the microphone
//! (`pw-record`) and letting go writes what was said at the caret. What is said never leaves the
//! computer.
//!
//! The model is not part of FEMME: the first switch-on downloads it with [`INSTALL`] to
//! `$XDG_DATA_HOME/femme/duyu-small` (`FEMME_DICTATION_DIR`). `FEMME_DICTATION_QUANT` picks its
//! precision (`int8`, `q4`, `fp32`) and `FEMME_DICTATION_LANG` the language (`mix`, `tr`, `en`,
//! `auto`).

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use gpui::{AppContext as _, Context, Task};

/// Installs the model when it is missing, then becomes [`SERVER`] in the same process.
const INSTALL: &str = include_str!("dictation/install.py");
/// The transcription server, run with the model's own Python.
const SERVER: &str = include_str!("dictation/server.py");
/// Where the server listens, on this computer only.
const PORT: u16 = 8177;
/// How long the model may go without a new line in its log before the switch says it is in
/// trouble. Loading takes about a second; it is a download that may be slow, and that one prints
/// as it goes.
const QUIET_FOR: Duration = Duration::from_secs(120);

/// A child process, killed when dropped.
struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

/// What the switch and the composer see.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// The switch is off.
    Off,
    /// The model is loading.
    Loading,
    /// Ctrl+Alt records.
    Ready,
    /// The microphone is being recorded.
    Recording,
}

/// The dictation switch and what it runs.
pub struct Dictation {
    on: bool,
    server: Option<Proc>,
    ready: bool,
    trouble: Option<String>,
    /// The recorder and the file it writes.
    rec: Option<(Proc, PathBuf)>,
    loading: Option<Task<()>>,
}

impl Dictation {
    /// The switch, on when it was on at the last quit: then the model loads at once.
    pub fn new(cx: &mut Context<Self>) -> Self {
        // the model must not keep its memory after FEMME is closed
        cx.on_app_quit(|t: &mut Dictation, _| {
            t.release();
            async {}
        })
        .detach();
        let mut this = Dictation {
            on: false,
            server: None,
            ready: false,
            trouble: None,
            rec: None,
            loading: None,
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

    /// What Ctrl+Alt would do now.
    pub fn state(&self) -> State {
        match (self.on, self.ready, self.rec.is_some()) {
            (false, _, _) => State::Off,
            (true, false, _) => State::Loading,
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
        self.rec = None;
        self.server = None;
        self.ready = false;
    }

    /// Asks the server until it answers or its process ends. A log that stands still for
    /// [`QUIET_FOR`] is said, and the asking goes on: a slow line may still get there.
    fn wait_ready(&self, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let step = Duration::from_secs(1);
            let (mut quiet, mut written) = (Duration::ZERO, 0);
            loop {
                cx.background_executor().timer(step).await;
                let up = cx
                    .background_spawn(async { curl(&["-f", "/health"]).is_ok() })
                    .await;
                let now = std::fs::metadata(log_path()).map_or(0, |m| m.len());
                quiet = if now == written { quiet + step } else { step };
                written = now;
                let over = this.update(cx, |t, cx| {
                    // the process first: when it is gone, whatever answered is another program
                    let exited = t
                        .server
                        .as_mut()
                        .is_none_or(|p| !matches!(p.0.try_wait(), Ok(None)));
                    if exited {
                        t.server = None;
                        t.trouble = Some(why_not());
                    } else if up {
                        t.ready = true;
                        t.trouble = None;
                    } else if quiet >= QUIET_FOR && t.trouble.is_none() {
                        t.trouble = Some("The speech model is taking too long to load.".into());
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

    /// Starts recording the microphone.
    pub fn record(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.state() != State::Ready {
            return Err("dictation is not ready".into());
        }
        let wav = std::env::temp_dir().join(format!("femme-dictation-{}.wav", std::process::id()));
        let child = Command::new("pw-record")
            .args(["--rate", "16000", "--channels", "1", "--format", "s16"])
            .arg(&wav)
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
        if let Some((_, wav)) = self.rec.take() {
            std::fs::remove_file(wav).ok();
            cx.notify();
        }
    }

    /// Ends the recording and resolves to what was said.
    pub fn finish(&mut self, cx: &mut Context<Self>) -> Task<Result<String, String>> {
        let rec = self.rec.take();
        cx.notify();
        cx.background_spawn(async move {
            let (mut proc, wav) = rec.ok_or("nothing is being recorded")?;
            // SIGINT, not a kill: pw-record writes the length into the header as it ends
            let pid = proc.0.id().to_string();
            Command::new("kill").args(["-INT", &pid]).status().ok();
            proc.0.wait().ok();
            let file = format!("@{}", wav.display());
            let said = curl(&["--data-binary", &file, "/transcribe"]);
            std::fs::remove_file(&wav).ok();
            text_of(&said?)
        })
    }
}

/// One request to the server; the last argument is the path. Its body when the server answered.
fn curl(args: &[&str]) -> Result<String, String> {
    let (path, rest) = args.split_last().ok_or("no path")?;
    let out = Command::new("curl")
        .args(["-s", "-m", "60"])
        .args(rest)
        .arg(format!("http://127.0.0.1:{PORT}{path}"))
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
/// `setpriv` ends it with FEMME however FEMME ends: one left behind would keep the port.
fn serve() -> Result<Child, String> {
    let log = std::fs::File::create(log_path()).map_err(|e| e.to_string())?;
    let err = log.try_clone().map_err(|e| e.to_string())?;
    Command::new("setpriv")
        .args(["--pdeathsig", "KILL", "python3", "-I", "-c", INSTALL])
        .arg(model_dir().ok_or("no home directory")?)
        .arg(env_or("FEMME_DICTATION_QUANT", "int8"))
        .arg(env_or("FEMME_DICTATION_LANG", "mix"))
        .arg(PORT.to_string())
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

/// Where the model is installed: `$FEMME_DICTATION_DIR`, else `$XDG_DATA_HOME/femme/duyu-small`.
fn model_dir() -> Option<PathBuf> {
    let set = |name| std::env::var_os(name).filter(|v| !v.is_empty());
    if let Some(dir) = set("FEMME_DICTATION_DIR") {
        return Some(dir.into());
    }
    let data = set("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(set("HOME")?).join(".local/share")))?;
    Some(data.join("femme/duyu-small"))
}

/// Why the server's process ended, for the switch's tooltip.
fn why_not() -> String {
    let path = log_path();
    let log = std::fs::read_to_string(&path).unwrap_or_default();
    let why = reason(&log).map_or(String::new(), |r| format!(": {r}"));
    format!(
        "The speech model did not start{why}. The log is {}",
        path.display()
    )
}

/// The line the scripts write for the user as they give up.
fn reason(log: &str) -> Option<&str> {
    log.lines().rev().find_map(|l| l.strip_prefix("femme: "))
}

fn log_path() -> PathBuf {
    std::env::temp_dir().join("femme-dictation.log")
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
    fn the_scripts_last_word_is_the_reason() {
        let log = "installing\nfemme: an old one\nspm.model: done\nfemme: no network\n";
        assert_eq!(reason(log), Some("no network"));
        assert_eq!(reason("Traceback\nImportError: femme: no\n"), None);
    }
}
