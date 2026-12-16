//! Local models: the "Local models" switch of the menu loads Inkling 2 Mini (uncensored) on this
//! computer with llama.cpp and unloads it again. While it is loaded, pi's `inkling` provider
//! (`/model inkling`, `inkling/inkling-2-mini-sq-10`) has a server at `127.0.0.1:8178`, and
//! turning the switch on makes sure `~/.pi/agent/models.json` points there. Nothing leaves the
//! computer.
//!
//! The model is not part of FEMME. When Strata has installed it (`~/.local/share/strata`, its
//! config `install/strata-inkling-2-mini-sq-10.json` or `FEMME_STRATA_CONFIG`), Strata's server
//! runs it. Otherwise it is expected for llama.cpp in `~/inkling` (`FEMME_LOCAL_MODELS_DIR`), the
//! engine at `llama-server` there (or the one on `PATH`, or `FEMME_LLAMA_SERVER`) and the weights
//! at `inkling-2-mini-sq-10.gguf` (`FEMME_INKLING_GGUF`). `FEMME_INKLING_CTX` sets the context
//! (16384 by default) and `FEMME_INKLING_ARGS` is added whole, split on spaces, for the offload
//! flags this computer's graphics card needs (see docs/00_STATE.md, awaiting-human).

use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Context, Task};

/// The model's id in pi and the `--alias` llama-server answers to.
const MODEL_ID: &str = "inkling-2-mini-sq-10";
/// The provider name in pi's `models.json` (`inkling/<id>` in `/model`).
const PROVIDER: &str = "inkling";
/// Where the server listens, on this computer only.
const PORT: u16 = 8178;
/// How long the model may take to load before the switch says it is in trouble. It is a 26.4B
/// mixture of experts, not a speech model: a cold read off the disk takes a while. Past it the
/// server is left running (the load may still finish) and the switch shows the red dot.
const LOAD_FOR: Duration = Duration::from_secs(300);
/// How long the port check may take: a listener answers or refuses at once.
const PROBE_FOR: Duration = Duration::from_millis(300);
/// The prefix of a `curl` that could not be run at all, as against no answer.
const CURL: &str = "curl: ";

/// A child process, killed when dropped.
struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

/// The local models switch and what it runs.
pub struct LocalModels {
    on: bool,
    server: Option<Proc>,
    trouble: Option<String>,
    loading: Option<Task<()>>,
}

impl LocalModels {
    /// The switch, on when it was on at the last quit: then the model loads at once.
    pub fn new(cx: &mut Context<Self>) -> Self {
        // the model must not keep the graphics memory after FEMME is closed
        cx.on_app_quit(|t: &mut LocalModels, _| {
            t.release();
            async {}
        })
        .detach();
        let mut this = LocalModels {
            on: false,
            server: None,
            trouble: None,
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

    /// Why local models cannot work, while they cannot.
    pub fn trouble(&self) -> Option<&str> {
        self.trouble.as_deref()
    }

    /// Loads the model, or unloads it. The choice is kept for the next start.
    pub fn set_on(&mut self, on: bool, cx: &mut Context<Self>) {
        self.on = on;
        save(on);
        self.release();
        self.trouble = None;
        if on {
            self.loading = Some(self.start(cx));
        }
        cx.notify();
    }

    fn release(&mut self) {
        self.loading = None;
        if self.server.take().is_some() {
            std::fs::remove_file(pid_path()).ok();
        }
    }

    /// Patches pi's file, takes the port, starts the server and asks it until it answers, the
    /// process ends or [`LOAD_FOR`] is over. The file and the port are checked off the UI thread.
    fn start(&self, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let (patch, busy) = cx
                .background_spawn(async {
                    kill_orphan();
                    let patch = pi_dir().and_then(|d| patch_provider(&d.join("models.json")).err());
                    (patch, port_busy())
                })
                .await;
            let mut notes: Vec<String> = patch.into_iter().collect();
            if busy {
                notes.push(format!("Something is already serving 127.0.0.1:{PORT}."));
                this.update(cx, |t, cx| {
                    t.trouble = Some(notes.join(" · "));
                    cx.notify();
                })
                .ok();
                return;
            }
            // starting a process and keeping the child is the one part that runs on this thread
            let started = this.update(cx, |t, cx| match serve() {
                Ok(child) => {
                    t.server = Some(Proc(child));
                    t.trouble = (!notes.is_empty()).then(|| notes.join(" · "));
                    true
                }
                Err(why) => {
                    notes.push(why);
                    t.trouble = Some(notes.join(" · "));
                    cx.notify();
                    false
                }
            });
            if !matches!(started, Ok(true)) {
                return;
            }
            let start = Instant::now();
            while start.elapsed() < LOAD_FOR {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let probe = cx.background_spawn(async { curl("/health") }).await;
                let done = this.update(cx, |t, cx| {
                    // the child first: a server answering after ours exited is not the one this
                    // switch started, and it must not read as ready
                    let exited = t
                        .server
                        .as_mut()
                        .is_none_or(|p| !matches!(p.0.try_wait(), Ok(None)));
                    if exited {
                        t.server = None;
                        std::fs::remove_file(pid_path()).ok();
                        let why = format!(
                            "The local model did not start: see {}",
                            log_path().display()
                        );
                        t.trouble = Some(note(t.trouble.take(), &why));
                        cx.notify();
                        return true;
                    }
                    match probe {
                        // a curl that cannot run will not run on the next try either
                        Err(e) if e.starts_with(CURL) => {
                            let why = format!("The health check did not run: {e}");
                            t.trouble = Some(note(t.trouble.take(), &why));
                            cx.notify();
                            true
                        }
                        // loading (503) still counts as no answer: keep asking
                        Err(_) => false,
                        Ok(_) => {
                            cx.notify();
                            true
                        }
                    }
                });
                if done.unwrap_or(true) {
                    return;
                }
            }
            this.update(cx, |t, cx| {
                let why = "The local model is taking too long to load.";
                t.trouble = Some(note(t.trouble.take(), why));
                cx.notify();
            })
            .ok();
        })
    }
}

