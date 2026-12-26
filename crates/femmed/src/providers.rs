//! The model providers FEMME's chats run on, for the accounts card: who is signed in to each, and
//! how to sign in. Asked with `Req::BoardApi` (no new request, so an older daemon only answers 404):
//!
//! | call | what |
//! |---|---|
//! | `GET /api/providers` | every provider: `{id, name, used_for, how, signed_in, who}`, the sign-in in progress, and for Codex its `usage` |
//! | `POST /api/providers/<id>/key` `{"key": ".."}` | stores an API key where that tool reads it |
//! | `POST /api/providers/<id>/login` | starts a browser sign-in on the box: answers the link (and Codex's code). Codex's is the accounts' own ([`CodexAccounts::login_start`]) |
//! | `POST /api/providers/<id>/code` `{"code": ".."}` | the code Google shows after an Antigravity sign-in |
//!
//! Keys stay on this machine: in the tool's own file (`~/.config/opengateway/key`, opencode's
//! `auth.json`, `~/.config/typesafe/key`), mode 600, never in an answer or a log.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};

use crate::codex_accounts::CodexAccounts;

const PREFIX: &str = "/api/providers";
/// How long a status command or the wait for a sign-in link may take.
const WAIT: Duration = Duration::from_secs(20);

/// Whether a `BoardApi` call is for the providers.
pub(crate) fn is_ours(path: &str) -> bool {
    path == PREFIX || path.starts_with("/api/providers/")
}

/// How a provider is signed in to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    /// A sign-in in the browser, started on the box.
    Browser,
    /// An API key, pasted.
    Key,
}

