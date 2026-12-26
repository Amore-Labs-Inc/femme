//! A Codex chat starts on the login of `~/.codex/auth.json`, and a switch of the box's account reaches it
//! while it is idle. Whatever codex does with that, the chat goes on. Against a stand-in for codex.

mod common;

use std::time::Duration;

use common::*;
use femme_proto::state::{Agent, SessionStatus};
use femmed::core::Core;

/// `$HOME/codex.mode` says what it does with a login. `$HOME/codex.ran` gets a line per process, login,
/// thread and turn: `<own|given> <what>`.
const FAKE_CODEX: &str = r#"#!/usr/bin/python3 -I
import json, os, sys, time
home = os.environ["HOME"]
mode = open(home + "/codex.mode").read().strip()
on = "own"
def out(v): print(json.dumps(v), flush=True)
def ran(what):
    with open(home + "/codex.ran", "a") as f: f.write(f"{on} {what}\n")
if "app-server" not in sys.argv: sys.exit(0)
ran("process")
if mode == "dies": sys.exit(3)
for line in sys.stdin:
    v = json.loads(line)
    m, i = v.get("method"), v.get("id")
    if m == "initialize": out({"id": i, "result": {}})
    elif m == "account/login/start":
        ran("login")
        if mode == "silent": continue
        if mode == "refuse": out({"id": i, "error": {"code": -32600, "message": "no"}}); continue
        on = "given"
        out({"id": i, "result": {"type": "chatgptAuthTokens"}})
    elif m in ("thread/start", "thread/resume"):
        ran("thread")
        out({"id": i, "result": {"thread": {"id": "t1"}, "model": "gpt-6-astra"}})
        if mode == "dies with its thread": sys.exit(3)
    elif m == "turn/start":
        ran("turn " + v["params"]["input"][0]["text"])
        out({"id": i, "result": {"turn": {"id": "u1", "status": "inProgress"}}})
        out({"method": "turn/started", "params": {"threadId": "t1", "turn": {"id": "u1"}}})
        out({"method": "turn/completed", "params": {"threadId": "t1", "turn": {"id": "u1", "status": "completed"}}})
    elif i is not None: out({"id": i, "result": {}})
"#;

/// An unsigned token that ends in ten days.
fn jwt() -> String {
    use base64::Engine as _;
    let enc = |s: String| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(s);
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let claims = format!(
        r#"{{"exp":{},"email":"one@example.test","https://api.openai.com/auth":{{"chatgpt_user_id":"u"}}}}"#,
        now + 864_000
    );
    format!("{}.{}.sig", enc("{}".into()), enc(claims))
}

/// A box on account 1 of two, with a codex that does as `mode` says.
fn codex_box(mode: &str) -> Box_ {
    let b = Box_::new();
    let dir = b.home().parent().unwrap().to_owned();
    let codex = dir.join("bin/codex");
    std::fs::write(&codex, FAKE_CODEX).unwrap();
    std::fs::set_permissions(&codex, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::write(b.home().join("codex.mode"), mode).unwrap();
    let put = |at: std::path::PathBuf, v: serde_json::Value| {
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, v.to_string()).unwrap();
    };
    let auth = |n: u32| {
        serde_json::json!({"auth_mode": "chatgpt", "last_refresh": "2026-12-01T00:00:00Z",
            "tokens": {"id_token": jwt(), "access_token": jwt(), "refresh_token": format!("rt-{n}"),
                       "account_id": format!("acc-{n}")}})
    };
    let root = dir.join("state/codex-accounts");
    put(b.home().join(".codex/auth.json"), auth(1));
    put(root.join("1/auth.json"), auth(1));
    put(root.join("2/auth.json"), auth(2));
    let two = [1, 2].map(|n| serde_json::json!({"number": n, "account_id": format!("acc-{n}")}));
    put(
        root.join("accounts.json"),
        serde_json::json!({"accounts": two, "active": 1}),
    );
    b
}

/// What the box's codex processes did.
fn ran(b: &Box_) -> String {
    std::fs::read_to_string(b.home().join("codex.ran")).unwrap_or_default()
}

/// What a chat's processes did: a message, the box moves to account 2, another message.
async fn two_messages(mode: &str) -> Vec<String> {
    let b = codex_box(mode);
    let (d, _stop) = b.start(None).await;
    let mut req = headless(&b.home());
    req.agent = Agent::Codex;
    let s = d.create_session(req).await.unwrap();
    for (text, wanted) in [("hello", "turn hello"), ("more", "turn more")] {
        d.prompt(&pane_of(&s), text).await.unwrap();
        for _ in 0..500 {
            if ran(&b).contains(wanted) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(ran(&b).contains(wanted), "{mode}: {}", ran(&b));
        wait_for(&d, s.sid, "idle", |s| {
            s.is_some_and(|s| s.status == SessionStatus::Idle)
        })
        .await;
        if text == "hello" {
            d.codex_accounts.switch(2).await.unwrap();
        }
    }
    let lines = ran(&b).lines().map(str::to_owned).collect();
    lines
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_codex_chat_goes_on_whatever_codex_does_with_a_switch() {
    // the daemon asks ChatGPT for the accounts' usage: not from a test, and a no would sign them out
    std::env::set_var("HTTPS_PROXY", "http://127.0.0.1:1");
    let (taken, refused, silent) = tokio::join!(
        two_messages("take"),
        two_messages("refuse"),
        two_messages("silent"),
    );
    let first = ["own process", "own thread", "own turn hello", "own login"];
    for (got, last) in [
        (taken, "given turn more"),
        (refused, "own turn more"),
        (silent, "own turn more"),
    ] {
        assert_eq!(got[..4], first);
        assert_eq!(got[4..], [last]);
    }
}

/// Starts a chat whose codex dies as `mode` says, until it is given up: what its processes did.
async fn given_up(mode: &str) -> Vec<String> {
    let b = codex_box(mode);
    let (d, _stop) = b.start(None).await;
    let mut req = headless(&b.home());
    req.agent = Agent::Codex;
    let s = d.create_session(req).await.unwrap();
    wait_for(&d, s.sid, "failed", |s| {
        s.is_some_and(|s| s.status == SessionStatus::Failed)
    })
    .await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    ran(&b).lines().map(str::to_owned).collect()
}

/// Nothing about accounts starts a codex anew: one that dies at every start, before or after it has its
/// thread, is given up as any agent is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_codex_that_dies_at_every_start_is_given_up() {
    std::env::set_var("HTTPS_PROXY", "http://127.0.0.1:1");
    let (before, after) = tokio::join!(given_up("dies"), given_up("dies with its thread"));
    assert_eq!(before, ["own process"; 2]);
    let once = ["own process", "own thread"];
    assert_eq!(after, [once, once].concat());
}
