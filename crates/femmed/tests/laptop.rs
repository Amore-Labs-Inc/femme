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

/// The link, both ways: `pc` is the laptop, `srv` is what the laptop calls the box, which does not
/// answer while there is a `$D/no-server`. `$D/unlinked`: the ssh config knows no laptop. `$D/away`: it does not answer.
/// `$D/hangs`: nor does it say so, as one that has just gone to sleep.
/// `$D/cut`: the connection that carries a long text ([`long`]) ends as soon as the laptop has it and
/// before the laptop's answer is back, once.
const SSH: &str = r#"#!/bin/sh
D=__DIR__
printf '%s\n' "$*" >> $D/ssh.log
if [ "$1" = -G ]; then
  echo "hostname pc"; [ -e $D/unlinked ] || [ $HOME = $D/laptop ] || echo "proxycommand nc -U /x"; exit 0
fi
to=laptop; case " $* " in *" -- srv "*) to=box;; esac
down() { echo "nc: /x/pc.ssh: Connection refused" >&2; exit 255; }
[ $to = laptop ] && [ -e $D/away ] && down
[ $to = box ] && [ -e $D/no-server ] && down
for last; do :; done
[ $to = laptop ] && [ -e $D/hangs ] && exec sleep 30
run="env -i HOME=$D/$to PATH=/usr/bin:/bin sh -c"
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

    /// The state of the daemon of `machine`: on the laptop, where the app's daemon has it.
    fn state(&self, machine: &str) -> PathBuf {
        let name = if machine == "box" {
            "femme"
        } else {
            "femme-local"
        };
        self.home(machine).join(".local/state").join(name)
    }

    fn sock(&self, machine: &str) -> PathBuf {
        self.state(machine).join("femmed.sock")
    }

    /// Starts the daemon of `machine`.
    fn up(&mut self, machine: &str) {
        let home = self.home(machine);
        let log = std::fs::File::create(home.join("log")).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_femmed"))
            .args(["local", "--state"])
            .arg(self.state(machine))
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
        self.run_in(machine, &self.manager.0, args)
    }

    /// The same inside chat `sid`, and whether it worked: what it printed, or why not.
    fn worker(&self, sid: &str, args: &[&str]) -> Result<String, String> {
        let o = self.run_in("laptop", sid, args);
        let say = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        match o.status.success() {
            true => Ok(say(&o.stdout)),
            false => Err(say(&o.stderr)),
        }
    }

    fn run_in(&self, machine: &str, sid: &str, args: &[&str]) -> Output {
        self.command(machine, sid, args).output().unwrap()
    }

    fn command(&self, machine: &str, sid: &str, args: &[&str]) -> Command {
        let path = format!("{}:/usr/bin:/bin", self.dir.path().join("bin").display());
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_femmed"));
        cmd.args(args)
            .env_clear()
            .env("HOME", self.home(machine))
            .env("PATH", &path)
            .env("FEMME_SOCK", self.sock(machine))
            .env("FEMME_SID", sid)
            .env("FEMME_SSH", "srv")
            .env("FEMME_SERVER_SOCK", self.sock("box"))
            .current_dir(self.home(machine))
            .stdin(Stdio::null());
        cmd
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

    /// Asks `f` until it says yes.
    fn until(&self, what: &str, f: impl Fn() -> bool) {
        let started = Instant::now();
        while !f() {
            assert!(started.elapsed() < WAIT, "{what}; {}", self.log("laptop"));
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// How many chats `machine` has. `machine` has.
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
    // nor from a `femmed local` on the box in its usual folder, whose socket ends as the laptop's
    let usual = two.home("box").join("x/femme-local");
    std::fs::create_dir(two.home("box").join("x")).unwrap();
    std::os::unix::fs::symlink(two.state("box"), &usual).unwrap();
    let mut cmd = two.command("box", &two.manager.0, &spawn);
    let o = cmd
        .env("FEMME_SOCK", usual.join("femmed.sock"))
        .output()
        .unwrap();
    let why = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(
        !o.status.success() && why.contains("does not answer"),
        "{why}"
    );
    for args in [
        &["read", &id][..],
        &["wait", &id],
        &["send", &id, "x"],
        &["stop", &id],
        &["close", &id],
    ] {
        refuses(&two, "the laptop does not answer", args);
    }
    // what ssh itself says is not shown, unless it is asked for
    let o = two.run("box", &["chats"]);
    assert!(o.status.success() && o.stderr.is_empty(), "{o:?}");
    let list = String::from_utf8_lossy(&o.stdout).into_owned();
    let mut shown = two.command("box", &two.manager.0, &["chats"]);
    let shown = shown.env("FEMME_LINK_DEBUG", "1").output().unwrap().stderr;
    assert!(String::from_utf8_lossy(&shown).contains("Connection refused"));
    assert!(
        list.contains(&two.manager.0),
        "its own chats are listed all the same: {list}"
    );
    assert!(list.contains("chats on the laptop are not shown"), "{list}");
    std::fs::remove_file(two.flag("away")).unwrap();

    std::fs::write(two.flag("unlinked"), "").unwrap();
    refuses(&two, "no laptop is linked to this machine", &spawn);
    refuses(&two, "no chat", &["read", "nobody"]);
    assert!(two.ok("box", &["chats"]).contains("no laptop is linked"));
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
fn the_laptop_is_asked_only_when_a_chat_was_started_there_and_never_for_long() {
    let two = Two::start();
    let asked = || std::fs::read_to_string(two.flag("ssh.log")).map_or(0, |l| l.lines().count());
    // nothing was started there: as if there were no laptop
    std::fs::write(two.flag("hangs"), "").unwrap();
    let nobody = femme_proto::Id::new().to_string();
    assert!(!two.ok("box", &["chats"]).contains("laptop"));
    for args in [
        &["read", "nobody"][..],
        &["send", "nobody", "x"],
        &["stop", "nobody"],
        &["close", "nobody"],
    ] {
        let no = two.no(args);
        assert!(no.contains("no chat") && !no.contains("laptop"), "{no}");
    }
    two.ok("box", &["wait", "--timeout", "1", &nobody]);
    assert_eq!(asked(), 0);
    std::fs::remove_file(two.flag("hangs")).unwrap();

    let id = two.local("work");
    assert!(two.ok("box", &["chats"]).contains(&id));
    // away: at once; asleep a moment ago: its own chats at once and the rest after the limit
    for (how, limit) in [("away", 2), ("hangs", 7)] {
        std::fs::write(two.flag(how), "").unwrap();
        let started = Instant::now();
        let list = two.ok("box", &["chats"]);
        assert!(
            started.elapsed() < Duration::from_secs(limit),
            "{how}: {:?}",
            started.elapsed()
        );
        assert!(
            list.starts_with(&two.manager.0) && list.contains("are not shown"),
            "{list}"
        );
        std::fs::remove_file(two.flag(how)).unwrap();
    }
    assert!(two.ok("box", &["chats"]).contains(&id), "it is shown again");

    // the last one is closed: said once, then the laptop is left alone
    two.ok("box", &["close", &id]);
    assert!(two
        .ok("box", &["chats"])
        .contains("no chat started from here is open"));
    let before = asked();
    assert!(!two.ok("box", &["chats"]).contains("laptop"));
    assert_eq!(asked(), before);
    // what it said can still be read, and the next one is seen
    assert!(two.ok("box", &["read", &id]).contains("echo: work"));
    let id = two.local("more");
    assert!(two.ok("box", &["chats"]).contains(&id));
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

#[test]
fn a_worker_on_the_laptop_reports_to_the_chat_that_started_it_and_to_no_other() {
    let two = Two::start();
    let id = two.local("work");
    let other = two.ok("box", &["open", "--prompt", "somebody else"]);
    let boss = &two.manager;

    let sent = two.worker(&id, &["send", &boss.1, "the-first-report"]);
    assert!(sent.as_ref().is_ok_and(|s| s.contains(&boss.0)), "{sent:?}");
    let got = || two.ok("box", &["read", &boss.0]);
    two.until("it arrives", || got().contains("the-first-report"));
    // it is signed with the worker, which the manager can answer
    let chats = two.ok("box", &["chats"]);
    let line = chats.lines().find(|l| l.contains(&id)).unwrap();
    let handle = line.split(['(', ')']).nth(1).unwrap();
    assert!(
        got().contains(&format!("[from FEMME chat {handle}")),
        "{}",
        got()
    );

    for chat in [other.trim(), "nobody"] {
        let no = two.worker(&id, &["send", chat, "x"]).unwrap_err();
        assert!(
            no.contains("not sent") && no.contains("only the chat"),
            "{no}"
        );
    }
    // the way back is for sending: nothing of the box is read or stopped over it
    for args in [
        &["read", &boss.0][..],
        &["stop", &boss.0],
        &["close", &boss.0],
    ] {
        assert!(two.worker(&id, args).is_err(), "{args:?}");
    }
    assert!(!two.ok("laptop", &["chats"]).contains(&boss.0));
    // a chat the user opened on the laptop has no such way
    let own = two.ok("laptop", &["open", "--prompt", "mine"]);
    let no = two.worker(own.trim(), &["send", &boss.1, "x"]).unwrap_err();
    assert!(no.contains("no chat"), "{no}");

    // a drop in the middle: once, not twice
    std::fs::write(two.flag("cut"), "").unwrap();
    two.worker(&id, &["send", &boss.1, &long("the-second-report")])
        .unwrap();
    assert!(!two.flag("cut").exists(), "the link was cut");
    two.until("it arrives", || got().contains("the-second-report"));
    let sent = |m: &&str| m.starts_with("[user]") && m.contains("the-second-report");
    assert_eq!(got().split("\n\n").filter(sent).count(), 1, "{}", got());

    std::fs::write(two.flag("no-server"), "").unwrap();
    let no = two
        .worker(&id, &["send", &boss.1, "the-lost-report"])
        .unwrap_err();
    assert!(
        no.contains("not sent: the server cannot be reached"),
        "{no}"
    );
    assert_eq!(no.trim().lines().count(), 1, "one plain line: {no}");
    std::fs::remove_file(two.flag("no-server")).unwrap();
    assert!(!got().contains("the-lost-report"));

    let args = std::fs::read_to_string(two.flag("ssh.log")).unwrap();
    assert!(args.contains(" srv ") && !args.contains("report"), "{args}");
}

#[test]
fn what_a_worker_starts_stays_on_the_laptop() {
    let two = Two::start();
    let id = two.local("work");
    let before = two.count("box");
    for (n, how) in [&["--local"][..], &[]].into_iter().enumerate() {
        let task = format!("child {n}");
        let args = [&["spawn", "--model", "haiku"][..], how, &[&task]].concat();
        let child = two.worker(&id, &args).unwrap();
        let child = child.split_whitespace().next().unwrap();
        // the manager sees it, under the worker, and can read it
        let chats = two.ok("box", &["chats"]);
        let line = chats.lines().find(|l| l.contains(child)).expect(&chats);
        assert!(
            line.contains("(local") && line.contains("spawned by"),
            "{line}"
        );
        assert!(two
            .ok("box", &["wait", child])
            .contains(&format!("echo: {task}")));
    }
    assert_eq!(two.count("box"), before);
    assert!(!has(&two.home("box").join("claude.ran"), "child"));
}

#[test]
fn a_worker_that_asks_shows_its_manager_the_question() {
    let two = Two::start();
    let id = two.local("ask");
    let said = two.ok("box", &["wait", &id]);
    assert!(
        said.contains("waiting on a question for the user"),
        "{said}"
    );
    let read = two.ok("box", &["read", &id]);
    for shown in [&said, &read] {
        assert!(shown.contains("1. a") && shown.contains("2. b"), "{shown}");
        assert!(shown.contains("it waits for an answer"), "{shown}");
    }
    assert!(two.ok("box", &["chats"]).contains("Blocked"));
    // stopped, it takes messages again
    two.ok("box", &["stop", &id]);
    two.until("the question is taken back", || {
        two.run("box", &["send", &id, "take b"]).status.success()
    });
    let read = || two.ok("box", &["read", &id]);
    two.until("it goes on", || read().contains("take b"));
    let said = two.ok("box", &["wait", &id]);
    assert!(
        said.contains("done") && !read().contains("it waits for an answer"),
        "{said}"
    );
}

#[test]
fn a_worker_goes_on_while_the_app_is_closed_and_its_answer_is_found_after() {
    let mut two = Two::start();
    let close = |two: &mut Two| {
        // as the app ends its daemon
        let mut d = two.daemons.pop().unwrap();
        let pid = d.id().to_string();
        assert!(Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .unwrap()
            .success());
        assert!(d.wait().unwrap().success());
    };
    let waits = |two: &Two, id: &str| {
        let mut wait = two.command("box", &two.manager.0, &["wait", id]);
        let wait = wait.stdout(Stdio::piped()).stderr(Stdio::piped());
        let wait = wait.spawn().unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        wait
    };
    let told = |wait: Child| {
        let o = wait.wait_with_output().unwrap();
        let say = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (o.status.success(), say(&o.stdout) + &say(&o.stderr))
    };

    // a restart, as for an update, in the middle of a turn that is waited for
    let id = two.local("slow");
    let wait = waits(&two, &id);
    close(&mut two);
    std::thread::sleep(Duration::from_secs(1));
    two.up("laptop");
    let (ok, said) = told(wait);
    assert!(
        ok && said.contains("done") && said.contains("all answered"),
        "{said}"
    );
    assert!(said.contains("tick 50"), "its whole turn: {said}");

    // closed, and it stays closed: said while waiting, and when asked anew
    let id = two.local("slow");
    let wait = waits(&two, &id);
    close(&mut two);
    let no = two.worker(&id, &["send", &two.manager.1, "x"]).unwrap_err();
    assert!(
        no.contains("not sent: FEMME is closed on this laptop"),
        "{no}"
    );
    let (ok, said) = told(wait);
    assert!(
        !ok && said.contains("FEMME on the laptop was closed"),
        "{said}"
    );
    assert!(said.contains(&id), "{said}");
    assert!(two
        .no(&["wait", &id])
        .contains("FEMME is not open on the laptop"));
    // it went on by itself, and is found once the app is open again
    two.up("laptop");
    let started = Instant::now();
    let said = two.ok("box", &["wait", &id]);
    assert!(said.contains("done") && said.contains("tick 50"), "{said}");
    assert!(
        started.elapsed() < Duration::from_secs(6),
        "it was done already"
    );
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
