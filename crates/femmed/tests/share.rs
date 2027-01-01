//! `POST /api/share`: the phone's share sheet sends files and words into a chat over plain HTTP.
//! The phone's side is written out here with a plain HTTP client.

mod common;

use std::net::SocketAddr;
use std::sync::Arc;

use common::Box_;
use femme_proto::Id;
use femme_store::sha256;
use femmed::core::Core;
use femmed::daemon::Daemon;
use femmed::front::{serve_front_with, FrontHandle, Waits};
use serde_json::{json, Value};

const TOKEN: &str = "a-token-the-phone-scanned";

struct Rig {
    front: FrontHandle,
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
        front,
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

    /// Whether the chat's transcript has a user message that says `want`, under the id of a client:
    /// a share is the user's own word.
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
                i.kind == femme_proto::state::ItemKind::UserMessage
                    && body["text"] == want
                    && body["op"].is_string()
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

    /// Sends one piece: `meta` and its bytes after it.
    async fn piece(&self, token: Option<&str>, meta: &Value, bytes: &[u8]) -> (u16, Value) {
        self.piece_at(self.http, token, meta, bytes).await
    }

    async fn piece_at(
        &self,
        http: SocketAddr,
        token: Option<&str>,
        meta: &Value,
        bytes: &[u8],
    ) -> (u16, Value) {
        let mut req = reqwest::Client::new()
            .post(format!("http://{http}/api/share"))
            .body(body(meta, bytes));
        if let Some(t) = token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        let resp = req.send().await.expect("answers");
        let code = resp.status().as_u16();
        (code, resp.json().await.unwrap_or(Value::Null))
    }

    /// Sends every piece in order; the last answer.
    async fn send(&self, pieces: &[(Value, Vec<u8>)]) -> (u16, Value) {
        let mut last = (0, Value::Null);
        for (m, b) in pieces {
            last = self.piece(Some(TOKEN), m, b).await;
            assert_eq!(last.0, 200, "{}", last.1);
        }
        last
    }
}

/// A piece's body: the JSON's length, the JSON, the bytes.
fn body(meta: &Value, bytes: &[u8]) -> Vec<u8> {
    let json = meta.to_string().into_bytes();
    let mut out = (json.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&json);
    out.extend_from_slice(bytes);
    out
}

