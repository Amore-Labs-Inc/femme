//! `POST /api/share`: the phone's share sheet sends files and words into a chat over plain HTTP.
//! The phone's side is written out here with a plain HTTP client.

mod common;

use std::net::SocketAddr;
use std::sync::Arc;

use base64::Engine;
use common::Box_;
use femme_proto::Id;
use femme_store::sha256;
use femmed::core::Core;
use femmed::daemon::Daemon;
use femmed::front::{serve_front_with, FrontHandle, Waits};
use serde_json::{json, Value};

const TOKEN: &str = "a-token-the-phone-scanned";

struct Rig {
    _front: FrontHandle,
    d: Arc<Daemon>,
    http: SocketAddr,
    _stop: tokio::sync::oneshot::Sender<()>,
    b: Box_,
}

async fn rig() -> Rig {
    std::env::set_var("SHELL", "/bin/sh");
    let b = Box_::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http = listener.local_addr().unwrap();
    let d = Daemon::open(b.config(http.to_string())).unwrap();
    let front = serve_front_with(
        d.clone(),
        SocketAddr::from(([127, 0, 0, 1], 0)),
        Waits::default(),
    )
    .await
    .expect("the front starts");
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let core: Arc<dyn Core> = d.clone();
    tokio::spawn(femmed::serve_on_with(
        listener,
        core,
        Some(front.gate()),
        async move {
            let _ = stopped.await;
        },
    ));
    d.store
        .write(|tx| tx.enroll_device("phone", &sha256(TOKEN.as_bytes()), 1_000))
        .expect("enrolls");
    Rig {
        _front: front,
        d,
        http,
        _stop: stop,
        b,
    }
}