/// One problem on top of another: both stay, once each.
fn note(have: Option<String>, why: &str) -> String {
    match have {
        Some(h) if h.contains(why) => h,
        Some(h) => format!("{h} · {why}"),
        None => why.to_owned(),
    }
}

/// One request to the server, its body when the server answered. `--noproxy` keeps a proxy in the
/// environment out of the loopback call.
fn curl(path: &str) -> Result<String, String> {
    let out = Command::new("curl")
        .args(["-s", "-f", "-m", "10", "--noproxy", "*"])
        .arg(format!("http://127.0.0.1:{PORT}{path}"))
        .output()
        .map_err(|e| format!("{CURL}{e}"))?;
    if !out.status.success() {
        return Err("the local model did not answer".into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Whether anything at all listens on the port: a llama-server still loading, another program, or
/// a socket that never speaks HTTP all answer here and none of them would answer `/health`.
fn port_busy() -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], PORT));
    TcpStream::connect_timeout(&addr, PROBE_FOR).is_ok()
}

/// Kills a llama-server this switch started in an earlier run that was killed hard: the pid in
/// the pidfile, and only while its command line is still llama-server on our port. Then forgets it.
fn kill_orphan() {
    let pid = match std::fs::read_to_string(pid_path()) {
        Ok(text) => text.trim().to_owned(),
        Err(_) => return,
    };
    std::fs::remove_file(pid_path()).ok();
    let cmdline = match std::fs::read(format!("/proc/{pid}/cmdline")) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).replace('\0', " "),
        Err(_) => return,
    };
    if !cmdline.contains("llama-server") || !cmdline.contains(&PORT.to_string()) {
        return;
    }
    Command::new("kill").args(["-TERM", &pid]).status().ok();
    // give it a moment to let go of the port before the caller looks
    for _ in 0..30 {
        if !port_busy() {
            return;
        }
        std::thread::sleep(PROBE_FOR);
    }
}

