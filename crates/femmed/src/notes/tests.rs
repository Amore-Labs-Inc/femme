//! The calls under `/api/notes` over a whole daemon.

use std::sync::Arc;
use std::time::Instant;

use femme_proto::state::{Agent, Attention, Mode, Session, SessionStatus};
use femme_proto::Id;

use super::*;
use crate::config::Config;

struct Box {
    d: Arc<Daemon>,
    _dir: tempfile::TempDir,
}

const A: &str = "01KD0000000000000000000001";
const B: &str = "01KD0000000000000000000002";

impl Box {
    fn new() -> Box {
        let mut dir = tempfile::Builder::new();
        let dir = dir.prefix("femmed-n-").tempdir_in("/tmp").unwrap();
        let home = dir.path().display().to_string();
        let mut cfg = Config::from_vars([("HOME".to_string(), home)]);
        cfg.state_dir = dir.path().join("state");
        cfg.runtime_dir = dir.path().join("rt");
        Box {
            d: Daemon::open(cfg).unwrap(),
            _dir: dir,
        }
    }

    /// A chat called `label`, on the conversation `talk`, started by `parent`.
    fn chat(&self, label: &str, talk: Option<&str>, parent: Option<Sid>) -> Sid {
        let session = Session {
            id: Id(0),
            handle: String::new(),
            rev: 0,
            name: None,
            owner: "board".into(),
            agent: Agent::Claude,
            mode: Mode::Headless,
            cwd: "/".into(),
            label: Some(label.into()),
            agent_sid: talk.map(str::to_owned),
            model: None,
            status: SessionStatus::Idle,
            attention: Attention::None,
            created: 0,
            closed: None,
            permission: None,
            context: None,
            effort: None,
            goal: None,
            bg_tasks: Vec::new(),
            parent,
        };
        self.d
            .write(|tx, _| Ok(tx.insert_session(&session)?.id))
            .unwrap()
    }

    fn close(&self, sid: Sid) {
        self.d.update(sid, |s| s.closed = Some(1)).unwrap();
    }

    /// Seats `sid` at seat `n` of `person`.
    fn seat(&self, person: &str, n: usize, sid: Sid) {
        self.d.org.change(|st| {
            let p = st.people.iter_mut().find(|p| p.id == person).unwrap();
            p.seats[n].sid = Some(sid);
        });
    }

    async fn ask(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let body = match body {
            Value::Null => String::new(),
            v => v.to_string(),
        };
        let path = format!("/api/notes{path}");
        let (status, said) = call(&self.d, method, &path, &body).await;
        (status, serde_json::from_str(&said).unwrap())
    }

    async fn get(&self, path: &str) -> Value {
        let (status, v) = self.ask("GET", path, Value::Null).await;
        assert_eq!(status, 200, "{path}: {v}");
        v
    }

    async fn make(&self, id: &str, place: (&str, &str), body: &str) -> Value {
        let mut v = json!({ "id": id, "body": body });
        v[place.0] = json!(place.1);
        let (status, v) = self.ask("POST", "", v).await;
        assert_eq!(status, 200, "{v}");
        v["note"].clone()
    }

    async fn save(&self, id: &str, body: &str, over: &Value, base: Option<&str>) -> (u16, Value) {
        let v = json!({ "body": body, "base_rev": over["rev"], "base": base });
        self.ask("PATCH", &format!("/{id}"), v).await
    }
}

