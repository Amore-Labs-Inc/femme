//! Dictation: speak into the message box. The "Dictation" switch of the menu loads a speech model
//! on this computer ([`SERVER`], Odesa-1 Mini, English only) and unloads it again; while it is
//! loaded, F8 in a composer records the microphone (`pw-record`) and F8 again writes what was
//! said at the caret. Nothing leaves the computer.
//!
//! The model is not part of FEMME: it is expected in `~/odesa` (`FEMME_DICTATION_DIR`), a Python
//! venv at `.venv` and the weights at `model`. `FEMME_DICTATION_BITS=8` loads it in 8 bits:
//! 2.3 GB of graphics memory instead of 3.9, and four times slower (measured on an RTX 4050).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use gpui::{AppContext as _, Context, Task};

/// The transcription server, run with the model's own Python.
const SERVER: &str = include_str!("dictation/server.py");
/// Where the server listens, on this computer only.
const PORT: u16 = 8177;
/// How long the model may take to load before the switch says it is in trouble.
const LOAD_FOR: Duration = Duration::from_secs(180);
/// The key that starts and ends a recording, said in notices.
pub const KEY: &str = "F8";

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
    /// F8 records.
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
        // the model must not keep the graphics memory after FEMME is closed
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

    /// What F8 would do now.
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

    /// Asks the server until it answers, the process ends, or [`LOAD_FOR`] is over.
    fn wait_ready(&self, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let step = Duration::from_secs(1);
            for _ in 0..LOAD_FOR.as_secs() {
                cx.background_executor().timer(step).await;
                let up = cx
                    .background_spawn(async { curl(&["/health"]).is_ok() })
                    .await;
                let gone = this.update(cx, |t, cx| {
                    let exited = t
                        .server
                        .as_mut()
                        .is_none_or(|p| !matches!(p.0.try_wait(), Ok(None)));
                    if up {
                        t.ready = true;
                    } else if exited {
                        t.server = None;
                        t.trouble = Some(format!(
                            "The speech model did not start: see {}",
                            log_path().display()
                        ));
                    }
                    if up || exited {
                        cx.notify();
                    }
                    up || exited
                });
                if gone.unwrap_or(true) {
                    return;
                }
            }
            this.update(cx, |t, cx| {
                t.trouble = Some("The speech model is taking too long to load.".into());
                cx.notify();
            })
            .ok();
        })
    }

    /// Starts recording the microphone.
    pub fn record(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.state() != State::Ready {
            return Err("dictation is not ready".into());
        }
        let wav = std::env::temp_dir().join(format!("femme-dictation-{}.wav", std::process::id()));
        let child = Command::new("pw-record")
            .args(["--rate", "16000", "--channels", "1"])
            .arg(&wav)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("pw-record: {e}"))?;
        self.rec = Some((Proc(child), wav));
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
        .args(["-s", "-f", "-m", "60"])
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

/// Starts the server, its output in [`log_path`].
fn serve() -> Result<Child, String> {
    let home = std::env::var("HOME").map_err(|_| "no home directory")?;
    let dir = std::env::var("FEMME_DICTATION_DIR")
        .map_or_else(|_| Path::new(&home).join("odesa"), PathBuf::from);
    let (python, model) = (dir.join(".venv/bin/python"), dir.join("model"));
    if !python.is_file() || !model.is_dir() {
        return Err(format!(
            "The speech model is not installed in {}",
            dir.display()
        ));
    }
    let bits = std::env::var("FEMME_DICTATION_BITS").unwrap_or_else(|_| "16".into());
    let log = std::fs::File::create(log_path()).map_err(|e| e.to_string())?;
    let err = log.try_clone().map_err(|e| e.to_string())?;
    Command::new(python)
        .args(["-c", SERVER])
        .arg(model)
        .arg(PORT.to_string())
        .arg(bits)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(err)
        .spawn()
        .map_err(|e| format!("The speech model did not start: {e}"))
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
}
