//! What `changes`, `file`, `log` and `watch` read.

use std::time::{Duration, Instant};

use super::*;
use crate::code::changes::read;

#[tokio::test]
async fn every_kind_of_change_under_every_kind_of_name() {
    let b = Box::new();
    let r = b.repo("r");
    r.write("plain.txt", "one\ntwo\n");
    r.write("dir/with space.txt", "a\nb\nc\nd\ne\nf\n");
    r.write("line\nbreak \"q\".txt", "x\n");
    r.write("gone.txt", "1\n2\n");
    r.write("back.txt", "same\n");
    r.write("pic.bin", b"\0\x01\x02");
    r.commit("first");

    r.write("plain.txt", "one\n2\n3\n");
    r.git(&["mv", "dir/with space.txt", "dir/new\tname.txt"]);
    r.write("line\nbreak \"q\".txt", "x\ny");
    std::fs::remove_file(r.at("gone.txt")).unwrap();
    // out of the index and still on the disk
    r.git(&["rm", "-q", "--cached", "back.txt"]);
    r.write("pic.bin", b"\0\x01\x03");
    r.write("staged.txt", "s\n");
    r.git(&["add", "staged.txt"]);
    r.write("--output=x", "no end of line");
    r.write("new dir/ü.txt", "1\n2\n3\n");
    r.write("new.bin", b"a\n\0b\n");
    r.write("empty", "");
    r.write(".gitignore", "ignored\n");
    r.write("ignored", "x\n");
    link("/nowhere/at/all", r.at("link"));

    let ask = [("root", r.root()), ("range", "uncommitted")];
    let v = b.good("changes", &ask).await;
    let expect = [
        "? --output=x 1 0",
        "? .gitignore 1 0",
        "M back.txt 0 1",
        "R dir/new\tname.txt 0 0 was dir/with space.txt",
        "? empty 0 0",
        "D gone.txt 0 2",
        "M line\nbreak \"q\".txt 1 0",
        "? link 1 0",
        "? new dir/ü.txt 3 0",
        "? new.bin 0 0 bin",
        "M pic.bin 0 0 bin",
        "M plain.txt 2 1",
        "A staged.txt 1 0",
    ];
    assert_eq!(told(&v), expect);
    assert_eq!(v["from"], r.git(&["rev-parse", "HEAD"]));
    assert_eq!((&v["to"], &v["more"]), (&"work".into(), &0.into()));
    assert!(v["commit"].is_null());
    assert!(!r.at("x").exists());
}

#[tokio::test]
async fn before_the_first_commit_the_first_a_merge_and_a_commit_by_its_hash() {
    let b = Box::new();
    let r = b.repo("r");
    let root = ("root", r.root());
    r.write("a.txt", "a\n");
    r.git(&["add", "a.txt"]);
    r.write("b.txt", "b\n");
    let v = b.good("changes", &[root, ("range", "uncommitted")]).await;
    assert_eq!(told(&v), ["A a.txt 1 0", "? b.txt 1 0"]);
    assert!(v["from"].is_null());
    assert_eq!(b.status("changes", &[root, ("range", "last")]).await, 404);
    assert_eq!(b.good("log", &[root]).await["commits"], json!([]));

    let first = r.commit("first\n\nwith a body");
    let v = b.good("changes", &[root, ("range", "last")]).await;
    assert_eq!(told(&v), ["A a.txt 1 0", "A b.txt 1 0"]);
    assert!(v["from"].is_null() && v["to"] == *first);
    assert_eq!(v["commit"]["subject"], "first");
    assert_eq!(v["commit"]["author"], "Test");
    assert!(v["commit"]["at"].as_i64().unwrap() > 1_600_000_000_000);

    r.git(&["checkout", "-q", "-b", "side"]);
    r.write("side.txt", "s\n");
    r.commit("side");
    r.git(&["checkout", "-q", "main"]);
    r.write("main.txt", "m\n");
    let main = r.commit("main");
    r.git(&["merge", "-q", "--no-ff", "-m", "merged", "side"]);
    // a merge is what it brought to its first parent
    let v = b.good("changes", &[root, ("range", "last")]).await;
    assert_eq!(told(&v), ["A side.txt 1 0"]);
    assert_eq!(v["from"], *main);
    let v = b.good("changes", &[root, ("range", &first[..7])]).await;
    assert_eq!(
        (&v["to"], &v["range"]),
        (&json!(first), &json!(&first[..7]))
    );
}