fn titles(notes: &Value) -> Vec<&str> {
    let all = notes.as_array().unwrap().iter();
    all.map(|n| n["title"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn a_chat_shows_its_own_notes_and_its_managers_and_a_pair_is_one() {
    let b = Box::new();
    let (opus, astra) = (b.chat("opus", None, None), b.chat("astra", None, None));
    b.seat("femme", 0, opus);
    b.seat("femme", 1, astra);
    let desk = b.chat("desk", None, None);
    b.seat("desk", 0, desk);
    let worker = b.chat("worker", None, Some(opus));
    let helper = b.chat("helper", None, Some(worker));
    let filed = b.chat("filed", None, None);
    let on_its_own = b.chat("stray", None, None);
    let file = |st: &mut crate::org::State| st.filed.insert(filed, "desk".into());
    b.d.org.change(file);

    let sid = |s: Sid| s.to_string();
    b.make(A, ("chat", &sid(astra)), "of the pair").await;
    b.make(B, ("chat", &sid(desk)), "of the desk").await;
    b.make("worker-note", ("chat", &sid(worker)), "of the worker")
        .await;
    b.make("stray-note", ("scope", &format!("chat:{on_its_own}")), "x")
        .await;

    for lead in [opus, astra] {
        let v = b.get(&format!("?chat={lead}")).await;
        assert_eq!((&v["v"], &v["scope"]), (&json!(1), &json!("org:femme")));
        assert_eq!(titles(&v["notes"]), ["of the pair"]);
        assert_eq!(v["manager"], Value::Null, "nor its workers'");
        assert_eq!(v["scopes"]["org:femme"]["person"], "femme");
        assert_eq!(v["scopes"].as_object().unwrap().len(), 1);
    }
    let v = b.get(&format!("?chat={worker}")).await;
    assert_eq!(v["scope"], json!(format!("chat:{worker}")));
    assert_eq!(titles(&v["notes"]), ["of the worker"]);
    assert_eq!(v["manager"]["scope"], "org:femme");
    assert_eq!(titles(&v["manager"]["notes"]), ["of the pair"]);
    let own = &v["scopes"][format!("chat:{worker}")];
    let named = json!({"kind": "chat", "title": "worker", "sid": sid(worker), "open": true});
    assert_eq!(own, &named);
    // through its parents, and by its filing
    let v = b.get(&format!("?chat={helper}")).await;
    assert_eq!(titles(&v["notes"]), [""; 0]);
    assert_eq!(titles(&v["manager"]["notes"]), ["of the pair"]);
    let v = b.get(&format!("?scope=chat:{filed}")).await;
    assert_eq!(titles(&v["manager"]["notes"]), ["of the desk"]);
    let v = b.get(&format!("?chat={on_its_own}")).await;
    assert_eq!(v["manager"], Value::Null);

    // another chat, on another model, in the desk's seat: the notes are there
    b.seat("desk", 0, b.chat("desk again", None, None));
    let v = b.get("?scope=org:desk").await;
    assert_eq!(titles(&v["notes"]), ["of the desk"]);

    let v = b.get("?all=1").await;
    let all = ["x", "of the worker", "of the desk", "of the pair"];
    assert_eq!(titles(&v["notes"]), all, "newest change first");
    assert_eq!(v["scopes"].as_object().unwrap().len(), 4);
}

#[tokio::test]
async fn a_resumed_conversation_keeps_its_notes_and_a_closed_chat_too() {
    let b = Box::new();
    let first = b.chat("first", Some("talk-1"), None);
    b.make(A, ("chat", &first.to_string()), "from before").await;
    // two chats on one conversation, both open, are two chats
    let second = b.chat("second", Some("talk-1"), None);
    let of_second = format!("?chat={second}");
    assert_eq!(titles(&b.get(&of_second).await["notes"]), [""; 0]);
    b.close(first);
    b.make(B, ("chat", &second.to_string()), "from now").await;
    let v = b.get(&of_second).await;
    assert_eq!(v["scope"], json!(format!("chat:{second}")));
    assert_eq!(titles(&v["notes"]), ["from now", "from before"]);
    assert_eq!(v["scopes"][format!("chat:{first}")]["open"], false);
    assert_eq!(titles(&b.get("?all=1").await["notes"]).len(), 2);
    assert_eq!(b.get(&format!("?chat={first}")).await["rev"], v["rev"]);
}

#[tokio::test]
async fn a_search_wants_all_the_words_in_any_case_and_without_dots() {
    let b = Box::new();
    b.make(A, ("scope", "org:desk"), "Değişiklik\nIşık açık kalsın")
        .await;
    b.make(B, ("scope", "org:femme"), "Launch\n- [x] the isik")
        .await;
    let found = |q: &'static str| {
        let path = format!("?all=1&q={q}");
        let b = &b;
        async move {
            let v = b.get(&path).await;
            let n = titles(&v["notes"]).into_iter().map(str::to_owned);
            n.collect::<Vec<_>>()
        }
    };
    assert_eq!(found("degisiklik+ACIK").await, ["Değişiklik"]);
    assert_eq!(found("I%C5%9EIK").await, ["Launch", "Değişiklik"]);
    assert_eq!(found("%C4%B0SIK%20launch").await, ["Launch"]);
    assert_eq!(found("nothing").await, [""; 0]);
    let v = b.get("?scope=org:desk&q=kalsin").await;
    assert_eq!(v["notes"][0]["snippet"], "Işık açık kalsın");
    assert_eq!(b.get("?scope=org:desk&q=launch").await["notes"], json!([]));
}

#[tokio::test]
async fn a_note_is_made_once_whatever_is_sent_again() {
    let b = Box::new();
    let made = b.make(A, ("scope", "org:desk"), "# One\ntext").await;
    assert_eq!(
        (&made["title"], &made["body"]),
        (&json!("One"), &json!("# One\ntext"))
    );
    assert_eq!(
        (&made["scope"], &made["deleted"]),
        (&json!("org:desk"), &Value::Null)
    );
    assert_eq!(b.make(A, ("scope", "org:desk"), "# One\ntext").await, made);
    // another text, or another place: what there is, not changed
    assert_eq!(b.make(A, ("scope", "org:femme"), "two").await, made);
    b.ask("DELETE", &format!("/{A}"), Value::Null).await;
    let gone = b.make(A, ("scope", "org:desk"), "# One\ntext").await;
    assert!(gone["deleted"].is_i64());
    // without an id the daemon chooses one
    let (_, v) = b
        .ask("POST", "", json!({ "scope": "org:desk", "body": "" }))
        .await;
    assert_eq!(v["note"]["id"].as_str().unwrap().len(), 26);
}

#[tokio::test]
async fn a_note_made_as_a_deleted_one_is_in_no_list_but_theirs() {
    let b = Box::new();
    let v = json!({ "id": A, "scope": "org:desk", "body": "Old\ntext", "deleted": true });
    let (status, made) = b.ask("POST", "", v.clone()).await;
    assert_eq!((status, made["note"]["deleted"].is_i64()), (200, true));
    assert_eq!(b.ask("POST", "", v).await.1, made, "sent again");
    assert!(titles(&b.get("?all=1").await["notes"]).is_empty());
    assert!(titles(&b.get("?scope=org:desk").await["notes"]).is_empty());
    assert_eq!(titles(&b.get("?deleted=1").await["notes"]), ["Old"]);
    let feed = b.get("/changes?since=0").await;
    assert!(feed["notes"][0]["deleted"].is_i64());
    let (_, back) = b.ask("POST", &format!("/{A}/restore"), Value::Null).await;
    assert_eq!(back["note"]["body"], "Old\ntext");
    // of a manager that is no more: it is put away all the same, and a usual one is not made there
    let mut left =
        json!({ "id": "01KD0000000000000000000003", "scope": "org:nobody", "body": "Left" });
    assert_eq!(b.ask("POST", "", left.clone()).await.0, 404);
    left["deleted"] = json!(true);
    assert_eq!(b.ask("POST", "", left).await.0, 200);
    let gone = b.get("?deleted=1").await;
    assert_eq!(titles(&gone["notes"]), ["Left"]);
    assert!(gone["scopes"].is_object());
    // only `true` is
    let usual = json!({ "id": B, "scope": "org:desk", "body": "New", "deleted": null });
    b.ask("POST", "", usual).await;
    assert_eq!(
        b.get(&format!("/{B}")).await["note"]["deleted"],
        Value::Null
    );
}

#[tokio::test]
async fn a_save_is_stored_merged_or_refused() {
    let b = Box::new();
    let first = b.make(A, ("scope", "org:desk"), "a\nb").await;
    let (status, v) = b.save(A, "a\nb\nmine", &first, None).await;
    assert_eq!((status, &v["merged"]), (200, &json!(false)));
    let now = v["note"].clone();
    assert!(now["rev"].as_u64() > first["rev"].as_u64());

    // the same again is no change, whatever it was typed over
    let (_, v) = b.save(A, "a\nb\nmine", &first, None).await;
    assert_eq!((&v["note"], &v["merged"]), (&now, &json!(false)));

    // over an older one: refused as it is, merged with what it was typed over
    let (status, v) = b.save(A, "A\nb", &first, None).await;
    assert_eq!((status, &v["note"]), (409, &now));
    assert!(v["error"].is_string());
    let (status, v) = b.save(A, "A\nb", &first, Some("a\nb")).await;
    assert_eq!((status, &v["merged"]), (200, &json!(true)));
    assert_eq!(v["note"]["body"], "A\nb\nmine");
    // nothing typed: what there is
    let merged = v["note"].clone();
    let (_, v) = b.save(A, "a\nb", &first, Some("a\nb")).await;
    assert_eq!((&v["note"], &v["merged"]), (&merged, &json!(true)));
}

#[tokio::test]
async fn a_deleted_note_comes_back_when_somebody_still_writes_in_it() {
    let b = Box::new();
    let made = b.make(A, ("scope", "org:desk"), "a").await;
    let (_, v) = b.save(A, "a\nb", &made, None).await;
    let now = v["note"].clone();
    // it says something this one has not seen
    let old = format!("/{A}?base_rev={}", made["rev"]);
    let (status, v) = b.ask("DELETE", &old, Value::Null).await;
    assert_eq!((status, &v["note"]), (409, &now));
    let path = format!("/{A}?base_rev={}", now["rev"]);
    let (status, v) = b.ask("DELETE", &path, Value::Null).await;
    assert_eq!(status, 200);
    let gone = v["note"].clone();
    assert!(gone["deleted"].is_i64() && gone["body"] == "a\nb");
    assert_eq!(b.get("?all=1").await["notes"], json!([]));
    assert_eq!(b.get(&format!("/{A}")).await["note"], gone);
    // again: it is gone already
    let (status, v) = b.ask("DELETE", &old, Value::Null).await;
    assert_eq!((status, &v["note"]), (200, &gone));

    // a late save of what it said does not bring it back, a new line does
    let (_, v) = b.save(A, "a\nb", &made, Some("a")).await;
    assert_eq!(v["note"], gone);
    let (_, v) = b.save(A, "a\nb", &now, Some("a\nb")).await;
    assert_eq!(v["note"], gone);
    let (status, v) = b.save(A, "a\nb\nc", &now, Some("a\nb")).await;
    assert_eq!((status, &v["note"]["deleted"]), (200, &Value::Null));
    assert_eq!(v["note"]["body"], "a\nb\nc");

    b.ask("DELETE", &format!("/{A}"), Value::Null).await;
    let (_, v) = b.ask("POST", &format!("/{A}/restore"), Value::Null).await;
    assert_eq!(titles(&json!([v["note"]])), ["a"]);
    assert_eq!(v["note"]["deleted"], Value::Null);
    let (_, again) = b.ask("POST", &format!("/{A}/restore"), Value::Null).await;
    assert_eq!(again, v);
}

#[tokio::test]
async fn the_feed_comes_in_pages_and_has_the_deleted_ones() {
    let b = Box::new();
    let long = "x".repeat(200 << 10);
    for n in 0..5 {
        b.make(
            &format!("note-{n:04}"),
            ("scope", "org:desk"),
            &format!("{n}\n{long}"),
        )
        .await;
    }
    b.ask("DELETE", "/note-0000", Value::Null).await;
    let (mut since, mut got, mut pages) = (0, Vec::new(), 0);
    loop {
        let v = b.get(&format!("/changes?since={since}")).await;
        assert!(v.to_string().len() < 600 << 10);
        for n in v["notes"].as_array().unwrap() {
            got.push((n["title"].clone(), n["deleted"].is_i64()));
        }
        since = v["rev"].as_u64().unwrap();
        pages += 1;
        if v["more"] == false {
            break;
        }
    }
    let row = |n: usize, gone| (json!(n.to_string()), gone);
    let all = [
        row(1, false),
        row(2, false),
        row(3, false),
        row(4, false),
        row(0, true),
    ];
    assert_eq!((got, pages), (all.to_vec(), 3));
    let v = b.get(&format!("/changes?since={since}")).await;
    assert_eq!(v, json!({ "rev": since, "notes": [], "more": false }));
}

#[tokio::test]
async fn a_question_is_held_until_a_note_changes() {
    let b = Box::new();
    let made = b.make(A, ("scope", "org:desk"), "a").await;
    let rev = &made["rev"];
    // one that is behind is answered at once
    let started = Instant::now();
    b.get("?all=1&since=0&wait=20").await;
    assert!(started.elapsed() < Duration::from_secs(5));
    // nothing new: the same after the wait
    let v = b.get(&format!("/changes?since={rev}&wait=1")).await;
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert_eq!((&v["rev"], &v["notes"]), (rev, &json!([])));

    let started = Instant::now();
    let paths = [
        format!("?all=1&since={rev}&wait=20"),
        format!("/changes?since={rev}&wait=20"),
    ];
    let saves = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        // no change wakes nobody
        b.save(A, "a", &made, None).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        b.save(A, "b", &made, None).await
    };
    let (list, feed, _) = tokio::join!(b.get(&paths[0]), b.get(&paths[1]), saves);
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(600) && took < Duration::from_secs(10));
    assert_eq!(titles(&list["notes"]), ["b"]);
    assert_eq!(titles(&feed["notes"]), ["b"]);
    assert_eq!(list["rev"], feed["rev"]);
}