/// A value only the owner knows: an empty variable counts as unset.
fn env_set(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// The directory the model is expected in: `$FEMME_LOCAL_MODELS_DIR`, else `~/inkling`.
fn models_dir() -> Option<PathBuf> {
    if let Some(dir) = env_set("FEMME_LOCAL_MODELS_DIR") {
        return Some(PathBuf::from(dir));
    }
    let home = std::env::var("HOME").ok()?;
    Some(Path::new(&home).join("inkling"))
}

/// The weights: `$FEMME_INKLING_GGUF`, else the model's file in [`models_dir`].
fn weights(dir: &Path) -> PathBuf {
    env_set("FEMME_INKLING_GGUF")
        .map_or_else(|| dir.join(format!("{MODEL_ID}.gguf")), PathBuf::from)
}

/// The engine: `$FEMME_LLAMA_SERVER`, the one in [`models_dir`], else `llama-server` on `PATH`.
fn engine(dir: &Path) -> PathBuf {
    if let Some(bin) = env_set("FEMME_LLAMA_SERVER") {
        return PathBuf::from(bin);
    }
    let local = dir.join("llama-server");
    if local.is_file() {
        return local;
    }
    PathBuf::from("llama-server")
}

/// The flags after the model and before the fixed ones: context and the owner's own.
fn flags() -> Vec<String> {
    let ctx = env_set("FEMME_INKLING_CTX").unwrap_or_else(|| "16384".into());
    let mut args = vec!["-c".to_owned(), ctx];
    if let Some(extra) = env_set("FEMME_INKLING_ARGS") {
        args.extend(extra.split_whitespace().map(str::to_owned));
    }
    args
}

/// Strata's own install of the model, when there is one: the command that serves it (its
/// python, `server.py` and the model's config: `$FEMME_STRATA_CONFIG`, else the one Strata's
/// installer wrote).
fn strata() -> Option<Command> {
    let share = PathBuf::from(std::env::var_os("HOME")?).join(".local/share/strata");
    let config = std::env::var_os("FEMME_STRATA_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| share.join(format!("install/strata-{MODEL_ID}.json")));
    let term = share.join("terminal/current");
    let python = term.join("python/bin/python3.12");
    let server = term.join("serve/server.py");
    if !(config.is_file() && python.is_file() && server.is_file()) {
        return None;
    }
    // killing server.py takes its engine with it (checked on the laptop: no orphan, the
    // graphics memory freed), so Proc's plain kill is enough
    let mut cmd = Command::new(python);
    cmd.current_dir(term)
        .arg(server)
        .args(["--engine", "strata", "--config"])
        .arg(config)
        .args(["--port", &PORT.to_string(), "--no-api-key"]);
    Some(cmd)
}

/// llama.cpp's server for the `.gguf` in [`models_dir`].
fn llama() -> Result<Command, String> {
    let dir = models_dir().ok_or("no home directory")?;
    let gguf = weights(&dir);
    if !gguf.is_file() {
        return Err(format!(
            "The local model is not installed: neither Strata's (~/.local/share/strata/install/strata-{MODEL_ID}.json) nor {} (set \
             FEMME_STRATA_CONFIG, FEMME_INKLING_GGUF or FEMME_LOCAL_MODELS_DIR)",
            gguf.display()
        ));
    }
    let mut cmd = Command::new(engine(&dir));
    cmd.arg("-m")
        .arg(&gguf)
        // the owner's own flags first: the host, port and alias below must not be moved
        .args(flags())
        .args(["--host", "127.0.0.1", "--port", &PORT.to_string()])
        .args(["--alias", MODEL_ID, "--jinja"]);
    Ok(cmd)
}

/// Starts the server, its output in [`log_path`], its pid in [`pid_path`]: Strata's when Strata
/// has installed the model (its own `.strata` weights), else llama.cpp's.
fn serve() -> Result<Child, String> {
    let mut cmd = match strata() {
        Some(cmd) => cmd,
        None => llama()?,
    };
    let log_at = log_path();
    if let Some(parent) = log_at.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let log = std::fs::File::create(&log_at).map_err(|e| format!("{}: {e}", log_at.display()))?;
    let err = log.try_clone().map_err(|e| e.to_string())?;
    let child = cmd
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(err)
        .spawn()
        .map_err(|e| {
            let program = cmd.get_program().to_string_lossy().into_owned();
            format!("The local model did not start ({program}): {e}")
        })?;
    if let Some(parent) = pid_path().parent() {
        std::fs::create_dir_all(parent).ok();
    }
    std::fs::write(pid_path(), child.id().to_string()).ok();
    Ok(child)
}

/// `$XDG_STATE_HOME/femme` (an absolute path only, as the spec says), else `~/.local/state/femme`.
fn state_dir() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state")))?;
    Some(state.join("femme"))
}

/// Where the engine's own output goes: `$XDG_STATE_HOME/femme/local-models.log`.
fn log_path() -> PathBuf {
    state_dir()
        .map(|d| d.join("local-models.log"))
        .unwrap_or_else(|| std::env::temp_dir().join("femme-local-models.log"))
}

/// The pid of the server this switch started, for the next run to find if this one is killed hard.
fn pid_path() -> PathBuf {
    state_dir()
        .map(|d| d.join("local-models.pid"))
        .unwrap_or_else(|| std::env::temp_dir().join("femme-local-models.pid"))
}

/// Where pi keeps `models.json`: `$FEMME_PI_DIR`, else `~/.pi/agent`.
fn pi_dir() -> Option<PathBuf> {
    if let Some(dir) = env_set("FEMME_PI_DIR") {
        return Some(PathBuf::from(dir));
    }
    let home = std::env::var("HOME").ok()?;
    Some(Path::new(&home).join(".pi/agent"))
}

/// Points pi's `inkling` provider at this computer's server, adding it when it is missing and
/// leaving everything else in the file alone. Answers whether the file changed.
fn patch_provider(path: &Path) -> Result<bool, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        // no models.json yet: start one with just this provider
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            r#"{"$schema": "https://pi.dev/schemas/models.schema.json"}"#.into()
        }
        Err(e) => return Err(format!("pi's models.json cannot be read: {e}")),
    };
    let mut doc: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("pi's models.json is not JSON: {e}"))?;
    if !patch_value(&mut doc).map_err(|e| format!("pi's models.json is left alone: {e}"))? {
        return Ok(false);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("pi's models.json folder {}: {e}", dir.display()))?;
    }
    let out = serde_json::to_string_pretty(&doc)
        .map_err(|e| format!("pi's models.json cannot be written: {e}"))?;
    // written beside it and renamed, as the daemon does for this file: pi never reads half a file.
    // The pid keeps this apart from the daemon's own scratch file (`models.json.femme`).
    let tmp = path.with_extension(format!("json.femme.{}", std::process::id()));
    if let Err(e) = std::fs::write(&tmp, out + "\n").and_then(|()| std::fs::rename(&tmp, path)) {
        std::fs::remove_file(&tmp).ok();
        return Err(format!("pi's models.json cannot be written: {e}"));
    }
    Ok(true)
}

