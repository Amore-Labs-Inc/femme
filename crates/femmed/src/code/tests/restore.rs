//! `restore`, the one write.

use std::os::unix::fs::PermissionsExt;

use sha2::{Digest, Sha256};

use super::*;

pub(super) fn sha(s: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(s))
}

pub(super) async fn put(b: &Box, r: &Repo, path: &str, text: &str, expect: &str) -> (u16, Value) {
    let body = json!({ "root": r.root(), "path": path, "text": text, "expect": expect });
    b.ask("POST", "restore", &body.to_string()).await
}

fn mode(r: &Repo, path: &str) -> u32 {
    r.at(path).metadata().unwrap().permissions().mode() & 0o777
}

/// The names in the repository's top folder, so that a file left behind is seen.
fn names(r: &Repo) -> Vec<String> {
    let all = std::fs::read_dir(&r.0).unwrap().flatten();
    let mut all: Vec<String> = all
        .map(|e| e.file_name().into_string().unwrap())
        .filter(|n| n != ".git")
        .collect();
    all.sort();
    all
}

#[tokio::test]
async fn a_version_goes_in_the_files_place_and_the_one_before_is_kept() {
    let b = Box::new();
    let r = b.repo("r");
    r.write("run me.sh", "never committed\r\n");
    std::fs::set_permissions(r.at("run me.sh"), PermissionsExt::from_mode(0o750)).unwrap();
    let was = sha("never committed\r\n");
    let (status, v) = put(&b, &r, "run me.sh", "old\n", &was.to_uppercase()).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(
        (r.read("run me.sh"), mode(&r, "run me.sh")),
        ("old\n".into(), 0o750)
    );
    let blob = v["was"].as_str().unwrap();
    assert_eq!(r.git(&["cat-file", "-p", blob]), "never committed");
    assert_eq!(r.git(&["cat-file", "-s", blob]), "17");
    assert_eq!(names(&r), ["run me.sh"]);
}

#[tokio::test]
async fn a_file_that_is_not_what_the_user_saw_is_left_alone() {
    let b = Box::new();
    let r = b.repo("r");
    r.write("a.txt", "newer\n");
    for expect in [&sha("seen\n"), "none"] {
        assert_eq!(
            put(&b, &r, "a.txt", "old\n", expect).await.0,
            409,
            "{expect}"
        );
    }
    for path in ["gone.txt", "no/gone.txt"] {
        assert_eq!(
            put(&b, &r, path, "old\n", &sha("seen\n")).await.0,
            409,
            "{path}"
        );
    }
    assert_eq!(put(&b, &r, "a.txt", "old\n", "abc").await.0, 400);
    let big = "x".repeat(TEXT_MAX + 1);
    assert_eq!(put(&b, &r, "a.txt", &big, &sha("newer\n")).await.0, 400);
    assert_eq!(b.ask("POST", "restore", "{").await.0, 400);
    assert_eq!(b.ask("GET", "restore", "").await.0, 404);
    assert_eq!(
        (r.read("a.txt"), names(&r)),
        ("newer\n".into(), vec!["a.txt".into()])
    );
}

#[tokio::test]
async fn a_deleted_file_comes_back_with_its_folder_and_may_run_as_before() {
    let b = Box::new();
    let r = b.repo("r");
    r.write("deep/er/x.sh", "x\n");
    std::fs::set_permissions(r.at("deep/er/x.sh"), PermissionsExt::from_mode(0o755)).unwrap();
    r.commit("first");
    std::fs::remove_dir_all(r.at("deep")).unwrap();
    let (status, v) = put(&b, &r, "deep/er/x.sh", "x\n", "none").await;
    assert_eq!((status, &v["was"]), (200, &Value::Null), "{v}");
    assert_eq!(mode(&r, "deep/er/x.sh") & 0o100, 0o100);
    assert_eq!(r.git(&["status", "--porcelain"]), "");
    put(&b, &r, "deep/new.txt", "n\n", "none").await;
    assert_eq!(mode(&r, "deep/new.txt") & 0o111, 0);
}