#[tokio::test]
async fn the_newest_rev_is_known_after_a_restart() {
    let b = Box::new();
    let made = b.make(A, ("scope", "org:desk"), "a").await;
    let again = Daemon::open(b.d.cfg.clone()).unwrap();
    assert_eq!(json!(*again.notes.0.borrow()), made["rev"]);
}

#[tokio::test]
async fn what_makes_no_sense_is_refused() {
    let b = Box::new();
    let nobody = Sid::new();
    let new = |v: Value| ("POST", "".to_owned(), v);
    let long = "x".repeat(TEXT_MAX + 1);
    b.make(A, ("scope", "org:desk"), "a").await;
    let patch = |v: Value| ("PATCH", format!("/{A}"), v);
    let get = |p: &str| ("GET", p.to_owned(), Value::Null);
    let here = "org:desk";
    let asked = [
        (404, get(&format!("?chat={nobody}"))),
        (404, get("?scope=org:nobody")),
        (404, get(&format!("?scope=chat:{nobody}"))),
        (400, get("?chat=x")),
        (400, get("?scope=x")),
        (400, get("")),
        (400, get("?all=1&scope=org:desk")),
        (400, get("/changes")),
        (400, get("/changes?since=x")),
        (404, get("/01KD0000000000000000000009")),
        (404, get(&format!("/{A}/restore"))),
        (404, new(json!({ "chat": nobody.to_string(), "body": "" }))),
        (400, new(json!({ "scope": here }))),
        (400, new(json!({ "scope": here, "body": 1 }))),
        (400, new(json!({ "body": "" }))),
        (
            400,
            new(json!({ "scope": here, "id": "short", "body": "" })),
        ),
        (
            400,
            new(json!({ "scope": here, "id": "a/b/c/d/e/f", "body": "" })),
        ),
        (
            400,
            new(json!({ "scope": here, "id": 12345678, "body": "" })),
        ),
        (400, new(Value::Null)),
        (413, new(json!({ "scope": here, "body": long }))),
        (400, patch(json!({ "body": "x" }))),
        (400, patch(json!({ "base_rev": 1 }))),
        (
            413,
            patch(json!({ "body": "x", "base": long.repeat(2), "base_rev": 1 })),
        ),
        (
            404,
            (
                "PATCH",
                "/01KD0000000000000000000009".into(),
                json!({ "body": "x", "base_rev": 1 }),
            ),
        ),
        (400, ("DELETE", format!("/{A}?base_rev=x"), Value::Null)),
        (
            404,
            ("DELETE", "/01KD0000000000000000000009".into(), Value::Null),
        ),
        (404, ("DELETE", "".into(), Value::Null)),
        (404, ("PUT", format!("/{A}"), json!({}))),
    ];
    for (status, (method, path, body)) in asked {
        let (got, v) = b.ask(method, &path, body).await;
        assert_eq!(got, status, "{method} {path}: {v}");
        assert!(v["error"].is_string(), "{method} {path}: {v}");
    }
    assert_eq!(b.get(&format!("/{A}")).await["note"]["body"], "a");
    let most = json!({ "scope": here, "body": "x".repeat(TEXT_MAX) });
    assert_eq!(b.ask("POST", "", most).await.0, 200);
}

