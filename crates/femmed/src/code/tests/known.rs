//! What is refused: repositories of no chat, secrets and ignored files, and a restore while a chat is
//! at work.

use femme_proto::state::SessionStatus;

use super::restore::{put, sha};
use super::*;
use crate::code::secret::is_secret;

#[tokio::test]
async fn only_the_repositories_of_chats_are_answered_for() {
    let b = Box::new();
    let (cwd, named, old, never) = (
        b.strange("cwd"),
        b.strange("named"),
        b.strange("old"),
        b.strange("never"),
    );
    for r in [&cwd, &named, &old, &never] {
        r.write("a.txt", "a\n");
    }
    b.chat("one", &cwd.at("deep"), None);
    let two = b.chat("two", &b.home, None);
    b.calls(two, 5, json!({ "file_path": named.at("a.txt") }));
    b.close(b.chat("done", &old.0, None));
    let file = [("path", "a.txt"), ("from", "none"), ("to", "work")];
    for (r, status) in [(&cwd, 200), (&named, 200), (&old, 200), (&never, 403)] {
        let root = ("root", r.root());
        let all = [&[root][..], &file].concat();
        assert_eq!(b.status("file", &all).await, status, "{}", r.root());
        let range = [root, ("range", "uncommitted")];
        assert_eq!(b.status("changes", &range).await, status);
        assert_eq!(b.status("log", &[root]).await, status);
        assert_eq!(b.status("watch", &[root]).await, status);
        let at = r.at("a.txt");
        let find = [("sid", two.to_string()), ("text", at.display().to_string())];
        let find = find.each_ref().map(|(n, v)| (*n, v.as_str()));
        assert_eq!(b.status("find", &find).await, status);
    }
    assert_eq!(put(&b, &never, "a.txt", "b\n", &sha("a\n")).await.0, 403);
    assert_eq!(never.read("a.txt"), "a\n");
}

#[test]
fn secrets_go_by_their_names() {
    for path in [
        ".env",
        "app/.env.local",
        "prod.env",
        "certs/server.KEY",
        "ca.pem",
        "id_ed25519",
        ".ssh/config",
        "x/.aws/credentials",
        "secrets.yaml",
        "client_secret_12.json",
        "credentials.json",
        "infra/live.tfstate",
        ".npmrc",
        ".env-prod",
        ".env_live",
        // a sign of three bytes after it
        ".env→x",
        "auth.json",
        "prod-secrets.yaml",
        "app/application_default_credentials.json",
        "home/.docker/config.json",
    ] {
        assert!(is_secret(path), "{path}");
    }
    for path in [
        ".env.example",
        ".env-example",
        ".environment/readme.md",
        "src/env.rs",
        "src/secrets.rs",
        "secrets/mod.rs",
        "id_ed25519.pub",
        "keyboard.json",
        "src/key.rs",
        "credentials.go",
        "environment",
    ] {
        assert!(!is_secret(path), "{path}");
    }
}

#[tokio::test]
async fn secret_and_ignored_files_are_named_and_not_shown() {
    let b = Box::new();
    let r = b.repo("r");
    r.write(".env", "KEY=hunter2\n");
    r.write("in/id_rsa", "hunter2\n");
    r.write(".gitignore", "*.log\nout/\n/:odd\n");
    r.write("kept.log", "tracked\n");
    r.git(&["add", "-f", "kept.log"]);
    let head = r.commit("first");
    for path in ["a.log", "out/deep/x", ":odd"] {
        r.write(path, "hunter2\n");
    }
    link("in", r.at("way"));
    link("out", r.at("way2"));
    let side = async |path: &str, from: &str| {
        let q = [
            ("root", r.root()),
            ("path", path),
            ("from", from),
            ("to", "work"),
        ];
        let v = b.good("file", &q).await;
        assert!(!v.to_string().contains("hunter2"), "{path}: {v}");
        v
    };
    for (path, why) in [
        (".env", "secret"),
        ("in/id_rsa", "secret"),
        ("way/id_rsa", "secret"),
        ("a.log", "ignored"),
        ("out/deep/x", "ignored"),
        ("way2/deep/x", "ignored"),
        (":odd", "ignored"),
    ] {
        let v = side(path, &head).await;
        assert_eq!(v["new"]["why"], why, "{path}: {v}");
        assert_eq!(put(&b, &r, path, "x\n", &sha("hunter2\n")).await.0, 400);
    }
    // in the commit too
    assert_eq!(side(".env", &head).await["old"]["why"], "secret");
    assert_eq!(side("kept.log", &head).await["new"]["text"], "tracked\n");
    assert_eq!(side("nothing.txt", &head).await["new"], Value::Null);
    assert_eq!(put(&b, &r, "new.log", "x\n", "none").await.0, 400);
    assert_eq!(r.read(".env"), "KEY=hunter2\n");
}