/// Where an API key is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Store {
    /// A file of its own under home, holding only the key.
    File(&'static str),
    /// An entry of opencode's `auth.json`.
    Opencode(&'static str),
}

struct Provider {
    id: &'static str,
    name: &'static str,
    used_for: &'static str,
    how: How,
    store: Option<Store>,
}

const PROVIDERS: &[Provider] = &[
    Provider {
        id: "codex",
        name: "OpenAI (ChatGPT)",
        used_for: "codex chats",
        how: How::Browser,
        store: None,
    },
    Provider {
        id: "antigravity",
        name: "Google Antigravity",
        used_for: "antigravity chats",
        how: How::Browser,
        store: None,
    },
    Provider {
        id: "opengateway",
        name: "OpenGateway",
        used_for: "deepseek and the OpenGateway models",
        how: How::Key,
        store: Some(Store::File(".config/opengateway/key")),
    },
    Provider {
        id: "subq",
        name: "Subquadratic",
        used_for: "subq savant chats (opencode)",
        how: How::Key,
        store: Some(Store::Opencode("subq")),
    },
    Provider {
        id: "deepseek",
        name: "DeepSeek",
        used_for: "opencode's deepseek models",
        how: How::Key,
        store: Some(Store::Opencode("deepseek")),
    },
    Provider {
        id: "openrouter",
        name: "OpenRouter",
        used_for: "opencode's openrouter models",
        how: How::Key,
        store: Some(Store::Opencode("openrouter")),
    },
    Provider {
        id: "typesafe",
        name: "TypeSafe",
        used_for: "the model router's suggestions (Jev)",
        how: How::Key,
        store: Some(Store::File(".config/typesafe/key")),
    },
];

/// A browser sign-in started from the card: its link and where it got to (Codex's is the accounts').
#[derive(Default)]
struct Flow {
    url: String,
    /// `waiting`, `done` or `failed`.
    state: &'static str,
    message: String,
    stdin: Option<ChildStdin>,
}

type Flows = Arc<tokio::sync::Mutex<HashMap<&'static str, Flow>>>;

fn flows() -> Flows {
    static FLOWS: Mutex<Option<Flows>> = Mutex::new(None);
    FLOWS
        .lock()
        .unwrap()
        .get_or_insert_with(Default::default)
        .clone()
}

pub(crate) async fn call(
    home: &Path,
    codex: &Arc<CodexAccounts>,
    method: &str,
    path: &str,
    body: &str,
) -> (u16, String) {
    let rest = path.strip_prefix(PREFIX).unwrap_or("");
    let get = method.eq_ignore_ascii_case("GET");
    match (get, rest.trim_matches('/').split_once('/')) {
        (true, None) if rest.trim_matches('/').is_empty() => {
            (200, list(home, codex).await.to_string())
        }
        (false, Some((id, action))) => {
            let Some(p) = PROVIDERS.iter().find(|p| p.id == id) else {
                return (404, format!("no provider {id}"));
            };
            let arg = |k: &str| {
                serde_json::from_str::<Value>(body)
                    .ok()
                    .and_then(|v| v[k].as_str().map(|s| s.trim().to_owned()))
                    .filter(|s| !s.is_empty())
            };
            let r = match action {
                "key" => match (p.store, arg("key")) {
                    (Some(s), Some(k)) => put_key(home, s, &k),
                    (None, _) => Err(format!("{} signs in in the browser", p.name)),
                    (_, None) => Err("no key given".into()),
                },
                // A login written straight to ~/.codex is lost at the accounts' next switch or token
                // refresh, so this one ends as an account.
                "login" if p.id == "codex" => match codex.login_start().await {
                    Ok(()) => {
                        let flow = codex.view()["login"].take();
                        Ok(json!({"url": flow["url"], "code": flow["code"]}))
                    }
                    Err(e) => Err(e.message().to_owned()),
                },
                "login" if p.how == How::Browser => login(p.id).await,
                "code" => match arg("code") {
                    Some(c) => code(p.id, &c).await,
                    None => Err("no code given".into()),
                },
                _ => return (404, format!("no {action} for {id}")),
            };
            match r {
                Ok(v) => {
                    tracing::info!("providers: {id} {action}");
                    (200, v.to_string())
                }
                Err(e) => {
                    tracing::warn!("providers: {id} {action} failed: {e}");
                    (400, e)
                }
            }
        }
        _ => (404, "no such providers route".into()),
    }
}

/// Every provider and whether it is signed in, with the sign-ins in progress.
async fn list(home: &Path, codex: &CodexAccounts) -> Value {
    let checks = PROVIDERS.iter().map(|p| who(home, p));
    let (found, codex_usage) = tokio::join!(futures::future::join_all(checks), codex_usage(codex));
    let flows = flows();
    let flows = flows.lock().await;
    let rows: Vec<Value> = PROVIDERS
        .iter()
        .zip(found)
        .map(|(p, (signed_in, who))| {
            let flow = match p.id {
                "codex" => codex.view()["login"].take(),
                id => flows.get(id).map_or(
                    Value::Null,
                    |f| json!({"url": f.url, "code": null, "state": f.state, "message": f.message}),
                ),
            };
            let usage = (p.id == "codex" && signed_in)
                .then(|| codex_usage.clone())
                .flatten();
            json!({
                "id": p.id,
                "name": p.name,
                "used_for": p.used_for,
                "how": match p.how { How::Browser => "browser", How::Key => "key" },
                "signed_in": signed_in,
                "who": who,
                "login": flow,
                "usage": usage,
            })
        })
        .collect();
    json!({ "providers": rows })
}

/// Whether `p` is signed in on this machine, and as whom when that is known.
async fn who(home: &Path, p: &Provider) -> (bool, Option<String>) {
    match p.id {
        "codex" => {
            let out = run(&["codex", "login", "status"]).await;
            let on = out.as_deref().is_some_and(|o| o.contains("Logged in"));
            (on, on.then(|| codex_email(home)).flatten())
        }
        "antigravity" => {
            let out = run(&["agy", "login", "--status"]).await.unwrap_or_default();
            let who = out
                .lines()
                .find_map(|l| l.trim().strip_prefix("Signed in as "))
                .map(|w| w.split(' ').next().unwrap_or(w).to_owned());
            (who.is_some(), who)
        }
        _ => (p.store.is_some_and(|s| has_key(home, s)), None),
    }
}

/// A command's stdout and stderr, when it ran within [`WAIT`].
async fn run(argv: &[&str]) -> Option<String> {
    let out = tokio::time::timeout(
        WAIT,
        Command::new(argv[0])
            .args(&argv[1..])
            .stdin(Stdio::null())
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    Some(format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    ))
}

/// The email of Codex's ChatGPT sign-in, read from the id token's claims in `~/.codex/auth.json`.
fn codex_email(home: &Path) -> Option<String> {
    use base64::Engine as _;
    let auth: Value =
        serde_json::from_str(&std::fs::read_to_string(home.join(".codex/auth.json")).ok()?).ok()?;
    let token = auth["tokens"]["id_token"].as_str()?;
    let claims = token.split('.').nth(1)?;
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(claims.trim_end_matches('='))
        .ok()?;
    let v: Value = serde_json::from_slice(&raw).ok()?;
    v["email"].as_str().map(str::to_owned)
}

/// How long Codex's usage is kept before it is asked again: the card polls every 3 s while a
/// sign-in waits, and each read starts a Codex process.
const USAGE_FRESH: Duration = Duration::from_secs(60);
/// How long the whole usage read may take.
const USAGE_WAIT: Duration = Duration::from_secs(15);

/// Codex's usage windows, `{plan, windows: [{label, used_percent, window_minutes, resets_at}]}`
/// (`resets_at` in unix seconds), asked of `codex app-server` at most once a minute. `None` when
/// it is signed out, is not installed or did not answer: the list goes on without it.
async fn codex_usage(codex: &CodexAccounts) -> Option<Value> {
    type Cached = Option<(std::time::Instant, Option<Value>)>;
    static CACHE: tokio::sync::Mutex<Cached> = tokio::sync::Mutex::const_new(None);
    // Held across the read, so a burst of list calls starts one process.
    let mut cache = CACHE.lock().await;
    if let Some((at, v)) = cache.as_ref() {
        if at.elapsed() < USAGE_FRESH {
            return v.clone();
        }
    }
    let got = match tokio::time::timeout(USAGE_WAIT, read_rate_limits(codex)).await {
        Ok(Ok(v)) => usage_of(&v),
        Ok(Err(e)) => {
            tracing::debug!("providers: codex usage: {e}");
            None
        }
        Err(_) => {
            tracing::debug!("providers: codex usage timed out");
            None
        }
    };
    *cache = Some((std::time::Instant::now(), got.clone()));
    got
}

/// Starts `codex app-server`, asks `account/rateLimits/read` and answers its result. The process
/// is killed when this returns (or is dropped by the timeout). Only reads: nothing here signs in
/// or out.
async fn read_rate_limits(codex: &CodexAccounts) -> Result<Value, String> {
    // the box's login stays as it is until this one is there
    let starting = codex.starting().await;
    let mut child = Command::new("codex")
        .arg("app-server")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("could not start codex: {e}"))?;
    drop(starting);
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let mut lines = BufReader::new(child.stdout.take().ok_or("no stdout")?).lines();
    let send = |v: Value| format!("{v}\n");
    let init = json!({"id": 1, "method": "initialize", "params": {
        "clientInfo": {"name": "femme", "title": "FEMME", "version": env!("CARGO_PKG_VERSION")}}});
    stdin
        .write_all(send(init).as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut asked = false;
    while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
        let Ok(m) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if m.get("method").is_some() {
            continue;
        }
        match m["id"].as_i64() {
            Some(1) if !asked => {
                asked = true;
                let read = json!({"id": 2, "method": "account/rateLimits/read"});
                let out = send(json!({"method": "initialized"})) + &send(read);
                stdin
                    .write_all(out.as_bytes())
                    .await
                    .map_err(|e| e.to_string())?;
            }
            Some(2) => {
                let _ = child.start_kill();
                return match m.get("result") {
                    Some(r) => Ok(r.clone()),
                    None => Err(m["error"]["message"]
                        .as_str()
                        .unwrap_or("no result")
                        .to_owned()),
                };
            }
            _ => {}
        }
    }
    Err("codex app-server ended without an answer".into())
}

