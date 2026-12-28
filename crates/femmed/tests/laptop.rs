//! `femmed spawn --local` from the box to the laptop, end to end: two `femmed local` daemons, each
//! with a home of its own, play the two machines, and an `ssh` on the box's `PATH` plays the link:
//! it runs what it is given in the laptop's home, or fails as a link that is down does.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use femme_proto::rpc::{Err as WireErr, ErrCode, StreamKind, C2S, S2C};

/// The longest any one wait may take.
const WAIT: Duration = Duration::from_secs(20);

/// The link. `$D/unlinked`: the ssh config knows no laptop. `$D/away`: it does not answer.
/// `$D/cut`: the connection that carries a long text ([`long`]) ends as soon as the laptop has it and
/// before the laptop's answer is back, once.
const SSH: &str = r#"#!/bin/sh
D=__DIR__
if [ "$1" = -G ]; then
  echo "hostname pc"; [ -e $D/unlinked ] || echo "proxycommand nc -U /x"; exit 0
fi
[ -e $D/away ] && exit 255
for last; do :; done
printf '%s\n' "$*" >> $D/ssh.log
run="env -i HOME=$D/laptop PATH=/usr/bin:/bin sh -c"
[ -e $D/cut ] && exec /usr/bin/python3 -I $D/bin/cut.py $D/cut $run "$last"
exec $run "$last"
"#;

const CUT: &str = r#"
import os, subprocess, sys, threading, time
flag, cmd = sys.argv[1], sys.argv[2:]
p = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
cut = threading.Event()
def back():
    while (b := os.read(p.stdout.fileno(), 65536)):
        if not cut.is_set():
            os.write(1, b)
    os._exit(p.wait())
threading.Thread(target=back, daemon=True).start()
while (b := os.read(0, 65536)):
    if len(b) > 1000 and os.path.exists(flag):
        os.unlink(flag)
        cut.set()
        p.stdin.write(b); p.stdin.flush()
        time.sleep(1)
        p.kill()
        os._exit(255)
    p.stdin.write(b); p.stdin.flush()
p.stdin.close()
time.sleep(5)
"#;

/// `text` with a tail that makes its request by far the longest thing said on the link, which is
/// how `cut.py` knows it (what is long is compressed, so not by its words).
fn long(text: &str) -> String {
    let tail: Vec<String> = (0..80)
        .map(|_| femme_proto::Id::new().to_string())
        .collect();
    format!("{text} {}", tail.join(" "))
}

/// The two machines and the link.
struct Two {
    daemons: Vec<Child>,
    /// The chat on the box that starts the others: its id and handle.
    manager: (String, String),
    // Last: the files go after the processes.
    dir: tempfile::TempDir,
}

impl Two {
    fn start() -> Two {
        // /tmp: a unix socket path must fit in 108 bytes.
        let dir = tempfile::Builder::new()
            .prefix("femmed-lap")
            .tempdir_in("/tmp")
            .unwrap();
        let d = dir.path();
        std::fs::create_dir_all(d.join("bin")).unwrap();
        let ssh = SSH.replace("__DIR__", &d.display().to_string());
        common::write_tool(&d.join("bin/ssh"), &ssh);
        std::fs::write(d.join("bin/cut.py"), CUT).unwrap();
        let mut two = Two {
            daemons: Vec::new(),
            manager: Default::default(),
            dir,
        };
        for machine in ["box", "laptop"] {
            let bin = two.home(machine).join(".local/bin");
            std::fs::create_dir_all(&bin).unwrap();
            let claude = common::FAKE_CLAUDE.replace("__FEMMED__", env!("CARGO_BIN_EXE_femmed"));
            common::write_tool(&bin.join("claude"), &claude);
            std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_femmed"), bin.join("femmed")).unwrap();
            two.up(machine);
        }
        std::fs::create_dir_all(two.home("laptop").join("work")).unwrap();
        let id = two.ok("box", &["open", "--prompt", "hello"]);
        let chats = two.ok("box", &["chats"]);
        let handle = chats.split(['(', ')']).nth(1).unwrap().to_owned();
        two.manager = (id.trim().to_owned(), handle);
        two
    }