#[tokio::test]
async fn a_link_is_never_written_through() {
    let b = Box::new();
    let r = b.repo("r");
    let out = b.home.join("out");
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("a"), "theirs\n").unwrap();
    r.write("real", "real\n");
    link(out.join("a"), r.at("to-file"));
    link("real", r.at("to-own"));
    link("nowhere", r.at("dangling"));
    link(&out, r.at("dir"));
    link(out.join("not-there"), r.at("dir2"));
    for (path, now) in [
        ("to-file", "theirs\n"),
        ("to-own", "real\n"),
        ("dir/a", "theirs\n"),
    ] {
        assert_eq!(
            put(&b, &r, path, "mine\n", &sha(now)).await.0,
            400,
            "{path}"
        );
    }
    for path in [
        "dangling",
        "dir/new",
        "dir/sub/new",
        "dir2/new",
        ".git/hooks/x",
    ] {
        assert_eq!(put(&b, &r, path, "mine\n", "none").await.0, 400, "{path}");
    }
    assert_eq!(r.read("real"), "real\n");
    assert_eq!(std::fs::read_to_string(out.join("a")).unwrap(), "theirs\n");
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);
}

#[tokio::test]
async fn of_two_at_once_one_wins() {
    let b = Box::new();
    let r = b.repo("r");
    r.write("a.txt", "0\n");
    let was = sha("0\n");
    let (one, two) = tokio::join!(
        put(&b, &r, "a.txt", "1\n", &was),
        put(&b, &r, "a.txt", "2\n", &was)
    );
    let mut all = [one.0, two.0];
    all.sort();
    assert_eq!(all, [200, 409]);
}

#[tokio::test]
async fn a_folder_that_is_gone_from_a_repository_inside_is_not_made_there() {
    let b = Box::new();
    let r = b.repo("r");
    let inner = r.at("lib");
    std::fs::create_dir_all(&inner).unwrap();
    r.git(&["init", "-q", "lib"]);
    r.write(".gitignore", "out/\n");
    for path in ["lib/gone/x.txt", "lib/x.txt", "out/deep/x.txt"] {
        assert_eq!(put(&b, &r, path, "x\n", "none").await.0, 400, "{path}");
        assert!(!r.at(path).parent().unwrap().join("x.txt").exists());
    }
    assert!(!inner.join("gone").exists() && !r.at("out").exists());
}

#[tokio::test]
async fn a_version_of_a_commit_is_written_as_git_checks_it_out() {
    let b = Box::new();
    let r = b.repo("r");
    r.write(".gitattributes", "*.bat eol=crlf\n*.bin filter=lfs\n");
    r.write("run.bat", "one\r\n");
    let hash = r.commit("first");
    r.write("run.bat", "two\r\n");
    let ask = |path: &str, text: &str, now: &str| {
        let body = json!({
            "root": r.root(), "path": path, "text": text, "expect": sha(now),
            "rev": hash, "name": path,
        });
        let b = &b;
        async move { b.ask("POST", "restore", &body.to_string()).await }
    };
    // not the text of that commit
    assert_eq!(ask("run.bat", "other\n", "two\r\n").await.0, 409);
    let (status, v) = ask("run.bat", "one\n", "two\r\n").await;
    assert_eq!((status, r.read("run.bat")), (200, "one\r\n".into()), "{v}");
    assert_eq!(r.git(&["status", "--porcelain"]), "");

    // the commit has the filter's word for the file, not the file
    let pointer = "version https://git-lfs.example/spec/v1\n";
    r.write("a.bin", pointer);
    r.git(&["-c", "filter.lfs.clean=cat", "add", "a.bin"]);
    r.git(&["commit", "-q", "-m", "pointer"]);
    let body = json!({
        "root": r.root(), "path": "a.bin", "text": pointer, "expect": sha(pointer),
        "rev": r.git(&["rev-parse", "HEAD"]), "name": "a.bin",
    });
    let (status, v) = b.ask("POST", "restore", &body.to_string()).await;
    assert!(status == 400 && v.to_string().contains("lfs"), "{v}");
    assert_eq!(names(&r), [".gitattributes", "a.bin", "run.bat"]);
}