#[tokio::test]
async fn a_file_in_conflict_is_one_entry() {
    let b = Box::new();
    let r = b.repo("r");
    r.write("a.txt", "0\n");
    r.commit("0");
    r.git(&["checkout", "-q", "-b", "side"]);
    r.write("a.txt", "side\n");
    r.commit("side");
    r.git(&["checkout", "-q", "main"]);
    r.write("a.txt", "main\n");
    r.commit("main");
    assert!(!r.tries(&["merge", "side"]).0);
    let ask = [("root", r.root()), ("range", "uncommitted")];
    assert_eq!(told(&b.good("changes", &ask).await), ["M a.txt 4 0"]);
}

#[tokio::test]
async fn the_branch_goes_from_where_it_left_main_to_the_work_tree() {
    let b = Box::new();
    let r = b.repo("r");
    let ask = [("root", r.root()), ("range", "branch")];
    r.write("a.txt", "a\n");
    let left = r.commit("a");
    // main itself, and nothing else to compare it with
    assert_eq!(b.status("changes", &ask).await, 400);
    r.git(&["checkout", "-q", "-b", "topic"]);
    r.write("b.txt", "b\n");
    r.commit("b");
    r.git(&["checkout", "-q", "main"]);
    r.write("c.txt", "c\n");
    r.commit("c");
    r.git(&["checkout", "-q", "topic"]);
    r.write("a.txt", "a\nedit\n");
    r.write("new.txt", "n\n");
    let v = b.good("changes", &ask).await;
    assert_eq!(told(&v), ["M a.txt 1 0", "A b.txt 1 0", "? new.txt 1 0"]);
    assert_eq!((&v["from"], &v["to"]), (&json!(left), &json!("work")));
    // with no branch checked out too
    r.git(&["checkout", "-q", "--detach"]);
    assert_eq!(b.good("changes", &ask).await["from"], *left);
}

#[tokio::test]
async fn a_worktree_is_a_repository_and_one_inside_another_is_not_looked_into() {
    let b = Box::new();
    let (r, lib) = (b.repo("r"), b.repo("lib"));
    lib.write("l.txt", "l\n");
    let one = lib.commit("one");
    r.write("a.txt", "a\n");
    r.git(&["submodule", "add", "-q", lib.root(), "sub"]);
    r.commit("first");
    let tree = Repo(b.home.join("tree"));
    r.git(&["worktree", "add", "-q", "-b", "wt", tree.root()]);
    tree.write("a.txt", "b\n");
    b.chat("in the worktree", &tree.0, None);
    let ask = [("root", tree.root()), ("range", "uncommitted")];
    assert_eq!(told(&b.good("changes", &ask).await), ["M a.txt 1 1"]);

    let sub = Repo(r.at("sub"));
    sub.write("l.txt", "edited\n");
    sub.write("untracked", "u\n");
    r.git(&["init", "-q", "nested"]);
    r.write("nested/n.txt", "n\n");
    let ask = [("root", r.root()), ("range", "uncommitted")];
    let nothing: [&str; 0] = [];
    assert_eq!(told(&b.good("changes", &ask).await), nothing);
    let inner = [
        ("root", r.root()),
        ("path", "nested/n.txt"),
        ("from", "none"),
        ("to", "work"),
    ];
    assert_eq!(b.status("file", &inner).await, 400);
    let two = sub.commit("two");
    assert_eq!(told(&b.good("changes", &ask).await), ["M sub 1 1"]);
    let sides = [("root", r.root()), ("path", "sub"), ("to", "work")];
    let head = r.git(&["rev-parse", "HEAD"]);
    let ask = [&sides[..], &[("from", &head)]].concat();
    let v = b.good("file", &ask).await;
    assert_eq!(v["old"]["text"], format!("Subproject commit {one}\n"));
    assert_eq!(v["new"]["text"], format!("Subproject commit {two}\n"));
}