/// The document half of [`patch_provider`]: true when it added or repaired something. Only the
/// `inkling` provider is touched, and inside it only the fields the model needs: the owner's own
/// fields and other models stay.
fn patch_value(doc: &mut serde_json::Value) -> Result<bool, String> {
    let root = doc
        .as_object_mut()
        .ok_or_else(|| "it is not a JSON object".to_owned())?;
    let providers = root
        .entry("providers")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or_else(|| "its providers is not an object".to_owned())?;
    let url = format!("http://127.0.0.1:{PORT}/v1");
    if !providers.contains_key(PROVIDER) {
        providers.insert(
            PROVIDER.to_owned(),
            serde_json::json!({
                "name": "Inkling (local)",
                "baseUrl": url,
                "api": "openai-completions",
                // llama-server asks for no key; pi wants one to offer the model at all
                "apiKey": "local",
                "models": [{ "id": MODEL_ID, "name": "Inkling 2 Mini (uncensored)" }],
            }),
        );
        return Ok(true);
    }
    let inkling = providers[PROVIDER]
        .as_object_mut()
        .ok_or_else(|| "its inkling provider is not an object".to_owned())?;
    let mut changed = false;
    if !inkling
        .get("name")
        .is_some_and(serde_json::Value::is_string)
    {
        inkling.insert("name".into(), "Inkling (local)".into());
        changed = true;
    }
    if inkling.get("baseUrl").and_then(|v| v.as_str()) != Some(url.as_str()) {
        inkling.insert("baseUrl".into(), url.into());
        changed = true;
    }
    if inkling.get("api").and_then(|v| v.as_str()) != Some("openai-completions") {
        inkling.insert("api".into(), "openai-completions".into());
        changed = true;
    }
    if !inkling
        .get("apiKey")
        .and_then(|v| v.as_str())
        .is_some_and(|k| !k.is_empty())
    {
        inkling.insert("apiKey".into(), "local".into());
        changed = true;
    }
    let models = inkling
        .entry("models")
        .or_insert_with(|| serde_json::json!([]))
        .as_array_mut()
        .ok_or_else(|| "its inkling models is not a list".to_owned())?;
    if !models
        .iter()
        .any(|m| m.get("id").and_then(|v| v.as_str()) == Some(MODEL_ID))
    {
        models.push(serde_json::json!({ "id": MODEL_ID, "name": "Inkling 2 Mini (uncensored)" }));
        changed = true;
    }
    Ok(changed)
}

