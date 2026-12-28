//! The fake `opencode` (`fixtures/opencode/fake-opencode.py`) speaks what `OpencodeDriver`
//! expects: every prompt its header documents, driven through the real driver over pipes.
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use femme_agents::{driver_for, AgentEvent, AgentStatus, Launch, Out, StopReason};
use femme_proto::rpc::PromptHow;
use femme_proto::state::{Agent, ItemKind, ItemStatus};

const KNOWN: &str = "ses_fake0000000000000000000000";

struct Rig {
    driver: Box<dyn femme_agents::Driver>,
    out: Out,
    stdin: std::process::ChildStdin,
    lines: mpsc::Receiver<Vec<u8>>,
    offset: u64,
    events: Vec<AgentEvent>,
    child: std::process::Child,
}

impl Rig {
    fn start(bin: &str, launch: &Launch) -> Rig {
        let driver = driver_for(Agent::Opencode);
        let spawn = driver.spawn(launch);
        let mut child = Command::new(format!("{bin}/{}", spawn.cmd[0]))
            .args(&spawn.cmd[1..])
            .envs(spawn.env.iter().cloned())
            .current_dir(&spawn.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for l in BufReader::new(stdout).split(b'\n') {
                if tx.send(l.unwrap()).is_err() {
                    break;
                }
            }
        });
        let mut rig = Rig {
            driver,
            out: Out::default(),
            stdin,
            lines: rx,
            offset: 0,
            events: Vec::new(),
            child,
        };
        rig.driver.on_start(launch, &mut rig.out);
        rig.flush();
        rig
    }

    fn flush(&mut self) {
        let b = self.out.take();
        if !b.is_empty() {
            self.stdin.write_all(&b).unwrap();
            self.stdin.flush().unwrap();
        }
    }

    fn prompt(&mut self, text: &str) {
        self.driver
            .prompt(text, PromptHow::Queue, &mut self.out)
            .unwrap();
        self.flush();
    }

    /// Feed lines until `pred` holds on the events since the call (or 10 s pass).
    fn until(&mut self, what: &str, pred: impl Fn(&[AgentEvent]) -> bool) -> Vec<AgentEvent> {
        let t0 = Instant::now();
        let start = self.events.len();
        while !pred(&self.events[start..]) {
            assert!(
                t0.elapsed() < Duration::from_secs(10),
                "{what}: not seen; events so far: {:#?}",
                &self.events[start..]
            );
            match self.lines.recv_timeout(Duration::from_millis(200)) {
                Ok(line) => {
                    let ev = self.driver.on_line(self.offset, &line, &mut self.out);
                    self.offset += line.len() as u64 + 1;
                    self.flush();
                    self.events.extend(ev);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let code = self.child.wait().unwrap().code();
                    let ev = self.driver.on_exit(code);
                    self.events.extend(ev);
                    assert!(
                        pred(&self.events[start..]),
                        "{what}: exited {code:?}: {:#?}",
                        &self.events[start..]
                    );
                }
            }
        }
        self.events[start..].to_vec()
    }

    fn turn(&mut self, what: &str) -> Vec<AgentEvent> {
        self.until(what, |e| {
            e.iter().any(|x| matches!(x, AgentEvent::TurnEnded { .. }))
        })
    }
}

fn texts(ev: &[AgentEvent], kind: ItemKind) -> Vec<String> {
    ev.iter()
        .filter_map(|e| match e {
            AgentEvent::ItemCompleted { kind: k, body, .. } if *k == kind => {
                body["text"].as_str().map(str::to_owned)
            }
            _ => None,
        })
        .collect()
}

fn stop(ev: &[AgentEvent]) -> StopReason {
    ev.iter()
        .find_map(|e| match e {
            AgentEvent::TurnEnded { stop, .. } => Some(stop.clone()),
            _ => None,
        })
        .unwrap()
}