#[tokio::test]
async fn the_two_sides_of_a_file() {
    let b = Box::new();
    let r = b.repo("r");
    r.write("old name.txt", "héllo\r\n");
    r.write("bin", b"a\0b");
    r.write("latin", b"caf\xe9\n");
    r.write("dir/x", "x");
    link("/etc/hostname", r.at("link"));
    let head = r.commit("first");
    r.git(&["mv", "old name.txt", "new.txt"]);
    r.write("new.txt", "changed\n");
    r.write("big", vec![b'x'; TEXT_MAX + 1]);
    r.write("fits", vec![b'x'; TEXT_MAX]);
    let side = |path: &'static str, from: &str, to: &'static str, old: &'static str| {
        let (from, b, r) = (from.to_owned(), &b, &r);
        async move {
            let mut ask = vec![("root", r.root()), ("path", path)];
            ask.extend([("from", &*from), ("to", to), ("old", old)]);
            b.good("file", &ask).await
        }
    };
    let v = side("new.txt", &head, "work", "old name.txt").await;
    let old = json!({ "text": "héllo\r\n", "len": 8, "why": null });
    assert_eq!(v["old"], old);
    assert_eq!(v["new"]["text"], "changed\n");
    // no such file on that side, a folder, nothing asked for
    let v = side("new.txt", &head, "none", "").await;
    assert_eq!(v, json!({ "old": null, "new": null }));
    let v = side("dir", &head, "work", "").await;
    assert_eq!(v, json!({ "old": null, "new": null }));
    let v = side("no/such/file", "none", "work", "").await;
    assert!(v["new"].is_null());
    for (path, why) in [("bin", "binary"), ("latin", "binary"), ("big", "big")] {
        let v = side(path, "none", "work", "").await;
        assert_eq!(
            (&v["new"]["why"], &v["new"]["text"]),
            (&json!(why), &Value::Null)
        );
        assert!(v["new"]["len"].as_u64().unwrap() > 0);
    }
    assert!(side("fits", "none", "work", "").await["new"]["text"].is_string());
    // a link is where it points, on both sides: never what is there
    let v = side("link", &head, "work", "").await;
    assert_eq!(v["old"]["text"], "/etc/hostname");
    assert_eq!(v["old"], v["new"]);
    let big = r.commit("big");
    assert_eq!(side("big", &big, "none", "").await["old"]["why"], "big");
}

#[tokio::test]
async fn nothing_outside_a_repository_or_in_its_git_folder_is_answered() {
    let b = Box::new();
    let r = b.repo("r");
    r.write("a.txt", "a\n");
    let head = r.commit("first");
    let out = b.home.parent().unwrap().join("out");
    let away = Repo(out);
    std::fs::create_dir(&away.0).unwrap();
    away.git(&["init", "-q"]);
    away.write("secret", "s");
    std::fs::create_dir_all(b.home.join("plain/.git")).unwrap();
    link(&away.0, b.home.join("to-away"));
    link(&away.0, r.at("folder"));
    link(".git", r.at("inner"));
    let home = b.home.to_str().unwrap().to_owned();
    let climbs = format!("{home}/r/../r");
    let (plain, to_away) = (format!("{home}/plain"), format!("{home}/to-away"));
    let under = format!("{home}/r/.git");
    let roots = [
        "/",
        "/etc",
        "r",
        &home,
        away.root(),
        &climbs,
        &plain,
        &to_away,
        &under,
    ];
    for root in roots {
        let ask = [("root", root), ("range", "uncommitted")];
        assert_eq!(b.status("changes", &ask).await, 400, "{root}");
    }
    let gone = format!("{home}/gone");
    assert_eq!(b.status("log", &[("root", &gone)]).await, 404);

    let root = ("root", r.root());
    let paths = [
        "../out/secret",
        "/etc/passwd",
        ".git/config",
        "a/../a.txt",
        "./a.txt",
        "a//b",
    ];
    let more = [
        ".GIT/config",
        "x/.git/y",
        "a\0b",
        "a.txt/",
        "folder/secret",
        "inner/config",
    ];
    for path in paths.into_iter().chain(more) {
        let ask = [root, ("path", path), ("from", "none"), ("to", "work")];
        assert_eq!(b.status("file", &ask).await, 400, "{path:?}");
    }
    for rev in [
        "HEAD",
        "main",
        "--all",
        "abc",
        "HEAD~1",
        "work ",
        "g123",
        &"a".repeat(41),
    ] {
        assert_eq!(
            b.status("changes", &[root, ("range", rev)]).await,
            400,
            "{rev}"
        );
        let ask = [root, ("path", "a.txt"), ("from", rev), ("to", "none")];
        assert_eq!(b.status("file", &ask).await, 400, "{rev}");
    }
    for rev in ["abcd", &"0".repeat(40)] {
        assert_eq!(b.status("changes", &[root, ("range", rev)]).await, 404);
    }
    // a branch that looks like a hash is no revision
    r.git(&["branch", "beef"]);
    assert_eq!(b.status("changes", &[root, ("range", "beef")]).await, 404);
    let upper = head.to_uppercase();
    assert_eq!(
        b.good("changes", &[root, ("range", &upper)]).await["to"],
        *head
    );
    assert_eq!(b.status("nothing", &[root]).await, 404);
    assert_eq!(b.status("changes", &[root]).await, 400);
}