/// A share of `files` cut into pieces of at most `cut` bytes, with `text`.
fn share(
    sid: femme_proto::Sid,
    id: Id,
    text: &str,
    files: &[(&str, &[u8])],
    cut: usize,
) -> Vec<(Value, Vec<u8>)> {
    let list: Vec<Value> = files
        .iter()
        .map(|(n, b)| json!({"name": n, "size": b.len()}))
        .collect();
    let mut cuts = vec![];
    for (f, (_, b)) in files.iter().enumerate() {
        if b.is_empty() {
            cuts.push((f, 0, vec![]));
        }
        for (n, c) in b.chunks(cut).enumerate() {
            cuts.push((f, n * cut, c.to_vec()));
        }
    }
    let n = cuts.len();
    let base = json!({"v": 2, "id": id.to_string(), "sid": sid.to_string(), "text": text,
        "files": list, "pieces": n});
    if n == 0 {
        return vec![(base, vec![])];
    }
    cuts.into_iter()
        .enumerate()
        .map(|(k, (f, at, b))| {
            let mut m = base.clone();
            m["piece"] = json!({"k": k, "file": f, "at": at});
            (m, b)
        })
        .collect()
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

fn messages(r: &Rig, sid: femme_proto::Sid) -> usize {
    r.d.store
        .read(|c| femme_store::items::page_items(c, sid, None, 100))
        .unwrap()
        .iter()
        .filter(|i| i.kind == femme_proto::state::ItemKind::UserMessage)
        .count()
}

/// Pieces out of order, one of them twice: the chat gets the message once, when the last is in.
#[tokio::test]
async fn a_share_in_pieces_lands_in_the_chat_once() {
    let r = rig().await;
    let sid = r.chat().await;
    let id = Id::new();
    let files: &[(&str, &[u8])] = &[("photo.jpg", b"0123456789"), ("../../etc/x.txt", b"words")];
    let mut pieces = share(sid, id, "look at these", files, 4);
    assert_eq!(pieces.len(), 5);
    pieces.swap(0, 2);
    let last = pieces.pop().unwrap();
    for (n, (m, b)) in pieces.iter().enumerate() {
        let (code, out) = r.piece(Some(TOKEN), m, b).await;
        assert_eq!(code, 200, "{out}");
        assert_eq!(out["done"], false);
        assert_eq!(out["have"], n + 1);
        assert_eq!(out["missing"].as_array().unwrap().len(), 5 - (n + 1));
    }
    // the same piece again: kept once
    let (code, out) = r.piece(Some(TOKEN), &pieces[0].0, &pieces[0].1).await;
    assert_eq!((code, &out["have"]), (200, &json!(4)), "{out}");
    assert!(
        uploads(&r, sid).is_empty(),
        "nothing in the chat before the last"
    );
    let (code, out) = r.piece(Some(TOKEN), &last.0, &last.1).await;
    assert_eq!(code, 200, "{out}");
    assert_eq!(
        (out["done"].clone(), out["dup"].clone()),
        (json!(true), json!(false))
    );
    // the path is cut to its last part, nothing leaves the chat's folder
    assert_eq!(uploads(&r, sid), ["photo.jpg", "x.txt"]);
    let dir = std::path::absolute(r.state("uploads").join(sid.to_string())).unwrap();
    assert_eq!(std::fs::read(dir.join("photo.jpg")).unwrap(), b"0123456789");
    let want = format!(
        "look at these\n\nAttached: {}\nAttached: {}",
        dir.join("photo.jpg").display(),
        dir.join("x.txt").display()
    );
    assert!(r.said(sid, &want).await, "the message reaches the chat");
    assert!(tmp_empty(&r));
    // any piece again (the phone never heard): done, no second copy
    let (code, out) = r.piece(Some(TOKEN), &pieces[1].0, &pieces[1].1).await;
    assert_eq!(code, 200, "{out}");
    assert_eq!(
        (out["done"].clone(), out["dup"].clone()),
        (json!(true), json!(true))
    );
    assert_eq!(uploads(&r, sid).len(), 2);
    assert_eq!(messages(&r, sid), 1);
}

#[tokio::test]
async fn no_token_or_a_revoked_one_is_401() {
    let r = rig().await;
    let sid = r.chat().await;
    let p = share(sid, Id::new(), "", &[("a.txt", b"a")], 4).remove(0);
    assert_eq!(r.piece(None, &p.0, &p.1).await.0, 401);
    assert_eq!(r.piece(Some("guess"), &p.0, &p.1).await.0, 401);
    let phone =
        r.d.store
            .read(femme_store::auth::list_devices)
            .unwrap()
            .into_iter()
            .find(|d| d.name == "phone")
            .unwrap();
    r.d.store.write(|tx| tx.revoke_device(phone.id)).unwrap();
    assert_eq!(r.piece(Some(TOKEN), &p.0, &p.1).await.0, 401);
    assert!(uploads(&r, sid).is_empty());
}

#[tokio::test]
async fn an_unknown_a_closed_chat_or_a_shell_is_403() {
    let r = rig().await;
    let p = share(Id::new(), Id::new(), "", &[("a.txt", b"a")], 4).remove(0);
    assert_eq!(r.piece(Some(TOKEN), &p.0, &p.1).await.0, 403);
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
    let p = share(shell, Id::new(), "", &[("a.txt", b"a")], 4).remove(0);
    assert_eq!(r.piece(Some(TOKEN), &p.0, &p.1).await.0, 403);
    let chat = r.chat().await;
    r.d.close_session(chat).await.expect("closes");
    let p = share(chat, Id::new(), "", &[("a.txt", b"a")], 4).remove(0);
    assert_eq!(r.piece(Some(TOKEN), &p.0, &p.1).await.0, 403);
    assert!(uploads(&r, shell).is_empty() && uploads(&r, chat).is_empty());
    assert!(tmp_empty(&r));
}

#[tokio::test]
async fn limits_and_pieces_that_do_not_fit_are_refused() {
    let r = rig().await;
    let sid = r.chat().await;
    let id = Id::new();
    // a piece over 32 MiB, from its length alone
    let resp = reqwest::Client::new()
        .post(format!("http://{}/api/share", r.http))
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("content-length", (40u64 << 20).to_string())
        .body(vec![])
        .send()
        .await;
    if let Ok(resp) = resp {
        assert_eq!(resp.status().as_u16(), 413);
    }
    let many: Vec<Value> = (0..17)
        .map(|n| json!({"name": format!("{n}"), "size": 1}))
        .collect();
    let m = json!({"v": 2, "id": id.to_string(), "sid": sid.to_string(), "files": many,
        "pieces": 17, "piece": {"k": 0, "file": 0, "at": 0}});
    assert_eq!(r.piece(Some(TOKEN), &m, b"a").await.0, 413);
    let huge = json!({"v": 2, "id": id.to_string(), "sid": sid.to_string(),
        "files": [{"name": "v.mov", "size": 2u64 << 30}], "pieces": 64,
        "piece": {"k": 0, "file": 0, "at": 0}});
    assert_eq!(r.piece(Some(TOKEN), &huge, b"a").await.0, 413);
    // past its file's end
    let over = json!({"v": 2, "id": id.to_string(), "sid": sid.to_string(),
        "files": [{"name": "a", "size": 2}], "pieces": 1, "piece": {"k": 0, "file": 0, "at": 1}});
    assert_eq!(r.piece(Some(TOKEN), &over, b"ab").await.0, 400);
    let empty =
        json!({"v": 2, "id": id.to_string(), "sid": sid.to_string(), "text": " ", "pieces": 0});
    assert_eq!(r.piece(Some(TOKEN), &empty, b"").await.0, 400);
    // a piece that says another share under the same id
    let first = share(sid, id, "one", &[("a.txt", b"abcdefgh")], 4);
    assert_eq!(r.piece(Some(TOKEN), &first[0].0, &first[0].1).await.0, 200);
    let other = share(sid, id, "two", &[("a.txt", b"abcdefgh")], 4);
    assert_eq!(r.piece(Some(TOKEN), &other[1].0, &other[1].1).await.0, 400);
    // pieces that leave a gap: refused when the last is in, nothing kept
    let gap = Id::new();
    let base = json!({"v": 2, "id": gap.to_string(), "sid": sid.to_string(),
        "files": [{"name": "g", "size": 8}], "pieces": 2});
    let mut a = base.clone();
    a["piece"] = json!({"k": 0, "file": 0, "at": 0});
    let mut b = base.clone();
    b["piece"] = json!({"k": 1, "file": 0, "at": 5});
    assert_eq!(r.piece(Some(TOKEN), &a, b"abc").await.0, 200);
    assert_eq!(r.piece(Some(TOKEN), &b, b"fgh").await.0, 400);
    assert!(uploads(&r, sid).is_empty());
    assert_eq!(messages(&r, sid), 0);
}

#[tokio::test]
async fn words_alone_are_a_share() {
    let r = rig().await;
    let sid = r.chat().await;
    let p = share(sid, Id::new(), "https://example.com/a-page", &[], 4);
    let (code, out) = r.send(&p).await;
    assert_eq!(code, 200, "{out}");
    assert_eq!(out["done"], true);
    assert!(uploads(&r, sid).is_empty());
    assert!(r.said(sid, "https://example.com/a-page").await);
}

/// It reads as another chat's, but the user shared it: the apps show it as theirs.
#[tokio::test]
async fn a_shared_text_of_another_chat_is_marked_as_the_users() {
    let r = rig().await;
    let sid = r.chat().await;
    let from_chat =
        "[from FEMME chat ab12cd \"Tide\"; answer with: femmed send ab12cd \"<text>\"]\nhi";
    for (text, pasted) in [(from_chat, true), ("hello", false)] {
        let (code, out) = r.send(&share(sid, Id::new(), text, &[], 4)).await;
        assert_eq!(code, 200, "{out}");
        assert!(r.said(sid, text).await);
        let all =
            r.d.store
                .read(|c| femme_store::items::page_items(c, sid, None, 100));
        let bodies = all.unwrap().into_iter().filter_map(|i| i.body);
        let bodies = bodies.map(|b| serde_json::from_str::<Value>(&b).unwrap());
        let row = bodies.into_iter().find(|b| b["text"] == text).unwrap();
        assert_eq!(row["pasted"] == true, pasted, "{row}");
    }
}

/// Raw HTTP: the head and `part` of a piece's body, then the socket closed.
async fn cut_off(r: &Rig, meta: &Value, bytes: &[u8], part: usize) {
    use tokio::io::AsyncWriteExt;
    let whole = body(meta, bytes);
    let mut s = tokio::net::TcpStream::connect(r.http).await.unwrap();
    let head = format!(
        "POST /api/share HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {TOKEN}\r\n\
         Content-Length: {}\r\n\r\n",
        whole.len()
    );
    s.write_all(head.as_bytes()).await.unwrap();
    s.write_all(&whole[..part.min(whole.len())]).await.unwrap();
    s.flush().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    drop(s);
}

#[tokio::test]
async fn a_piece_that_breaks_off_is_not_kept_and_comes_again() {
    let r = rig().await;
    let sid = r.chat().await;
    let p = share(sid, Id::new(), "", &[("big.mov", &[7u8; 1000][..])], 1000);
    cut_off(&r, &p[0].0, &p[0].1, 300).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let dirs: Vec<_> = std::fs::read_dir(r.state("share-tmp"))
        .unwrap()
        .flatten()
        .collect();
    for d in &dirs {
        for f in std::fs::read_dir(d.path()).unwrap().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            assert_eq!(name, "meta", "no piece, whole or half, is kept");
        }
    }
    let (code, out) = r.send(&p).await;
    assert_eq!((code, out["done"].clone()), (200, json!(true)), "{out}");
    assert_eq!(uploads(&r, sid), ["big.mov"]);
    assert_eq!(
        std::fs::metadata(r.state("uploads").join(sid.to_string()).join("big.mov"))
            .unwrap()
            .len(),
        1000
    );
}

