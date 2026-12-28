//! `repos` and `find`: which repositories a chat works in, and what a word of a message is.

use femme_proto::state::{
    Agent, Attention, Item, ItemKind, ItemStatus, Mode, Session, SessionStatus,
};
use femme_proto::Id;

use super::*;
use crate::code::find::names;
use crate::code::repos::{State, Tops};

impl Box {
    pub(super) fn chat(&self, label: &str, cwd: &Path, parent: Option<Sid>) -> Sid {
        let session = Session {
            id: Id(0),
            handle: String::new(),
            rev: 0,
            name: None,
            owner: "board".into(),
            agent: Agent::Claude,
            mode: Mode::Headless,
            cwd: cwd.display().to_string(),
            label: Some(label.into()),
            agent_sid: None,
            model: None,
            status: SessionStatus::Idle,
            attention: Attention::None,
            created: 1,
            closed: None,
            permission: None,
            context: None,
            effort: None,
            goal: None,
            bg_tasks: Vec::new(),
            parent,
        };
        let made = self.d.write(|tx, _| Ok(tx.insert_session(&session)?.id));
        made.unwrap()
    }

    /// A tool call of `sid` at `ts`.
    pub(super) fn calls(&self, sid: Sid, ts: i64, input: Value) {
        let body = json!({ "name": "Bash", "input": input, "call_id": "c" });
        let item = Item {
            sid,
            item_id: ulid::Ulid::generate().to_string(),
            seq: 0,
            rev: 0,
            kind: ItemKind::ToolCall,
            status: ItemStatus::Completed,
            preview: String::new(),
            body: Some(body.to_string()),
            blob_hash: None,
            ts,
            parent: None,
        };
        self.d.write(|tx, _| tx.put_item(&item)).unwrap();
    }

    fn seat(&self, person: &str, sid: Sid) {
        self.d.org.change(|st| {
            let p = st.people.iter_mut().find(|p| p.id == person).unwrap();
            p.seats[0].sid = Some(sid);
        });
    }

    pub(super) fn close(&self, sid: Sid) {
        self.d.update(sid, |s| s.closed = Some(9)).unwrap();
    }

    /// `name chat own` of each repository.
    async fn works(&self, sid: Sid) -> Vec<String> {
        let v = self.good("repos", &[("sid", &sid.to_string())]).await;
        let all = v["repos"].as_array().unwrap().iter();
        let s = |v: &Value| v.as_str().unwrap().to_owned();
        all.map(|r| format!("{} {} {}", s(&r["name"]), s(&r["chat"]), r["own"]))
            .collect()
    }
}

#[tokio::test]
async fn a_chat_works_where_its_calls_say_more_than_where_it_was_started() {
    let b = Box::new();
    let (started, works, once) = (b.repo("started"), b.repo("my work"), b.repo("once"));
    b.repo("only-written-about");
    works.write("src/a.rs", "a\n");
    let head = works.commit("first");
    works.write("new.rs", "n\n");
    let sid = b.chat("worker", &started.0, None);
    b.calls(sid, 5, json!({ "command": "ls ~/once/x; cat /etc/passwd" }));
    let file = works.at("src/a.rs");
    b.calls(
        sid,
        6,
        json!({ "file_path": file, "content": "see ~/only-written-about/x" }),
    );
    // long enough to be kept elsewhere than in the row
    let long = format!("cd \"$HOME/my work\" && true {}", "x".repeat(9000));
    b.calls(sid, 7, json!({ "command": long }));
    let expect = [
        "my work worker true",
        "started worker true",
        "once worker true",
    ];
    assert_eq!(b.works(sid).await, expect);

    let v = b.good("repos", &[("sid", &sid.to_string())]).await;
    let r = &v["repos"][0];
    let expect = json!({
        "root": works.root(), "name": "my work", "branch": "main", "head": head, "base": null,
        "dirty": 1, "sid": sid.to_string(), "chat": "worker", "own": true, "at": 7,
    });
    assert_eq!(*r, expect);
    // no commit yet
    assert!(v["repos"][1]["head"].is_null() && v["repos"][1]["branch"] == "main");
    drop(once);
    assert_eq!(b.status("repos", &[("sid", "x")]).await, 400);
    assert_eq!(
        b.status("repos", &[("sid", &Id::new().to_string())]).await,
        404
    );
}