    fn home(&self, machine: &str) -> PathBuf {
        self.dir.path().join(machine)
    }

    /// Where the daemon of `machine` listens: on the laptop, where the app's daemon does.
    fn sock(&self, machine: &str) -> PathBuf {
        self.home(machine)
            .join(".local/state/femme-local/femmed.sock")
    }

    /// Starts the daemon of `machine`.
    fn up(&mut self, machine: &str) {
        let home = self.home(machine);
        let log = std::fs::File::create(home.join("log")).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_femmed"))
            .arg("local")
            .env_clear()
            .env("HOME", &home)
            .env("XDG_RUNTIME_DIR", home.join("rt"))
            .env("PATH", "/usr/bin:/bin")
            .env("SHELL", "/bin/sh")
            .env("FEMME_HOLDER_DIRECT", "1")
            .env("FEMME_HOLDER_BIN", common::holder_bin())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        self.daemons.push(child);
        let started = Instant::now();
        while std::os::unix::net::UnixStream::connect(self.sock(machine)).is_err() {
            assert!(started.elapsed() < WAIT, "{machine}: {}", self.log(machine));
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn log(&self, machine: &str) -> String {
        std::fs::read_to_string(self.home(machine).join("log")).unwrap_or_default()
    }

    /// `femmed <args>` on `machine`; on the box, inside the manager's chat.
    fn run(&self, machine: &str, args: &[&str]) -> Output {
        let path = format!("{}:/usr/bin:/bin", self.dir.path().join("bin").display());
        Command::new(env!("CARGO_BIN_EXE_femmed"))
            .args(args)
            .env_clear()
            .env("HOME", self.home(machine))
            .env(
                "PATH",
                if machine == "box" {
                    &path
                } else {
                    "/usr/bin:/bin"
                },
            )
            .env("FEMME_SOCK", self.sock(machine))
            .env("FEMME_SID", &self.manager.0)
            .current_dir(self.home(machine))
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    /// What it printed, when it succeeded.
    fn ok(&self, machine: &str, args: &[&str]) -> String {
        let o = self.run(machine, args);
        let say = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        let (out, err) = (say(&o.stdout), say(&o.stderr));
        assert!(
            o.status.success(),
            "{args:?}: {out}{err}{}",
            self.log("laptop")
        );
        out
    }

    /// Why it failed.
    fn no(&self, args: &[&str]) -> String {
        let o = self.run("box", args);
        let out = String::from_utf8_lossy(&o.stdout).into_owned();
        assert_eq!(o.status.code(), Some(1), "{args:?} printed {out}");
        out + &String::from_utf8_lossy(&o.stderr)
    }

    /// Starts a chat on the laptop on `task`: its id.
    fn local(&self, task: &str) -> String {
        let work = self.home("laptop").join("work").display().to_string();
        let args = ["spawn", "--local", "--model", "haiku", "--cwd", &work, task];
        let out = self.ok("box", &args);
        let id = out.split_whitespace().next().unwrap().to_owned();
        assert_eq!(out.lines().count(), 1, "{out}");
        assert!(out.trim().len() > id.len(), "the model is named: {out}");
        id
    }

    fn flag(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// How many chats `machine` has.
    fn count(&self, machine: &str) -> usize {
        let chats = self.ok(machine, &["chats"]);
        chats
            .lines()
            .filter(|l| l.contains(" (") && !l.contains("(local"))
            .count()
    }
}

impl Drop for Two {
    fn drop(&mut self) {
        for d in &mut self.daemons {
            let _ = d.kill();
            let _ = d.wait();
        }
        // the holders outlive their daemon by design; they carry this run's folder in their arguments
        let mine = format!(
            "[f]emme-holder --sid .* --runtime-dir {}",
            self.dir.path().display()
        );
        let _ = Command::new("pkill").args(["-f", &mine]).status();
    }
}

fn has(path: &Path, text: &str) -> bool {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .contains(text)
}

#[test]
fn a_chat_on_the_laptop_is_started_followed_and_ended_from_the_box() {
    let two = Two::start();
    let id = two.local("say it-is-a-secret-plan");

    let said = two.ok("box", &["wait", &id]);
    assert!(said.contains("echo: say it-is-a-secret-plan"), "{said}");
    assert!(said.contains(&id) && said.contains("done") && said.contains("all answered"));
    // it ran there, in the folder that was named, and not here
    assert!(has(
        &two.home("laptop").join("claude.ran"),
        "it-is-a-secret-plan"
    ));
    assert!(!has(
        &two.home("box").join("claude.ran"),
        "it-is-a-secret-plan"
    ));
    // it was told where it runs and who started it
    let asked = two.ok("laptop", &["read", &id]);
    assert!(asked.contains("you run on the user's laptop") && asked.contains(&two.manager.1));

    let chats = two.ok("box", &["chats"]);
    let line = chats.lines().find(|l| l.contains(&id)).expect(&chats);
    assert!(
        line.contains(&format!("spawned by {}", two.manager.1)),
        "{line}"
    );
    assert!(
        line.contains("laptop/work") && line.contains("(local"),
        "{line}"
    );

    // no --cwd: this same path there
    let same = two.ok("box", &["spawn", "--local", "--model", "haiku", "hi"]);
    let same = same.split_whitespace().next().unwrap();
    let chats = two.ok("box", &["chats"]);
    let here = two.home("box").display().to_string();
    assert!(
        chats.lines().any(|l| l.contains(same) && l.contains(&here)),
        "{chats}"
    );

    // by its handle too, and what is sent says who sent it
    let handle = line.split(['(', ')']).nth(1).unwrap();
    two.ok("box", &["send", handle, "and now-this"]);
    let started = Instant::now();
    while !two
        .ok("box", &["read", handle])
        .contains("echo: [from FEMME chat")
    {
        assert!(
            started.elapsed() < WAIT,
            "{}",
            two.ok("box", &["read", &id])
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    two.ok("box", &["send", &id, "slow"]);
    two.ok("box", &["stop", &id]);
    two.ok("box", &["close", &id]);
    assert!(!two.ok("box", &["chats"]).contains(&id));

    // the texts went through the pipe, not in an argument
    let args = std::fs::read_to_string(two.flag("ssh.log")).unwrap();
    assert!(args.contains("proxy"), "{args}");
    for text in ["secret-plan", "now-this", "/work"] {
        assert!(!args.contains(text), "{args}");
    }
}

#[test]
fn the_users_own_chats_on_the_laptop_stay_theirs() {
    let two = Two::start();
    let own = two.ok("laptop", &["open", "--prompt", "my-own-words"]);
    let own = own.trim();
    let chats = two.ok("laptop", &["chats"]);
    let handle = chats.split(['(', ')']).nth(1).unwrap().to_owned();
    // one that this chat started there is seen beside it
    let id = two.local("work");
    let list = two.ok("box", &["chats"]);
    assert!(
        list.contains(&id) && !list.contains(own) && !list.contains(&handle),
        "{list}"
    );
    for chat in [own, &handle] {
        for args in [
            &["read", chat][..],
            &["send", chat, "x"],
            &["stop", chat],
            &["close", chat],
        ] {
            let why = two.no(args);
            assert!(
                why.contains("no chat") && !why.contains("my-own-words"),
                "{why}"
            );
        }
    }
    assert!(two.no(&["wait", own]).contains("no chat"));
    assert!(
        two.ok("laptop", &["chats"]).contains(own),
        "it is still open"
    );
}

#[test]
fn a_laptop_that_cannot_be_reached_is_an_error_and_nothing_starts_here() {
    let mut two = Two::start();
    let id = two.local("work");
    let before = two.count("box");
    let spawn = [
        "spawn", "--local", "--model", "haiku", "--cwd", "/tmp", "task",
    ];
    let refuses = |two: &Two, why: &str, args: &[&str]| {
        let started = Instant::now();
        let said = two.no(args);
        assert!(said.contains(why), "{args:?}: {said}");
        assert_eq!(said.trim().lines().count(), 1, "one plain line: {said}");
        assert!(started.elapsed() < Duration::from_secs(10), "at once");
    };

    refuses(
        &two,
        "/no/such is not a folder on the laptop",
        &[
            "spawn", "--local", "--model", "haiku", "--cwd", "/no/such", "task",
        ],
    );
    refuses(
        &two,
        "not a model I can start",
        &["spawn", "--local", "--model", "nonesuch 9", "task"],
    );

    std::fs::write(two.flag("away"), "").unwrap();
    refuses(&two, "the laptop does not answer", &spawn);
    refuses(&two, "the laptop does not answer", &["read", &id]);
    refuses(&two, "the laptop does not answer", &["wait", &id]);
    let list = two.ok("box", &["chats"]);
    assert!(
        list.contains(&two.manager.0),
        "its own chats are listed all the same: {list}"
    );
    assert!(
        list.contains("chats on the laptop are not listed"),
        "{list}"
    );
    std::fs::remove_file(two.flag("away")).unwrap();

    std::fs::write(two.flag("unlinked"), "").unwrap();
    refuses(&two, "no laptop is linked to this machine", &spawn);
    refuses(&two, "no chat", &["read", "nobody"]);
    assert!(!two.ok("box", &["chats"]).contains("laptop"));
    std::fs::remove_file(two.flag("unlinked")).unwrap();

    let laptop = &mut two.daemons[1];
    laptop.kill().unwrap();
    laptop.wait().unwrap();
    refuses(&two, "FEMME is not open on the laptop", &spawn);
    std::fs::remove_file(two.home("laptop").join(".local/bin/femmed")).unwrap();
    refuses(&two, "femmed is not installed on the laptop", &spawn);

    assert_eq!(two.count("box"), before);
    assert!(!has(&two.home("box").join("claude.ran"), "task"));
}

#[test]
fn a_link_that_drops_neither_loses_nor_doubles() {
    let two = Two::start();
    std::fs::write(two.flag("cut"), "").unwrap();
    let id = two.local(&long("start-it"));
    assert!(!two.flag("cut").exists(), "the link was cut");
    two.ok("box", &["wait", &id]);
    assert_eq!(two.count("laptop"), 1);

    std::fs::write(two.flag("cut"), "").unwrap();
    two.ok("box", &["send", &id, &long("again-it")]);
    assert!(!two.flag("cut").exists(), "the link was cut");
    let started = Instant::now();
    let asked = || two.ok("laptop", &["read", &id]);
    while !asked().contains("again-it") {
        assert!(started.elapsed() < WAIT, "it arrives");
        std::thread::sleep(Duration::from_millis(50));
    }
    two.ok("box", &["wait", &id]);
    let asked = asked();
    for text in ["start-it", "again-it"] {
        let sent = |m: &&str| m.starts_with("[user]") && m.contains(text);
        assert_eq!(asked.split("\n\n").filter(sent).count(), 1, "{asked}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_laptop_of_another_version_says_so() {
    let mut two = tokio::task::spawn_blocking(Two::start).await.unwrap();
    two.daemons[1].kill().unwrap();
    two.daemons[1].wait().unwrap();
    std::fs::remove_file(two.sock("laptop")).unwrap();
    let listener = tokio::net::UnixListener::bind(two.sock("laptop")).unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (r, w) = stream.into_split();
                let conn = femme_transport::mux_server(r, w);
                let Ok((StreamKind::Ctrl, mut tx, mut rx)) = conn.accept().await else {
                    return;
                };
                let Ok(Some(C2S::Hello { .. })) = rx.recv_msg::<C2S>().await else {
                    return;
                };
                let msg = "protocol 1 is not supported".to_owned();
                let code = ErrCode::Unsupported;
                let _ = tx
                    .send(&S2C::Resp {
                        op: femme_proto::Id(0),
                        result: Err(WireErr { code, msg }),
                    })
                    .await;
                tokio::time::sleep(WAIT).await;
            });
        }
    });
    let why = tokio::task::spawn_blocking(move || {
        two.no(&[
            "spawn", "--local", "--model", "haiku", "--cwd", "/tmp", "task",
        ])
    });
    let why = tokio::time::timeout(WAIT, why).await.unwrap().unwrap();
    assert!(
        why.contains("not supported") && why.contains("has to be updated"),
        "{why}"
    );
}