impl Rig {
    async fn chat(&self) -> femme_proto::Sid {
        let sid = self
            .d
            .create_session(femmed::core::CreateSession {
                effort: None,
                parent: None,
                cwd: self.b.home().display().to_string(),
                agent: femme_proto::state::Agent::Claude,
                mode: femme_proto::state::Mode::Headless,
                label: Some("share target".into()),
                name: None,
                owner: "board".into(),
                model: None,
                resume: None,
                fork: false,
            })
            .await
            .expect("a chat opens")
            .sid;
        let idle = async {
            loop {
                let s = self
                    .d
                    .store
                    .read(|c| femme_store::sessions::get_session(c, sid));
                if s.unwrap()
                    .is_some_and(|s| s.status == femme_proto::state::SessionStatus::Idle)
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(30), idle)
            .await
            .expect("the agent comes up");
        sid
    }

    /// Whether the chat's transcript has a user message that says `want`.
    async fn said(&self, sid: femme_proto::Sid, want: &str) -> bool {
        for _ in 0..100 {
            let items = self
                .d
                .store
                .read(|c| femme_store::items::page_items(c, sid, None, 100))
                .unwrap();
            if items.iter().any(|i| {
                let body: Value =
                    serde_json::from_str(i.body.as_deref().unwrap_or("null")).unwrap();
                i.kind == femme_proto::state::ItemKind::UserMessage && body["text"] == want
            }) {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        false
    }

    fn state(&self, name: &str) -> std::path::PathBuf {
        self.d.cfg.state_path(name)
    }

    /// Sends a share; `files` are (name, bytes). `length` overrides Content-Length's body.
    async fn send(&self, token: Option<&str>, meta: Value, body: Vec<u8>) -> (u16, Value) {
        let head = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(meta.to_string());
        let mut req = reqwest::Client::new()
            .post(format!("http://{}/api/share", self.http))
            .header("x-femme-share", head)
            .body(body);
        if let Some(t) = token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        let resp = req.send().await.expect("answers");
        let code = resp.status().as_u16();
        (code, resp.json().await.unwrap_or(Value::Null))
    }
}

fn share(sid: femme_proto::Sid, id: Id, files: &[(&str, &[u8])]) -> (Value, Vec<u8>) {
    let list: Vec<Value> = files
        .iter()
        .map(|(n, b)| json!({"name": n, "size": b.len()}))
        .collect();
    let body = files.iter().flat_map(|(_, b)| b.to_vec()).collect();
    let meta = json!({"v": 1, "id": id.to_string(), "sid": sid.to_string(),
        "text": "look at these", "files": list});
    (meta, body)
}

fn uploads(r: &Rig, sid: femme_proto::Sid) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(r.state("uploads").join(sid.to_string()))
        .map(|d| {
            d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn tmp_empty(r: &Rig) -> bool {
    match std::fs::read_dir(r.state("share-tmp")) {
        Ok(mut d) => d.next().is_none(),
        Err(_) => true,
    }
}

#[tokio::test]
async fn a_share_lands_in_the_chat_once() {
    let r = rig().await;
    let sid = r.chat().await;
    let id = Id::new();
    let files: &[(&str, &[u8])] = &[("photo.jpg", b"jpeg bytes"), ("../../etc/x.txt", b"words")];
    let (meta, body) = share(sid, id, files);
    let (code, out) = r.send(Some(TOKEN), meta.clone(), body.clone()).await;
    assert_eq!(code, 200, "{out}");
    assert_eq!(out["ok"], true);
    assert_eq!(out["dup"], false);
    // the path is cut to its last part, nothing leaves the chat's folder
    assert_eq!(uploads(&r, sid), ["photo.jpg", "x.txt"]);
    let dir = std::path::absolute(r.state("uploads").join(sid.to_string())).unwrap();
    assert_eq!(std::fs::read(dir.join("photo.jpg")).unwrap(), b"jpeg bytes");
    let want = format!(
        "look at these\n\nAttached: {}\nAttached: {}",
        dir.join("photo.jpg").display(),
        dir.join("x.txt").display()
    );
    assert!(r.said(sid, &want).await, "the message reaches the chat");
    assert!(tmp_empty(&r));

    // the same share again (the phone retried): taken once
    let (code, out) = r.send(Some(TOKEN), meta.clone(), body).await;
    assert_eq!(code, 200, "{out}");
    assert_eq!(out["dup"], true);
    assert_eq!(uploads(&r, sid).len(), 2, "no second copy");

    // another share under that id is refused
    let (meta2, body2) = share(sid, id, &[("other.jpg", b"other")]);
    let (code, _) = r.send(Some(TOKEN), meta2, body2).await;
    assert_eq!(code, 400);
}

#[tokio::test]
async fn no_token_or_a_revoked_one_is_401() {
    let r = rig().await;
    let sid = r.chat().await;
    let (meta, body) = share(sid, Id::new(), &[("a.txt", b"a")]);
    assert_eq!(r.send(None, meta.clone(), body.clone()).await.0, 401);
    assert_eq!(
        r.send(Some("guess"), meta.clone(), body.clone()).await.0,
        401
    );
    let phone =
        r.d.store
            .read(femme_store::auth::list_devices)
            .unwrap()
            .into_iter()
            .find(|d| d.name == "phone")
            .unwrap();
    r.d.store.write(|tx| tx.revoke_device(phone.id)).unwrap();
    assert_eq!(r.send(Some(TOKEN), meta, body).await.0, 401);
    assert!(uploads(&r, sid).is_empty());
}

#[tokio::test]
async fn an_unknown_chat_is_403() {
    let r = rig().await;
    let (meta, body) = share(Id::new(), Id::new(), &[("a.txt", b"a")]);
    assert_eq!(r.send(Some(TOKEN), meta, body).await.0, 403);
}

#[tokio::test]
async fn sizes_that_do_not_add_up_leave_nothing() {
    let r = rig().await;
    let sid = r.chat().await;
    // says 10 bytes, sends 4
    let meta = json!({"v": 1, "id": Id::new().to_string(), "sid": sid.to_string(),
        "files": [{"name": "a.bin", "size": 10}]});
    assert_eq!(r.send(Some(TOKEN), meta, b"abcd".to_vec()).await.0, 400);
    assert!(uploads(&r, sid).is_empty());
    assert!(tmp_empty(&r));
}

#[tokio::test]
async fn limits_are_checked_from_the_head() {
    let r = rig().await;
    let sid = r.chat().await;
    let many: Vec<Value> = (0..17)
        .map(|n| json!({"name": format!("{n}"), "size": 0}))
        .collect();
    let meta = json!({"v": 1, "id": Id::new().to_string(), "sid": sid.to_string(), "files": many});
    assert_eq!(r.send(Some(TOKEN), meta, vec![]).await.0, 413);
    let huge = json!({"v": 1, "id": Id::new().to_string(), "sid": sid.to_string(),
        "files": [{"name": "v.mov", "size": 600u64 << 20}]});
    assert_eq!(r.send(Some(TOKEN), huge, vec![]).await.0, 413);
    let empty = json!({"v": 1, "id": Id::new().to_string(), "sid": sid.to_string(), "text": " "});
    assert_eq!(r.send(Some(TOKEN), empty, vec![]).await.0, 400);
}

#[tokio::test]
async fn words_alone_are_a_share() {
    let r = rig().await;
    let sid = r.chat().await;
    let meta = json!({"v": 1, "id": Id::new().to_string(), "sid": sid.to_string(),
        "text": "https://example.com/a-page"});
    let (code, out) = r.send(Some(TOKEN), meta, vec![]).await;
    assert_eq!(code, 200, "{out}");
    assert!(uploads(&r, sid).is_empty());
    assert!(r.said(sid, "https://example.com/a-page").await);
}

#[tokio::test]
async fn an_upload_that_breaks_off_leaves_nothing() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let r = rig().await;
    let sid = r.chat().await;
    let meta = json!({"v": 1, "id": Id::new().to_string(), "sid": sid.to_string(),
        "files": [{"name": "big.mov", "size": 1000}]});
    let head = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(meta.to_string());
    let mut s = tokio::net::TcpStream::connect(r.http).await.unwrap();
    let req = format!(
        "POST /api/share HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {TOKEN}\r\n\
         X-Femme-Share: {head}\r\nContent-Length: 1000\r\n\r\n"
    );
    s.write_all(req.as_bytes()).await.unwrap();
    s.write_all(&[7u8; 300]).await.unwrap();
    s.flush().await.unwrap();
    // the part written so far is on disk while it arrives
    let mut seen = false;
    for _ in 0..50 {
        if !tmp_empty(&r) {
            seen = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(seen, "the share is written to its folder as it comes");
    s.shutdown().await.unwrap();
    let mut answer = String::new();
    let _ = s.read_to_string(&mut answer).await;
    for _ in 0..50 {
        if tmp_empty(&r) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(tmp_empty(&r), "the half upload is gone");
    assert!(uploads(&r, sid).is_empty());
}

/// The phone's connection breaks once the body is in, while the chat is being handed the message;
/// the phone sends the same share again. One message, one file.
#[tokio::test]
async fn a_share_whose_connection_breaks_after_the_body_arrives_once() {
    use tokio::io::AsyncWriteExt;
    let r = rig().await;
    let sid = r.chat().await;
    let id = Id::new();
    let (meta, body) = share(sid, id, &[("photo.jpg", b"jpeg bytes")]);
    let head = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(meta.to_string());
    let mut s = tokio::net::TcpStream::connect(r.http).await.unwrap();
    let req = format!(
        "POST /api/share HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {TOKEN}\r\n\
         X-Femme-Share: {head}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    s.write_all(&body).await.unwrap();
    s.flush().await.unwrap();
    drop(s);
    // the retry: busy while the first runs, then the recorded answer
    let mut last = (0, Value::Null);
    for _ in 0..100 {
        last = r.send(Some(TOKEN), meta.clone(), body.clone()).await;
        if last.0 != 409 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(last.0, 200, "{}", last.1);
    assert_eq!(uploads(&r, sid), ["photo.jpg"], "one file");
    let dir = std::path::absolute(r.state("uploads").join(sid.to_string())).unwrap();
    let want = format!(
        "look at these\n\nAttached: {}",
        dir.join("photo.jpg").display()
    );
    assert!(r.said(sid, &want).await);
    let items =
        r.d.store
            .read(|c| femme_store::items::page_items(c, sid, None, 100))
            .unwrap();
    let mine = items
        .iter()
        .filter(|i| i.kind == femme_proto::state::ItemKind::UserMessage)
        .count();
    assert_eq!(mine, 1, "one message");
}

#[tokio::test]
async fn a_shell_or_a_closed_chat_is_refused_from_the_head() {
    let r = rig().await;
    let shell =
        r.d.create_session(femmed::core::CreateSession {
            effort: None,
            parent: None,
            cwd: r.b.home().display().to_string(),
            agent: femme_proto::state::Agent::Shell,
            mode: femme_proto::state::Mode::Tui,
            label: None,
            name: None,
            owner: "board".into(),
            model: None,
            resume: None,
            fork: false,
        })
        .await
        .expect("a shell opens")
        .sid;
    let (meta, body) = share(shell, Id::new(), &[("a.txt", b"a")]);
    assert_eq!(r.send(Some(TOKEN), meta, body).await.0, 403);
    assert!(uploads(&r, shell).is_empty());

    let chat = r.chat().await;
    r.d.close_session(chat).await.expect("closes");
    let (meta, body) = share(chat, Id::new(), &[("a.txt", b"a")]);
    assert_eq!(r.send(Some(TOKEN), meta, body).await.0, 403);
    assert!(uploads(&r, chat).is_empty());
}