#[test]
fn the_fake_opencode_drives_every_path_the_daemon_uses() {
    if Command::new("python3")
        .arg("-c")
        .arg("pass")
        .status()
        .is_err()
    {
        eprintln!("no python3: skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("femme-fake-opencode-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // written by another process, so that no fork of this one can hold it open when it is run
    let wrote = std::process::Command::new("sh")
        .args(["-c", "printf %s \"$1\" > \"$0\" && chmod 755 \"$0\""])
        .arg(dir.join("opencode"))
        .arg(include_str!("../fixtures/opencode/fake-opencode.py"))
        .status();
    assert!(wrote.unwrap().success());
    let bin = dir.display().to_string();
    let launch = Launch {
        cwd: std::env::temp_dir().display().to_string(),
        model: Some("subq/subq-savant-1.4".into()),
        effort: Some("high".into()),
        ..Default::default()
    };
    let mut r = Rig::start(&bin, &launch);
    r.prompt("model"); // held until the session is ready and the model and effort are set
    let ev = r.turn("model");
    assert!(
        matches!(&ev[0], AgentEvent::Started { model: Some(m), agent_sid } if m == "opencode/muse-ember-1.1-free" && agent_sid.starts_with("ses_")),
        "{ev:#?}"
    );
    assert!(ev.contains(&AgentEvent::ModelChanged("subq/subq-savant-1.4".into())));
    assert_eq!(texts(&ev, ItemKind::UserMessage), ["model"]);
    assert_eq!(
        texts(&ev, ItemKind::AssistantMessage),
        ["model: subq/subq-savant-1.4 effort: high"]
    );
    assert_eq!(stop(&ev), StopReason::EndTurn);
    let sid = r.driver.agent_session_id().unwrap().to_owned();

    r.prompt("tool");
    let ev = r.turn("tool");
    assert!(ev.iter().any(|e| matches!(e, AgentEvent::ItemCompleted { kind: ItemKind::ToolResult, status: ItemStatus::Completed, body, .. } if body["output"] == "hi\n")));
    assert_eq!(texts(&ev, ItemKind::AssistantMessage), ["done"]);

    r.prompt("think");
    let ev = r.turn("think");
    assert_eq!(texts(&ev, ItemKind::Thinking), ["Thinking about it."]);

    // a prompt while a turn runs is held (opencode refuses a second one), then runs
    r.prompt("slow");
    r.until("slow tool", |e| {
        e.iter().any(|x| {
            matches!(
                x,
                AgentEvent::ItemStarted {
                    kind: ItemKind::ToolCall,
                    ..
                }
            )
        })
    });
    r.prompt("after");
    assert_eq!(r.driver.held_prompts().len(), 1);
    // a message for the running turn waits for its end, behind the one already held
    r.driver
        .prompt("steer", PromptHow::Steer, &mut r.out)
        .unwrap();
    assert_eq!(r.driver.held_prompts().len(), 2);
    r.driver.interrupt(&mut r.out).unwrap();
    r.flush();
    let ev = r.turn("cancel");
    assert_eq!(stop(&ev), StopReason::Interrupted);
    assert!(ev.iter().any(|e| matches!(
        e,
        AgentEvent::ItemCompleted {
            kind: ItemKind::ToolCall,
            status: ItemStatus::Failed,
            ..
        }
    )));
    let ev = r.turn("after");
    assert_eq!(texts(&ev, ItemKind::AssistantMessage), ["echo: after"]);
    let ev = r.turn("steer");
    assert_eq!(texts(&ev, ItemKind::AssistantMessage), ["echo: steer"]);

    r.driver.set_permission_mode("plan", &mut r.out).unwrap();
    r.flush();
    r.until("plan mode", |e| {
        e.contains(&AgentEvent::PermissionMode("plan".into()))
    });

    r.prompt("fail");
    let ev = r.turn("fail");
    assert_eq!(
        stop(&ev),
        StopReason::Error("fake opencode: the model call failed".into())
    );
    assert_eq!(r.driver.status(), AgentStatus::Idle);

    r.driver.set_model("no-such/model", &mut r.out).unwrap();
    r.flush();
    let ev = r.until("bad model", |e| {
        e.iter().any(|x| {
            matches!(
                x,
                AgentEvent::ItemCompleted {
                    kind: ItemKind::Event,
                    ..
                }
            )
        })
    });
    assert!(texts(&ev, ItemKind::Event)[0].contains("model not found"));

    drop(r.stdin);
    let code = r.child.wait().unwrap().code();
    assert_eq!(code, Some(0));
    assert!(!sid.is_empty());

    // a known session resumes without history, on the model it has; an unknown one falls back
    // to load, then new
    let mut r = Rig::start(
        &bin,
        &Launch {
            resume: Some(KNOWN.into()),
            model: None,
            ..launch.clone()
        },
    );
    let ev = r.until("resumed", |e| {
        e.iter().any(|x| matches!(x, AgentEvent::Started { .. }))
    });
    assert!(ev.contains(&AgentEvent::Started {
        agent_sid: KNOWN.into(),
        model: Some("opencode/muse-ember-1.1-free".into())
    }));
    assert!(texts(&ev, ItemKind::UserMessage).is_empty());
    let mut r = Rig::start(
        &bin,
        &Launch {
            resume: Some("ses_nope".into()),
            ..launch
        },
    );
    let ev = r.until("new after failed resume", |e| {
        e.iter().any(|x| matches!(x, AgentEvent::Started { .. }))
    });
    assert!(texts(&ev, ItemKind::Event)[0].contains("session not found"));
    let _ = std::fs::remove_dir_all(&dir);
}