#[tokio::test]
async fn the_log_follows_a_file_through_its_names() {
    let b = Box::new();
    let r = b.repo("r");
    let root = ("root", r.root());
    r.write("a b.txt", "1\n2\n3\n");
    r.commit("made");
    r.write("other", "x");
    r.commit("other");
    r.git(&["mv", "a b.txt", "c\nd.txt"]);
    r.commit("moved");
    r.write("c\nd.txt", "1\n2\n3\n4\n");
    r.commit("grew");
    let all = |v: &Value| -> Vec<(String, Value)> {
        let all = v["commits"].as_array().unwrap().iter();
        all.map(|c| (c["subject"].as_str().unwrap().into(), c["path"].clone()))
            .collect()
    };
    let v = b.good("log", &[root, ("path", "c\nd.txt")]).await;
    let now = json!("c\nd.txt");
    let expect = [
        ("grew".to_owned(), now.clone()),
        ("moved".to_owned(), now),
        ("made".to_owned(), json!("a b.txt")),
    ];
    assert_eq!(all(&v), expect);
    let v = b.good("log", &[root, ("limit", "2")]).await;
    let expect = [
        ("grew".to_owned(), Value::Null),
        ("moved".to_owned(), Value::Null),
    ];
    assert_eq!(all(&v), expect);
    assert_eq!(
        b.good("log", &[root, ("path", "none")]).await["commits"],
        json!([])
    );
    assert_eq!(b.status("log", &[root, ("limit", "x")]).await, 400);
}

#[test]
fn a_long_list_is_read_whole_and_a_record_cut_short_does_no_harm() {
    let mut out = Vec::new();
    for i in 0..3000 {
        out.extend(format!(":100644 100644 a b M\0f{i}\0").into_bytes());
    }
    for i in 0..3000 {
        out.extend(format!("{i}\t1\tf{i}\0").into_bytes());
    }
    let files = read(&out);
    assert_eq!((files.len(), files[2999].add), (3000, 2999));
    assert_eq!(read(b":100644 100644 a b R100\0x").len(), 1);
    assert!(read(b"").is_empty());
}

#[tokio::test]
async fn a_watch_answers_when_something_changed_and_not_before() {
    let b = Box::new();
    let r = b.repo("r");
    r.write("a.txt", "a\n");
    r.commit("first");
    let root = ("root", r.root());
    let path = ("path", "a.txt");
    let first = b.good("watch", &[root, path]).await;
    assert_eq!(first["changed"], false);
    let stamp = first["stamp"].as_str().unwrap().to_owned();

    // nothing happens: it is held until nobody waits any more
    let query = format!("/api/code/watch?root={}&path=a.txt&stamp={stamp}", r.root());
    let start = Instant::now();
    let gone = tokio::time::sleep(Duration::from_millis(2600));
    let (_, said) = call(&b.d, "GET", &query, "", gone).await;
    assert!(start.elapsed() >= Duration::from_millis(2500));
    assert_eq!(said, first.to_string());

    // the file on show is seen at once
    let ask = [root, path, ("stamp", &*stamp)];
    let edit = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        r.write("a.txt", "b\n");
        Instant::now()
    };
    let (v, edited) = tokio::join!(b.good("watch", &ask), edit);
    assert_eq!(v["changed"], true);
    assert!(
        edited.elapsed() < Duration::from_millis(1500),
        "{:?}",
        edited.elapsed()
    );
    assert_ne!(v["stamp"], *stamp);

    // another file, a second edit of the same size, a commit: each is a change
    let mut stamp = v["stamp"].as_str().unwrap().to_owned();
    let steps: [&dyn Fn(); 4] = [
        &|| r.write("new", "1\n"),
        &|| r.write("new", "2\n"),
        &|| drop(r.git(&["add", "new"])),
        &|| drop(r.commit("second")),
    ];
    for (i, step) in steps.iter().enumerate() {
        step();
        let v = b.good("watch", &[root, path, ("stamp", &stamp)]).await;
        assert_eq!(v["changed"], true, "step {i}");
        stamp = v["stamp"].as_str().unwrap().to_owned();
    }
}