#[tokio::test]
async fn a_branch_a_detached_head_and_what_they_are_compared_with() {
    let b = Box::new();
    let up = b.repo("up");
    up.write("a", "a\n");
    up.commit("a");
    let r = Repo(b.home.join("r"));
    up.git(&["clone", "-q", up.root(), r.root()]);
    let sid = b.chat("c", &r.at("no/such/folder"), None);
    let one = |v: Value| v["repos"][0].clone();
    let ask = sid.to_string();
    let v = one(b.good("repos", &[("sid", &ask)]).await);
    assert_eq!(
        (&v["branch"], &v["base"]),
        (&json!("main"), &json!("origin/main"))
    );
    r.git(&["checkout", "-q", "--detach"]);
    let v = one(b.good("repos", &[("sid", &ask)]).await);
    assert!(v["branch"].is_null() && v["base"] == "origin/main");
}

#[tokio::test]
async fn a_manager_shows_its_workers_repositories_the_last_at_work_first() {
    let b = Box::new();
    let names = ["one", "two", "three", "done", "strange"];
    let [one, two, three, done, strange] = names.map(|n| b.repo(n));
    let seat_dir = b.repo("org/desk/a");
    let desk = b.chat("desk", &seat_dir.0, None);
    b.seat("desk", desk);
    let first = b.chat("first", &one.0, Some(desk));
    let filed = b.chat("filed", &two.0, None);
    b.d.org.change(|st| st.filed.insert(filed, "desk".into()));
    let ended = b.chat("ended", &done.0, Some(desk));
    let below = b.chat("below", &three.0, Some(ended));
    b.chat("stranger", &strange.0, None);
    b.close(ended);
    b.calls(first, 10, json!({ "command": "ls" }));
    b.calls(filed, 30, json!({ "command": "ls" }));
    b.calls(below, 20, json!({ "command": "ls ~/one" }));
    // a repository is the chat's that worked in it last
    let expect = ["two filed false", "one below false", "three below false"];
    let mut works = b.works(desk).await;
    works[1..].sort();
    assert_eq!(works, expect);
    // any chat has those it started, itself first
    assert_eq!(b.works(first).await, ["one first true"]);

    for sid in [first, filed, below] {
        b.close(sid);
    }
    // all are done: the closed ones are better than nothing
    let mut works = b.works(desk).await;
    works.sort();
    let expect = [
        "done ended false",
        "one below false",
        "three below false",
        "two filed false",
    ];
    assert_eq!(works, expect);
}

#[tokio::test]
async fn three_repositories_of_a_chat_and_twelve_in_all() {
    let b = Box::new();
    let lead = b.chat("lead", &b.home, None);
    for w in 0..6 {
        let worker = b.chat(&format!("w{w}"), &b.home, Some(lead));
        for n in 0..5 {
            b.repo(&format!("r{w}-{n}"));
            let command = format!("ls ~/r{w}-{n}");
            b.calls(worker, 100 + w, json!({ "command": command }));
        }
    }
    let works = b.works(lead).await;
    assert_eq!(works.len(), 12);
    assert_eq!(
        works[..4],
        [
            "r5-4 w5 false",
            "r5-3 w5 false",
            "r5-2 w5 false",
            "r4-4 w4 false"
        ]
    );
}