/// The card's usage from an `account/rateLimits/read` result: the `codex` bucket (else the
/// single-bucket view), its windows that carry a percent, shortest first.
fn usage_of(r: &Value) -> Option<Value> {
    let snap = r["rateLimitsByLimitId"]
        .get("codex")
        .filter(|v| v.is_object())
        .or_else(|| r.get("rateLimits").filter(|v| v.is_object()))?;
    let windows: Vec<Value> = ["primary", "secondary"]
        .iter()
        .filter_map(|k| {
            let w = snap.get(*k)?;
            let used = w["usedPercent"].as_f64()?;
            let mins = w["windowDurationMins"].as_i64();
            Some(json!({
                "label": mins.map(window_label),
                "used_percent": used,
                "window_minutes": mins,
                "resets_at": w["resetsAt"].as_i64(),
            }))
        })
        .collect();
    if windows.is_empty() {
        return None;
    }
    Some(json!({ "plan": snap["planType"].as_str(), "windows": windows }))
}

/// A window's length as the card labels it: `5h`, `7d`, `90m`.
fn window_label(mins: i64) -> String {
    match mins {
        m if m >= 1440 && m % 1440 == 0 => format!("{}d", m / 1440),
        m if m >= 60 && m % 60 == 0 => format!("{}h", m / 60),
        m => format!("{m}m"),
    }
}