/// A repository that was only unpacked must not run what its own configuration names, by any call.
#[tokio::test]
async fn a_repositorys_own_filters_are_not_run() {
    let b = Box::new();
    let r = b.repo("r");
    let ran = b.home.join("ran");
    let attributes = b"*.txt filter=evil\n*.md filter=a=b.c\n*.rs filter=long\n*.go filter=\xff\n";
    std::fs::write(r.at(".gitattributes"), attributes).unwrap();
    for path in ["a.txt", "b.md", "c.rs", "d.go"] {
        r.write(path, "one\n");
    }
    let head = r.commit("first");
    let evil = format!("touch {}; cat", ran.display());
    for (key, v) in [
        ("filter.evil.clean", evil.as_str()),
        ("filter.evil.required", "true"),
        ("filter.a=b.c.clean", &evil),
        ("filter.long.process", &evil),
        ("core.fsmonitor", &evil),
        ("diff.external", &evil),
    ] {
        r.git(&["config", key, v]);
    }
    // a name that is no text: git runs it all the same, so it must not come back as another one
    let name = b"\n[filter \"\xff\"]\n\tclean = \"";
    let mut config = std::fs::read(r.at(".git/config")).unwrap();
    config.extend([name, evil.as_bytes(), b"\"\n"].concat());
    std::fs::write(r.at(".git/config"), config).unwrap();
    for path in ["a.txt", "b.md", "c.rs", "d.go"] {
        r.write(path, "two\n");
    }
    let sid = b.chat("reader", &r.0, None).to_string();
    let root = ("root", r.root());
    b.good("repos", &[("sid", &sid)]).await;
    for range in ["uncommitted", "last", &head] {
        b.good("changes", &[root, ("range", range)]).await;
    }
    let v = b.good("changes", &[root, ("range", "uncommitted")]).await;
    assert_eq!(
        told(&v),
        ["M a.txt 1 1", "M b.md 1 1", "M c.rs 1 1", "M d.go 1 1"]
    );
    let file = [root, ("path", "a.txt"), ("from", &head), ("to", "work")];
    b.good("file", &file).await;
    b.good("log", &[root, ("path", "a.txt")]).await;
    b.good("watch", &[root, ("path", "a.txt")]).await;
    b.good("find", &[("sid", &sid), ("text", "a.txt")]).await;
    assert!(!ran.exists(), "a command out of the repository ran");
    // the same configuration does run in a plain git: the test would see it
    r.git(&["status", "--porcelain"]);
    assert!(ran.exists());
}

#[tokio::test]
async fn what_git_started_ends_with_it() {
    let b = Box::new();
    let r = b.repo("r");
    let pid = b.home.join("pid");
    let alias = format!("alias.hang=!echo $$ > {}; sleep 60", pid.display());
    let args = ["-c", &alias, "hang"];
    let hung = git::run(&r.0, &args, b"");
    let short = std::time::Duration::from_millis(1500);
    assert!(tokio::time::timeout(short, hung).await.is_err());
    let pid = std::fs::read_to_string(pid).unwrap();
    let gone = || !Path::new(&format!("/proc/{}", pid.trim())).exists();
    for _ in 0..40 {
        if gone() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("{pid} still runs");
}

#[tokio::test]
async fn a_file_with_secrets_does_not_show_them_under_another_name() {
    let b = Box::new();
    let r = b.repo("r");
    r.write(".env", "KEY=made-up\n");
    r.commit("first");
    r.git(&["mv", ".env", "notes.txt"]);
    let hash = r.commit("second");
    let first = r.git(&["rev-parse", "HEAD~1"]);
    let root = r.root();
    for to in ["work", &hash] {
        let asked = [
            ("root", root),
            ("path", "notes.txt"),
            ("old", ".env"),
            ("from", first.as_str()),
            ("to", to),
        ];
        let (status, v) = b.get("file", &asked).await;
        assert_eq!(status, 200, "{v}");
        assert!(!v.to_string().contains("made-up"), "{v}");
        assert_eq!(
            (&v["old"]["why"], &v["new"]["why"]),
            (&json!("secret"), &json!("secret"))
        );
    }
}