/// The file whose presence says the switch was on: `$XDG_STATE_HOME/femme/local-models`.
fn pref_path() -> Option<PathBuf> {
    state_dir().map(|d| d.join("local-models"))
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
    fn a_missing_provider_is_added_and_everything_else_stays() {
        let mut doc = serde_json::json!({
            "providers": {"opengateway": {"api": "openai-completions", "models": [{"id": "x"}]}}
        });
        assert!(patch_value(&mut doc).unwrap());
        assert_eq!(doc["providers"]["opengateway"]["models"][0]["id"], "x");
        let inkling = &doc["providers"]["inkling"];
        assert_eq!(inkling["baseUrl"], format!("http://127.0.0.1:{PORT}/v1"));
        assert_eq!(inkling["api"], "openai-completions");
        assert_eq!(inkling["models"][0]["id"], MODEL_ID);
    }

    #[test]
    fn a_provider_that_already_points_here_is_left_alone() {
        let mut doc = serde_json::json!({});
        assert!(patch_value(&mut doc).unwrap());
        assert!(!patch_value(&mut doc).unwrap());
    }

    #[test]
    fn a_stale_port_is_fixed() {
        let mut doc = serde_json::json!({
            "providers": {"inkling": {"baseUrl": "http://127.0.0.1:1/v1",
                "models": [{"id": MODEL_ID}]}}
        });
        assert!(patch_value(&mut doc).unwrap());
        assert_eq!(
            doc["providers"]["inkling"]["baseUrl"],
            format!("http://127.0.0.1:{PORT}/v1")
        );
    }

    #[test]
    fn the_owners_own_fields_and_other_models_survive() {
        let mut doc = serde_json::json!({
            "providers": {"inkling": {
                "name": "mine", "baseUrl": "http://127.0.0.1:1/v1", "api": "openai-completions",
                "apiKey": "!cat /tmp/key", "headers": {"X-Thing": "1"},
                "modelOverrides": {"other": {"note": "kept"}},
                "models": [{"id": "other"}, {"id": MODEL_ID}]
            }}
        });
        assert!(patch_value(&mut doc).unwrap());
        let inkling = &doc["providers"]["inkling"];
        assert_eq!(inkling["name"], "mine");
        assert_eq!(inkling["apiKey"], "!cat /tmp/key");
        assert_eq!(inkling["headers"]["X-Thing"], "1");
        assert_eq!(inkling["modelOverrides"]["other"]["note"], "kept");
        assert_eq!(inkling["models"].as_array().unwrap().len(), 2);
        assert_eq!(inkling["baseUrl"], format!("http://127.0.0.1:{PORT}/v1"));
        assert!(!patch_value(&mut doc).unwrap());
    }

    #[test]
    fn what_is_not_a_models_file_is_refused_not_replaced() {
        for mut doc in [serde_json::json!(null), serde_json::json!([1, 2])] {
            assert!(patch_value(&mut doc).is_err());
        }
        let mut doc = serde_json::json!({"providers": "nope"});
        assert!(patch_value(&mut doc).is_err());
        assert_eq!(doc["providers"], "nope");
        let mut doc = serde_json::json!({"providers": {"inkling": {"models": "nope"}}});
        assert!(patch_value(&mut doc).is_err());
        assert_eq!(doc["providers"]["inkling"]["models"], "nope");
    }

    #[test]
    fn the_patch_is_written_and_read_back() {
        let dir = std::env::temp_dir().join(format!("femme-lm-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("models.json");
        std::fs::write(&path, r#"{"providers": {}}"#).unwrap();
        assert!(patch_provider(&path).unwrap());
        assert!(!patch_provider(&path).unwrap());
        let doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(doc["providers"]["inkling"]["models"][0]["id"], MODEL_ID);
        assert!(!path
            .with_extension(format!("json.femme.{}", std::process::id()))
            .exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn problems_add_up_instead_of_hiding_each_other() {
        assert_eq!(note(None, "a"), "a");
        assert_eq!(note(Some("a".into()), "b"), "a · b");
        assert_eq!(note(Some("a · b".into()), "b"), "a · b");
    }
}