#[tokio::test]
async fn a_note_merged_past_the_limit_can_still_be_made_shorter() {
    let b = Box::new();
    let sid = b.chat("work", None, None);
    let made = b.make(A, ("chat", &sid.to_string()), "T").await;
    let long = |c: &str| format!("T\n{}", c.repeat(TEXT_MAX - 2));
    assert_eq!(b.save(A, &long("a"), &made, Some("T")).await.0, 200);
    assert_eq!(b.save(A, &long("b"), &made, Some("T")).await.0, 200);
    let now = b.get(&format!("/{A}")).await["note"].clone();
    let text = now["body"].as_str().unwrap();
    assert!(text.len() > TEXT_MAX);
    let (status, v) = b.save(A, "T\nshort", &now, Some(text)).await;
    assert_eq!((status, &v["note"]["body"]), (200, &json!("T\nshort")));
}

#[test]
fn only_its_own_paths_are_the_notes_and_a_save_is_no_use() {
    assert!(is_ours("/api/notes") && is_ours("/api/notes?all=1") && is_ours("/api/notes/x"));
    assert!(!is_ours("/api/notesx"));
    assert_eq!(feature("POST", "/api/notes"), Some("notes: new"));
    assert_eq!(
        feature("post", "/api/notes/x/restore"),
        Some("notes: restore")
    );
    assert_eq!(
        feature("DELETE", "/api/notes/x?base_rev=1"),
        Some("notes: delete")
    );
    assert_eq!(feature("PATCH", "/api/notes/x"), None);
    assert_eq!(feature("GET", "/api/notes"), None);
    assert_eq!(decoded("a%20b+c%C5%9f%2"), "a b cş%2");
}