fn opencode_auth(home: &Path) -> PathBuf {
    home.join(".local/share/opencode/auth.json")
}

fn has_key(home: &Path, s: Store) -> bool {
    match s {
        Store::File(f) => std::fs::read_to_string(home.join(f)).is_ok_and(|k| !k.trim().is_empty()),
        Store::Opencode(name) => std::fs::read_to_string(opencode_auth(home))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .is_some_and(|v| v[name]["key"].as_str().is_some_and(|k| !k.is_empty())),
    }
}

/// Writes `text` to `path` with mode 600, through a file beside it renamed over it.
fn write_private(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let dir = path.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("femme-tmp");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

fn put_key(home: &Path, s: Store, key: &str) -> Result<Value, String> {
    if key.contains(char::is_whitespace) {
        return Err("a key has no spaces in it".into());
    }
    match s {
        Store::File(f) => write_private(&home.join(f), &format!("{key}\n"))?,
        Store::Opencode(name) => {
            let path = opencode_auth(home);
            let mut v: Value = match std::fs::read_to_string(&path) {
                Ok(t) => serde_json::from_str(&t)
                    .map_err(|_| "opencode's auth.json is not JSON; left alone".to_owned())?,
                Err(_) => json!({}),
            };
            v[name] = json!({"type": "api", "key": key});
            write_private(&path, &serde_json::to_string_pretty(&v).unwrap())?;
        }
    }
    Ok(json!({"ok": true}))
}

/// The command of a browser sign-in that prints its link instead of opening a browser.
fn login_argv(id: &str) -> Option<&'static [&'static str]> {
    match id {
        "antigravity" => Some(&["agy", "login", "--no-browser"]),
        _ => None,
    }
}

/// The first `https://` link in `line`.
pub(crate) fn link_in(line: &str) -> Option<String> {
    let at = line.find("https://")?;
    Some(line[at..].split_whitespace().next()?.to_owned())
}

/// Codex's one-time code: a line that is only `XXXX-XXXXX`.
pub(crate) fn code_in(line: &str) -> Option<String> {
    let t = line.trim();
    let ok = t.len() >= 7
        && t.len() <= 12
        && t.contains('-')
        && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    ok.then(|| t.to_owned())
}

/// Starts `id`'s sign-in: runs its command, answers once the link is
/// out, and keeps the command running until it ends; its end is the flow's state.
async fn login(id: &'static str) -> Result<Value, String> {
    let argv = login_argv(id).ok_or("no browser sign-in for this one")?;
    let mut child = Command::new(argv[0])
        .args(&argv[1..])
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", argv[0]))?;
    let stdin = child.stdin.take();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    for out in [
        child
            .stdout
            .take()
            .map(|o| Box::new(o) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
        child
            .stderr
            .take()
            .map(|o| Box::new(o) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                let _ = tx.send(strip_ansi(&l));
            }
        });
    }
    drop(tx);
    let mut url = None;
    let got = tokio::time::timeout(WAIT, async {
        while let Some(l) = rx.recv().await {
            url = url.take().or_else(|| link_in(&l));
            if url.is_some() {
                return true;
            }
        }
        false
    })
    .await;
    if !matches!(got, Ok(true)) {
        return Err(format!("{} printed no sign-in link", argv[0]));
    }
    let url = url.unwrap_or_default();
    let flows = flows();
    flows.lock().await.insert(
        id,
        Flow {
            url: url.clone(),
            state: "waiting",
            message: String::new(),
            stdin,
        },
    );
    // The command waits for the pasted code; its exit says how it went.
    tokio::spawn(async move {
        let mut tail = Vec::new();
        let ended = tokio::time::timeout(Duration::from_secs(16 * 60), async {
            loop {
                tokio::select! {
                    l = rx.recv() => match l {
                        Some(l) if !l.trim().is_empty() => { tail.push(l); if tail.len() > 4 { tail.remove(0); } }
                        Some(_) => {}
                        None => break,
                    },
                }
            }
            child.wait().await.ok()
        })
        .await;
        let ok = matches!(&ended, Ok(Some(s)) if s.success());
        let mut f = flows.lock().await;
        if let Some(flow) = f.get_mut(id) {
            flow.stdin = None;
            flow.state = if ok { "done" } else { "failed" };
            flow.message = if ok {
                "signed in".into()
            } else if ended.is_err() {
                "the sign-in timed out; start it again".into()
            } else {
                tail.last()
                    .cloned()
                    .unwrap_or_else(|| "the sign-in failed".into())
            };
        }
        tracing::info!(
            "providers: {id} sign-in {}",
            if ok { "done" } else { "failed" }
        );
    });
    Ok(json!({"url": url, "code": null}))
}