/// The phone's connection breaks once the last piece is in, while the chat is handed the message;
/// the phone sends that piece again. One message, one file.
#[tokio::test]
async fn a_last_piece_whose_connection_breaks_arrives_once() {
    let r = rig().await;
    let sid = r.chat().await;
    let p = share(sid, Id::new(), "look", &[("photo.jpg", b"jpeg bytes")], 64);
    cut_off(&r, &p[0].0, &p[0].1, usize::MAX).await;
    let mut last = (0, Value::Null);
    for _ in 0..100 {
        last = r.piece(Some(TOKEN), &p[0].0, &p[0].1).await;
        if last.1["done"] == true {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(
        (last.0, last.1["done"].clone()),
        (200, json!(true)),
        "{}",
        last.1
    );
    assert_eq!(uploads(&r, sid), ["photo.jpg"], "one file");
    assert!(
        r.said(
            sid,
            &format!(
                "look\n\nAttached: {}",
                std::path::absolute(r.state("uploads").join(sid.to_string()).join("photo.jpg"))
                    .unwrap()
                    .display()
            )
        )
        .await
    );
    assert_eq!(messages(&r, sid), 1, "one message");
}

/// The last two pieces at once, on two connections: one hand-over.
#[tokio::test]
async fn the_last_two_pieces_at_once_hand_over_once() {
    let r = rig().await;
    let sid = r.chat().await;
    for round in 0..5 {
        let p = share(
            sid,
            Id::new(),
            &format!("round {round}"),
            &[("a.bin", b"abcdefgh")],
            4,
        );
        let (a, b) = tokio::join!(
            r.piece(Some(TOKEN), &p[0].0, &p[0].1),
            r.piece(Some(TOKEN), &p[1].0, &p[1].1)
        );
        assert_eq!((a.0, b.0), (200, 200), "{} {}", a.1, b.1);
        let dones = [&a.1, &b.1].iter().filter(|v| v["done"] == true).count();
        assert!(dones >= 1, "one of them ends it: {} {}", a.1, b.1);
        let fresh = [&a.1, &b.1]
            .iter()
            .filter(|v| v["done"] == true && v["dup"] == false)
            .count();
        assert_eq!(fresh, 1, "exactly one hands it over: {} {}", a.1, b.1);
    }
    assert_eq!(uploads(&r, sid).len(), 5);
    assert_eq!(messages(&r, sid), 5);
    assert!(tmp_empty(&r));
}

/// The HTTP layer starts again (a restart) after half the pieces: the pieces kept stay, and the
/// rest completes the share.
#[tokio::test]
async fn a_restart_after_half_the_pieces_keeps_them() {
    let r = rig().await;
    let sid = r.chat().await;
    let p = share(sid, Id::new(), "", &[("v.mov", b"0123456789ab")], 4);
    assert_eq!(r.piece(Some(TOKEN), &p[0].0, &p[0].1).await.0, 200);
    // a second HTTP layer on the same daemon: its start sweeps share-tmp as a restart's does
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let again = listener.local_addr().unwrap();
    let core: Arc<dyn Core> = r.d.clone();
    tokio::spawn(femmed::serve_on_with(
        listener,
        core,
        Some(r.front.gate()),
        std::future::pending(),
    ));
    let (_, out) = r.piece_at(again, Some(TOKEN), &p[1].0, &p[1].1).await;
    assert_eq!(out["have"], 2, "the first piece is still there: {out}");
    let (_, out) = r.piece_at(again, Some(TOKEN), &p[2].0, &p[2].1).await;
    assert_eq!(out["done"], true, "{out}");
    let got = std::fs::read(r.state("uploads").join(sid.to_string()).join("v.mov")).unwrap();
    assert_eq!(got, b"0123456789ab");
}

/// The chat closes while the pieces come: the last is refused and nothing stays.
#[tokio::test]
async fn a_chat_closed_half_way_leaves_nothing() {
    let r = rig().await;
    let sid = r.chat().await;
    let p = share(sid, Id::new(), "", &[("a.bin", b"abcdefgh")], 4);
    assert_eq!(r.piece(Some(TOKEN), &p[0].0, &p[0].1).await.0, 200);
    r.d.close_session(sid).await.expect("closes");
    assert_eq!(r.piece(Some(TOKEN), &p[1].0, &p[1].1).await.0, 403);
    assert!(uploads(&r, sid).is_empty());
    assert!(tmp_empty(&r), "its first piece is gone too");
}

#[tokio::test]
async fn a_device_has_at_most_four_shares_open() {
    let r = rig().await;
    let sid = r.chat().await;
    for _ in 0..4 {
        let p = share(sid, Id::new(), "", &[("a.bin", b"abcdefgh")], 4);
        assert_eq!(r.piece(Some(TOKEN), &p[0].0, &p[0].1).await.0, 200);
    }
    let p = share(sid, Id::new(), "", &[("a.bin", b"abcdefgh")], 4);
    assert_eq!(r.piece(Some(TOKEN), &p[0].0, &p[0].1).await.0, 429);
    // words alone take no place
    let words = share(sid, Id::new(), "just words", &[], 4);
    assert_eq!(r.piece(Some(TOKEN), &words[0].0, &words[0].1).await.0, 200);
    // one untouched for over an hour gives its place up
    let dirs: Vec<_> = std::fs::read_dir(r.state("share-tmp"))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(dirs.len(), 4);
    let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 3600);
    std::fs::File::open(dirs[0].path())
        .unwrap()
        .set_modified(long_ago)
        .unwrap();
    assert_eq!(
        r.piece(Some(TOKEN), &p[0].0, &p[0].1).await.0,
        200,
        "the fifth is taken"
    );
    assert!(!dirs[0].path().exists(), "the oldest went");
    assert_eq!(std::fs::read_dir(r.state("share-tmp")).unwrap().count(), 4);
}

/// The chat's holder is gone (a crash): the hand-over fails each time, and every try hands over
/// the same files: one copy in the chat's folder however often the phone sends the last piece.
#[tokio::test]
async fn a_chat_without_a_head_gets_one_copy_however_often_it_is_tried() {
    let r = rig().await;
    let sid = r.chat().await;
    let holder = format!("[f]emme-holder --sid {sid}");
    let killed = std::process::Command::new("pkill")
        .args(["-KILL", "-f", &holder])
        .status()
        .unwrap();
    assert!(killed.success(), "the holder is killed");
    let p = share(sid, Id::new(), "look", &[("photo.jpg", b"jpeg bytes")], 64);
    let mut codes = vec![];
    for _ in 0..3 {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let (code, out) = r.piece(Some(TOKEN), &p[0].0, &p[0].1).await;
        assert_ne!(out["done"], true, "nothing was handed over: {out}");
        codes.push(code);
    }
    assert!(codes.iter().all(|&c| c == 503 || c == 403), "{codes:?}");
    assert!(
        uploads(&r, sid).len() <= 1,
        "one copy at most: {:?}",
        uploads(&r, sid)
    );
    assert_eq!(messages(&r, sid), 0);
}

/// A delivered share's id outlives the daily retention's 24 hours: a resend 25 days later is
/// answered as done and not delivered again; after 30 days the id is forgotten.
#[tokio::test]
async fn a_delivered_id_is_kept_30_days() {
    let r = rig().await;
    let sid = r.chat().await;
    let p = share(sid, Id::new(), "keep me", &[("a.txt", b"a")], 64);
    let (_, out) = r.send(&p).await;
    assert_eq!((&out["done"], &out["dup"]), (&json!(true), &json!(false)));
    for _ in 0..100 {
        if messages(&r, sid) == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(messages(&r, sid), 1, "delivered once");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    const DAY: i64 = 86_400_000;
    let rows = |c: &rusqlite::Connection| {
        Ok(c.query_row("SELECT COUNT(*) FROM ops", [], |r| r.get::<_, i64>(0))?)
    };

    r.d.store.retain(now + 25 * DAY).unwrap();
    assert_eq!(r.d.store.read(rows).unwrap(), 1, "kept after 25 days");
    let (code, out) = r.piece(Some(TOKEN), &p[0].0, &p[0].1).await;
    assert_eq!(code, 200, "{out}");
    assert_eq!((&out["done"], &out["dup"]), (&json!(true), &json!(true)));
    assert_eq!(messages(&r, sid), 1, "not delivered twice");

    r.d.store.retain(now + 31 * DAY).unwrap();
    assert_eq!(r.d.store.read(rows).unwrap(), 0, "gone after 31 days");
}

/// Sixteen small pieces at the same time all fit the box's 64 places, and the share arrives once.
#[tokio::test]
async fn sixteen_small_pieces_at_once_all_pass() {
    let r = rig().await;
    let sid = r.chat().await;
    let p = share(sid, Id::new(), "", &[("a.bin", b"0123456789abcdef")], 1);
    assert_eq!(p.len(), 16);
    let answers =
        futures::future::join_all(p.iter().map(|(m, b)| r.piece(Some(TOKEN), m, b))).await;
    assert!(answers.iter().all(|(code, _)| *code == 200), "{answers:?}");
    assert_eq!(
        answers
            .iter()
            .filter(|(_, out)| out["done"] == json!(true) && out["dup"] == json!(false))
            .count(),
        1,
        "handed over once"
    );
    for _ in 0..100 {
        if messages(&r, sid) == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(messages(&r, sid), 1);
}