#[tokio::test]
async fn a_word_of_a_message_is_a_file_or_a_commit() {
    let b = Box::new();
    let (r, second) = (b.repo("r"), b.repo("second"));
    r.write("src/config.go", "x\n");
    r.write("a/mod.rs", "x\n");
    r.write("b/mod.rs", "x\n");
    r.write("odd:12", "x\n");
    let hash = r.commit("first");
    r.write("src/fresh.go", "x\n");
    second.write("only/there.md", "x\n");
    second.commit("first");
    let sid = b.chat("c", &r.0, None).to_string();
    let worker = b.chat("w", &second.0, Some(sid.parse().unwrap()));
    let _ = worker;
    let find = |text: String| {
        let (b, sid) = (&b, &sid);
        async move { b.get("find", &[("sid", sid), ("text", &text)]).await }
    };
    let root = r.root();
    let hits = [
        ("src/config.go".to_owned(), "src/config.go", None),
        ("./src/config.go:7".to_owned(), "src/config.go", Some(7)),
        ("config.go:3-9".to_owned(), "src/config.go", Some(3)),
        ("config.go:3:14".to_owned(), "src/config.go", Some(3)),
        ("fresh.go".to_owned(), "src/fresh.go", None),
        ("odd:12".to_owned(), "odd:12", None),
        (format!("{root}/a/mod.rs:2"), "a/mod.rs", Some(2)),
        (format!("file://{root}/a/mod%2Ers"), "a/mod.rs", None),
        ("~/r/b/mod.rs".to_owned(), "b/mod.rs", None),
    ];
    for (text, path, line) in hits.clone() {
        let expect = json!({ "kind": "file", "root": root, "path": path, "line": line });
        assert_eq!(find(text.clone()).await, (200, expect), "{text}");
    }
    let (_, v) = find("there.md".into()).await;
    assert_eq!(v["root"], second.root());
    let (_, v) = find(hash[..8].to_owned()).await;
    assert_eq!(v, json!({ "kind": "commit", "root": root, "hash": hash }));
    // two of that name, none, a folder, out of home, out of the repository
    let none = [
        "mod.rs",
        "nothing.rs",
        "src",
        "/etc/passwd",
        "../r/a/mod.rs",
        "deadbeef",
    ];
    for text in none {
        assert_eq!(find(text.into()).await.0, 404, "{text}");
    }
    // the same words all at once: those that are found, and no other
    let mut there: Vec<&str> = hits.iter().map(|(text, ..)| text.as_str()).collect();
    there.extend(["there.md", &hash[..8], &hash]);
    let all: Vec<&str> = there.iter().chain(&none).copied().collect();
    let body = json!({ "sid": sid, "names": all }).to_string();
    let (status, v) = b.ask("POST", "names", &body).await;
    let found = v["there"].as_array().unwrap().iter();
    let mut found: Vec<&str> = found.map(|w| w.as_str().unwrap()).collect();
    found.sort_unstable();
    there.sort_unstable();
    assert_eq!((status, found), (200, there));

    // One screenful after the other does not read every repository again. By its whole path a new file
    // is there at once, and a click finds it either way.
    r.write("src/later.go", "x\n");
    let body = json!({ "sid": sid, "names": ["later.go", "src/later.go"] }).to_string();
    let (_, v) = b.ask("POST", "names", &body).await;
    assert_eq!(v["there"], json!(["src/later.go"]));
    let (status, v) = find("later.go".into()).await;
    assert_eq!((status, &v["path"]), (200, &json!("src/later.go")));
}

#[test]
fn a_line_at_the_end_of_a_name() {
    let own = |s: &str| (s.to_owned(), None);
    assert_eq!(names("a.rs"), [own("a.rs")]);
    assert_eq!(
        names("a.rs:4-8"),
        [own("a.rs:4-8"), ("a.rs".into(), Some(4))]
    );
    assert_eq!(names("a::b"), [own("a::b")]);
    assert_eq!(names("a:0")[1], ("a".into(), None));
}

#[test]
fn a_status_is_read_field_by_field() {
    let head = "0123456789012345678901234567890123456789";
    let out = format!(
        "# branch.oid {head}\0# branch.head a/b\0\
         1 .M N... 100644 100644 100644 {head} {head} a b\nc\0\
         2 R. N... 100644 100644 100644 {head} {head} R100 new name\0? old name\0\
         u UU N... 100644 100644 100644 100644 {head} {head} {head} both sides\0\
         ? un tracked\0? nested/\0"
    );
    let s = State::read(out.as_bytes());
    assert_eq!(
        (s.head.as_deref(), s.branch.as_deref()),
        (Some(head), Some("a/b"))
    );
    assert_eq!(
        s.changed,
        ["a b\nc", "new name", "both sides", "un tracked"]
    );
    let s = State::read(b"# branch.oid (initial)\0# branch.head (detached)\0");
    assert_eq!(s, State::default());
}

#[test]
fn the_paths_a_command_names() {
    let b = Box::new();
    let home = b.home.to_str().unwrap();
    let tops = Tops::new(&b.home, &b.home.join("org"));
    let paths = |s: String| {
        let mut out = Vec::new();
        tops.paths_in(&json!({ "a": [{ "command": s }] }), &mut out);
        let of_home = out.iter().filter_map(|p| p.strip_prefix(&b.home).ok());
        of_home.map(|p| p.display().to_string()).collect::<Vec<_>>()
    };
    assert_eq!(paths(format!("cd {home}/a/b&&ls")), ["a/b"]);
    assert_eq!(
        paths("git -C '~/a b/c' log > ~/x.log".into()),
        ["a b/c", "x.log"]
    );
    assert_eq!(paths("X=${HOME}/a; ls $HOME/b:/usr".into()), ["b", "a"]);
    assert!(paths(format!("ls /mnt{home}/a a~/b")).is_empty());
    assert_eq!(paths(format!("{home}/a b/ü.txt"))[0], "a b/ü.txt");
}