#[tokio::test]
async fn a_line_ends_one_way_whoever_wrote_it() {
    let b = Box::new();
    let made = b.make(A, ("scope", "org:desk"), "T\r\none\rtwo\r\n").await;
    assert_eq!(made["body"], "T\none\ntwo\n");
    // the base too: what was not typed is no change, and a merge doubles nothing
    let (_, v) = b.save(A, "T\none\ntwo\nmore", &made, None).await;
    let theirs = "T\r\none!\r\ntwo\r\n";
    let (_, v) = match v["note"]["rev"] != made["rev"] {
        true => b.save(A, theirs, &made, Some("T\r\none\r\ntwo\r\n")).await,
        false => panic!("{v}"),
    };
    assert_eq!(v["note"]["body"], "T\none!\ntwo\nmore");

    // one that is stored with them, from before: no line of it stands twice
    let old =
        b.d.store
            .write(|tx| tx.note_create(B, "org:desk", "T\r\none\r\ntwo"))
            .unwrap();
    let over = json!({ "rev": old.rev - 1 });
    let (_, v) = b.save(B, "T\none\ntwo!", &over, Some("T\none\ntwo")).await;
    assert_eq!(v["note"]["body"], "T\none\ntwo!");
}

#[tokio::test]
async fn what_was_deleted_lately_is_listed_and_older_ones_are_only_kept() {
    let b = Box::new();
    let old = "01KD0000000000000000000003";
    let empty = "01KD0000000000000000000004";
    b.make(A, ("scope", "org:desk"), "Launch\nask Dora").await;
    b.make(B, ("scope", "org:femme"), "Packing").await;
    b.make(old, ("scope", "org:desk"), "Old").await;
    b.make(empty, ("scope", "org:desk"), " \n").await;
    assert_eq!(b.get("?deleted=1").await["notes"], json!([]));
    for id in [B, A, old, empty] {
        b.ask("DELETE", &format!("/{id}"), Value::Null).await;
    }
    let at = femme_store::now_ms() - DELETED_FOR_MS;
    b.d.store
        .write(|tx| {
            let sql = "UPDATE notes SET deleted = ?2 WHERE id = ?1";
            tx.execute(sql, rusqlite::params![old, at - 60_000])?;
            Ok(tx.execute(sql, rusqlite::params![B, at + 60_000])?)
        })
        .unwrap();
    let v = b.get("?deleted=1").await;
    assert_eq!(titles(&v["notes"]), ["Launch", "Packing"]);
    assert!(v["notes"][0]["deleted"].is_i64() && v["rev"].is_u64());
    assert_eq!(v["scopes"]["org:femme"]["title"], "FEMME");
    assert_eq!(
        titles(&b.get("?deleted=1&q=dora").await["notes"]),
        ["Launch"]
    );
    assert_eq!(
        b.get(&format!("/{old}")).await["note"]["body"],
        "Old",
        "kept"
    );

    b.ask("POST", &format!("/{A}/restore"), Value::Null).await;
    assert_eq!(titles(&b.get("?deleted=1").await["notes"]), ["Packing"]);
    assert_eq!(titles(&b.get("?all=1").await["notes"]), ["Launch"]);
    let (status, _) = b.ask("GET", "?all=1&deleted=1", Value::Null).await;
    assert_eq!(status, 400);
}