#[tokio::test]
async fn nothing_is_put_back_while_a_chat_is_at_work_there() {
    let b = Box::new();
    let (r, other) = (b.repo("r"), b.repo("other"));
    r.write("a.txt", "now\n");
    let sid = b.chat("builder", &b.home, None);
    b.calls(sid, 5, json!({ "file_path": r.at("a.txt") }));
    let elsewhere = b.chat("elsewhere", &other.0, None);
    let is = |sid, status| b.d.update(sid, |s| s.status = status).unwrap();
    is(elsewhere, SessionStatus::Working);
    for status in [
        SessionStatus::Working,
        SessionStatus::Starting,
        SessionStatus::Blocked,
    ] {
        is(sid, status);
        let (code, v) = put(&b, &r, "a.txt", "old\n", &sha("now\n")).await;
        assert_eq!(code, 409, "{v}");
        assert!(v["error"].as_str().unwrap().contains("builder is at work"));
        assert_eq!(r.read("a.txt"), "now\n");
    }
    is(sid, SessionStatus::Idle);
    let (code, v) = put(&b, &r, "a.txt", "old\n", &sha("now\n")).await;
    assert_eq!(code, 200, "{v}");
    // and back again: the restore itself is undone the same way
    let was = r.git(&["cat-file", "-p", v["was"].as_str().unwrap()]);
    let (code, _) = put(&b, &r, "a.txt", &format!("{was}\n"), &sha("old\n")).await;
    assert_eq!((code, r.read("a.txt")), (200, "now\n".into()));
}

#[tokio::test]
async fn work_in_the_background_and_in_a_fourth_repository_counts_too() {
    let b = Box::new();
    let r = b.repo("r");
    r.write("a.txt", "now\n");
    let others = ["w", "x", "y", "z"].map(|n| b.repo(n));
    let sid = b.chat("builder", &others[0].0, None);
    // the repository it just moved to is the one it names least
    for (n, o) in others.iter().enumerate() {
        for i in 0..5 {
            b.calls(sid, (n * 10 + i) as i64, json!({ "file_path": o.at("f") }));
        }
    }
    b.calls(sid, 90, json!({ "file_path": r.at("a.txt") }));
    let task = |kind: &str| {
        let task = json!({ "task_id": "t", "task_type": kind, "description": "npm run dev" });
        vec![serde_json::from_value(task).unwrap()]
    };
    let now = sha("now\n");
    b.d.update(sid, |s| s.status = SessionStatus::Working)
        .unwrap();
    let (status, v) = put(&b, &r, "a.txt", "old\n", &now).await;
    let why = v["error"].as_str().unwrap();
    assert!(status == 409 && why.contains("let its turn end"), "{why}");
    b.d.update(sid, |s| s.status = SessionStatus::Idle).unwrap();
    // its turn is over: the words name what goes on
    for (kind, what) in [("local_agent", "an agent"), ("local_bash", "a shell")] {
        b.d.update(sid, |s| s.bg_tasks = task(kind)).unwrap();
        let (status, v) = put(&b, &r, "a.txt", "old\n", &now).await;
        let why = v["error"].as_str().unwrap();
        assert_eq!(status, 409, "{kind}");
        assert!(why.contains(what) && why.contains("(npm run dev)"), "{why}");
        assert!(why.starts_with("builder") && !why.contains("turn"), "{why}");
    }
    assert_eq!(r.read("a.txt"), "now\n");
    b.d.update(sid, |s| s.bg_tasks = task("monitor_mcp"))
        .unwrap();
    assert_eq!(put(&b, &r, "a.txt", "old\n", &now).await.0, 200);
}