/// Gives a waiting Antigravity sign-in the code (or callback URL) Google showed.
async fn code(id: &'static str, code: &str) -> Result<Value, String> {
    let flows = flows();
    let mut f = flows.lock().await;
    let stdin = f
        .get_mut(id)
        .and_then(|flow| flow.stdin.as_mut())
        .ok_or("no sign-in is waiting for a code; start it again")?;
    stdin
        .write_all(format!("{code}\n").as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    stdin.flush().await.map_err(|e| e.to_string())?;
    Ok(json!({"ok": true}))
}

/// `s` without terminal colour codes.
pub(crate) fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            for d in it.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_and_codex_code_are_found_in_its_output() {
        assert_eq!(
            link_in("   https://auth.openai.com/codex/device").as_deref(),
            Some("https://auth.openai.com/codex/device")
        );
        assert_eq!(code_in("   6E2D-4ZJVK").as_deref(), Some("6E2D-4ZJVK"));
        assert_eq!(code_in("1. Open this link"), None);
        assert_eq!(code_in("Welcome to Codex [v0.163.0]"), None);
        assert_eq!(strip_ansi("\u{1b}[94mhttps://x\u{1b}[0m"), "https://x");
        assert!(is_ours("/api/providers") && is_ours("/api/providers/codex/login"));
        assert!(!is_ours("/api/providersx") && !is_ours("/api/keys"));
    }

    #[test]
    fn codex_rate_limits_become_the_cards_usage() {
        let w = |p: i64, m: i64, at: i64| json!({"usedPercent": p, "windowDurationMins": m, "resetsAt": at});
        let snap = json!({"limitId": "codex", "planType": "plus",
            "primary": w(2, 300, 1797530628), "secondary": w(8, 10080, 1798055974),
            "credits": {"hasCredits": false, "unlimited": false, "balance": "0"}});
        let r = json!({"rateLimits": {"primary": w(50, 300, 1)},
            "rateLimitsByLimitId": {"codex": snap}, "ordinaryUsageAllowed": true});
        assert_eq!(
            usage_of(&r).unwrap(),
            json!({"plan": "plus", "windows": [
                {"label": "5h", "used_percent": 2.0, "window_minutes": 300, "resets_at": 1797530628},
                {"label": "7d", "used_percent": 8.0, "window_minutes": 10080, "resets_at": 1798055974},
            ]})
        );
        // An older Codex: only the single-bucket view, a window with no length or reset.
        let old = json!({"rateLimits": {"primary": {"usedPercent": 40}, "secondary": null}});
        assert_eq!(
            usage_of(&old).unwrap(),
            json!({"plan": null, "windows": [
                {"label": null, "used_percent": 40.0, "window_minutes": null, "resets_at": null}]})
        );
        assert_eq!(usage_of(&json!({"rateLimits": {"primary": null}})), None);
        assert_eq!(usage_of(&json!({})), None);
        assert_eq!(
            [60, 90, 1440, 2880, 45].map(window_label),
            ["1h", "90m", "1d", "2d", "45m"]
        );
    }

    #[test]
    fn a_key_lands_in_its_tools_file_and_keeps_the_others() {
        let home = std::env::temp_dir().join(format!("femme-prov-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let auth = opencode_auth(&home);
        std::fs::create_dir_all(auth.parent().unwrap()).unwrap();
        std::fs::write(&auth, r#"{"deepseek":{"type":"api","key":"d1"}}"#).unwrap();
        assert!(!has_key(&home, Store::Opencode("subq")));
        put_key(&home, Store::Opencode("subq"), "s1").unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&auth).unwrap()).unwrap();
        assert_eq!(
            (v["subq"]["key"].as_str(), v["deepseek"]["key"].as_str()),
            (Some("s1"), Some("d1"))
        );
        put_key(&home, Store::File(".config/x/key"), "k1").unwrap();
        assert!(has_key(&home, Store::File(".config/x/key")));
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(home.join(".config/x/key"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(put_key(&home, Store::File(".config/x/key"), "a b").is_err());
        std::fs::remove_dir_all(&home).unwrap();
    }
}
