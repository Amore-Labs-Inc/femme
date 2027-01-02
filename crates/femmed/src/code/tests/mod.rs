//! The calls under `/api/code` over real repositories in a home of their own, and a whole daemon.

mod chats;
mod known;
mod look;
mod restore;
mod stamp;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

use super::*;
use crate::config::Config;

struct Box {
    d: Arc<Daemon>,
    home: PathBuf,
    _dir: tempfile::TempDir,
}

impl Box {
    fn new() -> Box {
        let mut dir = tempfile::Builder::new();
        let dir = dir.prefix("femmed-c-").tempdir_in("/tmp").unwrap();
        let home = dir.path().canonicalize().unwrap().join("home");
        std::fs::create_dir(&home).unwrap();
        let mut cfg = Config::from_vars([("HOME".to_string(), home.display().to_string())]);
        cfg.state_dir = dir.path().join("state");
        cfg.runtime_dir = dir.path().join("rt");
        Box {
            d: Daemon::open(cfg).unwrap(),
            home,
            _dir: dir,
        }
    }

    /// An empty repository at `~/<name>`, on `main`, that some chat was seen in.
    fn repo(&self, name: &str) -> Repo {
        let repo = self.strange(name);
        crate::code::known::met(&repo.0);
        repo
    }

    /// One no chat has anything to do with.
    fn strange(&self, name: &str) -> Repo {
        let repo = Repo(self.home.join(name));
        std::fs::create_dir_all(&repo.0).unwrap();
        repo.git(&["init", "-q", "-b", "main"]);
        repo
    }

    async fn ask(&self, method: &str, path: &str, body: &str) -> (u16, Value) {
        let path = format!("/api/code/{path}");
        let gone = std::future::pending();
        let (status, said) = call(&self.d, method, &path, body, gone).await;
        (status, serde_json::from_str(&said).unwrap())
    }

    async fn get(&self, what: &str, query: &[(&str, &str)]) -> (u16, Value) {
        let query: Vec<String> = query
            .iter()
            .map(|(n, v)| format!("{n}={}", encoded(v)))
            .collect();
        self.ask("GET", &format!("{what}?{}", query.join("&")), "")
            .await
    }

    async fn good(&self, what: &str, query: &[(&str, &str)]) -> Value {
        let (status, v) = self.get(what, query).await;
        assert_eq!(status, 200, "{what} {query:?}: {v}");
        v
    }

    async fn status(&self, what: &str, query: &[(&str, &str)]) -> u16 {
        let (status, v) = self.get(what, query).await;
        assert!(status == 200 || v["error"].is_string(), "{v}");
        status
    }
}

fn encoded(s: &str) -> String {
    s.bytes().map(|b| format!("%{b:02X}")).collect()
}

struct Repo(PathBuf);

impl Repo {
    fn root(&self) -> &str {
        self.0.to_str().unwrap()
    }

    /// Git as a person nobody is, without the settings of whoever runs the tests.
    fn tries(&self, args: &[&str]) -> (bool, String) {
        let out = std::process::Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(["-c", "protocol.file.allow=always"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(&self.0)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout).trim_end().to_owned();
        (out.status.success(), said)
    }

    fn git(&self, args: &[&str]) -> String {
        let (good, said) = self.tries(args);
        assert!(good, "git {args:?}: {said}");
        said
    }

    fn at(&self, path: &str) -> PathBuf {
        self.0.join(path)
    }

    fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
        let at = self.at(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, bytes).unwrap();
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.at(path)).unwrap()
    }

    /// Commits everything there is, and answers the hash.
    fn commit(&self, subject: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", subject]);
        self.git(&["rev-parse", "HEAD"])
    }
}

/// `status path add del`, and the old name and `bin` where there is one.
fn told(changes: &Value) -> Vec<String> {
    let files = changes["files"].as_array().unwrap().iter();
    let line = |f: &Value| {
        let s = |n: &str| f[n].as_str().unwrap_or_default().to_owned();
        let mut line = format!("{} {} {} {}", s("status"), s("path"), f["add"], f["del"]);
        if f["old"].is_string() {
            line += &format!(" was {}", s("old"));
        }
        if f["bin"] == true {
            line += " bin";
        }
        line
    };
    files.map(line).collect()
}

fn link(to: impl AsRef<Path>, at: PathBuf) {
    std::os::unix::fs::symlink(to, at).unwrap();
}
