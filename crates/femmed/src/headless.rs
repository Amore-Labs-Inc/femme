//! Headless sessions (M3): the agent runs with piped stdio in its session's holder, and one actor
//! task per session drives it through the sans-IO driver of `femme-agents`. The actor owns the
//! driver: commands (prompt, interrupt, answer, model, takeover, close) arrive on a channel, the
//! agent's stdout arrives from the holder's spool, and after EVERY driver call what the driver
//! wants written goes to the agent's stdin. What the driver reports lands in the store (transcript
//! items, the session's status) and on the hub, and the spool offset that covers it is committed in
//! the same transaction, then told to the holder.
//!
//! A daemon restart leaves the agent running in its holder: [`Daemon::reconcile`] calls
//! [`reattach`], which builds a fresh driver, `attach`es it with what was persisted (`agent_state`)
//! and replays the spool from `spool_committed`. A replay writes nothing that is already there
//! ([`put`]), so the transcript after a restart is the one an uninterrupted run would have made.
//!
//! The takeover machine ([`crate::takeover`]) runs in the actor too: it moves a session between its
//! headless agent and the agent's own TUI in pane 1, never with two agent processes at once.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use bytes::Bytes;
use femme_agents::calls::Meter;
use femme_agents::hooks::HookEvent;
use femme_agents::items::{body, Event, QuestionItem, TurnEnd};
use femme_agents::{
    driver_for, AgentEvent, AgentStatus, Attach, Driver, DropReason, Error as DriverError,
    HeldPrompt, Launch, Out, StopReason,
};
use femme_proto::holder::{HolderEvent, Target};
use femme_proto::rpc::{Answer, PromptHow};
use femme_proto::state::{
    Agent, Attention, BgTask, Context, Goal, GoalState, Item, ItemKind, ItemStatus, McpServer,
    Mode, Question, Session, SessionStatus,
};
use femme_proto::{Id, Sid};
use femme_store::calls::ModelCall;
use femme_store::{items as store_items, sessions, Store, Tx};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::time::Instant;

use self::recompact::{is_compact, own_effort, Recompact, Step};
pub(crate) use self::recompact::{COMPACT_EFFORT, RESUME};
use crate::codex_accounts::Starting;
use crate::config::Config;
use crate::core::CoreError;
use crate::daemon::{core_err, now_ms, Daemon};
use crate::holder_client::{Holder, SpoolLines};
use crate::notify::Turn;
use crate::router::asks::Ending;
use crate::scheduler::UsageSnapshot;
use crate::sent;
use crate::session::{
    agent_label, find_on_path, gateway_env, gone, holder_err, label, COLS, MAIN, ROWS,
};
use crate::takeover::{Act, Ev, Phase, Takeover, SIGTERM};

pub(crate) mod backfill;
pub(crate) mod btw;
pub(crate) mod codex_account;
pub(crate) use codex_account::is_wait_line;
pub(crate) mod convs;
pub(crate) mod fork;
pub(crate) mod handoff;
pub(crate) mod mcp;
pub(crate) mod pi_convs;
mod recompact;
pub(crate) mod title;
pub(crate) mod upgrade;

/// What ends the agent's TUI politely. ponytail: Claude's, for every agent; Codex and Pi get theirs
/// when their TUIs are wired.
const EXIT_CMD: &str = "/exit\r";
/// From an unrequested exit to the restart.
const RESTART_DELAY: Duration = Duration::from_secs(2);
/// A second unrequested exit this soon after a restart fails the session.
const FAIL_WINDOW: Duration = Duration::from_secs(30);
/// How long, after an exit, the actor waits for the spool bytes the agent wrote before it died.
const DRAIN: Duration = Duration::from_secs(2);
/// The takeover machine's clock.
const TICK: Duration = Duration::from_millis(100);

/// How often a chat looks whether it may sleep: a quarter of `idle_sleep`, a minute at most;
/// never when that is zero.
fn doze_every(cfg: &Config) -> Option<Duration> {
    (!cfg.idle_sleep.is_zero())
        .then(|| (cfg.idle_sleep / 4).clamp(Duration::from_millis(250), Duration::from_secs(60)))
}

/// How often a chat looks whether it may move to a newly installed Claude Code: a few times per
/// `upgrade_idle`, a minute at most.
fn upgrade_every(cfg: &Config) -> Duration {
    (cfg.upgrade_idle / 4).clamp(Duration::from_secs(1), Duration::from_secs(60))
}
/// Items on a headless session's `/screen`, and the most of one item shown.
// ponytail: the last 50 items, each cut at 4000 bytes, no paging; the desktop reads the store's
// pages, add a cursor to `/screen` if a client wants the rest.
const SCREEN_ITEMS: usize = 50;
const SCREEN_ITEM_MAX: usize = 4000;
/// The most of the agent's stderr that goes into an `Event` item.
const STDERR_MAX: usize = 4096;

// ---- what the driver keeps that the spool does not hold -----------------------------------------

/// `agent_state.json`: [`Driver::pending_answers`] and the prompts that wait for the agent
/// ([`Driver::held_prompts`], and the ones waiting for the next process), written whenever they
/// change.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Saved {
    answers: Vec<(String, Answer)>,
    held: Vec<HeldPrompt>,
    /// The session began as a fork: the conversation it copies and the id of the copy (empty
    /// where the engine gives the copy its id: Codex, Antigravity, opencode). A new process
    /// forks (again) while the copy is not there: for Claude Code and pi, while the copy has no
    /// file of its own; for the others, while the row has no conversation.
    #[serde(default)]
    fork_from: Option<(String, String)>,
    /// The Claude Code the agent's process runs ([`Actor::version`]).
    #[serde(default)]
    version: Option<String>,
    /// The process made a scheduled task ([`Driver::cron_made`]).
    #[serde(default)]
    cron: bool,
    /// The process was ended because the chat was quiet ([`Actor::doze_check`]): nothing runs
    /// until the next message, across daemon restarts too.
    #[serde(default)]
    asleep: bool,
    /// The agent asked to be woken later ([`Driver::wakeup_pending`]): a new daemon's driver does
    /// not know, so [`Actor::wakeup_until`] waits it out.
    #[serde(default)]
    wakeup: bool,
    /// The engines the chat ran on before a `/model` moved it ([`handoff`]): moving back resumes
    /// the engine's own conversation.
    #[serde(default)]
    engines: Vec<handoff::Engine>,
    /// The history a moved chat's next message carries in front of it ([`handoff::preamble`]),
    /// until a message was sent with it.
    #[serde(default)]
    carry: Option<String>,
    /// A compaction on Haiku under way: a new daemon goes on with it, and so back to the chat's
    /// model.
    #[serde(default)]
    recompact: Option<Recompact>,
    /// The process has not been judged since it started ([`Young`]).
    #[serde(default)]
    young: Option<Young>,
    /// Codex: the key of the account the process runs on. A usage limit is that account's, whichever
    /// one is active by then.
    #[serde(default)]
    account: Option<String>,
    #[serde(default)]
    codex: codex_account::Logins,
    /// FEMME's name for the process that runs, a new one for each: what it read and the ends of its
    /// turns carry it ([`crate::sent::run_of`]), so that two of them can be told to be one
    /// process's.
    #[serde(default)]
    run: Option<String>,
    /// The row that says a compaction runs, until it ended: a new daemon ends it as this one would.
    #[serde(default)]
    compacting: Option<String>,
}

/// A process that was starting when the last daemon ended. An engine takes a message before it reads
/// any (pi; every one of them after a restart), so what it did not echo yet is no message lost: it
/// is judged [`JUDGE`] after its first word, or at the end of a turn. Saved, so that a second
/// restart does not judge it at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Young {
    /// It has said nothing yet.
    Silent,
    /// It has, and may be about to read.
    Spoke,
}

/// How long after its first word a process that rests has read what it was given.
const JUDGE: Duration = Duration::from_millis(if cfg!(test) { 400 } else { 5000 });

impl Saved {
    /// The state of a new session that is `copy`, a fork of conversation `parent`.
    pub(crate) fn forked(parent: String, copy: String) -> Saved {
        Saved {
            fork_from: Some((parent, copy)),
            ..Saved::default()
        }
    }

    pub(crate) fn json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

// ---- the handle ---------------------------------------------------------------------------------

type Reply = oneshot::Sender<Result<(), CoreError>>;
/// Where a take-back's outcome goes: the message's text, or `None` when the turn was only
/// interrupted.
type Taken = oneshot::Sender<Result<Option<String>, CoreError>>;

/// How long a take-back waits for the agent to give the message up.
// ponytail: an agent that refuses the rewind says nothing the driver passes on, so the request
// is answered "only interrupted" after this; make the driver say it if the wait ever shows.
const TAKE_BACK_WAIT: Duration = Duration::from_secs(20);

/// Where a background task's output goes: `(tail, truncated)`.
type Tail = oneshot::Sender<Result<(String, bool), CoreError>>;

/// How long a task's output is waited for (the CLI answers at once; a client asks again anyway).
const TASK_OUTPUT_WAIT: Duration = Duration::from_secs(5);

enum Cmd {
    Prompt {
        text: String,
        how: PromptHow,
        /// The id the agent is to echo it under ([`crate::sent`]).
        id: Option<String>,
        /// What the agent alone reads in front of it (a [`handoff::RECORD`]).
        before: Option<String>,
        reply: Reply,
    },
    Interrupt {
        reply: Reply,
    },
    /// Esc right after sending: the newest message comes back (`Some`: its text), or the turn is
    /// only interrupted (`None`).
    TakeBack {
        reply: Taken,
    },
    /// Ctrl+B: the foreground task of the call (or every one) goes to the background.
    Background {
        tool_use_id: Option<String>,
        reply: Reply,
    },
    /// Stop a background task.
    StopTask {
        task_id: String,
        reply: Reply,
    },
    /// The end of a background task's output.
    TaskOutput {
        task_id: String,
        reply: Tail,
    },
    /// Claude's MCP servers, after connecting to `reconnect` again when one is named.
    Mcp {
        reconnect: Option<String>,
        reply: mcp::Listed,
    },
    /// See [`Daemon::waits_for_account`].
    Waits {
        reply: oneshot::Sender<Option<String>>,
    },
    /// A chat that gave up ([`Actor::fail`]) starts its process once more.
    StartAgain {
        reply: Reply,
    },
    /// End an idle chat's process so that it starts again and reads its MCP servers anew.
    Restart {
        reply: Reply,
    },
    Answer {
        request_id: String,
        answer: Answer,
        reply: Reply,
    },
    SetModel {
        model: String,
        reply: Reply,
    },
    /// Claude's permission mode (`plan`, `auto`, ...).
    SetPermission {
        mode: String,
        reply: Reply,
    },
    Takeover {
        to: Mode,
        reply: Reply,
    },
    /// Stop everything: the holder and its children go.
    Close {
        done: oneshot::Sender<()>,
    },
    /// A hook of the agent's TUI (takeover phases that wait for a turn to end).
    Hook(HookEvent),
    /// The text streamed so far of the items still open (the store has them when they are done).
    Streams {
        reply: oneshot::Sender<HashMap<String, String>>,
    },
}

/// The way into a session's actor. Dropping the last one stops the actor and leaves the agent be.
#[derive(Clone)]
pub(crate) struct Head {
    tx: mpsc::Sender<Cmd>,
}

#[cfg(test)]
impl Head {
    /// A way in with no actor and no agent behind it: `on` gets each prompt's text, the id it is to
    /// be echoed under and what stood in front of it, and says how handing it over went; `start`
    /// says how starting a chat that gave up went; `waits` answers [`Daemon::waits_for_account`].
    pub(crate) fn stand_in(
        mut on: impl FnMut(String, Option<String>, Option<String>) -> Result<(), CoreError>
            + Send
            + 'static,
        mut start: impl FnMut() -> Result<(), CoreError> + Send + 'static,
        waits: std::sync::Arc<std::sync::Mutex<Option<String>>>,
        stops: std::sync::Arc<std::sync::Mutex<usize>>,
    ) -> Head {
        let (tx, mut rx) = mpsc::channel(8);
        tokio::spawn(async move {
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    Cmd::Prompt {
                        text,
                        id,
                        before,
                        reply,
                        ..
                    } => drop(reply.send(on(text, id, before))),
                    Cmd::StartAgain { reply } => drop(reply.send(start())),
                    Cmd::Waits { reply } => drop(reply.send(waits.lock().unwrap().clone())),
                    Cmd::Interrupt { reply } => {
                        *stops.lock().unwrap() += 1;
                        drop(reply.send(Ok(())));
                    }
                    _ => {}
                }
            }
        });
        Head { tx }
    }
}

impl Head {
    async fn call(&self, cmd: impl FnOnce(Reply) -> Cmd) -> Result<(), CoreError> {
        let (reply, answer) = oneshot::channel();
        self.tx.send(cmd(reply)).await.map_err(|_| gone())?;
        answer.await.map_err(|_| gone())?
    }

    /// A prompt for the agent, echoed by it under `id` when it takes one. The outer error: the actor
    /// ended over it, and nobody can tell whether the agent has it.
    pub(crate) async fn prompt_as(
        &self,
        text: &str,
        how: PromptHow,
        id: Option<String>,
        before: Option<String>,
    ) -> Result<Result<(), CoreError>, CoreError> {
        let (reply, answer) = oneshot::channel();
        let cmd = Cmd::Prompt {
            text: text.into(),
            how,
            id,
            before,
            reply,
        };
        if self.tx.send(cmd).await.is_err() {
            return Ok(Err(gone()));
        }
        answer.await.map_err(|_| gone())
    }

    async fn start_again(&self) -> Result<(), CoreError> {
        self.call(|reply| Cmd::StartAgain { reply }).await
    }

    pub(crate) async fn interrupt(&self) -> Result<(), CoreError> {
        self.call(|reply| Cmd::Interrupt { reply }).await
    }

    /// See [`Daemon::waits_for_account`]; the error: the actor ended over it.
    async fn waits_for_account(&self) -> Result<Option<String>, CoreError> {
        let (reply, answer) = oneshot::channel();
        let asked = self.tx.send(Cmd::Waits { reply }).await;
        asked.map_err(|_| gone())?;
        answer.await.map_err(|_| gone())
    }

    /// The session's newest message back as text, or `None` when its turn was only interrupted.
    pub(crate) async fn take_back(&self) -> Result<Option<String>, CoreError> {
        let (reply, answer) = oneshot::channel();
        self.tx
            .send(Cmd::TakeBack { reply })
            .await
            .map_err(|_| gone())?;
        match tokio::time::timeout(TAKE_BACK_WAIT, answer).await {
            Ok(r) => r.map_err(|_| gone())?,
            Err(_) => Ok(None),
        }
    }

    pub(crate) async fn background(&self, tool_use_id: Option<&str>) -> Result<(), CoreError> {
        self.call(|reply| Cmd::Background {
            tool_use_id: tool_use_id.map(str::to_owned),
            reply,
        })
        .await
    }

    pub(crate) async fn stop_task(&self, task_id: &str) -> Result<(), CoreError> {
        self.call(|reply| Cmd::StopTask {
            task_id: task_id.into(),
            reply,
        })
        .await
    }

    /// The end of the task's output and whether there was more before it.
    pub(crate) async fn task_output(&self, task_id: &str) -> Result<(String, bool), CoreError> {
        let (reply, answer) = oneshot::channel();
        let task_id = task_id.into();
        self.tx
            .send(Cmd::TaskOutput { task_id, reply })
            .await
            .map_err(|_| gone())?;
        match tokio::time::timeout(TASK_OUTPUT_WAIT, answer).await {
            Ok(r) => r.map_err(|_| gone())?,
            Err(_) => Err(CoreError::Busy),
        }
    }

    pub(crate) async fn answer(&self, request_id: &str, answer: Answer) -> Result<(), CoreError> {
        self.call(|reply| Cmd::Answer {
            request_id: request_id.into(),
            answer,
            reply,
        })
        .await
    }

    pub(crate) async fn set_model(&self, model: &str) -> Result<(), CoreError> {
        self.call(|reply| Cmd::SetModel {
            model: model.into(),
            reply,
        })
        .await
    }

    pub(crate) async fn set_permission(&self, mode: &str) -> Result<(), CoreError> {
        self.call(|reply| Cmd::SetPermission {
            mode: mode.into(),
            reply,
        })
        .await
    }

    pub(crate) async fn takeover(&self, to: Mode) -> Result<(), CoreError> {
        self.call(|reply| Cmd::Takeover { to, reply }).await
    }

    pub(crate) async fn close(&self) {
        let (done, wait) = oneshot::channel();
        if self.tx.send(Cmd::Close { done }).await.is_ok() {
            let _ = wait.await;
        }
    }

    /// Passes a TUI hook on (fire and forget: the hook route must not wait for the actor).
    pub(crate) fn hook(&self, ev: HookEvent) {
        let _ = self.tx.try_send(Cmd::Hook(ev));
    }

    /// What the open items have streamed so far (empty when the actor is gone).
    pub(crate) async fn streams(&self) -> HashMap<String, String> {
        let (reply, answer) = oneshot::channel();
        if self.tx.send(Cmd::Streams { reply }).await.is_err() {
            return HashMap::new();
        }
        answer.await.unwrap_or_default()
    }
}

fn driver_err(e: DriverError) -> CoreError {
    match e {
        DriverError::State(_) => CoreError::Busy,
        DriverError::UnknownRequest(_) => CoreError::Conflict(e.to_string()),
        DriverError::Unsupported(_) | DriverError::Bad(_) => CoreError::Bad(e.to_string()),
    }
}

// ---- entry points -------------------------------------------------------------------------------

/// Starts the agent of a new session in its holder and the actor that drives it. On failure the
/// holder is stopped (the caller deletes the session).
pub(crate) async fn start(
    d: &Daemon,
    s: &Session,
    holder: Holder,
    saved: Saved,
) -> Result<(), String> {
    let parent = saved.fork_from.as_ref().map(|(parent, _)| parent.clone());
    // a fork of another engine's chat was given that chat's transcript (`fork::copy_transcript`)
    let copied = parent.is_some() && s.agent != Agent::Claude;
    let mut a = Actor::new(d, s, holder.clone(), 0, 0, saved);
    let events = holder.subscribe();
    let up = async {
        a.spool = Some(holder.spool_read(0).await.map_err(|e| e.to_string())?);
        a.spawn_process(d, s.agent_sid.clone()).await
    };
    if let Err(e) = up.await {
        let _ = holder.shutdown().await;
        return Err(e);
    }
    // a resumed conversation: what it holds, before the stream adds to it. A fork's own file
    // comes with its first turn: until then what it holds is what the original does.
    if let Some(uuid) = parent.as_ref().or(s.agent_sid.as_ref()).filter(|_| !copied) {
        if s.agent == Agent::Pi {
            pi_convs::backfill(d, s.id, uuid);
        } else {
            backfill::run(d, s.id, uuid, None, None).await;
        }
    }
    if parent.is_some() {
        // the original's title, read with its history, is not the copy's
        let label = s.label.clone();
        let _ = d.update(s.id, |s| s.label = label);
    }
    a.launch(d, events);
    Ok(())
}

/// Takes over the actor of a session whose holder outlived the daemon. A headless session gets a
/// fresh driver, `attach`ed, and the spool replayed from `spool_committed`; one taken over by its
/// TUI gets the machine back in its TUI phase (and resumes headless if the TUI ended meanwhile).
pub(crate) async fn reattach(d: &Daemon, s: &Session, holder: Holder) -> Result<(), CoreError> {
    let info = holder.info().await.map_err(holder_err)?;
    let (committed, state) = d
        .store
        .read(|c| {
            Ok((
                sessions::spool_committed(c, s.id)?,
                sessions::agent_state(c, s.id)?,
            ))
        })
        .map_err(core_err)?;
    let (epoch, mut saved) = state.map_or((0, Saved::default()), |(epoch, json)| {
        (epoch, serde_json::from_str(&json).unwrap_or_default())
    });
    // a new holder of an old chat ([`pick_up`]) has had no agent yet, and goes on with the old file
    let kept = std::fs::metadata(d.sessions.dirs.spool(s.id)).map_or(0, |m| m.len());
    let (hi, alive, exit) = info.agent.as_ref().map_or((kept, false, -1), |a| {
        (a.spool_hi, a.alive, a.exit.unwrap_or(-1))
    });
    // started by a daemon that named none
    if alive && saved.run.is_none() {
        saved.run = Some(new_run());
    }
    let mut a = Actor::new(d, s, holder.clone(), committed, epoch + 1, saved.clone());
    let events = holder.subscribe();
    if s.mode == Mode::Tui {
        // ponytail: what the headless agent wrote while the daemon was away, if anything, is not read
        a.committed = committed.max(hi);
        a.lines = SpoolLines::new(a.committed);
        a.recv_end = a.committed;
        a.spool = Some(holder.spool_read(a.committed).await.map_err(holder_err)?);
        if info.panes.iter().any(|p| p.no == MAIN && p.alive) {
            d.view(&holder, s.id).await?;
        } else {
            a.boot_acts = a.machine.step(Ev::PaneExited);
        }
    } else {
        let from = committed.min(hi);
        a.committed = from;
        a.lines = SpoolLines::new(from);
        a.recv_end = from;
        let path = d.sessions.path(&d.cfg);
        let launch = Launch {
            cwd: s.cwd.clone(),
            model: s.model.clone(),
            resume: s.agent_sid.clone(),
            fork_from: None,
            extra_env: d.sessions.child_env(&d.cfg, &path),
            hooks_path: None,
            effort: None,
        };
        let attach = Attach {
            resume_offset: from,
            agent_sid: s.agent_sid.clone(),
            model: s.model.clone(),
            answers: saved.answers.clone(),
            epoch: u32::try_from(a.epoch).unwrap_or(u32::MAX),
        };
        a.driver.attach(&launch, &attach, &mut a.out);
        d.write(|tx, _| tx.set_agent_state(s.id, a.epoch, &saved.json()))?;
        a.flush().await;
        a.spool = Some(holder.spool_read(from).await.map_err(holder_err)?);
        a.replay_until = Some(hi);
        a.live = alive;
        a.young = match saved.young {
            _ if !alive => None,
            None if s.status != SessionStatus::Starting => None,
            Some(Young::Spoke) => Some(Young::Spoke),
            _ if from < hi => Some(Young::Spoke),
            _ => Some(Young::Silent),
        };
        if alive {
            a.saved.asleep = false;
        } else if !saved.asleep {
            a.dead_at_attach = Some(exit);
        }
        a.resend = saved.held;
    }
    a.launch(d, events);
    Ok(())
}

impl Daemon {
    /// Starts a chat that gave up once more, on the user's word; nothing for any other. It is not
    /// tried again by itself: `Busy` when it did not start, and its row is `Failed` as before.
    pub async fn start_again(&self, sid: Sid) -> Result<(), CoreError> {
        let s = self.session(sid)?;
        if s.status != SessionStatus::Failed {
            return Ok(());
        }
        self.taken_up(&s).await?.start_again().await
    }

    /// The way to the actor a message to `s` goes to. A chat that gave up under an earlier daemon
    /// gets its actor now; a lead's does when its message is said again, and until then the answer
    /// is the one its actor would give.
    pub(crate) async fn head_for(&self, s: &Session) -> Result<Head, CoreError> {
        match s.status {
            SessionStatus::Failed if crate::org::is_lead(self, s.id) => {
                let stopped = || CoreError::Internal(LEAD_STOPPED.into());
                self.sessions.head(s.id).ok_or_else(stopped)
            }
            SessionStatus::Failed => self.taken_up(s).await,
            SessionStatus::Interrupted | SessionStatus::Crashed => {
                self.sessions.head(s.id).ok_or_else(gone)
            }
            _ => {
                let away = || CoreError::Internal(NOT_BACK.into());
                self.sessions.head(s.id).ok_or_else(away)
            }
        }
    }

    async fn taken_up(&self, s: &Session) -> Result<Head, CoreError> {
        // two messages at once take it up once
        let _one = self.sessions.taking_up.lock().await;
        if self.sessions.head(s.id).is_none() {
            pick_up(self, s).await?;
        }
        self.sessions.head(s.id).ok_or_else(gone)
    }
}

/// The event of an agent's process that ended and nobody had asked it to.
fn exit_line(agent: &str, how: &str) -> String {
    format!("{agent}{EXITED}{how})")
}

const EXITED: &str = " exited (";

/// How the process ended, when an event's text is an [`exit_line`]. The turn it ended in is stored as
/// interrupted, as one the user stopped is.
pub(crate) fn exited(text: &str) -> Option<&str> {
    let (agent, rest) = text.split_once(EXITED)?;
    let how = rest.split_once(')')?.0;
    (agent.len() < 24).then_some(how)
}

/// Why a message in a lead's own chat did not reach it: only its button starts a lead that gave up.
const LEAD_STOPPED: &str = "this lead stopped and did not start again, so it did not get this \
    message. Send it from the org chart: \"say it again\" there starts it.";

/// Why a message did not reach a chat whose holder has not answered since the daemon started.
const NOT_BACK: &str = "FEMME has just restarted and this chat is not back yet, so it did not get \
    this message. Send it again in a moment.";

/// The answer to a stop while the chat changes engines and a message waits for the new one.
const MOVING: &str = "not stopped, the chat is still moving to the other engine: stop it again \
                      when the answer begins";

/// Why a message did not reach a chat whose process did not start.
const NOT_STARTED: &str =
    "the chat did not start, so it did not get this message. Send it again to try once more.";

/// An actor for a chat that gave up under a daemon that is gone: `reconcile` leaves such a chat
/// alone. It is taken over as one asleep, so that nothing starts by itself.
async fn pick_up(d: &Daemon, s: &Session) -> Result<(), CoreError> {
    let state = d.store.read(|c| sessions::agent_state(c, s.id));
    let (epoch, json) = state.map_err(core_err)?.ok_or(CoreError::NotFound)?;
    let holder = match Holder::connect(&d.sessions.dirs, s.id).await {
        Ok(h) => h,
        // it went with the box
        Err(_) => d.sessions.spawn_holder(s.id).await.map_err(holder_err)?,
    };
    let saved = Saved {
        asleep: true,
        ..serde_json::from_str(&json).unwrap_or_default()
    };
    d.write(|tx, _| tx.set_agent_state(s.id, epoch, &saved.json()))?;
    reattach(d, s, holder).await
}

// ---- the actor ----------------------------------------------------------------------------------

struct Actor {
    /// The daemon, weakly: dropping it stops the actor (upgraded while handling one event).
    d: Weak<Daemon>,
    sid: Sid,
    agent: Agent,
    holder: Holder,
    driver: Box<dyn Driver>,
    /// Times the process's model calls from the same lines ([`Actor::time_call`]).
    meter: Option<Meter>,
    out: Out,
    machine: Takeover,
    t0: Instant,
    /// An agent process runs: spawned or found, its exit not seen yet.
    live: bool,
    /// Nothing of this process has been read yet: its first line makes a `Starting` session ready.
    starting: bool,
    young: Option<Young>,
    /// When a young process is judged.
    judge_at: Option<Instant>,
    spool: Option<mpsc::Receiver<(u64, Bytes)>>,
    lines: SpoolLines,
    /// End of the spool bytes received so far.
    recv_end: u64,
    /// The spool offset the transcript is stored up to (the store's `spool_committed`).
    committed: u64,
    epoch: u64,
    /// What `agent_state` holds.
    saved: Saved,
    /// Replaying the spool of an agent that outlived the daemon, up to where it stood at attach.
    replay_until: Option<u64>,
    /// The agent was already dead at attach: its exit is handled when the replay is through.
    dead_at_attach: Option<i32>,
    /// Takeover steps to run first (the TUI ended while the daemon was away).
    boot_acts: Vec<Act>,
    fold: FoldState,
    /// Writes a commit could not store, tried again first by the next one: the offset they
    /// complete is not committed before they are.
    // ponytail: unbounded while the store keeps failing, each batch is only a few KiB; cap it (and
    // fail the session) if a store that stays broken is ever seen.
    pending_puts: Vec<Put>,
    /// Who waits for the take-back under way.
    taking: Option<Taken>,
    /// Who waits for a background task's output, by task id.
    tails: Vec<(String, Tail)>,
    /// Who waits for Claude's MCP servers, by what was asked ([`AgentEvent::McpServers::asked`]).
    mcp_waits: Vec<(String, mcp::Listed)>,
    /// What the agent said about the saved messages, for the next commit ([`sent::settle`]).
    missed: Vec<sent::Gone>,
    /// Prompts for the next process: the ones the last one dropped, the ones saved before a restart.
    resend: Vec<HeldPrompt>,
    restart_at: Option<Instant>,
    restarted_at: Option<Instant>,
    tick_at: Option<Instant>,
    /// Codex chats: the generation of the daemon's accounts the process last took, the access token it
    /// was given (the account itself is `saved.account`), and the accounts' changes.
    account_gen: Option<u64>,
    account_access: Option<String>,
    account_rx: Option<tokio::sync::watch::Receiver<u64>>,
    /// The box's login as the process was started, until it has its thread; when the login it was given
    /// is given up; the token request a replay ended on; and the account a usage limit moves it to.
    account_starts: Option<crate::codex_accounts::BoxLogin>,
    account_late: Option<Instant>,
    /// When a chat whose messages wait for an account looks for one, and that a message was tried
    /// meanwhile.
    account_look: Option<Instant>,
    account_tried: bool,
    /// Accounts that failed this chat, by key.
    account_rest: HashMap<String, codex_account::Rest>,
    /// The chat has said that Codex refused a switch while messages wait.
    account_told: bool,
    /// When the message of the last turn was first given a turn. The next turn is for the same one,
    /// sent `again` on another account: it was read in the turn before.
    account_turn_at: i64,
    account_again: bool,
    account_asked: Option<String>,
    recover: Option<u32>,
    /// The agent's stderr tail from its last exit.
    stderr: String,
    takeover_reply: Option<Reply>,
    /// Where the conversation's transcript on disk ended, and when, as the TUI started: the
    /// backfill after it reads from there (`None`: the TUI was running when this daemon started).
    tui_from: Option<(u64, std::time::SystemTime)>,
    /// The agent died twice or would not start: nothing runs until the next message to the chat, or
    /// for a lead until one is said again ([`Daemon::start_again`]).
    failed: bool,
    /// The agent was stopped to start again on another provider's model.
    switching: bool,
    /// The agent was stopped for the chat to go on on another engine ([`Actor::move_to`]), and
    /// when a process that does not end by itself is signalled.
    moving: Option<(crate::models::Spec, Instant)>,
    /// The CLI's own compaction was refused and the daemon is running it on Haiku.
    recompact: Option<Recompact>,
    /// The user stopped the turn that runs: a compaction does not take it up again.
    stopped: bool,
    /// The agent is on Haiku and nobody asked for it ([`Actor::takes_model`]).
    astray: bool,
    /// A turn runs: not only a message on its way, which makes the driver's status Working too.
    turn: bool,
    /// The turn that runs began by itself (a background task ended, a scheduled fire).
    unasked: bool,
    /// The user asked for Haiku; the agent has not said yet that it is on it.
    haiku_asked: bool,
    /// The agent was stopped to start again and read its MCP servers anew (`Req::McpRestart`).
    reconnecting: bool,
    /// The agent was stopped to start again on a newly installed Claude Code: the version it ran
    /// and the new one.
    upgrading: Option<(String, String)>,
    /// The installed version the last such restart was for: not tried twice, should the new
    /// process not say that version.
    upgraded_to: Option<String>,
    /// The Claude Code this process runs: the one installed when it started, then what its `init`
    /// says (the CLI prints that with the first turn only).
    version: Option<String>,
    /// This process made a scheduled task, which a restart would end.
    cron: bool,
    /// A wakeup asked for before this daemon started may still come until then.
    wakeup_until: Option<Instant>,
    /// The agent's stdin was closed for the chat to sleep, and when a process that does not end
    /// by itself is signalled.
    dozing: Option<Instant>,
    /// The next look at whether the chat has been quiet long enough to sleep.
    doze_at: Option<Instant>,
    /// When the agent last said something or was given a prompt.
    quiet_since: Instant,
    /// The next look at whether a newer Claude Code is installed (Claude chats only).
    upgrade_at: Option<Instant>,
    stop: bool,
    /// Claude's `/goal` is on (set, or judged not met yet): the transcript on disk is followed for
    /// the checker's verdicts, which the stream never carries (see [`GoalTail`]).
    goal: Option<GoalTail>,
    /// Claude called `Monitor`: the transcript on disk is followed for the events that start a
    /// turn of their own, which the stream does not replay (it replays those taken mid-turn).
    // ponytail: followed from then on, not until the Monitor ends; close it on the
    // Monitor's task end if the read per chunk ever shows
    monitor: Option<GoalTail>,
    /// Claude's `PushNotification` calls sent to the phone, by call id: the outcome.
    pushes: HashMap<String, String>,
    /// A title was asked for this chat ([`title`]); once per process.
    // ponytail: a fork that failed is asked again after the next restart, not before
    titled: bool,
    /// Which message each turn answers, for the router's turn log ([`crate::router::turns`]).
    asked: crate::router::turns::Asked,
    /// The agent's last message of the turn that runs, and how the turn that just ended
    /// closed, asking the user something or not ([`crate::router::asks`]): its push says so.
    said: Option<String>,
    ending: Ending,
    /// The error of the last turn that failed.
    failed_why: String,
    /// Somebody was told that this chat fails at what others send, and no turn ended well since. After a
    /// restart it is told once more.
    failure_told: Arc<AtomicBool>,
    /// The end of a turn is being read: the row does not say it yet, and tells of a failure when it does.
    turn_ends: bool,
    /// The same two for a lead's closing report ([`crate::org::waiting::closes`]).
    said_done: bool,
    done: bool,
    /// Who waits for this chat's work: a worker's `finished` is its manager's news.
    waiting: crate::org::waiting::Waiting,
}

/// The transcript on disk of a session with a `/goal` (or a `Monitor`), read from where the goal
/// was set (the Monitor called).
struct GoalTail {
    path: Option<PathBuf>,
    read: u64,
}

/// Why a batch of events is being applied.
#[derive(Clone, Copy)]
enum Src {
    /// The agent's stdout line at this spool offset.
    Line(u64),
    /// The process exited ([`Driver::on_exit`]).
    Exit,
}

/// The phone hears that chat `sid` failed, late: it may be anywhere by now, and that is said of it all the
/// same. Not when the user has looked at it since.
fn push_failure(d: &Daemon, sid: Sid, others: bool) {
    let Ok(s) = d.session(sid) else { return };
    let seen = s.status == SessionStatus::Idle && s.attention == Attention::None;
    if seen || s.status == SessionStatus::Closed {
        return;
    }
    let turn = Turn {
        ending: Ending::Failed,
        woken: others && crate::org::waiting::in_org(d, sid),
    };
    let who = label(&s);
    // so that neither this one nor what the chat says next passes for a repeat
    d.notifier.attention(sid, &who, Attention::None);
    d.notifier
        .attention_asks(sid, &who, None, Attention::Done, turn);
    if s.attention != Attention::Done {
        d.notifier.attention(sid, &who, Attention::None);
    }
}

impl Actor {
    fn new(
        d: &Daemon,
        s: &Session,
        holder: Holder,
        committed: u64,
        epoch: u64,
        saved: Saved,
    ) -> Actor {
        let (version, cron) = (saved.version.clone(), saved.cron);
        let recompact = saved.recompact.clone();
        let wakeup_until = saved.wakeup.then(|| Instant::now() + WAKEUP_MAX);
        let saved_run = saved.run.clone();
        let compacting = saved.compacting.clone();
        Actor {
            d: d.me.clone(),
            sid: s.id,
            agent: s.agent,
            holder,
            driver: driver_for(s.agent),
            meter: Meter::new(s.agent, &s.id.to_string()),
            out: Out::default(),
            machine: Takeover::new(s.mode, EXIT_CMD),
            t0: Instant::now(),
            live: false,
            starting: false,
            young: None,
            judge_at: None,
            spool: None,
            lines: SpoolLines::new(committed),
            recv_end: committed,
            committed,
            epoch,
            saved,
            replay_until: None,
            dead_at_attach: None,
            boot_acts: Vec::new(),
            fold: FoldState {
                // until the agent says which model it runs on, the row's
                model: s.model.clone(),
                engine: Some(s.agent),
                run: saved_run,
                compacting,
                ..FoldState::default()
            },
            pending_puts: Vec::new(),
            taking: None,
            tails: Vec::new(),
            mcp_waits: Vec::new(),
            missed: Vec::new(),
            resend: Vec::new(),
            restart_at: None,
            restarted_at: None,
            tick_at: None,
            account_gen: None,
            account_access: None,
            account_rx: None,
            account_starts: None,
            account_late: None,
            account_look: None,
            account_tried: false,
            account_rest: HashMap::new(),
            account_told: false,
            account_turn_at: i64::MAX,
            account_again: false,
            account_asked: None,
            recover: None,
            stderr: String::new(),
            takeover_reply: None,
            tui_from: None,
            failed: false,
            switching: false,
            moving: None,
            recompact,
            stopped: false,
            astray: false,
            turn: false,
            unasked: false,
            haiku_asked: false,
            reconnecting: false,
            upgrading: None,
            upgraded_to: None,
            version,
            cron,
            wakeup_until,
            dozing: None,
            doze_at: doze_every(&d.cfg).map(|t| Instant::now() + t),
            quiet_since: Instant::now(),
            upgrade_at: (s.agent == Agent::Claude).then(|| Instant::now() + upgrade_every(&d.cfg)),
            stop: false,
            goal: None,
            monitor: None,
            pushes: HashMap::new(),
            titled: false,
            asked: Default::default(),
            said: None,
            ending: Ending::Finished,
            failed_why: String::new(),
            failure_told: Arc::default(),
            turn_ends: false,
            said_done: false,
            done: false,
            waiting: Default::default(),
        }
    }

    /// Registers the actor's handle and runs it.
    fn launch(self, d: &Daemon, events: broadcast::Receiver<HolderEvent>) {
        let (tx, rx) = mpsc::channel(32);
        d.sessions.set_head(self.sid, Head { tx });
        tokio::spawn(self.run(rx, events));
    }

    fn ms(&self) -> u64 {
        u64::try_from(self.t0.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    async fn run(
        mut self,
        mut rx: mpsc::Receiver<Cmd>,
        mut events: broadcast::Receiver<HolderEvent>,
    ) {
        if let Some(d) = self.d.upgrade() {
            self.begin(&d).await;
        }
        while !self.stop {
            let wake = [
                self.driver.wake_at().map(Instant::from_std),
                self.account_late,
                self.account_look,
                self.restart_at,
                self.tick_at,
                self.upgrade_at,
                self.doze_at,
                self.dozing,
                self.judge_at,
                self.moving.as_ref().map(|(_, kill_at)| *kill_at),
            ]
            .into_iter()
            .flatten()
            .min();
            tokio::select! {
                cmd = rx.recv() => {
                    let Some(cmd) = cmd else { break };
                    let Some(d) = self.d.upgrade() else { break };
                    self.on_cmd(&d, cmd).await;
                }
                chunk = next_chunk(&mut self.spool) => match chunk {
                    Some((offset, data)) => {
                        let Some(d) = self.d.upgrade() else { break };
                        self.on_chunk(&d, offset, data).await;
                    }
                    None => {
                        // ponytail: a stream that ends alone (holder error, bad frame) is not
                        // reopened; read again from `recv_end` if that is ever seen.
                        tracing::warn!(sid = %self.sid, "agent spool stream ended");
                        self.spool = None;
                    }
                },
                ev = events.recv() => {
                    let Some(d) = self.d.upgrade() else { break };
                    self.on_holder(&d, ev).await;
                }
                ok = codex_account::account_changed(&mut self.account_rx) => {
                    if !ok {
                        self.account_rx = None;
                    } else if let Some(d) = self.d.upgrade() {
                        self.account_sync(&d).await;
                    }
                }
                () = self.holder.closed() => {
                    if let Some(d) = self.d.upgrade() {
                        self.holder_gone(&d);
                    }
                    break;
                }
                () = sleep_until_opt(wake) => {
                    let Some(d) = self.d.upgrade() else { break };
                    self.on_timer(&d).await;
                }
            }
        }
    }

    /// What is left to do after attaching: a replay with nothing in it, a TUI that ended.
    async fn begin(&mut self, d: &Daemon) {
        self.account_begin(d);
        self.replay_check(d).await;
        let acts = std::mem::take(&mut self.boot_acts);
        if !acts.is_empty() {
            self.run_acts(d, acts).await;
        }
    }

    // ---- commands -------------------------------------------------------------------------------

    async fn on_cmd(&mut self, d: &Daemon, cmd: Cmd) {
        match cmd {
            Cmd::Prompt {
                text,
                how,
                id,
                before,
                reply,
            } => {
                // it goes the way of a moved chat's history: with this message, or with the next
                // one that reaches the agent when this one is held or is a `/` command
                let carry = self.saved.carry.clone();
                if let Some(b) = before {
                    self.saved.carry = Some(carry.clone().unwrap_or_default() + &b);
                }
                let r = self.prompt(d, &text, how, id.as_deref()).await;
                if r.is_err() {
                    self.saved.carry = carry;
                }
                let _ = reply.send(r);
            }
            Cmd::Interrupt { reply } => {
                let r = self.interrupt().await;
                let _ = reply.send(r);
            }
            Cmd::TakeBack { reply } => self.take_back(d, reply).await,
            Cmd::Background { tool_use_id, reply } => {
                let r = self.background(tool_use_id.as_deref()).await;
                let _ = reply.send(r);
            }
            Cmd::StopTask { task_id, reply } => {
                let r = self.task_call(|dr, out| dr.stop_task(&task_id, out)).await;
                let _ = reply.send(r);
            }
            Cmd::TaskOutput { task_id, reply } => {
                match self
                    .task_call(|dr, out| dr.task_output(&task_id, out))
                    .await
                {
                    Ok(()) => {
                        // askers that gave up (the wait ran out) go
                        self.tails.retain(|(_, t)| !t.is_closed());
                        self.tails.push((task_id, reply));
                    }
                    Err(e) => {
                        let _ = reply.send(Err(e));
                    }
                }
            }
            Cmd::Mcp { reconnect, reply } => {
                self.wake(d).await;
                match self
                    .task_call(|dr, out| dr.mcp(reconnect.as_deref(), out))
                    .await
                {
                    Ok(()) => {
                        self.mcp_waits.retain(|(_, w)| !w.is_closed());
                        self.mcp_waits.push((reconnect.unwrap_or_default(), reply));
                    }
                    Err(e) => {
                        let _ = reply.send(Err(e));
                    }
                }
            }
            Cmd::Waits { reply } => {
                let _ = reply.send(self.account_waits(d));
            }
            Cmd::StartAgain { reply } => {
                let r = self.start_again(d).await;
                let _ = reply.send(r);
            }
            Cmd::Restart { reply } => {
                let r = self.restart_idle(d).await;
                let _ = reply.send(r);
            }
            Cmd::Answer {
                request_id,
                answer,
                reply,
            } => {
                let r = self.answer(d, &request_id, &answer).await;
                let _ = reply.send(r);
            }
            Cmd::SetModel { model, reply } => {
                let r = self.set_model(d, &model).await;
                let _ = reply.send(r);
            }
            Cmd::SetPermission { mode, reply } => {
                self.wake(d).await;
                let r = self.set_permission(&mode).await;
                let _ = reply.send(r);
            }
            Cmd::Takeover { to, reply } => self.takeover(d, to, reply).await,
            Cmd::Close { done } => {
                let _ = self.holder.shutdown().await;
                self.stop = true;
                let _ = done.send(());
            }
            Cmd::Hook(ev) => {
                let acts = match ev {
                    HookEvent::Working => self.machine.step(Ev::TurnStarted),
                    HookEvent::Idle => self.machine.step(Ev::TurnEnded { now: self.ms() }),
                    _ => return,
                };
                self.run_acts(d, acts).await;
            }
            Cmd::Streams { reply } => {
                let _ = reply.send(self.fold.streams.clone());
            }
        }
    }

    /// The driver takes calls: headless, not replaying, not failed, no takeover under way.
    fn ready(&self) -> Result<(), CoreError> {
        if self.failed
            || self.replay_until.is_some()
            || self.machine.phase != Phase::Headless
            || self.saved.asleep
            || self.dozing.is_some()
        {
            return Err(CoreError::Busy);
        }
        Ok(())
    }

    /// `how` goes to the driver as is: a Steer joins the running turn at its next tool boundary,
    /// InterruptThenSend stops it first, Queue waits for it to end.
    async fn prompt(
        &mut self,
        d: &Daemon,
        text: &str,
        how: PromptHow,
        id: Option<&str>,
    ) -> Result<(), CoreError> {
        // `/model codex`: another engine. Before `ready`: a chat whose engine failed can still
        // leave it.
        let ask = model_ask(self.agent, text);
        // Codex takes the effort with each turn: `/effort ultra`, or `/model astra 6.3 ultra`
        if let Some(e) = (self.agent == Agent::Codex)
            .then(|| codex_effort(text))
            .flatten()
        {
            self.driver.set_effort(&e);
            self.update(d, None, |s| s.effort = Some(e));
            if effort_switch(text).is_some() {
                return Ok(());
            }
        }
        match ask {
            Some(ModelAsk::Move(spec)) => return self.move_to(d, spec).await,
            // not a message for the agent
            Some(ModelAsk::Stay) => return Ok(()),
            // a sleeping chat takes the model with its next process
            Some(ModelAsk::Same(ref m)) if self.saved.asleep => return self.set_model(d, m).await,
            _ => {}
        }
        // its process is ending for the chat to sleep: the next one, started at once, gets it
        if self.dozing.is_some() && self.moving.is_none() {
            self.resend.push(HeldPrompt {
                text: text.to_owned(),
                how,
                queued_at_ms: u64::try_from(now_ms()).unwrap_or(0),
                id: id.map(str::to_owned),
            });
            self.commit(d, Vec::new()).await;
            return Ok(());
        }
        self.wake(d).await;
        // each message to a chat that gave up asks for one more try. Not so a lead's, which has a
        // button for it ([`Daemon::start_again`])
        if self.gave_up(d) && self.moving.is_none() {
            if crate::org::is_lead(d, self.sid) {
                return Err(CoreError::Internal(LEAD_STOPPED.into()));
            }
            let _ = self.start_again(d).await;
            if self.failed {
                return Err(CoreError::Internal(NOT_STARTED.into()));
            }
        }
        self.ready()?;
        let row = d.session(self.sid)?;
        // a message sent while the chat moves is the new engine's
        if self.moving.is_some() {
            self.resend.push(HeldPrompt {
                text: text.to_owned(),
                how,
                queued_at_ms: u64::try_from(now_ms()).unwrap_or(0),
                id: id.map(str::to_owned),
            });
            return Ok(());
        }
        // between the steps of a compaction on Haiku the CLI is idle for a moment: a message sent
        // now would run on Haiku, so it waits for the steps to end
        if self.recompact.is_some() && model_switch(text).is_none() {
            if let Some(r) = self
                .recompact
                .as_mut()
                .filter(|_| how == PromptHow::InterruptThenSend)
            {
                r.resume = false;
            }
            self.resend.push(HeldPrompt {
                text: text.to_owned(),
                how,
                queued_at_ms: u64::try_from(now_ms()).unwrap_or(0),
                id: id.map(str::to_owned),
            });
            // saved at once: a daemon that ends now would lose it
            self.commit(d, Vec::new()).await;
            return Ok(());
        }
        // `/model deepseek` and back: the CLI cannot change provider, the daemon restarts it
        if let Some(ModelAsk::Same(m)) = ask {
            // Not a queued prompt: a `/` command waits for the running turn to end, so the pick
            // would show (and act) minutes late, and a chat still on a Claude Code older than
            // 2.1.321 takes `fable` for Fable 5.1 (since then it is Fable 5.2).
            // The id goes out now as the CLI's control request; its answer says yes (the row
            // follows) or why not (a row in the chat).
            return self.set_model(d, &m).await;
        }
        let takes = matches!(
            row.status,
            SessionStatus::Starting
                | SessionStatus::Idle
                | SessionStatus::Working
                | SessionStatus::Paused
        );
        if !takes || row.attention == Attention::Blocked {
            return Err(CoreError::Busy);
        }
        // a typed `/compact` runs on Haiku too: at once when nothing runs, else when the turn ends
        let back = as_id(row.model.clone());
        if self.agent == Agent::Claude
            && back.is_some()
            && !is_gateway(back.as_deref())
            && is_compact(text)
        {
            self.recompact = Some(Recompact {
                step: Step::Stopping,
                model: back,
                effort: Some(own_effort(d, row.effort)),
                command: text.trim().to_owned(),
                // a command is not saved, so it comes without an id: one that is not FEMME's
                id: Some(id.map_or_else(femme_agents::uuid_v4, str::to_owned)),
                resume: false,
                compacted: false,
            });
            if self.driver.status() == AgentStatus::Idle {
                self.recompact_step(d).await;
            }
            self.commit(d, Vec::new()).await;
            return Ok(());
        }
        // a moved chat's first message brings the history along, for an engine that reads none
        // from a file
        let carried = self
            .saved
            .carry
            .as_ref()
            .filter(|_| !sent::is_command(d, text))
            .map(|c| format!("{c}{text}"));
        let given = carried.as_deref().unwrap_or(text);
        self.account_sync(d).await;
        self.stopped |= how == PromptHow::InterruptThenSend;
        match id {
            Some(id) => self.driver.prompt_with_id(id, given, how, &mut self.out),
            None => self.driver.prompt(given, how, &mut self.out),
        }
        .map_err(driver_err)?;
        if carried.is_some() {
            self.saved.carry = None;
            self.save_state(d);
        }
        if !self.account_new_message(d, text).await {
            return Ok(());
        }
        self.flush().await;
        self.quiet_since = Instant::now();
        // for the router's log: what was asked, when, and what the chat ran on at that moment
        self.asked.sent(crate::router::turns::Request {
            text: text.to_owned(),
            at: Some(now_ms()),
            model: row.model.clone(),
            effort: row.effort.clone(),
        });
        let effort = effort_switch(text);
        let goal = goal_switch(text);
        match goal.as_ref().map(|g| g.state) {
            Some(GoalState::Active) => self.open_goal_tail(d),
            // the CLI runs the clear when its turn ends: no verdict read until then may put the
            // goal back on the row
            Some(GoalState::Cleared) => self.goal = None,
            _ => {}
        }
        // The agent's own turn starts a moment later: say `working` first, so a reader never takes
        // the last task as finished in between.
        self.update(d, None, |s| {
            s.status = SessionStatus::Working;
            s.attention = Attention::None;
            if effort.is_some() {
                s.effort = effort;
            }
            match goal {
                Some(g) => s.goal = Some(g),
                // an achieved goal stays on show until the next prompt
                None if s.goal.as_ref().is_some_and(|g| g.state == GoalState::Met) => {
                    s.goal = None;
                }
                None => {}
            }
        });
        self.commit(d, Vec::new()).await;
        Ok(())
    }

    /// Starts following the transcript on disk for the goal's verdicts, from its end now (the
    /// sentinel of the goal being set comes after). No file yet (a session's first prompt): it is
    /// looked up again on the next chunk.
    fn open_goal_tail(&mut self, d: &Daemon) {
        self.goal = Some(self.tail_from_now(d));
    }

    /// The transcript on disk, to be read from its end now.
    fn tail_from_now(&self, d: &Daemon) -> GoalTail {
        let path = d
            .session(self.sid)
            .ok()
            .and_then(|s| s.agent_sid)
            .and_then(|uuid| backfill::find(&d.cfg.home, &uuid));
        let read = path
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok())
            .map_or(0, |m| m.len());
        GoalTail { path, read }
    }

    /// The goal verdicts the transcript on disk gained since the last look: the newest goes to the
    /// row; `Met` or `Cleared` ends the following.
    async fn tail_goal(&mut self, d: &Daemon) {
        let Some(t) = &mut self.goal else {
            return;
        };
        let Some(data) = tail_read(t, d, self.sid).await else {
            return;
        };
        let last = data.split(|b| *b == b'\n').rev().find_map(goal_line);
        if let Some(g) = last {
            if matches!(g.state, GoalState::Met | GoalState::Cleared) {
                self.goal = None;
            }
            self.update(d, None, |s| s.goal = Some(g));
        }
    }

    /// The Monitor events the transcript on disk gained since the last look, each as its row. The
    /// row's id is the line's own, so a line read twice is one row.
    async fn tail_monitor(&mut self, d: &Daemon) {
        let Some(t) = &mut self.monitor else {
            return;
        };
        let Some(data) = tail_read(t, d, self.sid).await else {
            return;
        };
        for (id, text) in data.split(|b| *b == b'\n').filter_map(monitor_line) {
            let item = event_item(self.sid, id, &text, now_ms());
            if let Err(e) =
                d.write_items(|tx, _, published| put(tx, self.sid, &Put::Done(item), published))
            {
                tracing::warn!(sid = %self.sid, %e, "monitor event not stored");
            }
        }
    }

    async fn interrupt(&mut self) -> Result<(), CoreError> {
        // the message waits for an engine that is not there yet to be told
        if self.moving.is_some() && !self.resend.is_empty() {
            return Err(CoreError::Conflict(MOVING.into()));
        }
        if self.saved.asleep {
            return Ok(()); // nothing runs
        }
        self.ready()?;
        // a step's own command that has not begun is not the user's to stop: the last one leads
        // back to the chat's effort
        let steps = |r: &Recompact| r.own_command();
        if self.turn || !self.recompact.as_ref().is_some_and(steps) {
            self.driver.interrupt(&mut self.out).map_err(driver_err)?;
            self.stopped = self.driver.status() != AgentStatus::Idle || self.driver.stopping();
        }
        if let Some(r) = &mut self.recompact {
            r.resume = false;
        }
        self.flush().await;
        Ok(())
    }

    /// Asks the driver to take the session's newest message back; `reply` hears the text when the
    /// agent has given it up ([`Actor::apply`]). A message that cannot be taken back (not saved
    /// under an id of ours, not the one the agent works on, an agent that cannot) is an interrupt.
    async fn take_back(&mut self, d: &Daemon, reply: Taken) {
        let asked = self.ready().and_then(|()| {
            let newest = d.store.write(|tx| sent::newest(tx, self.sid));
            let (_, echo) = newest
                .map_err(crate::daemon::core_err)?
                .ok_or(CoreError::Busy)?;
            let echo = echo.ok_or(CoreError::Busy)?;
            self.driver
                .take_back(&echo, &mut self.out)
                .map_err(driver_err)
        });
        match asked {
            Ok(events) => {
                self.flush().await;
                self.taking = Some(reply);
                if !events.is_empty() {
                    // a message the driver still held: it is back already
                    self.apply(d, Src::Exit, events).await;
                }
            }
            Err(e) => {
                tracing::debug!(sid = %self.sid, %e, "not taken back: interrupting");
                let r = self.interrupt().await;
                let _ = reply.send(r.map(|()| None));
            }
        }
    }

    async fn background(&mut self, tool_use_id: Option<&str>) -> Result<(), CoreError> {
        self.ready()?;
        self.driver
            .background(tool_use_id, &mut self.out)
            .map_err(driver_err)?;
        self.flush().await;
        Ok(())
    }

    /// A driver call about a background task (stop it, ask for its output), written to the agent.
    async fn task_call(
        &mut self,
        f: impl FnOnce(&mut dyn Driver, &mut Out) -> Result<(), DriverError>,
    ) -> Result<(), CoreError> {
        self.ready()?;
        f(self.driver.as_mut(), &mut self.out).map_err(driver_err)?;
        self.flush().await;
        Ok(())
    }

    async fn answer(&mut self, d: &Daemon, request_id: &str, a: &Answer) -> Result<(), CoreError> {
        self.ready()?;
        self.driver
            .answer(request_id, a, &mut self.out)
            .map_err(driver_err)?;
        // One part of a question with several: the driver keeps the answer until the others are
        // in and writes nothing, and the CLI says nothing either. Its item is `Answered` now, so
        // the next `/input` reaches the next part.
        let part = if self.out.stdin.is_empty() {
            d.answered_part(self.sid, request_id, a)
        } else {
            None
        };
        self.flush().await;
        // the answers and the resume offset go together (the driver's contract)
        self.commit(d, part.into_iter().collect()).await;
        Ok(())
    }

    async fn set_model(&mut self, d: &Daemon, model: &str) -> Result<(), CoreError> {
        // a bare `haiku` is how a compaction asks for it (`backfill::stranded`): a pick goes by its id
        let id = match self.agent {
            Agent::Claude => model_switch(&format!("/model {model}")),
            _ => None,
        };
        let model = id.as_deref().unwrap_or(model);
        if self.saved.asleep {
            // the next process starts on the row's model
            self.update(d, None, |s| s.model = Some(model.to_owned()));
            return Ok(());
        }
        self.ready()?;
        let now = d.session(self.sid)?.model;
        if is_gateway(now.as_deref()) != is_gateway(Some(model)) {
            // Another provider is another process: this one ends between turns, and the next
            // continues the conversation on the new model (`agent_exited`).
            if self.driver.status() != AgentStatus::Idle {
                return Err(CoreError::Conflict(
                    "another provider restarts the agent: wait for the turn to end, or interrupt it"
                        .into(),
                ));
            }
            self.update(d, None, |s| s.model = Some(model.to_owned()));
            self.switching = true;
            return self.holder.agent_close_stdin().await.map_err(holder_err);
        }
        if self.agent == Agent::Claude && self.picked_model(d, model) {
            self.commit(d, Vec::new()).await;
            return Ok(());
        }
        self.driver
            .set_model(model, &mut self.out)
            .map_err(driver_err)?;
        self.flush().await;
        Ok(())
    }

    async fn set_permission(&mut self, mode: &str) -> Result<(), CoreError> {
        self.ready()?;
        self.driver
            .set_permission_mode(mode, &mut self.out)
            .map_err(driver_err)?;
        self.flush().await;
        Ok(())
    }

    /// Writes `agent_state` as it is now (what [`Actor::commit`] only writes when the driver's
    /// part of it changed).
    fn save_state(&self, d: &Daemon) {
        self.state_saved(d);
    }

    /// [`Actor::save_state`] for what may only go on once it is written: whether it is.
    fn state_saved(&self, d: &Daemon) -> bool {
        let (sid, epoch, json) = (self.sid, self.epoch, self.saved.json());
        let wrote = d.write(|tx, _| tx.set_agent_state(sid, epoch, &json));
        if let Err(e) = &wrote {
            tracing::warn!(sid = %self.sid, %e, "agent state not saved");
        }
        wrote.is_ok()
    }

    /// `/model <another engine>`: the chat's agent ends between turns and
    /// [`Actor::finish_move`] starts the other engine on the same conversation. A chat whose
    /// engine failed (nothing runs) moves at once.
    async fn move_to(&mut self, d: &Daemon, spec: crate::models::Spec) -> Result<(), CoreError> {
        if self.machine.phase != Phase::Headless {
            return Err(CoreError::Conflict(TERMINAL_STAYS.into()));
        }
        if self.moving.is_some() {
            return Err(CoreError::Conflict(
                "the chat is already moving to another engine".into(),
            ));
        }
        if self.replay_until.is_some()
            || self.switching
            || self.reconnecting
            || self.upgrading.is_some()
            || self.recompact.is_some()
            || self.dozing.is_some()
        {
            return Err(CoreError::Conflict(
                "the chat is starting, restarting or compacting: try again when it is idle".into(),
            ));
        }
        let row = d.session(self.sid)?;
        let mid_turn = self.driver.status() != AgentStatus::Idle
            || matches!(row.status, SessionStatus::Working | SessionStatus::Blocked)
            || row.attention == Attention::Blocked;
        if self.live && mid_turn {
            return Err(CoreError::Conflict(
                "another engine takes the chat over between turns: wait for the turn to end, or interrupt it"
                    .into(),
            ));
        }
        self.restart_at = None;
        if self.live {
            self.holder.agent_close_stdin().await.map_err(holder_err)?;
        }
        // nothing runs: the timer moves it at once (not here: a long history is summarized first,
        // and the client's request does not wait for that)
        let wait = if self.live { MOVE_KILL } else { Duration::ZERO };
        self.moving = Some((spec, Instant::now() + wait));
        self.update(d, None, |s| {
            s.status = SessionStatus::Starting;
            s.attention = Attention::None;
        });
        Ok(())
    }

    /// The old engine's process is gone: the conversation so far goes to the new one
    /// ([`handoff`]), the row becomes that engine's, and its process starts. An engine the chat
    /// ran on before goes on with its own conversation and is given what was said since.
    async fn finish_move(&mut self, d: &Daemon) {
        let Some((spec, _)) = self.moving.take() else {
            return;
        };
        let Ok(s) = d.session(self.sid) else {
            return;
        };
        let (from, to) = (self.agent, spec.agent);
        let items = handoff::items(d, self.sid);
        let last = items.last().map_or(0, |(i, _)| i.seq);
        // a chat that moves is no fork still to be made: its history comes from the transcript
        self.saved.fork_from = None;
        self.saved.engines.retain(|e| e.agent != from);
        self.saved.engines.push(handoff::Engine {
            agent: from,
            agent_sid: s.agent_sid.clone(),
            model: s.model.clone(),
            effort: s.effort.clone(),
            upto: last,
        });
        // its conversation there, while the engine still has it
        let back = self
            .saved
            .engines
            .iter()
            .find(|e| e.agent == to)
            .filter(|e| {
                let id = e.agent_sid.as_deref();
                id.is_some_and(|id| handoff::write::has(&d.cfg.home, to, id))
            })
            .cloned();
        let since = back.as_ref().map_or(0, |e| e.upto);
        let new: Vec<_> = items.into_iter().filter(|(i, _)| i.seq > since).collect();
        let model = spec
            .model
            .clone()
            .or_else(|| back.as_ref().and_then(|b| b.model.clone()));
        let effort = spec
            .effort
            .clone()
            .or_else(|| back.as_ref().and_then(|b| b.effort.clone()));
        let budget = handoff::budget(to, model.as_deref());
        let turns = handoff::turns(&new);
        if !handoff::fits(&turns, budget) {
            let secs = handoff::SUMMARY_MAX.as_secs();
            self.event(
                d,
                &format!(
                    "Moving to {}: the conversation is long, its older part is being summarized \
                     ({secs} seconds at most)",
                    spec.label
                ),
            );
        }
        let (turns, brought) = handoff::fit(d, &s.cwd, turns, budget).await;
        let given = handoff::write::give(
            &d.cfg.home,
            &s.cwd,
            from,
            to,
            back.as_ref().and_then(|b| b.agent_sid.as_deref()),
            model.as_deref(),
            &turns,
        );
        self.saved.carry = given.carry;
        self.save_state(d);
        // a message sent while the chat moved was saved for the old engine's echo
        for h in &mut self.resend {
            h.id = None;
        }
        let sid = self.sid;
        if let Err(e) = d.write_items(|tx, _, published| sent::forget_echoes(tx, sid, published)) {
            tracing::warn!(%sid, %e, "move: waiting messages keep their echo ids");
        }
        self.agent = to;
        self.fold.engine = Some(to);
        self.failed = false;
        self.restarted_at = None;
        self.goal = None;
        self.monitor = None;
        self.version = None;
        self.upgraded_to = None;
        // a moved chat keeps its name
        self.titled = true;
        self.upgrade_at = (to == Agent::Claude).then(|| Instant::now() + upgrade_every(&d.cfg));
        let resume = given.resume;
        self.update(d, None, |s| {
            s.agent = to;
            s.agent_sid = resume.clone();
            s.model = model;
            s.effort = effort;
            s.context = None;
            s.permission = None;
            s.goal = None;
            s.bg_tasks.clear();
            s.status = SessionStatus::Starting;
            s.attention = Attention::None;
        });
        let mut note = format!("Moved to {}", spec.label);
        note += match brought {
            handoff::Brought::Whole => "",
            handoff::Brought::Summary => {
                ": the older part of the conversation came along as a summary"
            }
            handoff::Brought::Cut => {
                ": the conversation was too long to bring along whole and no summary of its \
                 older part could be made, so that part is left out"
            }
        };
        self.event(d, &note);
        tracing::info!(sid = %self.sid, ?from, ?to, back = back.is_some(), turns = turns.len(), "chat moved to another engine");
        match self.spawn_process(d, resume).await {
            Ok(()) => self.send_held(d).await,
            Err(e) => {
                let text = format!(
                    "{} did not start: {e}. /model moves the chat to another engine.",
                    agent_label(to)
                );
                self.fail(d, &text).await;
            }
        }
    }

    async fn takeover(&mut self, d: &Daemon, to: Mode, reply: Reply) {
        if self.takeover_reply.is_some()
            || self.machine.in_transition()
            || self.replay_until.is_some()
            || self.failed
        {
            let _ = reply.send(Err(CoreError::Busy));
            return;
        }
        // Closing the agent's stdin ends its turn: the user interrupts it or waits, as the way back
        // waits for a turn in the terminal. A prompt written and not started yet counts (the driver
        // is `Working`), the machine only knows turns the agent began.
        if to == Mode::Tui
            && self.machine.phase == Phase::Headless
            && (self.machine.turn_active || self.driver.status() != AgentStatus::Idle)
        {
            tracing::info!(
                sid = %self.sid,
                "takeover refused: a turn is running, interrupt it or wait"
            );
            let _ = reply.send(Err(CoreError::Busy));
            return;
        }
        let mut acts = self.machine.step(Ev::Takeover { to, now: self.ms() });
        if !self.live && matches!(self.machine.phase, Phase::StoppingAgent { .. }) {
            // no process to stop (it died and its restart is pending): its exit is behind us
            self.restart_at = None;
            acts = self.machine.step(Ev::AgentExited);
        }
        if acts == [Act::Noop] {
            let _ = reply.send(Ok(()));
            return;
        }
        self.takeover_reply = Some(reply);
        self.run_acts(d, acts).await;
    }

    // ---- the holder -----------------------------------------------------------------------------

    async fn on_holder(
        &mut self,
        d: &Daemon,
        ev: Result<HolderEvent, broadcast::error::RecvError>,
    ) {
        use broadcast::error::RecvError;
        match ev {
            Ok(HolderEvent::AgentStderr(tail)) => self.stderr = tail,
            Ok(HolderEvent::ChildExited {
                target: Target::Agent,
                status,
            }) => self.agent_ended(d, status).await,
            Ok(HolderEvent::ChildExited {
                target: Target::Pane(MAIN),
                ..
            }) => {
                let acts = self.machine.step(Ev::PaneExited);
                self.run_acts(d, acts).await;
            }
            // ponytail: a TUI's title is not followed (the PTY path shows it), add when a client wants it
            Ok(_) => {}
            Err(RecvError::Lagged(n)) => {
                tracing::warn!(sid = %self.sid, n, "holder events were missed");
                self.catch_up(d).await;
            }
            Err(RecvError::Closed) => {
                self.holder_gone(d);
            }
        }
    }

    /// Events were missed: what the holder says now stands in for an exit among them, which
    /// nothing else would announce again (a takeover would wait for it for good).
    async fn catch_up(&mut self, d: &Daemon) {
        let Ok(info) = self.holder.info().await else {
            return;
        };
        match self.machine.phase {
            Phase::Headless | Phase::StoppingAgent { .. } => {
                if let Some(a) = info.agent.filter(|a| self.live && !a.alive) {
                    self.agent_ended(d, a.exit.unwrap_or(-1)).await;
                }
            }
            Phase::Tui | Phase::WaitingStop | Phase::StoppingTui { .. } => {
                if !self.failed && !info.panes.iter().any(|p| p.no == MAIN && p.alive) {
                    let acts = self.machine.step(Ev::PaneExited);
                    self.run_acts(d, acts).await;
                }
            }
        }
    }

    /// The holder itself is gone: nothing can run any more.
    fn holder_gone(&mut self, d: &Daemon) {
        self.stop = true;
        d.sessions.unhead(self.sid);
        d.sessions.forget(self.sid);
        let r = d.write(|tx, _| {
            tx.update_session(self.sid, |s| {
                if s.closed.is_none() {
                    s.status = SessionStatus::Crashed;
                    s.attention = Attention::None;
                    s.bg_tasks.clear();
                }
            })
        });
        match r {
            Ok(s) if s.closed.is_none() => {
                tracing::warn!(sid = %self.sid, "holder gone; session crashed");
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(sid = %self.sid, %e, "holder gone; session not marked"),
        }
    }

    async fn on_timer(&mut self, d: &Daemon) {
        let now = Instant::now();
        if self.account_late.is_some_and(|t| t <= now) {
            self.account_overdue(d).await;
        }
        if self.account_look.is_some_and(|t| t <= now) {
            self.account_look = Some(now + Duration::from_secs(60));
            self.account_sync(d).await;
        }
        if self.restart_at.is_some_and(|t| t <= now) {
            self.restart_at = None;
            self.restart(d).await;
        }
        if self.judge_at.is_some_and(|t| t <= now) {
            self.judge_young(d).await;
        }
        if self.tick_at.is_some_and(|t| t <= now) {
            self.tick_at = Some(now + TICK);
            let acts = self.machine.step(Ev::Tick { now: self.ms() });
            self.run_acts(d, acts).await;
        }
        if self.upgrade_at.is_some_and(|t| t <= now) {
            self.upgrade_at = Some(now + upgrade_every(&d.cfg));
            self.upgrade_check(d).await;
        }
        if self.doze_at.is_some_and(|t| t <= now) {
            self.doze_at = doze_every(&d.cfg).map(|t| now + t);
            self.doze_check(d).await;
        }
        if self
            .driver
            .wake_at()
            .is_some_and(|t| Instant::from_std(t) <= now)
        {
            let events = self.driver.wake(&mut self.out);
            self.flush().await;
            // also with no event: a held message that went out is not saved as held any more
            self.apply(d, Src::Line(self.recv_end), events).await;
        }
        if self.dozing.is_some_and(|t| t <= now) {
            // an engine that does not end when its stdin closes
            self.dozing = Some(now + MOVE_KILL);
            if let Err(e) = self.holder.signal(Target::Agent, SIGTERM).await {
                tracing::debug!(sid = %self.sid, %e, "sleep: the agent was not signalled");
            }
        }
        if self.moving.as_ref().is_some_and(|(_, t)| *t <= now) {
            if !self.live {
                // no process to wait for (its engine had failed)
                self.finish_move(d).await;
            } else if let Some((_, kill_at)) = self.moving.as_mut() {
                // an engine that does not end when its stdin closes
                *kill_at = now + MOVE_KILL;
                if let Err(e) = self.holder.signal(Target::Agent, SIGTERM).await {
                    tracing::debug!(sid = %self.sid, %e, "move: the agent was not signalled");
                }
            }
        }
    }

    /// Nothing would be lost if the agent's process ended now, and has not for `quiet`: a chat
    /// that is headless, idle with nothing asked, no background task (they die with the
    /// process), no goal pursued, no wakeup or scheduled task waiting, nothing held to send.
    fn restartable(&self, d: &Daemon, quiet: Duration) -> bool {
        let Ok(s) = d.session(self.sid) else {
            return false;
        };
        let pursuing = |g: &Goal| matches!(g.state, GoalState::Active | GoalState::NotMet);
        // a new process starts in the mode chats start in: one the user changed would be lost
        let usual_mode = match self.agent {
            Agent::Claude => matches!(s.permission.as_deref(), None | Some("bypassPermissions")),
            Agent::Qwen => matches!(s.permission.as_deref(), None | Some("auto-edit")),
            _ => matches!(s.permission.as_deref(), None | Some("default")),
        };
        self.live
            && usual_mode
            && !self.starting
            && self.moving.is_none()
            && !self.reconnecting
            && self.recompact.is_none()
            && self.ready().is_ok()
            && !self.switching
            && self.upgrading.is_none()
            && s.status == SessionStatus::Idle
            && s.attention != Attention::Blocked
            && s.bg_tasks.is_empty()
            && self.goal.is_none()
            && !s.goal.as_ref().is_some_and(pursuing)
            && self.driver.status() == AgentStatus::Idle
            && !self.wakeup_pending()
            && !self.cron
            && !self.driver.cron_made()
            && self.driver.held_prompts().is_empty()
            && self.resend.is_empty()
            && self.quiet_since.elapsed() >= quiet
    }

    fn wakeup_pending(&self) -> bool {
        self.driver.wakeup_pending() || self.wakeup_until.is_some_and(|t| t > Instant::now())
    }

    /// A chat quiet for `idle_sleep` ends its process (its stdin is closed): it holds no memory
    /// until [`Actor::wake`] starts it again on the same conversation. What makes it unsafe to
    /// end ([`Actor::restartable`]) keeps it awake.
    async fn doze_check(&mut self, d: &Daemon) {
        if self.dozing.is_some() || !self.restartable(d, d.cfg.idle_sleep) {
            return;
        }
        match self.holder.agent_close_stdin().await {
            Ok(()) => self.dozing = Some(Instant::now() + MOVE_KILL),
            Err(e) => tracing::debug!(sid = %self.sid, %e, "sleep: stdin not closed"),
        }
    }

    /// The agent died twice or would not start, under this daemon or an earlier one.
    fn gave_up(&self, d: &Daemon) -> bool {
        self.failed
            || d.session(self.sid)
                .is_ok_and(|s| s.status == SessionStatus::Failed)
    }

    /// A sleeping chat's process starts again; nothing for one that is awake, or that gave up: only
    /// a message starts that one.
    async fn wake(&mut self, d: &Daemon) {
        if !self.saved.asleep || self.moving.is_some() || self.gave_up(d) {
            return;
        }
        tracing::info!(sid = %self.sid, "chat woken");
        self.anew_if_unspoken(d);
        self.restart(d).await;
        // not a crash: the next exit may restart it
        self.restarted_at = None;
    }

    /// The user asks for a chat that gave up: one more process, on the same conversation. One that
    /// ends soon after is not started again by itself.
    async fn start_again(&mut self, d: &Daemon) -> Result<(), CoreError> {
        if d.session(self.sid)?.status != SessionStatus::Failed {
            return Ok(());
        }
        if self.machine.phase != Phase::Headless {
            return Err(CoreError::Busy);
        }
        tracing::info!(sid = %self.sid, "chat that gave up started once more");
        self.failed = false;
        self.update(d, None, |s| {
            s.status = SessionStatus::Starting;
            s.attention = Attention::None;
        });
        self.anew_if_unspoken(d);
        self.restart(d).await;
        match self.failed {
            true => Err(CoreError::Busy),
            false => Ok(()),
        }
    }

    fn anew_if_unspoken(&mut self, d: &Daemon) {
        // a chat nothing was said in has no conversation on disk to resume: it starts anew
        // (the message that wakes it is an item already, so the agent's own are looked for)
        let spoken = handoff::items(d, self.sid).iter().any(|(i, _)| {
            use ItemKind::{AssistantMessage, Thinking, ToolCall, TurnEnd};
            matches!(i.kind, AssistantMessage | Thinking | ToolCall | TurnEnd)
        });
        if !spoken && self.saved.fork_from.is_none() {
            self.update(d, None, |s| s.agent_sid = None);
        }
    }

    /// `Req::McpRestart`: the chat's process ends between turns (its stdin is closed) and
    /// [`Actor::agent_exited`] starts it again on the same conversation; a new process reads the
    /// connectors again. `Busy` unless the chat is idle with nothing asked and nothing held.
    async fn restart_idle(&mut self, d: &Daemon) -> Result<(), CoreError> {
        if self.saved.asleep {
            return Ok(()); // the next process reads them anyway
        }
        self.ready()?;
        let idle = d.session(self.sid)?.status == SessionStatus::Idle
            && self.driver.status() == AgentStatus::Idle
            && self.driver.held_prompts().is_empty();
        if !self.live || !idle || self.switching || self.upgrading.is_some() {
            return Err(CoreError::Busy);
        }
        self.holder
            .agent_close_stdin()
            .await
            .map_err(|e| CoreError::Internal(e.to_string()))?;
        self.reconnecting = true;
        Ok(())
    }

    /// The Claude Code the agent's process runs, as far as known.
    fn running(&self) -> Option<&str> {
        self.driver.version().or(self.version.as_deref())
    }

    /// The terminal's `/restart`, by itself: a chat that has been quiet long enough and runs
    /// another Claude Code than the installed one ends between turns (its stdin is closed), and
    /// [`Actor::agent_exited`] starts it again on the same conversation.
    async fn upgrade_check(&mut self, d: &Daemon) {
        if self.agent != Agent::Claude || !self.restartable(d, d.cfg.upgrade_idle) {
            return;
        }
        let path = d.sessions.path(&d.cfg);
        let env = d.sessions.child_env(&d.cfg, &path);
        let Some(new) = upgrade::installed(&path, &env, upgrade::FRESH).await else {
            return;
        };
        let Some(old) = self.running().map(str::to_owned) else {
            return;
        };
        if old == new || self.upgraded_to.as_deref() == Some(new.as_str()) {
            return;
        }
        match self.holder.agent_close_stdin().await {
            Ok(()) => {
                self.upgraded_to = Some(new.clone());
                self.upgrading = Some((old, new));
            }
            Err(e) => tracing::debug!(sid = %self.sid, %e, "upgrade: stdin not closed"),
        }
    }

    // ---- the spool ------------------------------------------------------------------------------

    async fn on_chunk(&mut self, d: &Daemon, offset: u64, data: Bytes) {
        // first: an event that starts a turn is in the file before the turn's first line here
        self.tail_monitor(d).await;
        self.ingest(d, offset, data).await;
        self.replay_check(d).await;
        self.tail_goal(d).await;
    }

    /// Feeds the driver the complete lines of a chunk.
    async fn ingest(&mut self, d: &Daemon, offset: u64, data: Bytes) {
        self.lines.push(offset, &data);
        self.recv_end = self.recv_end.max(offset + data.len() as u64);
        // when the chunk came, for all its lines: each one's writes to the store take a moment
        let now = now_ms();
        while let Some((at, line)) = self.lines.next_line() {
            let events = self.driver.on_line(at, &line, &mut self.out);
            self.time_call(d, now, at, &line);
            if !events.is_empty() {
                self.quiet_since = Instant::now();
            }
            self.flush().await;
            self.apply(d, Src::Line(at), events).await;
        }
    }

    /// Stores how long the model call took that `line` ends, if it ends one. A replayed line says when
    /// it is read again, not when it came.
    fn time_call(&mut self, d: &Daemon, now: i64, at: u64, line: &[u8]) {
        if self.replay_until.is_some() {
            return;
        }
        let main = self.driver.agent_session_id();
        let Some(c) = (self.meter.as_mut()).and_then(|m| m.line(now, at, line, main)) else {
            return;
        };
        let model = c.model.or_else(|| self.fold.model.clone());
        // Antigravity's is in the model's name, whatever the row says
        let effort = match self.agent {
            Agent::Antigravity => None,
            _ => d.session(self.sid).ok().and_then(|s| s.effort),
        };
        let row = ModelCall {
            id: c.id,
            sid: self.sid,
            at: c.at,
            live: true,
            engine: femme_store::calls::engine(self.agent).to_owned(),
            model: model.unwrap_or_else(|| "?".to_owned()),
            effort,
            calls: c.calls,
            api_ms: c.api_ms,
            ttft_ms: c.ttft_ms,
            decode_ms: c.decode.map(|t| t.ms),
            decode_tokens: c.decode.map(|t| t.tokens),
            output: c.output,
            thinking: c.thinking,
            input: c.input,
            cache_read: c.cache_read,
            cache_write: c.cache_write,
        };
        if let Err(e) = d.store.write(|tx| tx.put_calls(&[row])) {
            tracing::warn!(sid = %self.sid, %e, "a model call's times were not stored");
        }
    }

    async fn replay_check(&mut self, d: &Daemon) {
        if self.replay_until.is_some_and(|end| self.recv_end >= end) {
            self.end_replay(d).await;
        }
    }

    /// Every driver call is followed by this: what it wants written goes to the agent.
    async fn flush(&mut self) {
        if self.out.stdin.is_empty() {
            return;
        }
        let bytes = self.out.take();
        if let Err(e) = self.holder.agent_write(bytes).await {
            // the exit event follows and says what happened
            tracing::debug!(sid = %self.sid, %e, "agent stdin not written");
        }
    }

    /// Reads how the turn closed that ended while the daemon was away, if one did: a worker's question
    /// must not pass for a `finished`.
    async fn ended_away(&mut self, d: &Daemon) {
        if d.session(self.sid)
            .is_ok_and(|s| s.status != SessionStatus::Working)
        {
            return;
        }
        if self.waiting.failed() {
            (self.done, self.ending) = (false, Ending::Failed);
            return;
        }
        let kinds = [ItemKind::AssistantMessage];
        let newest = |c: &_| store_items::newest_of(c, self.sid, &kinds, 20);
        let newest = d.store.read(newest).unwrap_or_default();
        let last = newest.into_iter().find(|i| i.parent.is_none());
        self.done = last
            .as_ref()
            .is_some_and(|i| crate::org::waiting::closes(&i.preview));
        let body = last.and_then(|i| i.body).unwrap_or_default();
        let body: Value = serde_json::from_str(&body).unwrap_or_default();
        self.ending = match body["text"].as_str() {
            Some(said) => crate::router::asks::ending(&d.cfg, self.sid, said).await,
            None => Ending::Unread,
        };
    }

    /// The replay is through: the driver knows where the agent stands. Catch the clients up and
    /// the session row, and give the agent the prompts that were waiting.
    async fn end_replay(&mut self, d: &Daemon) {
        self.replay_until = None;
        self.fold.done = false;
        // now, not at the start: what the agent read while the daemon was away counts too
        let running = self.driver.status() != AgentStatus::Idle;
        self.waiting = crate::org::waiting::Waiting::recall(d, self.sid, running);
        self.account_cut_off(d);
        for (id, text) in &self.fold.streams {
            if !text.is_empty() {
                d.hub.publish_delta(self.sid, id.clone(), 0, text.clone());
            }
        }
        if self.saved.asleep {
            // its next process starts on the row's model
            self.recompact_heal(d).await;
            self.astray = false;
            self.never_handed_over(d).await;
            if !self.resend.is_empty() {
                self.wake(d).await;
            }
            return;
        }
        if let Some(code) = self.dead_at_attach.take() {
            self.live = true;
            self.agent_exited(d, code).await;
            self.never_handed_over(d).await;
            return;
        }
        let asked = match self.driver.status() {
            AgentStatus::Blocked => d
                .pending_question(self.sid)
                .ok()
                .flatten()
                .map(|q| q.prompt),
            _ => None,
        };
        let ds = self.driver.status();
        if ds == AgentStatus::Idle {
            self.ended_away(d).await;
        }
        self.update(d, asked.as_deref(), |s| match ds {
            AgentStatus::Working => {
                s.status = SessionStatus::Working;
                s.attention = Attention::None;
            }
            AgentStatus::Blocked => {
                s.status = SessionStatus::Blocked;
                s.attention = Attention::Blocked;
            }
            AgentStatus::Idle => {
                // a turn that ended while the daemon was away is `done` until someone looks
                let done = s.status == SessionStatus::Working || s.attention == Attention::Done;
                s.status = SessionStatus::Idle;
                s.attention = if done {
                    Attention::Done
                } else {
                    Attention::None
                };
            }
        });
        // asked while no daemon was there; answered twice does no harm
        if let Some(request) = self.account_asked.take() {
            if ds == AgentStatus::Working {
                self.account_tokens_wanted(d, &request).await;
            }
        }
        // before anything goes out: what the agent was just given is held by nobody until its echo
        match (ds, self.young) {
            (AgentStatus::Idle, None) => self.never_handed_over(d).await,
            (AgentStatus::Idle, Some(Young::Silent)) => {}
            (AgentStatus::Idle, Some(Young::Spoke)) => self.judge_at = Some(Instant::now() + JUDGE),
            // a turn runs: its end judges
            _ => self.young = None,
        }
        self.recompact_attached(d).await;
        if self.recompact.is_none() {
            self.send_held(d).await;
        }
        // an idle one gets its account now, so that it is known
        self.account_sync(d).await;
        self.commit(d, Vec::new()).await;
    }

    /// A young process said its first word a moment ago. One that rests has read by now what it was
    /// given; one at work is judged when its turn ends.
    async fn judge_young(&mut self, d: &Daemon) {
        self.judge_at = None;
        if self.young.take().is_none() {
            return;
        }
        let rests = d
            .session(self.sid)
            .is_ok_and(|s| s.status == SessionStatus::Idle);
        if rests && self.driver.status() == AgentStatus::Idle {
            self.never_handed_over(d).await;
        } else {
            self.commit(d, Vec::new()).await;
        }
    }

    /// The last daemon saved a message and stopped before the agent had it: nobody holds it, and
    /// an agent at rest will not say so. It is not received ([`sent::settle`]).
    async fn never_handed_over(&mut self, d: &Daemon) {
        let mut held = self.driver.held_prompts();
        held.extend(self.resend.iter().cloned());
        self.missed.push(sent::Gone::Idle(held_of(held)));
        self.commit(d, Vec::new()).await;
        crate::org::is_back(d, self.sid);
    }

    /// Follows the user's messages and the ends of turns among what the agent just reported, and
    /// writes each turn that ended to the router's log: what it ran on, how long it took and what
    /// was asked. A turn that wrote nothing is not one.
    fn log_turns(&mut self, d: &Daemon, puts: &[Put]) {
        for put in puts {
            let (Put::Done(item) | Put::Start(item)) = put else {
                continue;
            };
            if item.parent.is_some() || item.status != ItemStatus::Completed {
                continue;
            }
            let body: Value = item
                .body
                .as_deref()
                .and_then(|b| serde_json::from_str(b).ok())
                .unwrap_or(Value::Null);
            match item.kind {
                // a long message's body is a blob: its preview still names it
                ItemKind::UserMessage => {
                    let text = body["text"].as_str().unwrap_or(&item.preview);
                    self.asked.echoed(text);
                    if self.waiting.heard(d, self.sid, &item.item_id, text, false) {
                        d.notifier.answered(self.sid);
                        crate::org::word::heard(d, self.sid, text);
                    }
                }
                ItemKind::PeerMessage => {
                    let id = &item.item_id;
                    self.waiting.heard(d, self.sid, id, &item.preview, true);
                }
                // a long one's body is a blob: the question, if any, is at its end, not in the
                // preview, so nothing is read
                ItemKind::AssistantMessage => {
                    self.said = body["text"].as_str().map(str::to_owned);
                    self.said_done = crate::org::waiting::closes(&item.preview);
                }
                ItemKind::TurnEnd => {
                    let error = &body["stop"]["Error"];
                    self.failed_why = error.as_str().unwrap_or("an error").to_owned();
                    self.waiting.turn_ended(error.is_null());
                    if error.is_null() {
                        self.failure_told.store(false, Ordering::Relaxed);
                    }
                    let request = self.asked.ended();
                    let wrote = body["usage"]["output"].as_u64().is_some_and(|out| out > 0);
                    let (true, Some(request), Ok(s)) = (wrote, request, d.session(self.sid)) else {
                        continue;
                    };
                    // on what it ran: as the message went out, else as the row says now
                    let (model, effort) = match request.at {
                        Some(_) => (request.model.as_deref(), request.effort.as_deref()),
                        None => (s.model.as_deref(), s.effort.as_deref()),
                    };
                    crate::router::turns::ended(
                        &d.cfg,
                        &crate::router::turns::Ended {
                            sid: self.sid,
                            agent_sid: s.agent_sid.as_deref(),
                            turn: &item.item_id,
                            model,
                            effort,
                            end: item.body.as_deref(),
                            text: Some(&request.text),
                            asked_at: request.at,
                            now: now_ms(),
                        },
                    );
                }
                _ => {}
            }
        }
    }

    /// Hands the agent the prompts that are waiting for a process (saved before a restart, dropped
    /// by the last process).
    async fn send_held(&mut self, d: &Daemon) {
        if !self.live || self.resend.is_empty() {
            return;
        }
        let mut held = std::mem::take(&mut self.resend);
        // what was sent to go first goes first, and stops none of the others: they all run
        if !self.driver.waits() {
            held.sort_by_key(|h| h.how != PromptHow::InterruptThenSend);
        }
        for (i, mut h) in held.into_iter().enumerate() {
            // what waits for an account stops no turn, however it was sent long ago
            if self.driver.waits() || (i > 0 && h.how == PromptHow::InterruptThenSend) {
                h.how = PromptHow::Queue;
            }
            // a `/model` held from before: the control request, as `prompt` sends it, never the
            // typed command (a Claude Code older than 2.1.321 takes `fable` for Fable 5.1)
            let r = match (model_switch(&h.text), &h.id) {
                (Some(m), _) => self.driver.set_model(&m, &mut self.out),
                (None, Some(id)) => self
                    .driver
                    .prompt_with_id(id, &h.text, h.how, &mut self.out),
                (None, None) => self.driver.prompt(&h.text, h.how, &mut self.out),
            };
            if let Err(e) = r {
                tracing::warn!(sid = %self.sid, %e, "a held prompt was not sent again");
            }
        }
        self.flush().await;
        if self.driver.waits() {
            self.commit(d, Vec::new()).await;
            return;
        }
        self.update(d, None, |s| {
            if matches!(s.status, SessionStatus::Idle | SessionStatus::Starting) {
                s.status = SessionStatus::Working;
                s.attention = Attention::None;
            }
        });
        self.commit(d, Vec::new()).await;
    }

    // ---- what the driver reports ----------------------------------------------------------------

    /// Stores and publishes what the driver reported. The session row goes first when the agent is
    /// starting work or asking (a client sees `working` before the first item of the turn), last
    /// when it is done (a client that hears `done` finds the whole answer).
    async fn apply(&mut self, d: &Daemon, src: Src, mut events: Vec<AgentEvent>) {
        let replay = self.replay_until.is_some();
        for e in &events {
            match e {
                AgentEvent::TurnStarted => self.account_turn(d, replay),
                AgentEvent::Account { request, taken } => {
                    self.account_answered(d, *request, *taken).await
                }
                AgentEvent::TurnEnded {
                    stop: StopReason::EndTurn,
                    ..
                } => self.account_rest.clear(),
                _ => {}
            }
        }
        if !replay {
            for e in &events {
                match e {
                    AgentEvent::Started { .. } => self.account_started(d).await,
                    AgentEvent::TokensWanted { request } => {
                        self.account_tokens_wanted(d, request).await
                    }
                    _ => {}
                }
            }
            self.turn_ends = events
                .iter()
                .any(|e| matches!(e, AgentEvent::TurnEnded { .. }));
            self.account_sync(d).await;
            self.turn_ends = false;
        } else if let Some(AgentEvent::TokensWanted { request }) = events
            .iter()
            .rfind(|e| matches!(e, AgentEvent::TokensWanted { .. }))
        {
            self.account_asked = Some(request.clone());
        }
        let live_line = !replay && matches!(src, Src::Line(_));
        if live_line {
            let title = || {
                d.session(self.sid)
                    .map_or_else(|_| String::new(), |s| push_title(&s))
            };
            let (n, done) = (&d.notifier, &mut self.pushes);
            forward_pushes(n, self.sid, title, &events, done, false).await;
        }
        stamp_pushes(&mut events, &self.pushes);
        if live_line && self.monitor.is_none() && events.iter().any(calls_monitor) {
            self.monitor = Some(self.tail_from_now(d));
        }
        let base = match src {
            Src::Line(at) => format!("d{at}"),
            Src::Exit => format!("x{}", Id::new()),
        };
        let blocked = live_line && events.contains(&AgentEvent::CompactBlocked);
        let mut f = fold(&mut self.fold, self.sid, &base, events, now_ms());
        uncarry(&mut f.puts);
        let ended = live_line && f.turn_ended;
        // a replayed clear would wipe what the new conversation has written since
        if !live_line {
            f.puts.retain(|p| !matches!(p, Put::Clear));
        }
        if !replay {
            for (id, offset, text) in f.deltas {
                d.hub.publish_delta(self.sid, id, offset, text);
            }
        }
        // a replayed init too: after a daemon restart that is the only one there is
        if let Some(c) = &f.commands {
            save_commands(d, c);
        }
        if live_line {
            if let Some(u) = f.usage {
                *d.usage.lock().unwrap_or_else(|e| e.into_inner()) = Some(u);
            }
        }
        if !replay {
            self.resend.extend(f.dropped);
            if !f.missed.is_empty() {
                self.missed.push(sent::Gone::Prompts(f.missed));
            }
            if live_line && f.turn_started {
                (self.young, self.judge_at) = (None, None);
            } else if live_line && self.young == Some(Young::Silent) {
                self.young = Some(Young::Spoke);
                self.judge_at = Some(Instant::now() + JUDGE);
            }
            // idle with a saved message still waiting and nothing holding it: not got
            if live_line
                && self.young.is_none()
                && matches!(f.state, Some((SessionStatus::Idle, _)))
            {
                let held = self
                    .driver
                    .held_prompts()
                    .into_iter()
                    .chain(self.resend.iter().cloned());
                self.missed.push(sent::Gone::Idle(held_of(held.collect())));
                d.org.came_back(self.sid);
            }
        }
        self.turn = (self.turn || f.turn_started) && !f.turn_ended;
        if f.turn_started {
            // the one that begins may be the one the user stopped before it did
            self.stopped = self.driver.stopping();
            let _ = self.machine.step(Ev::TurnStarted);
            if live_line {
                if let Ok(s) = d.session(self.sid) {
                    d.wrote.lock().unwrap().remove(&s.handle);
                }
                crate::org::turn_started(d, self.sid);
            }
        }
        if live_line {
            self.log_turns(d, &f.puts);
            let spoke = |p: &Put| matches!(p, Put::Done(i) if i.kind == ItemKind::AssistantMessage && i.parent.is_none());
            if f.puts.iter().any(spoke) {
                crate::org::spoke(d, self.sid);
            }
            self.recompact_guard(f.turn_started, &f.puts).await;
        }
        if f.turn_started {
            self.ending = Ending::Finished;
        }
        if ended {
            self.done = std::mem::take(&mut self.said_done);
            self.ending = match self.said.take() {
                Some(said) => {
                    crate::router::hint::said(&self.sid.to_string(), &said);
                    crate::router::asks::ending(&d.cfg, self.sid, &said).await
                }
                None => Ending::Finished,
            };
            if self.waiting.failed() {
                self.ending = Ending::Failed;
            }
        }
        if f.turn_ended {
            let _ = self.machine.step(Ev::TurnEnded { now: self.ms() });
            if live_line {
                crate::org::turn_ended(d, self.sid);
            }
            // the first turn done: a chat with no title yet gets one
            if !self.titled {
                if let Ok(s) = d.session(self.sid) {
                    if title::wanted(&s) {
                        self.titled = true;
                        title::ask(d, &s);
                    }
                }
            }
        }
        if live_line && f.compacted > 0 {
            if let Some(r) = &mut self.recompact {
                // only of use before the first step: a message that went first compacted by itself
                r.compacted |= r.step == Step::Stopping && r.command == "/compact";
            }
        }
        let idle = live_line && (ended || matches!(f.state, Some((SessionStatus::Idle, _))));
        let row = RowFx {
            agent_sid: f.agent_sid,
            model: f.model.filter(|m| self.takes_model(d, m)),
            state: if live_line { f.state } else { None },
            ready: live_line && std::mem::take(&mut self.starting),
            driver: self.driver.status(),
            asked: f.asked.filter(|_| live_line),
            permission: f.permission,
            // what the agent last said is the same row on a replay; a compaction is counted once,
            // when its line is live
            ctx_used: f.ctx_used,
            ctx_window: f.ctx_window,
            ctx_compact_at: f.ctx_compact_at,
            compacted: if live_line { f.compacted } else { 0 },
            goal: f.goal,
            bg_tasks: f.bg_tasks,
        };
        for (task_id, output, truncated) in f.tails {
            // the oldest asker of that task: the CLI answers in the order it was asked
            if let Some(i) = self.tails.iter().position(|(id, _)| *id == task_id) {
                let (_, reply) = self.tails.remove(i);
                let _ = reply.send(output.map(|o| (o, truncated)).ok_or(CoreError::NotFound));
            }
        }
        for (asked, servers) in f.mcp {
            // the oldest asker of the same thing: the CLI answers in the order it was asked
            if let Some(i) = self.mcp_waits.iter().position(|(a, _)| *a == asked) {
                let (_, reply) = self.mcp_waits.remove(i);
                let _ = reply.send(Ok(servers));
            }
        }
        let first = row_first(row.state);
        if first {
            self.row(d, &row);
        }
        self.commit(d, f.puts).await;
        if !first {
            self.row(d, &row);
        }
        // after the rows are gone: the client puts the text back into an input with no bubble
        if let Some(text) = f.taken_back {
            crate::org::taken_back(d, self.sid);
            if let Some(reply) = self.taking.take() {
                let _ = reply.send(Ok(Some(text)));
            }
        }
        if blocked {
            self.recompact_start(d).await;
        } else if idle {
            self.recompact_next(d).await;
        }
    }

    fn row(&self, d: &Daemon, fx: &RowFx) {
        if fx.agent_sid.is_none()
            && fx.model.is_none()
            && fx.state.is_none()
            && fx.permission.is_none()
            && fx.ctx_used.is_none()
            && fx.ctx_window.is_none()
            && fx.ctx_compact_at.is_none()
            && fx.compacted == 0
            && fx.goal.is_none()
            && fx.bg_tasks.is_none()
            && !fx.ready
        {
            return;
        }
        self.update(d, fx.asked.as_deref(), |s| {
            if let Some(p) = &fx.permission {
                s.permission = Some(p.clone());
            }
            if let Some(a) = &fx.agent_sid {
                // a new conversation (`/clear`) has no goal
                if s.agent_sid.as_ref().is_some_and(|old| old != a) {
                    s.goal = None;
                }
                s.agent_sid = Some(a.clone());
            }
            if let Some(g) = &fx.goal {
                if !outlived_by_clear(s.goal.as_ref(), g) {
                    s.goal = Some(g.clone());
                }
            }
            if let Some(tasks) = &fx.bg_tasks {
                // a task listed before keeps the time it was first seen
                let since = |t: &BgTask| {
                    let old = s.bg_tasks.iter().find(|o| o.task_id == t.task_id);
                    old.map_or(t.since, |o| o.since)
                };
                s.bg_tasks = tasks
                    .iter()
                    .map(|t| BgTask {
                        since: since(t),
                        ..t.clone()
                    })
                    .collect();
            }
            if let Some(m) = &fx.model {
                s.model = Some(m.clone());
            }
            if fx.ready && s.status == SessionStatus::Starting {
                s.status = match fx.driver {
                    AgentStatus::Working => SessionStatus::Working,
                    AgentStatus::Blocked => SessionStatus::Blocked,
                    AgentStatus::Idle => SessionStatus::Idle,
                };
            }
            if let Some((status, attention)) = fx.state {
                s.status = status;
                s.attention = attention;
            }
            s.context = with_context(
                s.context,
                fx.ctx_used,
                fx.ctx_window,
                fx.ctx_compact_at,
                fx.compacted,
            );
        });
    }

    /// Whether this is a manager that others woke, and the phone heard of such a turn of it within the
    /// hour. The report that closes a job is what the user waits for: it always goes out.
    fn woken_again(&self, d: &Daemon) -> bool {
        self.waiting.woken()
            && !self.done
            && d.org.read(|st| st.seat_of(self.sid).is_some())
            && !d.manager_hour.take(self.sid, now_ms())
    }

    /// Whether the turn that ended is not told to the phone.
    fn no_news(&self, d: &Daemon) -> bool {
        if self.waiting.chore_done() {
            return true;
        }
        let manager = self.waiting.manager();
        match self.ending {
            Ending::Finished => manager || self.woken_again(d),
            Ending::Unsure => manager,
            Ending::Failed => self.account_runs_again() || self.failure_known(),
            // it may be a question for sure, and nobody knows
            Ending::Unread => false,
            // the one it asked is its manager
            Ending::Asks => manager && crate::org::waiting::told_manager(d, self.sid),
        }
    }

    /// Whether the turn failed at what others sent, and somebody was told of such a failure before.
    fn failure_known(&self) -> bool {
        self.waiting.failed_others() && self.failure_told.load(Ordering::Relaxed)
    }

    /// Tells of the turn that just failed: a worker's manager when `others` sent what it failed at, and
    /// the phone when that was the user or no manager can be reached.
    fn tell_failure(&self, d: &Daemon, others: bool, push: impl FnOnce(&Daemon) + Send + 'static) {
        let (true, Some(d)) = (others, d.me.upgrade()) else {
            return push(d);
        };
        let (sid, why) = (self.sid, self.failed_why.clone());
        self.failure_told.store(true, Ordering::Relaxed);
        tokio::spawn(async move {
            if !crate::org::waiting::tell_failed(&d, sid, &why).await {
                push(&d);
            }
        });
    }

    /// A message that was to be sent again is not, one that `others` sent or the user: now somebody
    /// hears of its failure ([`Actor::no_news`] held it back).
    fn tell_given_up(&self, d: &Daemon, others: bool) {
        if !(others && self.failure_known()) {
            let sid = self.sid;
            self.tell_failure(d, others, move |d| push_failure(d, sid, others));
        }
    }

    /// Updates the session row, and tells the notifier when its attention changed (`asked` is what
    /// a blocked agent asks, for the push). Not of a worker at what its manager gave it, unless it
    /// surely asks and did not write to the manager: the manager tells the user. And of a manager that others woke, once an hour. A turn that only
    /// set something or compacted the chat is no news: what the CLI prints then is not read as words.
    fn update(&self, d: &Daemon, asked: Option<&str>, f: impl FnOnce(&mut Session)) {
        let mut before = Attention::None;
        match d.update(self.sid, |s| {
            before = s.attention;
            f(s);
        }) {
            Ok(after) if after.attention != before => {
                let done = after.attention == Attention::Done;
                if !(done && self.no_news(d)) {
                    let who = label(&after);
                    let turn = Turn {
                        ending: self.ending,
                        // the report that closes a job is what the user waits for
                        woken: self.waiting.woken()
                            && !self.done
                            && crate::org::waiting::in_org(d, self.sid),
                    };
                    if done && self.ending == Ending::Failed {
                        let (sid, others) = (self.sid, self.waiting.failed_others());
                        if others {
                            return self.tell_failure(d, true, move |d| push_failure(d, sid, true));
                        }
                    }
                    d.notifier
                        .attention_asks(self.sid, &who, asked, after.attention, turn);
                }
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(sid = %self.sid, %e, "session row not updated"),
        }
    }

    /// One transaction: the items, the spool offset they complete, and the attach state when it
    /// changed. Then the holder hears the offset. A transaction that fails leaves its items in
    /// `pending_puts` for the next one: the offset only moves with the items it covers.
    async fn commit(&mut self, d: &Daemon, puts: Vec<Put>) {
        let puts: Vec<Put> = std::mem::take(&mut self.pending_puts)
            .into_iter()
            .chain(puts)
            .collect();
        let committed = self.committed.max(self.driver.resume_offset());
        if let Some(v) = self.driver.version() {
            self.version = Some(v.to_owned());
        }
        self.cron |= self.driver.cron_made();
        let saved = Saved {
            answers: self.driver.pending_answers(),
            held: self
                .driver
                .held_prompts()
                .into_iter()
                .chain(self.resend.iter().cloned())
                .collect(),
            fork_from: self.saved.fork_from.clone(),
            version: self.version.clone(),
            cron: self.cron,
            asleep: self.saved.asleep,
            wakeup: self.wakeup_pending(),
            engines: self.saved.engines.clone(),
            carry: self.saved.carry.clone(),
            recompact: self.recompact.clone(),
            young: self.young,
            account: self.saved.account.clone(),
            codex: self.saved.codex.clone(),
            run: self.saved.run.clone(),
            compacting: self.fold.compacting.clone(),
        };
        // not while replaying: the driver has not seen the questions it holds answers for yet
        let state = (self.replay_until.is_none() && saved != self.saved).then(|| saved.json());
        let before = self.committed;
        let missed = std::mem::take(&mut self.missed);
        if puts.is_empty() && committed == before && state.is_none() && missed.is_empty() {
            return;
        }
        let (sid, epoch) = (self.sid, self.epoch);
        let removed = removes(d, &puts);
        let r = d.write_items(|tx, _, published| {
            for p in &puts {
                put(tx, sid, p, published)?;
            }
            for g in &missed {
                sent::settle(tx, sid, g, published)?;
            }
            if committed != before {
                tx.set_spool_committed(sid, committed)?;
            }
            if let Some(json) = &state {
                tx.set_agent_state(sid, epoch, json)?;
            }
            Ok(())
        });
        if let Some(before) = removed {
            d.say_removed(sid, before);
        }
        match r {
            Ok(()) => {
                self.committed = committed;
                self.saved = saved;
                // ponytail: at-least-once, a daemon that dies between writing a held prompt to the
                // agent and saving this state sends that prompt again after its restart
                if committed != before {
                    if let Err(e) = self.holder.spool_commit(committed).await {
                        tracing::debug!(sid = %self.sid, %e, "spool commit not sent");
                    }
                }
            }
            Err(e) => {
                tracing::warn!(sid = %self.sid, %e, "transcript not stored, kept for later");
                self.pending_puts = puts;
                self.missed = missed;
            }
        }
    }

    /// An `Event` item of the daemon's own (a restart, a failure).
    fn event(&self, d: &Daemon, text: &str) {
        let item = event_item(self.sid, format!("x{}", Id::new()), text, now_ms());
        if let Err(e) =
            d.write_items(|tx, _, published| put(tx, self.sid, &Put::Done(item), published))
        {
            tracing::warn!(sid = %self.sid, %e, "event not stored");
        }
    }

    // ---- processes ------------------------------------------------------------------------------

    /// A fresh driver and a new agent process (`resume`: the agent's session to continue).
    async fn spawn_process(&mut self, d: &Daemon, resume: Option<String>) -> Result<(), String> {
        let s = d.session(self.sid).map_err(|e| e.to_string())?;
        let path = d.sessions.path(&d.cfg);
        let mut extra_env = d.sessions.child_env(&d.cfg, &path);
        // only Claude Code is pointed at the gateway by environment: pi has its provider in its own
        // `models.json`
        if self.agent == Agent::Claude {
            extra_env.extend(gateway_env(&d.cfg.home, s.model.as_deref())?);
        }
        extra_env.extend(artifact_env(self.agent, s.model.as_deref()));
        // Haiku is not on the gateway
        if self.agent == Agent::Claude && !is_gateway(s.model.as_deref()) {
            extra_env.push((
                femme_agents::claude::HAIKU_COMPACT_ENV.to_owned(),
                "1".to_owned(),
            ));
        }
        // the router is asked about this chat's subagents (`femmed route`, see `crate::router`)
        if self.agent == Agent::Claude {
            extra_env.push((
                femme_agents::claude::ROUTE_ENV.to_owned(),
                d.sessions.femmed_bin().to_string_lossy().into_owned(),
            ));
        }
        // A fork with no turn of its own has no transcript to resume: it is forked (again) from
        // the original, under the id its row carries. Once it has one, or after a `/clear` gave
        // it another conversation, it resumes like any session. pi writes the copy's file when
        // it starts; the other engines give the copy its id, so theirs is still to be made
        // while the row has none.
        let home = &d.cfg.home;
        let fork_from = match (&self.saved.fork_from, &resume, self.agent) {
            (Some((parent, copy)), Some(id), Agent::Claude)
                if id == copy && backfill::find(home, copy).is_none() =>
            {
                Some(parent.clone())
            }
            (Some((parent, copy)), Some(id), Agent::Pi)
                if id == copy && pi_convs::find(home, copy).is_none() =>
            {
                Some(parent.clone())
            }
            (
                Some((parent, _)),
                None,
                Agent::Codex | Agent::Antigravity | Agent::Opencode | Agent::Qwen,
            ) => Some(parent.clone()),
            _ => None,
        };
        // The desktop's chats think at medium until the row says otherwise (`/effort`, or the
        // effort a resumed conversation last ran on): that survives a restart. A fork starts at
        // the effort of the original (its row was made with it).
        let effort = fork_from
            .as_ref()
            .and(known_effort(s.effort.clone()))
            .or_else(|| match self.agent {
                // every opencode model is a `provider/model`: it thinks at its own default
                // unless the chat was asked for with an effort (`femmed spawn`)
                // so does Qwen Code (Exposure's one model has no levels)
                Agent::Opencode | Agent::Qwen => known_effort(s.effort.clone()),
                // Codex takes its models' own levels (`ultra` above `max`), as asked
                Agent::Codex => s.effort.clone().filter(|e| !e.is_empty()),
                _ => (s.owner.starts_with("device:") && !is_gateway(s.model.as_deref()))
                    .then(|| known_effort(s.effort.clone()).unwrap_or_else(|| "medium".into())),
            });
        self.update(d, None, |s| s.effort = effort.clone());
        let launch = Launch {
            cwd: s.cwd,
            model: model_id(self.sid, s.model),
            resume,
            fork_from,
            extra_env,
            // the stream is the status here; the hooks are for the TUI
            hooks_path: None,
            effort,
        };
        self.driver = driver_for(self.agent);
        self.meter = Meter::new(self.agent, &self.sid.to_string());
        // what this process will run, until its `init` says so itself: asked now, not from memory
        self.version = match self.agent {
            Agent::Claude => upgrade::installed(&path, &launch.extra_env, Duration::ZERO).await,
            _ => None,
        };
        self.cron = false;
        self.quiet_since = Instant::now();
        let mut sp = self.driver.spawn(&launch);
        let prog = sp.cmd.first().cloned().ok_or("empty command")?;
        sp.cmd[0] =
            find_on_path(&prog, &path).ok_or_else(|| format!("{prog}: not found on PATH"))?;
        let starting = self.account_start(d).await?;
        Starting::over(starting, self.holder.spawn_agent(sp.cmd, sp.cwd, sp.env))
            .await
            .map_err(|e| e.to_string())?;
        self.driver.on_start(&launch, &mut self.out);
        self.account_spawned(d);
        self.flush().await;
        self.live = true;
        self.starting = true;
        self.wakeup_until = None;
        self.saved.asleep = false;
        self.saved.run = Some(new_run());
        self.fold.run.clone_from(&self.saved.run);
        // the last process ended while no daemon looked, in the middle of a compaction
        self.fold.compaction_gone(&mut self.pending_puts);
        self.save_state(d);
        self.stderr.clear();
        Ok(())
    }

    /// The agent's TUI in pane 1, on the same conversation.
    async fn spawn_tui(&mut self, d: &Daemon) -> Result<(), String> {
        let s = d.session(self.sid).map_err(|e| e.to_string())?;
        let path = d.sessions.path(&d.cfg);
        let mut extra_env = d.sessions.child_env(&d.cfg, &path);
        // only Claude Code is pointed at the gateway by environment: pi has its provider in its own
        // `models.json`
        if self.agent == Agent::Claude {
            extra_env.extend(gateway_env(&d.cfg.home, s.model.as_deref())?);
        }
        let launch = Launch {
            cwd: s.cwd,
            model: model_id(self.sid, s.model),
            resume: s.agent_sid,
            fork_from: None,
            extra_env,
            hooks_path: d.sessions.hooks_path(self.agent),
            // the TUI goes on at the chat's effort, as the chat does after it
            effort: known_effort(s.effort),
        };
        let mut sp = self
            .driver
            .tui(&launch)
            .ok_or_else(|| format!("{} has no TUI", agent_label(self.agent)))?;
        let prog = sp.cmd.first().cloned().ok_or("empty command")?;
        sp.cmd[0] =
            find_on_path(&prog, &path).ok_or_else(|| format!("{prog}: not found on PATH"))?;
        // it stays on the box's login
        let starting = self.account_start(d).await?;
        self.account_starts = None;
        self.account_waited(d);
        let spawn = self
            .holder
            .spawn_pty(MAIN, sp.cmd, sp.cwd, sp.env, COLS, ROWS);
        Starting::over(starting, spawn)
            .await
            .map_err(|e| e.to_string())?;
        d.view(&self.holder, self.sid)
            .await
            .map_err(|e| e.to_string())
    }

    /// The process ended. A young one takes its judgement with it: what it had not read is lost,
    /// unless the next one was given it already.
    async fn agent_ended(&mut self, d: &Daemon, code: i32) {
        let young = self.young.is_some();
        self.agent_exited(d, code).await;
        if !young {
            return;
        }
        self.judge_at = None;
        self.young = self.live.then_some(Young::Silent);
        if !self.live {
            self.never_handed_over(d).await;
        }
    }

    /// The agent exited. Its last output is read first, then the driver closes what was open; the
    /// takeover machine says whether we asked for it, and if not the restart policy decides.
    async fn agent_exited(&mut self, d: &Daemon, code: i32) {
        if !self.live {
            return;
        }
        self.live = false;
        self.account_ended(d);
        let dozing = self.dozing.take().is_some();
        let before = d.session(self.sid).ok().map(|s| (s.status, s.attention));
        // the next process starts on the row's model and effort
        let steps = self.recompact.take();
        // The holder announces the exit once the agent's pipes are empty, but our spool stream is
        // another connection: take what it still carries.
        if let Some(hi) = self
            .holder
            .info()
            .await
            .ok()
            .and_then(|i| i.agent)
            .map(|a| a.spool_hi)
        {
            self.drain(d, hi).await;
        }
        // ponytail: a line the agent died in the middle of is lost (the driver takes whole lines
        // only); the turn it belonged to ends Interrupted through `on_exit`.
        self.lines = SpoolLines::new(self.recv_end);
        self.replay_until = None;
        let events = self.driver.on_exit(Some(code));
        self.apply(d, Src::Exit, events).await;
        self.recompact_drop(steps);
        self.fold.streams.clear();
        // its background tasks died with it, and nobody answers for their output any more
        self.tails.clear();
        self.mcp_waits.clear();
        self.update(d, None, |s| s.bg_tasks.clear());
        let acts = self.machine.step(Ev::AgentExited);
        if !acts.is_empty() {
            self.run_acts(d, acts).await;
            return;
        }
        if self.moving.is_some() {
            self.finish_move(d).await;
            return;
        }
        if dozing {
            if !self.resend.is_empty() {
                // a message came while the process was ending
                self.restart(d).await;
                self.restarted_at = None;
                return;
            }
            tracing::info!(sid = %self.sid, "quiet chat put to sleep");
            self.saved.asleep = true;
            self.save_state(d);
            // it looks as it did: idle, and `done` until someone looks
            if let Some((status, attention)) = before {
                self.update(d, None, |s| {
                    s.status = status;
                    s.attention = attention;
                });
            }
            return;
        }
        if std::mem::take(&mut self.switching) {
            let model = d.session(self.sid).ok().and_then(|s| s.model);
            self.event(
                d,
                &format!("Model: {}", model.as_deref().unwrap_or("default")),
            );
            self.restart(d).await;
            // a switch is not a crash: the next exit may restart it again
            self.restarted_at = None;
            return;
        }
        if std::mem::take(&mut self.reconnecting) {
            self.event(d, "Claude restarted to read its MCP servers again");
            self.restart(d).await;
            // asked for: the next exit may restart it again
            self.restarted_at = None;
            return;
        }
        if let Some((old, new)) = self.upgrading.take() {
            tracing::info!(sid = %self.sid, %old, %new, "chat restarted on the installed Claude Code");
            self.event(d, &format!("Claude Code {old} → {new}"));
            self.restart(d).await;
            // nor is this one
            self.restarted_at = None;
            return;
        }
        let tail = tail_of(&std::mem::take(&mut self.stderr), STDERR_MAX);
        let what = exit_line(agent_label(self.agent), &status_text(code));
        let note = if tail.trim().is_empty() {
            String::new()
        } else {
            format!("\n{}", tail.trim_end())
        };
        if self.restarted_at.is_some_and(|t| t.elapsed() < FAIL_WINDOW) {
            let text = format!("{what} again right after a restart: not started again.{note}");
            self.fail(d, &text).await;
        } else {
            self.event(d, &format!("{what}; starting it again in 2 s.{note}"));
            self.update(d, None, |s| {
                s.status = SessionStatus::Starting;
                s.attention = Attention::None;
            });
            self.restart_at = Some(Instant::now() + RESTART_DELAY);
        }
    }

    /// Reads the spool up to `hi`, which an exited agent had written.
    async fn drain(&mut self, d: &Daemon, hi: u64) {
        let deadline = Instant::now() + DRAIN;
        while self.recv_end < hi {
            let Some(rx) = self.spool.as_mut() else { break };
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Some((offset, data))) => self.ingest(d, offset, data).await,
                _ => break,
            }
        }
    }

    /// The restart after an exit nobody asked for: the same conversation, the prompts that were
    /// dropped sent again.
    async fn restart(&mut self, d: &Daemon) {
        let resume = d.session(self.sid).ok().and_then(|s| s.agent_sid);
        self.restarted_at = Some(Instant::now());
        match self.spawn_process(d, resume).await {
            Ok(()) => self.send_held(d).await,
            Err(e) => {
                let text = format!("{} did not start again: {e}", agent_label(self.agent));
                self.fail(d, &text).await;
            }
        }
    }

    /// Gives up: the session is `Failed` and says why; the next message to it tries once more.
    async fn fail(&mut self, d: &Daemon, text: &str) {
        self.failed = true;
        self.restart_at = None;
        let lost = self.account_loses();
        self.account_waited(d);
        // nothing runs now: every saved message still waiting was not got
        self.resend.clear();
        self.missed.push(sent::Gone::All);
        self.commit(d, Vec::new()).await;
        self.event(d, text);
        self.update(d, None, |s| {
            s.status = SessionStatus::Failed;
            s.attention = Attention::None;
        });
        if let Some(others) = lost {
            self.tell_given_up(d, others);
        }
        crate::org::gave_up(d, self.sid);
        if let Some(r) = self.takeover_reply.take() {
            let _ = r.send(Err(CoreError::Internal(text.into())));
        }
    }

    // ---- takeover -------------------------------------------------------------------------------

    async fn run_acts(&mut self, d: &Daemon, acts: Vec<Act>) {
        // the row's mode first: a hook of the new side must find it
        if let Some(m) = acts.iter().find_map(|a| match a {
            Act::Mode(m) => Some(*m),
            _ => None,
        }) {
            self.update(d, None, |s| {
                s.mode = m;
                s.status = SessionStatus::Starting;
                s.attention = Attention::None;
            });
        }
        for act in acts {
            let critical = matches!(act, Act::SpawnTui | Act::SpawnHeadless { .. });
            let r: Result<(), String> = match act {
                Act::Mode(_) | Act::Noop => Ok(()),
                Act::AgentCloseStdin => self
                    .holder
                    .agent_close_stdin()
                    .await
                    .map_err(|e| e.to_string()),
                Act::SignalAgent(sig) => self
                    .holder
                    .signal(Target::Agent, sig)
                    .await
                    .map_err(|e| e.to_string()),
                Act::SignalPane(sig) => self
                    .holder
                    .signal(Target::Pane(MAIN), sig)
                    .await
                    .map_err(|e| e.to_string()),
                Act::SendPaneText(t) => d
                    .type_into(self.sid, t.trim_end_matches('\r'))
                    .await
                    .map_err(|e| e.to_string()),
                Act::SpawnTui => {
                    // The prompts that waited for a headless process each have an Event item that
                    // says they did not run, and the conversation moves to the terminal: none may
                    // come back as a turn nobody asked for after the next restart.
                    let held = std::mem::take(&mut self.resend);
                    self.missed.push(sent::Gone::Prompts(held_of(held)));
                    self.commit(d, Vec::new()).await;
                    let len = d
                        .session(self.sid)
                        .ok()
                        .and_then(|s| s.agent_sid)
                        .and_then(|u| backfill::find(&d.cfg.home, &u))
                        .and_then(|p| std::fs::metadata(p).ok())
                        .map_or(0, |m| m.len());
                    self.tui_from = Some((len, std::time::SystemTime::now()));
                    self.spawn_tui(d).await
                }
                Act::ClosePane => {
                    let r = self.holder.close_pane(MAIN).await;
                    d.sessions.forget(self.sid);
                    r.map_err(|e| e.to_string())
                }
                // what happened in the TUI, from the agent's own transcript
                Act::Backfill => {
                    let (from, since) = self.tui_from.take().unzip();
                    if let Some(uuid) = d.session(self.sid).ok().and_then(|s| s.agent_sid) {
                        backfill::run(d, self.sid, &uuid, from, since).await;
                    }
                    Ok(())
                }
                Act::SpawnHeadless { resume } => {
                    let id = if resume {
                        d.session(self.sid).ok().and_then(|s| s.agent_sid)
                    } else {
                        None
                    };
                    self.spawn_process(d, id).await
                }
            };
            if let Err(e) = r {
                if critical {
                    let text = format!("{} did not start: {e}", agent_label(self.agent));
                    self.fail(d, &text).await;
                } else {
                    tracing::debug!(sid = %self.sid, %e, "takeover step failed");
                }
            }
        }
        self.settle();
    }

    /// A takeover that reached a stable phase is answered; one under way is clocked.
    fn settle(&mut self) {
        if self.machine.in_transition() {
            self.tick_at.get_or_insert_with(|| Instant::now() + TICK);
        } else {
            self.tick_at = None;
            if let Some(r) = self.takeover_reply.take() {
                let _ = r.send(Ok(()));
            }
        }
    }
}

async fn next_chunk(spool: &mut Option<mpsc::Receiver<(u64, Bytes)>>) -> Option<(u64, Bytes)> {
    match spool {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

async fn sleep_until_opt(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// The session row goes out before the items of a batch when it says the agent is working or
/// asking, after them when it says idle: a client sees `working` before the turn's first item, and
/// never `done` before the turn's last.
fn row_first(state: Option<(SessionStatus, Attention)>) -> bool {
    matches!(
        state,
        Some((SessionStatus::Working | SessionStatus::Blocked, _))
    )
}

/// The row's context window after a batch: the agent's latest word on what it has read, on its
/// window and on where it compacts by itself (each kept when a batch does not repeat it), and the
/// compactions the batch adds. An agent that
/// never says leaves `None`; a window of 0 is "not said yet".
fn with_context(
    old: Option<Context>,
    used: Option<u64>,
    window: Option<u64>,
    compact_at: Option<u64>,
    compacted: u32,
) -> Option<Context> {
    if used.is_none() && window.is_none() && compact_at.is_none() && compacted == 0 {
        return old;
    }
    let mut c = old.unwrap_or_default();
    if let Some(u) = used {
        c.used = u;
    }
    if let Some(w) = window {
        c.window = w;
    }
    c.compact_at = compact_at.or(c.compact_at);
    c.compactions = c.compactions.saturating_add(compacted);
    Some(c)
}

fn status_text(code: i32) -> String {
    if code < 0 {
        format!("killed by signal {}", -code)
    } else {
        format!("status {code}")
    }
}

/// The last `max` bytes of `s`, from a character boundary.
fn tail_of(s: &str, max: usize) -> String {
    let mut from = s.len().saturating_sub(max);
    while !s.is_char_boundary(from) {
        from += 1;
    }
    s[from..].to_string()
}

fn cut(s: &str, max: usize) -> &str {
    let mut end = max.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Claude Code's artifact tools (a page on claude.ai: the built-in MCP server `claude-artifacts`
/// with `publish_files`, `edit_version` and the rest, before about 2.1.337 the one tool `Artifact`)
/// are off in `claude -p` unless the environment asks for them. A Claude chat gets them; the
/// DeepSeek gateway route cannot use claude.ai, Codex and Pi have no such tools. The box has no
/// display, so the CLI never opens a browser itself.
pub(crate) fn artifact_env(agent: Agent, model: Option<&str>) -> Vec<(String, String)> {
    if agent != Agent::Claude || is_gateway(model) {
        return Vec::new();
    }
    vec![
        ("CLAUDE_CODE_ARTIFACT".to_owned(), "1".to_owned()),
        ("CLAUDE_CODE_ARTIFACT_AUTO_OPEN".to_owned(), "0".to_owned()),
    ]
}

/// A model of OpenGateway's (`deepseek/...`): another provider than Anthropic's.
pub(crate) fn is_gateway(model: Option<&str>) -> bool {
    model.is_some_and(|m| m.contains('/'))
}

/// DeepSeek through OpenGateway, the `+ deepseek` model.
pub(crate) const DEEPSEEK: &str = "deepseek/deepseek-v4.1-flash-ultrafast";

/// The model a `/model <name>` prompt asks for, when the daemon knows it: `deepseek`, an
/// OpenGateway id, Claude's aliases and ids.
pub(crate) fn model_switch(text: &str) -> Option<String> {
    let name = text.trim().strip_prefix("/model ")?.trim();
    Some(match name {
        "deepseek" => DEEPSEEK.to_owned(),
        f @ ("opus" | "sonnet" | "haiku" | "fable") => crate::models::claude_latest(f),
        m if m.contains('/') || m.starts_with("claude-") => m.to_owned(),
        _ => return None,
    })
}

/// What a `/model <name>` prompt asks of a chat.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ModelAsk {
    /// A model the chat's own engine switches to, as that engine names it.
    Same(String),
    /// A model of another engine: the chat moves there ([`handoff`]).
    Move(crate::models::Spec),
    /// The chat's own engine by its name (`/model codex` in a Codex chat): nothing to do.
    Stay,
}

/// What `text` asks of a chat on `agent` when it is a `/model <name>` the daemon knows. A Claude
/// chat switches between Claude's models and the gateway's ([`model_switch`]); every other name
/// is looked up as `femmed spawn` does ([`crate::models::resolve`]): the engine that runs it is
/// the chat's own (a switch) or another (a move).
pub(crate) fn model_ask(agent: Agent, text: &str) -> Option<ModelAsk> {
    let name = text.trim().strip_prefix("/model ")?.trim();
    if agent == Agent::Claude {
        if let Some(m) = model_switch(text) {
            return Some(ModelAsk::Same(m));
        }
    }
    // an id of the engine's own (`provider/model`), whatever words it holds
    if agent != Agent::Claude && name.contains('/') {
        return Some(ModelAsk::Same(name.to_owned()));
    }
    match crate::models::resolve(name, None) {
        Ok(spec) if spec.agent != agent => Some(ModelAsk::Move(spec)),
        // Claude Code's own to take (`/model opusplan`), as a command
        Ok(_) if agent == Agent::Claude => None,
        Ok(spec) => Some(spec.model.map_or(ModelAsk::Stay, ModelAsk::Same)),
        Err(_) => None,
    }
}

/// How long an engine that is being left has to end after its stdin closed, before it is
/// signalled (and between signals).
const MOVE_KILL: Duration = Duration::from_secs(3);
/// The longest delay of a wakeup an agent asks for.
const WAKEUP_MAX: Duration = Duration::from_secs(3600);

/// Why a chat shown as a terminal is not moved: its conversation is on the terminal's screen, and
/// FEMME has no transcript of it to hand to another engine.
pub(crate) const TERMINAL_STAYS: &str = "a terminal chat stays on its engine: FEMME keeps no \
    transcript of a terminal to bring along. Start a new chat on the other engine";

/// Takes the history a moved chat's message carried ([`handoff::preamble`]) off the engine's
/// echo of it: the transcript shows the message as it was typed, and the echo pairs with the row
/// saved for it.
fn uncarry(puts: &mut [Put]) {
    for p in puts {
        let (Put::Start(item) | Put::Done(item)) = p else {
            continue;
        };
        if item.kind != ItemKind::UserMessage {
            continue;
        }
        let Some(mut b) = item
            .body
            .as_deref()
            .and_then(|b| serde_json::from_str::<Value>(b).ok())
        else {
            continue;
        };
        let Some(own) = b["text"]
            .as_str()
            .and_then(handoff::strip)
            .map(str::to_owned)
        else {
            continue;
        };
        b["text"] = Value::String(own);
        item.preview = preview_of(item.kind, &b);
        item.body = Some(b.to_string());
    }
}

/// The levels `claude --effort` takes.
const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

/// The row's effort when it is a level `--effort` takes (`/effort auto` is none).
fn known_effort(effort: Option<String>) -> Option<String> {
    effort.filter(|e| EFFORTS.contains(&e.as_str()))
}

/// The row's model as `--model` takes it. A display name ("Fable 5.1", what the TUI's `/model`
/// answers with) is not an id: Claude Code refuses to start on one, so the process starts without
/// `--model` and its init says the model.
fn model_id(sid: Sid, model: Option<String>) -> Option<String> {
    let id = as_id(model.clone());
    if let Some(m) = model.filter(|_| id.is_none()) {
        tracing::warn!(%sid, model = %m, "the session's model is not an id: started without --model");
    }
    id
}

/// `model` when it is an id, not empty or a display name.
fn as_id(model: Option<String>) -> Option<String> {
    model.filter(|m| !m.is_empty() && !m.contains(char::is_whitespace))
}

/// The effort a Codex chat's `/effort <level>` or `/model <name> <level>` asks for.
fn codex_effort(text: &str) -> Option<String> {
    effort_switch(text).or_else(|| {
        let name = text.trim().strip_prefix("/model ")?;
        let spec = crate::models::resolve(name, None).ok()?;
        (spec.agent == Agent::Codex)
            .then_some(spec.effort)
            .flatten()
    })
}

/// The level an `/effort <level>` prompt sets.
pub(crate) fn effort_switch(text: &str) -> Option<String> {
    let level = text.trim().strip_prefix("/effort ")?.trim();
    (!level.is_empty() && !level.contains(char::is_whitespace)).then(|| level.to_lowercase())
}

/// The longest `/goal` condition Claude Code takes: it answers a longer one with "Goal condition is
/// limited to 4000 characters" and sets no goal.
const GOAL_MAX_CHARS: usize = 4000;

/// What a `/goal` prompt does to the session's goal: `/goal <condition>` sets one (`Active`,
/// the checker's sentinel confirms it), `/goal clear` ends it; `/goal` alone only asks.
fn goal_switch(text: &str) -> Option<Goal> {
    let rest = text.trim().strip_prefix("/goal")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let condition = rest.trim();
    // refused by the CLI: no goal is set, so none may show as working on the row
    if condition.chars().count() > GOAL_MAX_CHARS {
        return None;
    }
    let state = match condition {
        "" => return None,
        "clear" => GoalState::Cleared,
        _ => GoalState::Active,
    };
    Some(Goal {
        condition: condition.to_owned(),
        state,
        reason: None,
    })
}

/// The whole lines `t`'s file gained since the last look, which are then read. `None` when there
/// are none, or no file yet (it is looked up again next time).
async fn tail_read(t: &mut GoalTail, d: &Daemon, sid: Sid) -> Option<Vec<u8>> {
    if t.path.is_none() {
        t.path = d
            .session(sid)
            .ok()
            .and_then(|s| s.agent_sid)
            .and_then(|uuid| backfill::find(&d.cfg.home, &uuid));
    }
    let path = t.path.clone()?;
    let at = t.read;
    let mut data = match tokio::task::spawn_blocking(move || backfill::read_from(&path, at)).await {
        Ok(Ok(Some(data))) => data,
        Ok(Ok(None)) => {
            t.read = 0; // rewritten: start over
            return None;
        }
        _ => return None,
    };
    let end = data.iter().rposition(|b| *b == b'\n')?;
    t.read += end as u64 + 1;
    data.truncate(end);
    Some(data)
}

/// Claude Code's tool for telling the user's phone something (2.1.322).
const PUSH_TOOL: &str = "PushNotification";
/// What Claude Code answers the tool when its own push went nowhere: it only delivers through
/// Remote Control ("Mobile push not sent (Remote Control inactive).").
const PUSH_NOT_SENT: &str = "Mobile push not sent";
/// The outcome of a push that arrived, as the call's body says it (`push`); any other is the reason.
const PUSH_SENT: &str = "sent";

/// The `PushNotification` call an event holds, once its input is final: its id and message.
fn push_call(e: &AgentEvent) -> Option<(&str, &str)> {
    let (id, body) = match e {
        AgentEvent::ItemUpdated { id, body } => (id, body),
        AgentEvent::ItemCompleted {
            id,
            kind: ItemKind::ToolCall,
            body,
            ..
        } => (id, body),
        _ => return None,
    };
    let message = body["input"]["message"].as_str()?;
    (body["name"] == PUSH_TOOL && !message.trim().is_empty()).then_some((id, message))
}

/// Whether `events` hold call `id`'s result, and it says Claude Code's own push went nowhere.
fn push_unsent(events: &[AgentEvent], id: &str) -> bool {
    events.iter().any(|e| {
        matches!(e, AgentEvent::ItemCompleted { kind: ItemKind::ToolResult, body, .. }
            if body["call_id"] == id
                && body["output"].as_str().is_some_and(|o| o.contains(PUSH_NOT_SENT)))
    })
}

/// What a session is called in Claude's push: its label or name, else its folder.
pub(crate) fn push_title(s: &Session) -> String {
    let folder = || {
        let dir = std::path::Path::new(&s.cwd).file_name()?;
        Some(dir.to_string_lossy().into_owned())
    };
    (s.label.clone())
        .or_else(|| s.name.clone())
        .or_else(folder)
        .unwrap_or_else(|| label(s))
}

/// Sends the phone what Claude's `PushNotification` calls in `events` say, once per call, and
/// keeps each outcome in `done` by call id. `needs_result`: only a call whose result is among the
/// events and says Claude Code's own push went nowhere (a terminal pane, where Claude Code may
/// have delivered it, or held it back because the user is at the terminal).
// ponytail: the caller waits for ntfy (10 s at worst) so the outcome is on the row when the call
// shows; spawn it and update the item later if a slow ntfy ever stalls a chat
pub(crate) async fn forward_pushes(
    n: &crate::notify::Notifier,
    sid: Sid,
    title: impl FnOnce() -> String,
    events: &[AgentEvent],
    done: &mut HashMap<String, String>,
    needs_result: bool,
) {
    let calls: Vec<(&str, &str)> = events
        .iter()
        .filter_map(push_call)
        .filter(|(id, _)| !done.contains_key(*id) && (!needs_result || push_unsent(events, id)))
        .collect();
    if calls.is_empty() {
        return;
    }
    let title = title();
    for (id, message) in calls {
        if done.contains_key(id) {
            continue; // twice among the events
        }
        let outcome = match n.claude_push(sid, &title, message).await {
            Ok(()) => PUSH_SENT,
            Err(why) => why,
        };
        done.insert(id.to_owned(), outcome.to_owned());
    }
}

/// Writes the outcome of each forwarded push on its call's body (`push`), for the clients' row.
// ponytail: `done` lives in memory, so a call replayed after a daemon restart loses its outcome
// and the row shows Claude Code's own answer again
pub(crate) fn stamp_pushes(events: &mut [AgentEvent], done: &HashMap<String, String>) {
    for e in events {
        let (id, body) = match e {
            AgentEvent::ItemUpdated { id, body } => (id, body),
            AgentEvent::ItemCompleted {
                id,
                kind: ItemKind::ToolCall,
                body,
                ..
            } => (id, body),
            _ => continue,
        };
        if let (Some(outcome), Some(body)) = (done.get(id.as_str()), body.as_object_mut()) {
            body.insert("push".into(), Value::String(outcome.clone()));
        }
    }
}

/// The agent opened a `Monitor` call (Claude names the tool in the item's preview).
fn calls_monitor(e: &AgentEvent) -> bool {
    matches!(e, AgentEvent::ItemStarted { kind: ItemKind::ToolCall, preview, .. } if preview == "Monitor")
}

/// A transcript line that is a Monitor event starting a turn of its own (a `user` line; one taken
/// mid-turn is a `queued_command` attachment there, and the stream replays it): its id and row.
fn monitor_line(line: &[u8]) -> Option<(String, String)> {
    let v: Value = serde_json::from_slice(line).ok()?;
    if v["type"] != "user" || v["origin"]["kind"] != "task-notification" {
        return None;
    }
    let text = v["message"]["content"].as_str()?;
    Some((
        v["uuid"].as_str()?.to_owned(),
        femme_agents::claude::monitor_event(text)?,
    ))
}

/// A transcript line's goal verdict (`{"type":"attachment","attachment":{"type":"goal_status"..}}`).
/// A transcript line's word on the goal: a `goal_status` attachment (the checker's verdict), or
/// `/goal`'s own answer (`Goal set:` / `Goal cleared:` as a local command's output), so a clear
/// that lands after the last verdict is the last word.
fn goal_line(line: &[u8]) -> Option<Goal> {
    let v: Value = serde_json::from_slice(line).ok()?;
    if v["type"] == "attachment" {
        return femme_agents::claude::goal_status(&v["attachment"]);
    }
    if v["subtype"] != "local_command" {
        return None;
    }
    let out = v["content"].as_str()?;
    let out = out
        .strip_prefix("<local-command-stdout>")?
        .strip_suffix("</local-command-stdout>")
        .unwrap_or(out);
    let (condition, state) = out
        .strip_prefix("Goal set:")
        .map(|c| (c, GoalState::Active))
        .or_else(|| {
            out.strip_prefix("Goal cleared:")
                .map(|c| (c, GoalState::Cleared))
        })?;
    Some(Goal {
        condition: condition.trim().to_owned(),
        state,
        reason: None,
    })
}

/// A `/goal clear` was sent (the row says `Cleared`) and the stream now says `not met`: the
/// CLI runs the clear only when its turn ends, so a verdict from that turn is older than the
/// clear and does not put the goal back. A new `/goal` (`Active`) or an `achieved` still lands.
fn outlived_by_clear(now: Option<&Goal>, new: &Goal) -> bool {
    now.is_some_and(|g| g.state == GoalState::Cleared) && new.state == GoalState::NotMet
}

/// The mode after `now` in Claude's Shift+Tab order.
fn next_permission(now: Option<&str>) -> &'static str {
    match now {
        Some("acceptEdits") => "plan",
        Some("plan") => "auto",
        Some("auto") => "bypassPermissions",
        Some("default" | "manual") => "acceptEdits",
        // bypass, dontAsk, unknown
        _ => "default",
    }
}

/// `<state>/commands.json`: the `/` commands of the last `claude` that started, for the composer's
/// menu ([`commands`]).
// ponytail: one list for the box; project commands differ per folder, the last start wins.
fn save_commands(d: &Daemon, names: &[String]) {
    let path = d.cfg.state_path("commands.json");
    let json = serde_json::to_string(names).unwrap_or_default();
    if std::fs::read_to_string(&path).ok().as_deref() != Some(json.as_str()) {
        if let Err(e) = std::fs::write(&path, json) {
            tracing::debug!(%e, "commands not saved");
        }
    }
}

/// The `/` commands a Claude session takes: the saved list plus FEMME's own `btw`, `fork` and
/// `mcp`, sorted.
pub(crate) fn commands(d: &Daemon) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_to_string(d.cfg.state_path("commands.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    names.extend(["btw".into(), "fork".into(), "mcp".into()]);
    names.sort();
    names.dedup();
    names
}

/// Saves the commands once when no session has yet: a `claude -p /context` is answered without
/// the model, and its init line lists them.
pub(crate) async fn seed_commands(d: Weak<Daemon>) {
    let Some(dm) = d.upgrade() else { return };
    if dm.cfg.state_path("commands.json").exists() {
        return;
    }
    let path = dm.sessions.path(&dm.cfg);
    let Some(claude) = find_on_path("claude", &path) else {
        return;
    };
    let mut cmd = tokio::process::Command::new(claude);
    cmd.args([
        "-p",
        "--output-format=stream-json",
        "--verbose",
        "--no-session-persistence",
        "/context",
    ])
    .current_dir(&dm.cfg.home)
    .envs(dm.sessions.child_env(&dm.cfg, &path))
    .stdin(std::process::Stdio::null())
    .kill_on_drop(true);
    drop(dm);
    let Ok(out) = tokio::time::timeout(Duration::from_secs(60), cmd.output()).await else {
        return;
    };
    let Ok(out) = out else { return };
    let mut driver = driver_for(Agent::Claude);
    for line in out.stdout.split(|&b| b == b'\n') {
        for ev in driver.on_line(0, line, &mut Out::default()) {
            if let (AgentEvent::Commands(c), Some(d)) = (ev, d.upgrade()) {
                save_commands(&d, &c);
                return;
            }
        }
    }
}

// ---- events to rows (pure) ----------------------------------------------------------------------

/// What the driver's events leave behind between batches.
#[derive(Default)]
struct FoldState {
    /// The text streamed so far of the items still open: the offsets of the next delta, and what a
    /// client that missed it (a replay) is caught up with.
    streams: HashMap<String, String>,
    /// A turn ended (not interrupted) since the agent was last working: its idle is `done`.
    done: bool,
    /// The `TurnEnd` item of the turn that ended last: a take-back removes it with the turn.
    last_end: Option<String>,
    /// The model the agent said it runs on (`Started`, `ModelChanged`): each turn's end names it.
    model: Option<String>,
    /// The engine that runs: each turn's end names it.
    engine: Option<Agent>,
    /// [`Saved::run`]: each turn's end names it.
    run: Option<String>,
    /// The "Compacting" row of a compaction that has not ended ([`Saved::compacting`]).
    compacting: Option<String>,
    /// That compaction was refused and the daemon does it over: the turn's end does not end it.
    compact_over: bool,
}

impl FoldState {
    /// A compaction that did not come to its end takes its row back: clients show one as running
    /// for as long as the row stands.
    fn compaction_gone(&mut self, puts: &mut Vec<Put>) {
        if let Some(id) = self.compacting.take() {
            puts.push(Put::Remove(id));
        }
    }
}

/// `520k` for 519,516 tokens.
fn tokens_short(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..999_500 => format!("{}k", (n + 500) / 1_000),
        #[expect(clippy::cast_precision_loss, reason = "one decimal of it is shown")]
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

/// A name for an agent process.
fn new_run() -> String {
    ulid::Ulid::generate().to_string()
}

/// One write to the transcript.
enum Put {
    /// An item opens: never written over an item that is already there (a replay).
    Start(Item),
    /// An item is final (or a daemon-made one): not written again when it is the same.
    Done(Item),
    /// An open item's body changes.
    Update(String, Value),
    /// The agent took an item back: deleted, with a tombstone ([`Daemon::say_removed`]).
    Remove(String),
    /// `/clear`: every item of the session goes, with a tombstone each ([`Daemon::say_removed`]).
    Clear,
}

/// The store's rev before a write that holds a [`Put::Remove`], for [`Daemon::say_removed`].
fn removes(d: &Daemon, puts: &[Put]) -> Option<u64> {
    puts.iter()
        .any(|p| matches!(p, Put::Remove(_) | Put::Clear))
        .then(|| d.store.rev().ok())
        .flatten()
}

#[derive(Default)]
struct Folded {
    puts: Vec<Put>,
    /// `(item id, offset, text)` of streamed text, for the hub only.
    deltas: Vec<(String, u32, String)>,
    /// The session's status after the batch, if it said.
    state: Option<(SessionStatus, Attention)>,
    /// What a question asked, for the push.
    asked: Option<String>,
    agent_sid: Option<String>,
    model: Option<String>,
    usage: Option<UsageSnapshot>,
    /// The `/` commands the agent said it takes.
    commands: Option<Vec<String>>,
    permission: Option<String>,
    /// What the agent's latest model call read, in tokens.
    ctx_used: Option<u64>,
    /// The agent's context window in tokens, when the batch said.
    ctx_window: Option<u64>,
    /// Where the agent compacts by itself, when the batch said.
    ctx_compact_at: Option<u64>,
    /// How many times the batch says the conversation was compacted.
    compacted: u32,
    /// Prompts the process dropped without running them: sent again to the next one.
    dropped: Vec<HeldPrompt>,
    /// Prompts the agent refused: they will not run ([`crate::sent::settle`]).
    missed: Vec<sent::Held>,
    turn_started: bool,
    turn_ended: bool,
    /// Claude's `/goal` as the batch last said it.
    goal: Option<Goal>,
    /// Claude's background tasks as the batch last listed them.
    bg_tasks: Option<Vec<BgTask>>,
    /// Answers to `Driver::task_output`: `(task id, tail, truncated)`.
    tails: Vec<(String, Option<String>, bool)>,
    /// Answers to `Driver::mcp`: `(what was asked, the servers)`.
    mcp: Vec<(String, Vec<McpServer>)>,
    /// A prompt of the main thread landed (a mirrored pane's typed line).
    prompted: bool,
    /// The agent gave a prompt back: its text.
    taken_back: Option<String>,
}

/// The session row's share of a batch.
struct RowFx {
    agent_sid: Option<String>,
    model: Option<String>,
    state: Option<(SessionStatus, Attention)>,
    /// The first line of a new process: `Starting` is over.
    ready: bool,
    driver: AgentStatus,
    asked: Option<String>,
    permission: Option<String>,
    ctx_used: Option<u64>,
    ctx_window: Option<u64>,
    ctx_compact_at: Option<u64>,
    /// Compactions to count: only those of a live line. A restart replays the lines of the turn
    /// that was running, and the row counted them the first time; the lines the agent wrote while
    /// the daemon was away are read as that same replay, so they are not counted either.
    compacted: u32,
    goal: Option<Goal>,
    bg_tasks: Option<Vec<BgTask>>,
}

fn new_item(
    sid: Sid,
    id: String,
    kind: ItemKind,
    status: ItemStatus,
    b: Option<&Value>,
    now: i64,
) -> Item {
    Item {
        sid,
        item_id: id,
        seq: 0,
        rev: 0,
        kind,
        status,
        preview: b.map(|b| preview_of(kind, b)).unwrap_or_default(),
        body: b.map(Value::to_string),
        blob_hash: None,
        parent: None,
        ts: now,
    }
}

pub(crate) fn event_item(sid: Sid, id: String, text: &str, now: i64) -> Item {
    new_item(
        sid,
        id,
        ItemKind::Event,
        ItemStatus::Completed,
        Some(&body(&Event {
            text: text.into(),
            ..Default::default()
        })),
        now,
    )
}

/// Turns the driver's events of one line (or one exit) into writes and effects. `base` names the
/// items the daemon makes itself (`<base>-<n>`): the same spool line always gives the same ids.
fn fold(st: &mut FoldState, sid: Sid, base: &str, events: Vec<AgentEvent>, now: i64) -> Folded {
    let mut f = Folded::default();
    let mut own = 0;
    let mut next_id = || {
        own += 1;
        format!("{base}-{own}")
    };
    for ev in events {
        match ev {
            AgentEvent::Started { agent_sid, model } => {
                f.agent_sid = Some(agent_sid);
                if model.is_some() {
                    st.model = model.clone();
                    f.model = model;
                }
            }
            AgentEvent::TurnStarted => {
                st.done = false;
                f.turn_started = true;
                f.state = Some((SessionStatus::Working, Attention::None));
            }
            // A turn nobody prompted has no message item to open it: this item does, so a
            // client can tell the turn (and that it runs) from the one before. Its id is not one
            // of `next_id`'s, which the `TurnEnd` of lines stored before this item existed keep.
            AgentEvent::TurnUnprompted => f.puts.push(Put::Done(new_item(
                sid,
                format!("{base}-start"),
                ItemKind::TurnStart,
                ItemStatus::Completed,
                None,
                now,
            ))),
            AgentEvent::TurnEnded {
                stop,
                usage,
                duration_ms,
            } => {
                st.done = stop != StopReason::Interrupted;
                f.turn_ended = true;
                if !std::mem::take(&mut st.compact_over) {
                    st.compaction_gone(&mut f.puts);
                }
                let b = body(&TurnEnd {
                    stop,
                    usage,
                    duration_ms,
                    model: st.model.clone(),
                    engine: st.engine,
                    run: st.run.clone(),
                });
                let id = next_id();
                st.last_end = Some(id.clone());
                f.puts.push(Put::Done(new_item(
                    sid,
                    id,
                    ItemKind::TurnEnd,
                    ItemStatus::Completed,
                    Some(&b),
                    now,
                )));
            }
            AgentEvent::ItemStarted {
                id,
                kind,
                preview,
                parent,
            } => {
                let mut item = new_item(sid, id, kind, ItemStatus::InProgress, None, now);
                item.preview = preview;
                item.parent = parent;
                f.puts.push(Put::Start(item));
            }
            AgentEvent::ItemDelta { id, text } => {
                let acc = st.streams.entry(id.clone()).or_default();
                let offset = u32::try_from(acc.len()).unwrap_or(u32::MAX);
                acc.push_str(&text);
                f.deltas.push((id, offset, text));
            }
            AgentEvent::ItemUpdated { id, body } => f.puts.push(Put::Update(id, body)),
            AgentEvent::ItemRetracted { id } => {
                st.streams.remove(&id);
                f.puts.push(Put::Remove(id));
            }
            // The driver retracts the turn's items; the turn's end row and the saved message are
            // the daemon's own.
            AgentEvent::TakenBack { prompt_id, text } => {
                f.puts.push(Put::Remove(prompt_id));
                f.puts.extend(st.last_end.take().map(Put::Remove));
                f.taken_back = Some(text);
            }
            AgentEvent::ItemCompleted {
                id,
                kind,
                status,
                body,
                parent,
            } => {
                st.streams.remove(&id);
                if kind == ItemKind::UserMessage && parent.is_none() {
                    f.prompted = true;
                }
                // the CLI echoes `/clear` after the reset: it belongs to the chat just emptied
                let echo = kind == ItemKind::UserMessage
                    && parent.is_none()
                    && matches!(
                        body["text"].as_str().map(str::trim),
                        Some("/clear" | "/reset" | "/new")
                    );
                let mut item = new_item(sid, id, kind, status, Some(&body), now);
                item.parent = parent;
                if !echo {
                    f.puts.push(Put::Done(item));
                }
            }
            AgentEvent::QuestionAsked { item_id, q } => {
                f.asked = Some(q.prompt.clone());
                let b = body(&QuestionItem {
                    q,
                    answered: None,
                    reason: None,
                });
                f.puts.push(Put::Start(new_item(
                    sid,
                    item_id,
                    ItemKind::Question,
                    ItemStatus::Pending,
                    Some(&b),
                    now,
                )));
                f.state = Some((SessionStatus::Blocked, Attention::Blocked));
            }
            // the question's item is completed by its own event, the status follows from `Status`
            AgentEvent::QuestionResolved { .. } => {}
            AgentEvent::PromptDropped {
                text,
                how,
                reason,
                id,
            } => {
                let why = match &reason {
                    DropReason::Exited => "the agent exited first".to_string(),
                    DropReason::Refused(r) => r.clone(),
                };
                let line = format!("A message was not run ({why}): {}", cut(&text, 300));
                f.puts
                    .push(Put::Done(event_item(sid, next_id(), &line, now)));
                if reason != DropReason::Exited {
                    f.missed.push((id, text));
                } else {
                    f.dropped.push(HeldPrompt {
                        text,
                        how,
                        queued_at_ms: u64::try_from(now).unwrap_or(0),
                        id,
                    });
                }
            }
            AgentEvent::RateLimit {
                kind,
                percent,
                resets_at,
            } => {
                if kind == "session" {
                    f.usage = Some(UsageSnapshot {
                        percent: f64::from(percent),
                        resets_at: resets_at.map(|s| s * 1000),
                    });
                }
            }
            AgentEvent::ModelChanged(m) => {
                st.model = Some(m.clone());
                f.model = Some(m);
            }
            // the account switch that follows it is made by `apply`, not folded here
            AgentEvent::UsageLimit
            | AgentEvent::TokensWanted { .. }
            | AgentEvent::Account { .. } => {}
            AgentEvent::Commands(c) => f.commands = Some(c),
            AgentEvent::PermissionMode(m) => f.permission = Some(m),
            AgentEvent::Status(AgentStatus::Working) => {
                st.done = false;
                f.state = Some((SessionStatus::Working, Attention::None));
            }
            AgentEvent::Status(AgentStatus::Blocked) => {
                f.state = Some((SessionStatus::Blocked, Attention::Blocked));
            }
            AgentEvent::Status(AgentStatus::Idle) => {
                let attention = if st.done {
                    Attention::Done
                } else {
                    Attention::None
                };
                st.done = false;
                f.state = Some((SessionStatus::Idle, attention));
            }
            AgentEvent::Context {
                used,
                window,
                compact_at,
            } => {
                f.ctx_used = Some(used);
                f.ctx_window = window.or(f.ctx_window);
                f.ctx_compact_at = compact_at.or(f.ctx_compact_at);
            }
            // an empty chat and an empty context bar; `Started` follows with the new session id
            AgentEvent::Cleared => {
                st.streams.clear();
                st.last_end = None;
                st.compacting = None;
                f.puts.push(Put::Clear);
                f.ctx_used = Some(0);
            }
            // The two rows' words are read by clients: the desktop and the phone show the strip from
            // the one to the other. Nothing in the daemon reads them.
            AgentEvent::Compacting { id } => {
                if st.compacting.is_none() {
                    f.puts.push(Put::Done(event_item(
                        sid,
                        id.clone(),
                        "Compacting the conversation…",
                        now,
                    )));
                    st.compacting = Some(id);
                }
            }
            // The bar falls at the level up; the next model call says the size again.
            AgentEvent::Compacted {
                id,
                pre_tokens,
                post_tokens,
            } => {
                st.compacting = None;
                st.compact_over = false;
                f.compacted += 1;
                f.ctx_used = Some(post_tokens.unwrap_or(0));
                let text = match (pre_tokens, post_tokens) {
                    (Some(pre), Some(post)) => format!(
                        "Conversation compacted, {} to {}",
                        tokens_short(pre),
                        tokens_short(post)
                    ),
                    _ => "Conversation compacted".to_owned(),
                };
                f.puts.push(Put::Done(event_item(sid, id, &text, now)));
            }
            AgentEvent::CompactFailed { id, why } => {
                st.compaction_gone(&mut f.puts);
                if let Some(why) = why {
                    let text = format!("Compaction failed: {why}");
                    f.puts.push(Put::Done(event_item(sid, id, &text, now)));
                }
            }
            // the actor acts on it ([`Actor::recompact_start`])
            AgentEvent::CompactBlocked => st.compact_over = true,
            AgentEvent::Goal(g) => f.goal = Some(g),
            AgentEvent::BackgroundTasks(t) => {
                f.bg_tasks = Some(t.into_iter().map(|t| BgTask { since: now, ..t }).collect());
            }
            AgentEvent::TaskOutput {
                task_id,
                output,
                truncated,
            } => f.tails.push((task_id, output, truncated)),
            // the list nobody asked for (an `init`, the driver's own check) is the driver's
            AgentEvent::McpServers { servers, asked } => {
                f.mcp.extend(asked.map(|a| (a, servers)));
            }
            AgentEvent::Exited { .. } => st.compaction_gone(&mut f.puts),
            AgentEvent::Raw(_) => {}
        }
    }
    f
}

/// Held prompts as [`sent`] compares them with saved messages.
fn held_of(held: Vec<HeldPrompt>) -> Vec<sent::Held> {
    held.into_iter().map(|h| (h.id, h.text)).collect()
}

fn is_final(s: ItemStatus) -> bool {
    matches!(
        s,
        ItemStatus::Completed | ItemStatus::Failed | ItemStatus::Answered
    )
}

// ponytail: the store cuts a body at 1 MiB, so a longer one never equals what it stored and is
// written again (rev bumped) on a replay; compare against the cut body if that ever shows.
fn same(old: &Item, new: &Item) -> bool {
    old.kind == new.kind
        && old.status == new.status
        && old.parent == new.parent
        && match (&old.body, old.blob_hash, &new.body) {
            (Some(a), _, Some(b)) => a == b,
            (None, Some(h), Some(b)) => femme_store::sha256(b.as_bytes()) == h,
            (None, None, None) => true,
            _ => false,
        }
}

/// Applies one write inside the transaction; the items it stores go into `published`.
fn put(tx: &mut Tx<'_>, sid: Sid, p: &Put, published: &mut Vec<Item>) -> femme_store::Result<()> {
    match p {
        Put::Start(item) => {
            // A user's message that opens before it is whole (Codex's `item/started`) is its
            // echo: stored when it completes, where it pairs with the row saved for it. Stored
            // here it would be a second row, and the saved one never read.
            let echo = item.kind == ItemKind::UserMessage && item.parent.is_none();
            if !echo && store_items::get_item(tx, sid, &item.item_id)?.is_none() {
                published.push(tx.put_item(item)?);
            }
        }
        Put::Done(item) => {
            let mut item = item.clone();
            match store_items::get_item(tx, sid, &item.item_id)? {
                // the echo of a saved message, paired when it first came
                Some(old) if sent::is_read_mark(&old) => return Ok(()),
                Some(old) => {
                    if same(&old, &item) {
                        return Ok(());
                    }
                    item.ts = old.ts;
                }
                None => {
                    if sent::reconcile(tx, sid, &item, published)? {
                        return Ok(());
                    }
                }
            }
            published.push(tx.put_item(&item)?);
        }
        Put::Update(id, b) => {
            let Some(mut item) = store_items::get_item(tx, sid, id)? else {
                return Ok(());
            };
            if is_final(item.status) {
                return Ok(());
            }
            let preview = preview_of(item.kind, b);
            if !preview.is_empty() {
                item.preview = preview;
            }
            item.body = Some(b.to_string());
            item.blob_hash = None;
            published.push(tx.put_item(&item)?);
        }
        // A message goes with the mark that says it was read, or, not echoed yet, by the id
        // its echo would have had.
        Put::Remove(id) => match store_items::get_item(tx, sid, id)? {
            Some(old) => {
                if let Some(row) = sent::read_row(&old) {
                    if store_items::get_item(tx, sid, &row)?.is_some() {
                        tx.delete_item(sid, &row)?;
                    }
                }
                tx.delete_item(sid, id)?;
            }
            None => sent::unsend(tx, sid, id)?,
        },
        // ponytail: a message saved while the clear ran is deleted with the rest; its echo makes
        // it a row again
        Put::Clear => {
            tx.delete_items(sid)?;
        }
    }
    Ok(())
}

/// The first line of an item for list rows (the store cuts it to 512 bytes).
fn preview_of(kind: ItemKind, b: &Value) -> String {
    let s = |k: &str| b[k].as_str().unwrap_or("");
    let first = |t: &str| t.lines().next().unwrap_or("").to_string();
    match kind {
        ItemKind::UserMessage
        | ItemKind::PeerMessage
        | ItemKind::AssistantMessage
        | ItemKind::Thinking
        | ItemKind::Plan
        | ItemKind::Event => s("text").to_string(),
        ItemKind::ToolCall => {
            let hint = [
                "command",
                "file_path",
                "path",
                "pattern",
                "url",
                "query",
                "description",
            ]
            .iter()
            .find_map(|k| b["input"][k].as_str())
            .unwrap_or("");
            first(format!("{} {hint}", s("name")).trim())
        }
        ItemKind::ToolResult => first(s("output")),
        ItemKind::Question => s("prompt").to_string(),
        ItemKind::TurnStart | ItemKind::TurnEnd => String::new(),
    }
}

// ---- the screen and raw input -------------------------------------------------------------------

/// The text of a headless session's `/screen`: the items, oldest first, one block each; a pending
/// question lists its options with numbers (`input` answers with the number). An item still open
/// has no body in the store: `streams` holds the text it has so far.
fn render(items: &[(Item, Value)], streams: &HashMap<String, String>) -> String {
    let mut out = String::new();
    for (item, b) in items {
        let text = |k: &str| match b[k].as_str() {
            Some(t) => t.to_string(),
            None => streams
                .get(&item.item_id)
                .unwrap_or(&item.preview)
                .to_string(),
        };
        let line = match item.kind {
            ItemKind::UserMessage => match item.status {
                ItemStatus::Pending => format!("> {} (queued)", text("text")),
                ItemStatus::Failed => format!("> {} (not received)", text("text")),
                _ => format!("> {}", text("text")),
            },
            ItemKind::PeerMessage => format!("@{}: {}", text("from"), text("text")),
            ItemKind::AssistantMessage | ItemKind::Plan => text("text"),
            ItemKind::ToolCall => format!("* {}", item.preview),
            ItemKind::ToolResult => format!("  {}", item.preview),
            ItemKind::Event => format!("- {}", text("text")),
            ItemKind::Question => question_lines(item, b),
            ItemKind::Thinking | ItemKind::TurnStart | ItemKind::TurnEnd => continue,
        };
        out.push_str(cut(&line, SCREEN_ITEM_MAX));
        out.push('\n');
    }
    out
}

pub(crate) fn question_lines(item: &Item, b: &Value) -> String {
    let Ok(q) = serde_json::from_value::<QuestionItem>(b.clone()) else {
        return format!("? {}", item.preview);
    };
    let mut s = format!("? {}", q.q.prompt);
    if item.status == ItemStatus::Pending {
        for (n, o) in q.q.options.iter().enumerate() {
            s += &format!("\n  {}. {o}", n + 1);
        }
    } else if let Some(a) = &q.answered {
        s += &format!(" -> {}", answer_text(a, &q.q.options));
    } else if let Some(r) = &q.reason {
        s += &format!(" (not answered: {r})");
    }
    s
}

fn answer_text(a: &Answer, options: &[String]) -> String {
    let label = |i: &u16| {
        options
            .get(usize::from(*i))
            .cloned()
            .unwrap_or_else(|| format!("#{i}"))
    };
    match a {
        Answer::Option(i) => label(i),
        Answer::Options(v) => v.iter().map(label).collect::<Vec<_>>().join(", "),
        Answer::Text(t) => t.clone(),
        Answer::Cancel => "cancelled".into(),
    }
}

/// What raw input answers a question with: Esc cancels, a number picks that option (`Options` for a
/// multiple-choice question), `y` is the first option and `n` the second (Allow/Deny), or "Keep
/// planning" where a plan asks (its second option is an approval too). Anything else answers
/// nothing.
pub(crate) fn answer_from_input(bytes: &[u8], q: &Question) -> Option<Answer> {
    if bytes == b"\x1b" {
        return Some(Answer::Cancel);
    }
    let s = std::str::from_utf8(bytes)
        .ok()?
        .trim_matches(|c| matches!(c, '\r' | '\n' | ' '));
    let pick = |i: usize| {
        let n = u16::try_from(i).ok().filter(|_| i < q.options.len())?;
        Some(if q.multi {
            Answer::Options(vec![n])
        } else {
            Answer::Option(n)
        })
    };
    match s {
        "y" | "Y" => pick(0),
        "n" | "N" => pick(
            q.options
                .iter()
                .position(|o| o == "Keep planning")
                .unwrap_or(1),
        ),
        _ => s
            .parse::<usize>()
            .ok()
            .filter(|n| *n >= 1)
            .and_then(|n| pick(n - 1)),
    }
}

/// An item's body as JSON (`Null` when it has none, or it is gone).
fn body_value(store: &Store, i: &Item) -> Value {
    let text = match (&i.body, i.blob_hash) {
        (Some(b), _) => Some(b.clone()),
        (None, Some(h)) => store
            .get_blob(&h)
            .ok()
            .flatten()
            .and_then(|b| String::from_utf8(b).ok()),
        (None, None) => None,
    };
    text.and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null)
}

// ---- the daemon's side of it --------------------------------------------------------------------

impl Daemon {
    /// The open questions of a headless session, oldest first (a request with several has one
    /// item each, answered one by one).
    fn pending_questions(&self, sid: Sid) -> Result<Vec<(Item, QuestionItem)>, CoreError> {
        let items = self
            .store
            .read(|c| store_items::page_items(c, sid, None, 200))
            .map_err(core_err)?;
        Ok(items
            .into_iter()
            .rev()
            .filter(|i| i.kind == ItemKind::Question && i.status == ItemStatus::Pending)
            .filter_map(|i| {
                let q = serde_json::from_value(body_value(&self.store, &i)).ok()?;
                Some((i, q))
            })
            .collect())
    }

    /// The oldest open question of a headless session.
    pub(crate) fn pending_question(&self, sid: Sid) -> Result<Option<Question>, CoreError> {
        Ok(self
            .pending_questions(sid)?
            .into_iter()
            .next()
            .map(|(_, q)| q.q))
    }

    /// The write that turns the open question `request_id` into `Answered` with `a`.
    fn answered_part(&self, sid: Sid, request_id: &str, a: &Answer) -> Option<Put> {
        let (item, mut q) = self
            .pending_questions(sid)
            .ok()?
            .into_iter()
            .find(|(_, q)| q.q.request_id == request_id)?;
        q.answered = Some(a.clone());
        Some(Put::Done(new_item(
            sid,
            item.item_id,
            ItemKind::Question,
            ItemStatus::Answered,
            Some(&body(&q)),
            item.ts,
        )))
    }

    /// The text a headless session shows as its screen. The actor is asked first: an item that is
    /// done by the time the store is read is read in full.
    pub(crate) async fn headless_screen(&self, sid: Sid) -> Result<String, CoreError> {
        let streams = match self.sessions.head(sid) {
            Some(head) => head.streams().await,
            None => HashMap::new(),
        };
        let mut items = self
            .store
            .read(|c| store_items::page_items(c, sid, None, SCREEN_ITEMS))
            .map_err(core_err)?;
        items.reverse();
        let items: Vec<(Item, Value)> = items
            .into_iter()
            .map(|i| {
                let b = body_value(&self.store, &i);
                (i, b)
            })
            .collect();
        Ok(render(&items, &streams))
    }

    /// Raw input to a headless session: it answers the question the session waits on, or it is
    /// `Busy`.
    pub(crate) async fn headless_input(&self, sid: Sid, bytes: &[u8]) -> Result<(), CoreError> {
        self.sessions.head(sid).ok_or_else(gone)?;
        let q = self.pending_question(sid)?.ok_or(CoreError::Busy)?;
        let a = answer_from_input(bytes, &q).ok_or(CoreError::Busy)?;
        self.give_answer(sid, &q.request_id, a).await
    }

    /// Hands the agent the user's answer, which counts as their word in the chat; closing the card
    /// does not.
    async fn give_answer(&self, sid: Sid, id: &str, answer: Answer) -> Result<(), CoreError> {
        let says = answer != Answer::Cancel;
        let head = self.sessions.head(sid).ok_or_else(gone)?;
        head.answer(id, answer).await?;
        if says {
            crate::org::archive::answered(self, sid, crate::daemon::now_ms());
        }
        Ok(())
    }

    pub(crate) async fn interrupt_session(&self, sid: Sid) -> Result<(), CoreError> {
        let s = self.session(sid)?;
        if s.agent == Agent::Shell {
            return Err(CoreError::Busy);
        }
        if s.mode == Mode::Tui {
            return self.send_bytes(sid, b"\x1b").await;
        }
        self.sessions
            .head(sid)
            .ok_or(CoreError::Busy)?
            .interrupt()
            .await
    }

    /// `Req::TakeBack`: the session's newest message back as text (`Some`), its turn stopped and
    /// its rows gone; `None` when the turn was only interrupted (a terminal, an agent that cannot
    /// forget a message, a message that is not the one it works on).
    pub async fn take_back(&self, sid: Sid) -> Result<Option<String>, CoreError> {
        let s = self.session(sid)?;
        if s.agent != Agent::Claude || s.mode == Mode::Tui {
            return self.interrupt_session(sid).await.map(|()| None);
        }
        self.sessions
            .head(sid)
            .ok_or(CoreError::Busy)?
            .take_back()
            .await
    }

    pub(crate) async fn background_task(
        &self,
        sid: Sid,
        tool_use_id: Option<&str>,
    ) -> Result<(), CoreError> {
        let s = self.session(sid)?;
        if s.agent == Agent::Shell {
            return Err(CoreError::Busy);
        }
        if s.mode == Mode::Tui {
            return self.send_bytes(sid, b"\x02").await; // Ctrl+B
        }
        self.sessions
            .head(sid)
            .ok_or(CoreError::Busy)?
            .background(tool_use_id)
            .await
    }

    /// The actor of a headless Claude session, for its background tasks.
    fn task_head(&self, sid: Sid) -> Result<Head, CoreError> {
        let s = self.session(sid)?;
        if s.agent != Agent::Claude || s.mode != Mode::Headless {
            return Err(CoreError::Bad(
                "background tasks are a headless Claude session's".into(),
            ));
        }
        self.sessions.head(sid).ok_or(CoreError::Busy)
    }

    /// `Req::TaskStop`: stops the background task `task_id` of the session.
    pub async fn stop_task(&self, sid: Sid, task_id: &str) -> Result<(), CoreError> {
        self.task_head(sid)?.stop_task(task_id).await
    }

    /// `Req::TaskOutput`: the end of the task's output and whether there was more before it;
    /// `NotFound` when Claude has no such shell or Monitor.
    pub async fn task_output(&self, sid: Sid, task_id: &str) -> Result<(String, bool), CoreError> {
        self.task_head(sid)?.task_output(task_id).await
    }

    pub(crate) async fn answer_question(
        &self,
        sid: Sid,
        request_id: &str,
        answer: Answer,
    ) -> Result<(), CoreError> {
        let s = self.session(sid)?;
        if s.mode != Mode::Headless {
            return Err(CoreError::Bad(
                "only a headless session has questions to answer".into(),
            ));
        }
        self.give_answer(sid, request_id, answer).await
    }

    pub(crate) async fn switch_model(&self, sid: Sid, model: &str) -> Result<(), CoreError> {
        let s = self.session(sid)?;
        if s.mode != Mode::Headless {
            return Err(CoreError::Bad(
                "the model of a PTY session is the TUI's to change".into(),
            ));
        }
        self.sessions
            .head(sid)
            .ok_or_else(gone)?
            .set_model(model)
            .await
    }

    /// Claude's next permission mode, the order Shift+Tab steps through them.
    pub(crate) async fn cycle_permission(&self, sid: Sid) -> Result<(), CoreError> {
        let s = self.session(sid)?;
        if s.agent != Agent::Claude || s.mode != Mode::Headless {
            return Err(CoreError::Bad(
                "only a Claude chat has permission modes".into(),
            ));
        }
        self.sessions
            .head(sid)
            .ok_or_else(gone)?
            .set_permission(next_permission(s.permission.as_deref()))
            .await
    }

    pub(crate) async fn switch_mode(&self, sid: Sid, to: Mode) -> Result<(), CoreError> {
        let s = self.session(sid)?;
        if s.agent == Agent::Shell {
            return Err(CoreError::Bad("a shell has no headless mode".into()));
        }
        let head = self.sessions.head(sid).ok_or_else(|| {
            CoreError::Bad(
                "this session was not started headless, there is nothing to switch".into(),
            )
        })?;
        head.takeover(to).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use femme_proto::holder::{HolderAgent, HolderInfo, HolderPane, HolderReq, HolderResp};
    use femme_proto::{codec, HOLDER_VERSION};
    use futures::{SinkExt, StreamExt};
    use serde_json::json;
    use tokio::net::{UnixListener, UnixStream};
    use tokio_util::codec::LengthDelimitedCodec;

    use crate::config::Config;

    const SID: Sid = Id(7);

    fn question() -> Question {
        Question {
            request_id: "r1".into(),
            prompt: "Which?".into(),
            options: vec!["a".into(), "b".into()],
            multi: false,
            free_text: false,
        }
    }

    fn turn(stop: StopReason) -> Vec<AgentEvent> {
        vec![
            AgentEvent::TurnStarted,
            AgentEvent::ItemCompleted {
                id: "m1".into(),
                kind: ItemKind::AssistantMessage,
                status: ItemStatus::Completed,
                body: json!({"text": "hi"}),
                parent: None,
            },
            AgentEvent::TurnEnded {
                stop,
                usage: None,
                duration_ms: Some(5),
            },
            AgentEvent::Status(AgentStatus::Idle),
        ]
    }

    /// A turn the agent started itself gets an item for its start; a prompt's turn has its
    /// message for that.
    #[test]
    fn an_unprompted_turn_stores_its_start() {
        let starts = |events: Vec<AgentEvent>| {
            let f = fold(&mut FoldState::default(), SID, "d1", events, 7);
            let kinds = f.puts.iter().filter_map(|p| match p {
                Put::Done(i) if i.kind == ItemKind::TurnStart => Some((i.item_id.clone(), i.ts)),
                _ => None,
            });
            kinds.collect::<Vec<_>>()
        };
        let mut own = turn(StopReason::EndTurn);
        own.insert(1, AgentEvent::TurnUnprompted);
        assert_eq!(starts(own), [("d1-start".to_owned(), 7)]);
        assert_eq!(starts(turn(StopReason::EndTurn)), []);
    }

    fn item(kind: ItemKind, status: ItemStatus, preview: &str) -> Item {
        Item {
            sid: SID,
            item_id: "i".into(),
            seq: 1,
            rev: 1,
            kind,
            status,
            preview: preview.into(),
            body: None,
            blob_hash: None,
            parent: None,
            ts: 0,
        }
    }

    fn session_row(sid: Sid, mode: Mode, status: SessionStatus) -> Session {
        Session {
            id: sid,
            handle: String::new(),
            rev: 0,
            name: None,
            owner: "board".into(),
            agent: Agent::Claude,
            mode,
            cwd: "/".into(),
            label: None,
            agent_sid: None,
            model: None,
            status,
            attention: Attention::None,
            created: 0,
            closed: None,
            permission: None,
            context: None,
            effort: None,
            goal: None,
            bg_tasks: Vec::new(),
            parent: None,
        }
    }

    /// A store with one session, and a way to apply writes to it: what each one published.
    fn store_with_session() -> (Store, Sid) {
        let store = Store::open_memory().unwrap();
        let row = session_row(Id(0), Mode::Headless, SessionStatus::Starting);
        let sid = store.write(|tx| Ok(tx.insert_session(&row)?.id)).unwrap();
        (store, sid)
    }

    fn apply_puts(store: &Store, sid: Sid, puts: Vec<Put>) -> Vec<Item> {
        let mut published = Vec::new();
        store
            .write(|tx| {
                for p in &puts {
                    put(tx, sid, p, &mut published)?;
                }
                Ok(())
            })
            .unwrap();
        published
    }

    /// The echo of a saved message reads it, once: a replay of the same line changes nothing.
    #[test]
    fn a_saved_message_is_read_by_its_echo_and_a_replay_leaves_it_read() {
        let (store, sid) = store_with_session();
        let mut saved = item(ItemKind::UserMessage, ItemStatus::Pending, "fix it");
        saved.sid = sid;
        saved.item_id = "01JC0SAVED".into();
        saved.body =
            Some(r#"{"text":"fix it","echo":"c8eed47b-e7a7-4739-8260-f78e891051e8"}"#.into());
        saved.ts = 1_000;
        saved.seq = 0;
        apply_puts(&store, sid, vec![Put::Done(saved)]);
        let mut echo = item(ItemKind::UserMessage, ItemStatus::Completed, "fix it");
        echo.sid = sid;
        echo.item_id = "c8eed47b-e7a7-4739-8260-f78e891051e8".into();
        echo.body = Some(r#"{"text":"fix it"}"#.into());
        echo.ts = 4_000;
        echo.seq = 0;
        let first = apply_puts(&store, sid, vec![Put::Done(echo.clone())]);
        assert_eq!(
            first.iter().map(|i| (i.kind, i.status)).collect::<Vec<_>>(),
            [
                (ItemKind::UserMessage, ItemStatus::Completed),
                (ItemKind::Event, ItemStatus::Completed)
            ]
        );
        assert!(apply_puts(&store, sid, vec![Put::Done(echo)]).is_empty());
        let all = store
            .read(|c| store_items::page_items(c, sid, None, 10))
            .unwrap();
        assert_eq!(all.len(), 2, "the message and where it was read: {all:?}");
    }

    /// Codex opens the echo (`item/started`) before it completes it: one row, read.
    #[test]
    fn an_echo_that_opens_before_it_completes_still_reads_the_saved_message() {
        let (store, sid) = store_with_session();
        let mut saved = item(ItemKind::UserMessage, ItemStatus::Pending, "fix it");
        saved.sid = sid;
        saved.item_id = "01JC0SAVED".into();
        saved.body = Some(r#"{"text":"fix it"}"#.into());
        apply_puts(&store, sid, vec![Put::Done(saved)]);
        let mut open = item(ItemKind::UserMessage, ItemStatus::InProgress, "fix it");
        open.sid = sid;
        open.item_id = "01a2830a-981d-78a0-964e-55532eb4b9f9".into();
        open.body = None;
        let mut echo = open.clone();
        echo.status = ItemStatus::Completed;
        echo.body = Some(r#"{"text":"fix it"}"#.into());
        assert!(apply_puts(&store, sid, vec![Put::Start(open)]).is_empty());
        apply_puts(&store, sid, vec![Put::Done(echo)]);
        let mut all = store
            .read(|c| store_items::page_items(c, sid, None, 10))
            .unwrap();
        all.reverse();
        assert_eq!(
            all.iter().map(|i| (i.kind, i.status)).collect::<Vec<_>>(),
            [
                (ItemKind::UserMessage, ItemStatus::Completed),
                (ItemKind::Event, ItemStatus::Completed)
            ]
        );
    }

    #[test]
    fn a_clear_empties_the_transcript_and_the_context_bar() {
        let (store, sid) = store_with_session();
        let mut a = item(ItemKind::AssistantMessage, ItemStatus::Completed, "hello");
        a.sid = sid;
        a.item_id = "a1".into();
        apply_puts(&store, sid, vec![Put::Done(a)]);
        let mut st = FoldState::default();
        let f = fold(&mut st, sid, "d0", vec![AgentEvent::Cleared], 1);
        assert_eq!(f.ctx_used, Some(0));
        assert!(matches!(f.puts[..], [Put::Clear]));
        apply_puts(&store, sid, f.puts);
        // the CLI's echo of the command comes after the reset: no row for it, one for the next
        // message
        let said = |id: &str, text: &str| AgentEvent::ItemCompleted {
            id: id.into(),
            kind: ItemKind::UserMessage,
            status: ItemStatus::Completed,
            body: json!({ "text": text }),
            parent: None,
        };
        let f = fold(&mut st, sid, "d1", vec![said("c1", "/clear")], 2);
        assert!(f.puts.is_empty());
        let f = fold(&mut st, sid, "d2", vec![said("u1", "hello again")], 3);
        apply_puts(&store, sid, f.puts);
        let all = store
            .read(|c| store_items::page_items(c, sid, None, 10))
            .unwrap();
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0].item_id, "u1");
    }

    #[test]
    fn a_finished_turn_ends_done_and_an_interrupted_one_ends_quiet() {
        let mut st = FoldState::default();
        let f = fold(&mut st, SID, "d0", turn(StopReason::EndTurn), 1);
        assert_eq!(f.state, Some((SessionStatus::Idle, Attention::Done)));
        assert!(f.turn_started && f.turn_ended);
        assert_eq!(f.puts.len(), 2, "the message and the end of the turn");
        let f = fold(&mut st, SID, "d9", turn(StopReason::Interrupted), 1);
        assert_eq!(f.state, Some((SessionStatus::Idle, Attention::None)));
    }

    #[test]
    fn a_question_blocks_the_session_and_says_what_it_asks() {
        let mut st = FoldState::default();
        let ev = AgentEvent::QuestionAsked {
            item_id: "q1".into(),
            q: question(),
        };
        let f = fold(&mut st, SID, "d0", vec![ev], 1);
        assert_eq!(f.state, Some((SessionStatus::Blocked, Attention::Blocked)));
        assert_eq!(f.asked.as_deref(), Some("Which?"));
        match &f.puts[..] {
            [Put::Start(i)] => assert_eq!(
                (i.kind, i.status),
                (ItemKind::Question, ItemStatus::Pending)
            ),
            _ => panic!("one pending question item"),
        }
    }

    #[test]
    fn a_prompt_the_exit_dropped_is_kept_for_the_next_process_and_a_refused_one_is_not() {
        let drop = |text: &str, reason| AgentEvent::PromptDropped {
            text: text.into(),
            how: PromptHow::Queue,
            reason,
            id: None,
        };
        let evs = vec![
            drop("a", DropReason::Exited),
            drop("b", DropReason::Refused("no".into())),
        ];
        let f = fold(&mut FoldState::default(), SID, "x1", evs, 5);
        let kept: Vec<_> = f.dropped.iter().map(|h| h.text.as_str()).collect();
        assert_eq!(kept, ["a"]);
        let ids: Vec<_> = f
            .puts
            .iter()
            .map(|p| match p {
                Put::Done(i) => i.item_id.as_str(),
                _ => panic!("events are final"),
            })
            .collect();
        assert_eq!(
            ids,
            ["x1-1", "x1-2"],
            "each leaves an event, ids of their own"
        );
    }

    #[test]
    fn streamed_text_is_numbered_by_the_bytes_before_it() {
        let mut st = FoldState::default();
        let delta = |text: &str| AgentEvent::ItemDelta {
            id: "m1".into(),
            text: text.into(),
        };
        let f = fold(&mut st, SID, "d0", vec![delta("ab"), delta("cd")], 1);
        let got: Vec<_> = f
            .deltas
            .iter()
            .map(|(_, at, t)| (*at, t.as_str()))
            .collect();
        assert_eq!(got, [(0, "ab"), (2, "cd")]);
        assert_eq!(
            st.streams["m1"], "abcd",
            "kept for a client that missed them"
        );
        fold(&mut st, SID, "d1", turn(StopReason::EndTurn), 1);
        assert!(
            st.streams.is_empty(),
            "the completed item holds the text now"
        );
    }

    #[test]
    fn only_the_session_window_is_the_usage_and_its_reset_is_in_milliseconds() {
        let limit = |kind: &str| AgentEvent::RateLimit {
            kind: kind.into(),
            percent: 31.0,
            resets_at: Some(1000),
        };
        let f = fold(
            &mut FoldState::default(),
            SID,
            "d0",
            vec![limit("session")],
            1,
        );
        assert_eq!(
            f.usage,
            Some(UsageSnapshot {
                percent: 31.0,
                resets_at: Some(1_000_000)
            })
        );
        let f = fold(
            &mut FoldState::default(),
            SID,
            "d0",
            vec![limit("weekly")],
            1,
        );
        assert_eq!(f.usage, None);
    }

    fn say(used: u64, window: Option<u64>) -> AgentEvent {
        AgentEvent::Context {
            used,
            window,
            compact_at: None,
        }
    }

    fn compacted() -> AgentEvent {
        AgentEvent::Compacted {
            id: "c1".into(),
            pre_tokens: Some(45_000),
            post_tokens: None,
        }
    }

    /// What the chat shows of a compaction after the events: its rows, those taken back left out.
    fn compaction_rows(st: &mut FoldState, events: Vec<AgentEvent>) -> Vec<String> {
        let mut rows: Vec<(String, String)> = Vec::new();
        for p in fold(st, SID, "d0", events, 1).puts {
            match p {
                Put::Done(i) if i.kind == ItemKind::Event => {
                    rows.push((i.item_id, i.preview));
                }
                Put::Remove(id) => rows.push((id, "taken back".into())),
                _ => {}
            }
        }
        rows.into_iter()
            .map(|(id, t)| format!("{id}: {t}"))
            .collect()
    }

    fn compacting(id: &str) -> AgentEvent {
        AgentEvent::Compacting { id: id.into() }
    }

    #[test]
    fn a_compaction_is_two_rows_with_the_sizes_the_agent_knows() {
        let done = |pre_tokens, post_tokens| AgentEvent::Compacted {
            id: "b".into(),
            pre_tokens,
            post_tokens,
        };
        let mut st = FoldState::default();
        assert_eq!(
            compaction_rows(
                &mut st,
                vec![
                    compacting("a"),
                    compacting("a2"),
                    done(Some(519_516), Some(36_031)),
                ]
            ),
            [
                "a: Compacting the conversation…",
                "b: Conversation compacted, 520k to 36k"
            ]
        );
        assert_eq!(st.compacting, None);
        for (pre, post) in [(None, None), (Some(9), None), (None, Some(9))] {
            assert_eq!(
                compaction_rows(&mut st, vec![done(pre, post)]),
                ["b: Conversation compacted"]
            );
        }
        assert_eq!(
            context_after(vec![vec![
                say(519_516, Some(1_048_576)),
                done(Some(519_516), Some(36_031))
            ]]),
            ctx(36_031, 1_048_576, 1),
            "the bar falls to what is left"
        );
        assert_eq!(
            [999, 1_000, 36_031, 999_499, 999_500, 1_250_000].map(tokens_short),
            ["999", "1k", "36k", "999k", "1.0M", "1.2M"]
        );
    }

    #[test]
    fn an_exit_nobody_asked_for_is_known_by_its_line() {
        let line = exit_line("Claude", "killed by signal 9");
        assert_eq!(exited(&line), Some("killed by signal 9"));
        let whole = format!("{line}; starting it again in 2 s.\nno space left");
        assert_eq!(exited(&whole), Some("killed by signal 9"));
        assert_eq!(exited("Claude read your message"), None);
    }

    #[test]
    fn a_compaction_with_no_end_takes_its_row_back() {
        let ends = [
            turn(StopReason::EndTurn),
            turn(StopReason::Interrupted),
            vec![AgentEvent::Exited { code: Some(1) }],
            vec![AgentEvent::CompactFailed {
                id: "b".into(),
                why: None,
            }],
        ];
        for end in ends {
            // said to one daemon, ended before the next
            let mut st = FoldState::default();
            compaction_rows(&mut st, vec![compacting("a")]);
            let mut st = FoldState {
                compacting: st.compacting,
                ..FoldState::default()
            };
            let rows = compaction_rows(&mut st, end.clone());
            assert_eq!(
                rows.first().map(String::as_str),
                Some("a: taken back"),
                "{end:?}"
            );
            assert_eq!(st.compacting, None);
        }
        let mut st = FoldState::default();
        let failed = AgentEvent::CompactFailed {
            id: "b".into(),
            why: Some("too small".into()),
        };
        assert_eq!(
            compaction_rows(&mut st, vec![compacting("a"), failed]),
            [
                "a: Compacting the conversation…",
                "a: taken back",
                "b: Compaction failed: too small"
            ]
        );
    }

    #[test]
    fn a_compaction_the_daemon_does_over_keeps_its_row_past_the_turn() {
        let mut st = FoldState::default();
        let mut refused = vec![compacting("a"), AgentEvent::CompactBlocked];
        refused.extend(turn(StopReason::Interrupted));
        assert_eq!(
            compaction_rows(&mut st, refused),
            ["a: Compacting the conversation…"]
        );
        assert_eq!(
            compaction_rows(&mut st, vec![compacting("a2"), compacted()]),
            ["c1: Conversation compacted"]
        );
        assert_eq!(st.compacting, None);
    }

    fn ctx(used: u64, window: u64, compactions: u32) -> Option<Context> {
        Some(Context {
            used,
            window,
            compactions,
            compact_at: None,
        })
    }

    /// What the row's context is after the batches, each folded as one spool line.
    fn context_after(batches: Vec<Vec<AgentEvent>>) -> Option<Context> {
        let mut st = FoldState::default();
        let mut row = None;
        for (i, events) in batches.into_iter().enumerate() {
            let f = fold(&mut st, SID, &format!("d{i}"), events, 1);
            row = with_context(row, f.ctx_used, f.ctx_window, f.ctx_compact_at, f.compacted);
        }
        row
    }

    #[test]
    fn a_context_event_sets_what_was_read_and_a_window_stays_until_one_is_said_again() {
        assert_eq!(
            context_after(vec![vec![say(44_302, None)]]),
            ctx(44_302, 0, 0),
            "the window is 0 until the agent says"
        );
        assert_eq!(
            context_after(vec![
                vec![say(44_302, None)],
                vec![say(44_302, Some(1_000_000))]
            ]),
            ctx(44_302, 1_000_000, 0)
        );
        assert_eq!(
            context_after(vec![
                vec![say(44_302, Some(1_000_000))],
                vec![say(45_000, None)]
            ]),
            ctx(45_000, 1_000_000, 0),
            "a call that does not repeat the window leaves the one the row has"
        );
    }

    #[test]
    fn a_compaction_counts_empties_what_was_read_and_keeps_the_window() {
        assert_eq!(
            context_after(vec![
                vec![say(45_000, Some(1_000_000))],
                vec![compacted()],
                vec![compacted()]
            ]),
            ctx(0, 1_000_000, 2)
        );
        assert_eq!(
            context_after(vec![vec![
                say(45_000, Some(1_000_000)),
                compacted(),
                say(9_000, None)
            ]]),
            ctx(9_000, 1_000_000, 1),
            "a call after the compaction in the same batch says the new size"
        );
        assert_eq!(
            context_after(vec![vec![compacted()]]),
            ctx(0, 0, 1),
            "nothing read is known yet, the level is already one up"
        );
    }

    #[test]
    fn an_agent_that_never_says_leaves_the_row_without_a_context() {
        assert_eq!(context_after(vec![turn(StopReason::EndTurn)]), None);
        let kept = Context {
            used: 1,
            window: 2,
            compactions: 3,
            compact_at: Some(4),
        };
        assert_eq!(with_context(Some(kept), None, None, None, 0), Some(kept));
        // where the agent compacts stays until it is said again
        assert_eq!(
            with_context(Some(kept), Some(5), None, None, 0)
                .unwrap()
                .compact_at,
            Some(4)
        );
        let said = AgentEvent::Context {
            used: 5,
            window: None,
            compact_at: Some(9),
        };
        let row = context_after(vec![vec![said], vec![say(6, None)]]).unwrap();
        assert_eq!((row.used, row.compact_at), (6, Some(9)));
    }

    #[test]
    fn within_one_line_the_last_word_wins_and_the_last_window_said_stays() {
        let evs = vec![say(10, Some(100)), say(20, None), compacted(), compacted()];
        let f = fold(&mut FoldState::default(), SID, "d0", evs, 1);
        assert_eq!(
            (f.ctx_used, f.ctx_window, f.compacted),
            (Some(0), Some(100), 2),
            "the compactions came last: the bar is empty"
        );
        let evs = vec![say(10, Some(100)), compacted(), say(20, None)];
        let f = fold(&mut FoldState::default(), SID, "d0", evs, 1);
        assert_eq!(
            (f.ctx_used, f.ctx_window, f.compacted),
            (Some(20), Some(100), 1)
        );
    }

    #[test]
    fn a_replayed_context_changes_nothing_that_is_stored() {
        let (store, sid) = store_with_session();
        let write = |used, window, compacted| {
            store
                .write(|tx| {
                    tx.update_session(sid, |s| {
                        s.context = with_context(s.context, used, window, None, compacted)
                    })
                })
                .unwrap()
        };
        let first = write(Some(44_302), Some(1_000_000), 0);
        assert_eq!(first.context, ctx(44_302, 1_000_000, 0));
        // the same lines again, as a restart replays them
        let again = write(Some(44_302), Some(1_000_000), 0);
        assert_eq!(again.rev, first.rev, "nothing changed, nothing was written");
        // a compaction is not part of a replay (the actor adds 0 for it): it only counts live
        let live = write(None, None, 1);
        assert_eq!(live.context, ctx(44_302, 1_000_000, 1));
        assert!(live.rev > first.rev);
    }

    /// Claude took a refused reply back (`ItemRetracted`): its item is deleted and the session's
    /// change feed says so with a tombstone; an id the store does not hold is a no-op.
    #[test]
    fn a_retracted_item_is_deleted_with_a_tombstone() {
        let (store, sid) = store_with_session();
        let partial = new_item(
            sid,
            "m1:0".into(),
            ItemKind::AssistantMessage,
            ItemStatus::Completed,
            Some(&json!({"text": "Step one is"})),
            1,
        );
        apply_puts(&store, sid, vec![Put::Done(partial)]);
        let mut st = FoldState::default();
        st.streams.insert("m1:0".into(), "Step one is".into());
        let retract = |id: &str| AgentEvent::ItemRetracted { id: id.into() };
        let f = fold(
            &mut st,
            sid,
            "o9",
            vec![retract("m1:0"), retract("gone")],
            2,
        );
        assert!(st.streams.is_empty());
        assert!(
            matches!(&f.puts[..], [Put::Remove(a), Put::Remove(b)] if a == "m1:0" && b == "gone")
        );
        let before = store.rev().unwrap();
        assert!(apply_puts(&store, sid, f.puts).is_empty());
        assert!(store
            .read(|c| store_items::get_item(c, sid, "m1:0"))
            .unwrap()
            .is_none());
        let rows = store
            .changes_since(
                femme_proto::rpc::Scope::Session(sid),
                Some(before),
                usize::MAX,
            )
            .unwrap()
            .rows;
        assert!(
            matches!(&rows[..], [femme_proto::state::Row::Tombstone { id, .. }] if *id == format!("{sid}/m1:0")),
            "{rows:?}"
        );
    }

    /// The agent gave a prompt back (`TakenBack` and the driver's retractions): the saved message,
    /// the mark that says it was read, the interrupt marker and the turn's end all leave the
    /// transcript, and the text goes to whoever asked.
    #[test]
    fn a_prompt_taken_back_leaves_no_row_of_its_turn() {
        const ECHO: &str = "c8eed47b-e7a7-4739-8260-f78e891051e8";
        let (store, sid) = store_with_session();
        let mut saved = item(ItemKind::UserMessage, ItemStatus::Pending, "1 to 300");
        saved.sid = sid;
        saved.item_id = "01JC0SAVED".into();
        saved.body = Some(json!({"text": "1 to 300", "echo": ECHO}).to_string());
        apply_puts(&store, sid, vec![Put::Done(saved)]);
        let newest = store.write(|tx| sent::newest(tx, sid)).unwrap();
        assert_eq!(newest, Some(("1 to 300".into(), Some(ECHO.into()))));

        // the turn as the driver reports it: the echo, the marker, the end
        let mut st = FoldState::default();
        let done = |id: &str, kind, text: &str| AgentEvent::ItemCompleted {
            id: id.into(),
            kind,
            status: ItemStatus::Completed,
            body: json!({ "text": text }),
            parent: None,
        };
        let turn = vec![
            AgentEvent::TurnStarted,
            done(ECHO, ItemKind::UserMessage, "1 to 300"),
            done("marker", ItemKind::Event, "[Request interrupted by user]"),
            AgentEvent::TurnEnded {
                stop: StopReason::Interrupted,
                usage: None,
                duration_ms: None,
            },
        ];
        apply_puts(&store, sid, fold(&mut st, sid, "d5", turn, 2).puts);
        let all = |store: &Store| {
            let got = store.read(|c| store_items::page_items(c, sid, None, 10));
            got.unwrap()
        };
        assert_eq!(all(&store).len(), 4, "message, read mark, marker, turn end");

        let back = vec![
            AgentEvent::TakenBack {
                prompt_id: ECHO.into(),
                text: "1 to 300".into(),
            },
            AgentEvent::ItemRetracted { id: ECHO.into() },
            AgentEvent::ItemRetracted {
                id: "marker".into(),
            },
        ];
        let f = fold(&mut st, sid, "d9", back, 3);
        assert_eq!(f.taken_back.as_deref(), Some("1 to 300"));
        assert!(apply_puts(&store, sid, f.puts).is_empty());
        assert_eq!(all(&store), [], "nothing of the turn is left");

        // a message the driver still held was never echoed: it goes by its echo id
        let mut held = item(ItemKind::UserMessage, ItemStatus::Pending, "held");
        held.sid = sid;
        held.item_id = "01JC0HELD".into();
        held.body = Some(json!({"text": "held", "echo": "e2"}).to_string());
        apply_puts(&store, sid, vec![Put::Done(held)]);
        let back = AgentEvent::TakenBack {
            prompt_id: "e2".into(),
            text: "held".into(),
        };
        apply_puts(&store, sid, fold(&mut st, sid, "x1", vec![back], 4).puts);
        assert_eq!(all(&store), []);
    }

    #[test]
    fn a_replayed_write_changes_nothing_that_is_stored() {
        let (store, sid) = store_with_session();
        let open = || {
            vec![Put::Start(new_item(
                sid,
                "m1".into(),
                ItemKind::AssistantMessage,
                ItemStatus::InProgress,
                None,
                1,
            ))]
        };
        let close = || {
            vec![Put::Done(new_item(
                sid,
                "m1".into(),
                ItemKind::AssistantMessage,
                ItemStatus::Completed,
                Some(&json!({"text": "hi"})),
                2,
            ))]
        };
        assert_eq!(apply_puts(&store, sid, open()).len(), 1);
        let done = apply_puts(&store, sid, close());
        assert_eq!(done.len(), 1);
        // the same lines again, as a restart replays them
        assert!(apply_puts(&store, sid, open()).is_empty());
        assert!(apply_puts(&store, sid, close()).is_empty());
        let late = vec![Put::Update("m1".into(), json!({"text": "h"}))];
        assert!(
            apply_puts(&store, sid, late).is_empty(),
            "never over a final item"
        );
        let stored = store
            .read(|c| store_items::get_item(c, sid, "m1"))
            .unwrap()
            .unwrap();
        assert_eq!(
            (stored.rev, stored.ts),
            (done[0].rev, 1),
            "the item's rev and its first timestamp are the original's"
        );
    }

    // What this proves is the 4 KiB inline limit (the next test is about the 1 MiB cap).
    #[test]
    fn a_big_body_goes_to_a_blob_with_a_short_preview_and_is_not_written_twice() {
        let (store, sid) = store_with_session();
        let big = json!({"text": "x".repeat(store_items::INLINE_MAX + 1000)});
        let close = || {
            vec![Put::Done(new_item(
                sid,
                "m1".into(),
                ItemKind::AssistantMessage,
                ItemStatus::Completed,
                Some(&big),
                2,
            ))]
        };
        let stored = apply_puts(&store, sid, close());
        assert_eq!(stored.len(), 1);
        assert!(stored[0].blob_hash.is_some() && stored[0].body.is_none());
        assert!(
            stored[0].preview.len() <= 512,
            "{}",
            stored[0].preview.len()
        );
        assert!(apply_puts(&store, sid, close()).is_empty());
    }

    #[test]
    fn raw_input_answers_a_question_by_number_y_n_or_escape() {
        let q = question();
        assert_eq!(answer_from_input(b"1\n", &q), Some(Answer::Option(0)));
        assert_eq!(answer_from_input(b"2\r", &q), Some(Answer::Option(1)));
        assert_eq!(answer_from_input(b"y", &q), Some(Answer::Option(0)));
        assert_eq!(answer_from_input(b"N\r", &q), Some(Answer::Option(1)));
        assert_eq!(answer_from_input(b"\x1b", &q), Some(Answer::Cancel));
        assert_eq!(
            answer_from_input(b"3\n", &q),
            None,
            "there is no third option"
        );
        assert_eq!(answer_from_input(b"0", &q), None);
        assert_eq!(answer_from_input(b"hello", &q), None);
        // a plan's second option is an approval: `n` is its "Keep planning"
        let plan = Question {
            options: [
                "Approve · bypass",
                "Approve · accept edits",
                "Approve · manual",
                "Keep planning",
            ]
            .map(str::to_owned)
            .to_vec(),
            ..question()
        };
        assert_eq!(answer_from_input(b"y", &plan), Some(Answer::Option(0)));
        assert_eq!(answer_from_input(b"n", &plan), Some(Answer::Option(3)));
        let multi = Question { multi: true, ..q };
        assert_eq!(
            answer_from_input(b"2", &multi),
            Some(Answer::Options(vec![1]))
        );
    }

    #[test]
    fn the_screen_numbers_the_options_of_a_pending_question() {
        let asked = |status, answered| {
            let b = serde_json::to_value(QuestionItem {
                q: question(),
                answered,
                reason: None,
            })
            .unwrap();
            vec![
                (
                    item(ItemKind::UserMessage, ItemStatus::Completed, "hi"),
                    json!({"text": "hi"}),
                ),
                (
                    item(
                        ItemKind::AssistantMessage,
                        ItemStatus::Completed,
                        "echo: hi",
                    ),
                    json!({"text": "echo: hi"}),
                ),
                (item(ItemKind::Question, status, "Which?"), b),
                (
                    item(ItemKind::TurnEnd, ItemStatus::Completed, ""),
                    json!({}),
                ),
            ]
        };
        assert_eq!(
            render(&asked(ItemStatus::Pending, None), &HashMap::new()),
            "> hi\necho: hi\n? Which?\n  1. a\n  2. b\n"
        );
        assert_eq!(
            render(
                &asked(ItemStatus::Answered, Some(Answer::Option(1))),
                &HashMap::new()
            ),
            "> hi\necho: hi\n? Which? -> b\n"
        );
    }

    #[test]
    fn a_tool_call_previews_as_its_name_and_first_line_of_what_it_runs() {
        let b = json!({"name": "Bash", "input": {"command": "ls -la\nmore"}, "call_id": "c"});
        assert_eq!(preview_of(ItemKind::ToolCall, &b), "Bash ls -la");
        let r = json!({"call_id": "c", "output": "one\ntwo", "is_error": false});
        assert_eq!(preview_of(ItemKind::ToolResult, &r), "one");
    }

    #[test]
    fn a_model_of_another_engine_moves_the_chat_and_one_of_its_own_switches() {
        let ask = |agent, text: &str| model_ask(agent, text);
        let moved = |agent, text: &str| match ask(agent, text) {
            Some(ModelAsk::Move(spec)) => Some((spec.agent, spec.model, spec.effort)),
            _ => None,
        };
        let same = |m: &str| Some(ModelAsk::Same(m.to_owned()));
        // a Claude chat: Claude's models and the gateway's stay in Claude Code
        assert_eq!(ask(Agent::Claude, "/model opus"), same("claude-opus-5-6"));
        assert_eq!(ask(Agent::Claude, "/model deepseek"), same(DEEPSEEK));
        assert_eq!(ask(Agent::Claude, "/model opusplan"), None);
        assert_eq!(ask(Agent::Claude, "/model nope"), None);
        assert_eq!(ask(Agent::Claude, "hello"), None);
        assert_eq!(
            moved(Agent::Claude, "/model codex"),
            Some((Agent::Codex, None, None))
        );
        assert_eq!(
            moved(Agent::Claude, " /model antigravity "),
            Some((Agent::Antigravity, Some("gemini-4-neon-high".into()), None))
        );
        assert_eq!(
            moved(Agent::Claude, "/model subq"),
            Some((Agent::Opencode, Some("subq/subq-savant-1.4".into()), None))
        );
        assert_eq!(
            moved(Agent::Claude, "/model inkling"),
            Some((Agent::Pi, Some("inkling/inkling-2-mini-sq-10".into()), None))
        );
        // any other chat: a Claude model is a move (with its effort), its own engine's a switch
        assert_eq!(
            moved(Agent::Pi, "/model opus high"),
            Some((
                Agent::Claude,
                Some("claude-opus-5-6".into()),
                Some("high".into())
            ))
        );
        assert_eq!(
            ask(Agent::Pi, "/model deepseek"),
            same("opengateway/deepseek/deepseek-v4.1-flash-ultrafast")
        );
        assert_eq!(
            ask(Agent::Pi, "/model inkling"),
            same("inkling/inkling-2-mini-sq-10")
        );
        assert_eq!(
            ask(Agent::Opencode, "/model anthropic/claude-x"),
            same("anthropic/claude-x")
        );
        assert_eq!(
            moved(Agent::Codex, "/model deepseek").map(|m| m.0),
            Some(Agent::Pi)
        );
        assert_eq!(ask(Agent::Codex, "/model codex"), Some(ModelAsk::Stay));
    }

    #[test]
    fn the_history_a_message_carried_comes_off_its_echo() {
        let turns = handoff::turns(&[]);
        let carry = handoff::preamble(Agent::Claude, false, &turns);
        let echo = new_item(
            Id(1),
            "o9".into(),
            ItemKind::UserMessage,
            ItemStatus::Completed,
            Some(&serde_json::json!({ "text": format!("{carry}what is the word?") })),
            0,
        );
        let said = new_item(
            Id(1),
            "o10".into(),
            ItemKind::AssistantMessage,
            ItemStatus::Completed,
            Some(&serde_json::json!({ "text": format!("{carry}quoted") })),
            0,
        );
        let mut puts = vec![Put::Done(echo), Put::Done(said.clone())];
        uncarry(&mut puts);
        let [Put::Done(echo), Put::Done(kept)] = &puts[..] else {
            panic!()
        };
        assert_eq!(echo.preview, "what is the word?");
        assert_eq!(
            echo.body.as_deref(),
            Some(r#"{"text":"what is the word?"}"#)
        );
        assert_eq!(kept.body, said.body);
    }

    #[test]
    fn model_switches_and_permission_steps() {
        assert_eq!(model_switch("/model deepseek").as_deref(), Some(DEEPSEEK));
        assert_eq!(
            model_switch("/model opus").as_deref(),
            Some("claude-opus-5-6")
        );
        assert_eq!(
            model_switch("/model claude-haiku-5-5").as_deref(),
            Some("claude-haiku-5-5")
        );
        // a full id is that version, whatever the family's newest is
        assert_eq!(
            model_switch("/model claude-opus-5-5").as_deref(),
            Some("claude-opus-5-5")
        );
        assert_eq!(model_switch("/model whatever"), None);
        assert_eq!(
            goal_switch("/goal the file says done").map(|g| (g.state, g.condition)),
            Some((GoalState::Active, "the file says done".into()))
        );
        assert_eq!(
            goal_switch("/goal clear").map(|g| g.state),
            Some(GoalState::Cleared)
        );
        assert_eq!(goal_switch("/goal"), None);
        assert_eq!(goal_switch("/goals x"), None);
        // the CLI refuses a condition over its limit: it is no goal, whatever the row says
        let at = |n| goal_switch(&format!("/goal {}", "x".repeat(n))).map(|g| g.state);
        assert_eq!(at(GOAL_MAX_CHARS), Some(GoalState::Active));
        assert_eq!(at(GOAL_MAX_CHARS + 1), None);
        // the stream's `not met` of the turn that queued the clear does not undo it; a new goal does
        let g = |state| Goal {
            condition: "c".into(),
            state,
            reason: None,
        };
        let cleared = g(GoalState::Cleared);
        assert!(outlived_by_clear(Some(&cleared), &g(GoalState::NotMet)));
        assert!(!outlived_by_clear(Some(&cleared), &g(GoalState::Active)));
        assert!(!outlived_by_clear(Some(&cleared), &g(GoalState::Met)));
        assert!(!outlived_by_clear(
            Some(&g(GoalState::Active)),
            &g(GoalState::NotMet)
        ));
        assert!(!outlived_by_clear(None, &g(GoalState::NotMet)));
        let line = br#"{"type":"attachment","attachment":{"type":"goal_status","met":true,"condition":"c","reason":"r"}}"#;
        assert_eq!(
            goal_line(line).map(|g| (g.state, g.reason)),
            Some((GoalState::Met, Some("r".into())))
        );
        assert_eq!(goal_line(br#"{"type":"user"}"#), None);
        // `/goal`'s own answers, as the CLI writes them
        let cleared = br#"{"type":"system","subtype":"local_command","content":"<local-command-stdout>Goal cleared: love the loras</local-command-stdout>"}"#;
        assert_eq!(
            goal_line(cleared).map(|g| (g.state, g.condition)),
            Some((GoalState::Cleared, "love the loras".to_owned()))
        );
        let set = br#"{"type":"system","subtype":"local_command","content":"<local-command-stdout>Goal set: tests pass</local-command-stdout>"}"#;
        assert_eq!(goal_line(set).map(|g| g.state), Some(GoalState::Active));
        let other = br#"{"type":"system","subtype":"local_command","content":"<local-command-stdout>Set model to `x`</local-command-stdout>"}"#;
        assert_eq!(goal_line(other), None);
        let tick = |kind: &str, status: &str| {
            json!({"type":kind,"uuid":"u1","origin":{"kind":"task-notification"},"message":{"content":
                format!("<task-notification>\n<summary>Monitor event: \"ticks\"</summary>\n{status}<event>tick 2</event>\n</task-notification>")}})
            .to_string()
        };
        assert_eq!(
            monitor_line(tick("user", "").as_bytes()),
            Some(("u1".into(), "◷ ticks · tick 2".into()))
        );
        assert_eq!(
            monitor_line(tick("user", "<status>completed</status>").as_bytes()),
            None
        );
        assert_eq!(monitor_line(tick("attachment", "").as_bytes()), None);
        assert_eq!(
            monitor_line(br#"{"type":"user","message":{"content":"hi"}}"#),
            None
        );
        assert!(calls_monitor(&AgentEvent::ItemStarted {
            id: "t1".into(),
            kind: ItemKind::ToolCall,
            preview: "Monitor".into(),
            parent: None,
        }));
        assert_eq!(effort_switch(" /effort High ").as_deref(), Some("high"));
        assert_eq!(codex_effort("/effort ultra").as_deref(), Some("ultra"));
        assert_eq!(
            codex_effort("/model astra 6.3 highest").as_deref(),
            Some("ultra")
        );
        assert_eq!(codex_effort("/model opus max"), None, "not Codex's");
        assert_eq!(
            model_ask(Agent::Codex, "/model gpt-6-astra"),
            Some(ModelAsk::Same("gpt-6-astra".into()))
        );
        assert_eq!(effort_switch("/effort"), None);
        assert_eq!(effort_switch("/effort a b"), None);
        assert_eq!(known_effort(Some("xhigh".into())).as_deref(), Some("xhigh"));
        assert_eq!(known_effort(Some("auto".into())), None);
        assert_eq!(model_id(SID, Some("Fable 5.1".into())), None);
        let id = Some("claude-fable-5-2".to_owned());
        assert_eq!(model_id(SID, id.clone()), id);
        assert_eq!(
            model_id(SID, Some(DEEPSEEK.into())).as_deref(),
            Some(DEEPSEEK)
        );
        assert_eq!(model_switch("use the opus model"), None);
        assert!(is_gateway(Some(DEEPSEEK)) && !is_gateway(Some("claude-opus-5-5")));
    }

    #[test]
    fn a_claude_chat_gets_the_artifact_tool_the_others_do_not() {
        let on = |m| artifact_env(Agent::Claude, m);
        assert!(on(None).contains(&("CLAUDE_CODE_ARTIFACT".to_owned(), "1".to_owned())));
        assert!(!on(Some("claude-opus-5-5")).is_empty());
        assert!(on(Some(DEEPSEEK)).is_empty());
        assert!(artifact_env(Agent::Codex, None).is_empty());
        assert!(artifact_env(Agent::Pi, None).is_empty());
        let mut at = None;
        let mut seen = Vec::new();
        for _ in 0..5 {
            let next = next_permission(at);
            seen.push(next);
            at = Some(next);
        }
        assert_eq!(
            seen,
            [
                "default",
                "acceptEdits",
                "plan",
                "auto",
                "bypassPermissions"
            ]
        );
        assert_eq!(next_permission(Some("bypassPermissions")), "default");
        assert_eq!(next_permission(Some("manual")), "acceptEdits");
    }

    #[test]
    fn cuts_land_on_character_boundaries() {
        assert_eq!(cut("héllo", 2), "h");
        assert_eq!(tail_of("éa", 2), "a");
        assert_eq!(tail_of("abc", 10), "abc");
    }

    // ---- the actor, against a holder that only answers ----------------------------------------

    /// A holder for a test: `Hello` gets `info`, every other control request `Ok`, and what it was
    /// asked is kept. Nothing runs in it and its spool stays empty. With `once` it stops
    /// accepting after the first connection, so the next ones (the spool, a pane's view) fail.
    struct FakeHolder {
        info: Arc<Mutex<HolderInfo>>,
        asked: Arc<Mutex<Vec<HolderReq>>>,
        said: Arc<Mutex<Vec<u8>>>,
    }

    impl FakeHolder {
        fn start(d: &Daemon, sid: Sid, once: bool) -> FakeHolder {
            let path = d.sessions.dirs.socket(sid);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            FakeHolder::over(UnixListener::bind(&path).unwrap(), sid, once)
        }

        /// Answers from now on, also who has connected to `listener` before.
        fn over(listener: UnixListener, sid: Sid, once: bool) -> FakeHolder {
            let info = Arc::new(Mutex::new(HolderInfo {
                v: HOLDER_VERSION,
                sid,
                epoch: 1,
                started: 0,
                panes: Vec::new(),
                agent: Some(agent(true, None)),
            }));
            let asked = Arc::new(Mutex::new(Vec::new()));
            let said = Arc::new(Mutex::new(Vec::new()));
            let (i, a, l) = (info.clone(), asked.clone(), said.clone());
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    tokio::spawn(hold(stream, i.clone(), a.clone(), l.clone()));
                    if once {
                        break;
                    }
                }
            });
            FakeHolder { info, asked, said }
        }

        /// The agent prints a line.
        fn says(&self, line: &Value) {
            let mut said = self.said.lock().unwrap();
            said.extend(format!("{line}\n").bytes());
            let mut info = self.info.lock().unwrap();
            info.agent.as_mut().unwrap().spool_hi = said.len() as u64;
        }

        fn asked(&self) -> Vec<HolderReq> {
            self.asked.lock().unwrap().clone()
        }

        /// The lines the agent was written since the last look.
        fn take_stdin(&self) -> Vec<Value> {
            let mut written = Vec::new();
            for req in std::mem::take(&mut *self.asked.lock().unwrap()) {
                if let HolderReq::AgentWrite(data) = req {
                    written.extend_from_slice(&data);
                }
            }
            let lines = written.split(|b| *b == b'\n').filter(|l| !l.is_empty());
            lines.map(|l| serde_json::from_slice(l).unwrap()).collect()
        }
    }

    fn agent(alive: bool, exit: Option<i32>) -> HolderAgent {
        HolderAgent {
            pid: 1,
            alive,
            exit,
            spool_lo: 0,
            spool_hi: 0,
        }
    }

    async fn hold(
        stream: UnixStream,
        info: Arc<Mutex<HolderInfo>>,
        asked: Arc<Mutex<Vec<HolderReq>>>,
        said: Arc<Mutex<Vec<u8>>>,
    ) {
        let mut f = LengthDelimitedCodec::builder()
            .little_endian()
            .length_field_length(4)
            .max_frame_length(codec::MAX_FRAME)
            .new_framed(stream);
        while let Some(Ok(frame)) = f.next().await {
            let Ok(req) = codec::decode::<HolderReq>(&frame) else {
                return;
            };
            let reply = match &req {
                HolderReq::Hello { .. } => Some(HolderResp::Info(info.lock().unwrap().clone())),
                // a pane's view, the spool: the connection stays open, and silent
                HolderReq::Attach { .. } | HolderReq::SpoolRead { .. } | HolderReq::Term(_) => None,
                _ => Some(HolderResp::Ok),
            };
            let from = match &req {
                HolderReq::SpoolRead { from } => Some(*from),
                _ => None,
            };
            asked.lock().unwrap().push(req);
            // the rest of this connection is what the agent prints
            if let Some(mut offset) = from {
                loop {
                    let at = usize::try_from(offset).unwrap();
                    let data = said.lock().unwrap().get(at..).unwrap_or_default().to_vec();
                    if !data.is_empty() {
                        let next = offset + data.len() as u64;
                        let r = HolderResp::Spool { offset, data };
                        let sent = f.send(Bytes::from(codec::encode(&r).unwrap())).await;
                        if sent.is_err() {
                            return;
                        }
                        offset = next;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
            if let Some(r) = reply {
                let sent = f.send(Bytes::from(codec::encode(&r).unwrap())).await;
                if sent.is_err() {
                    return;
                }
            }
        }
    }

    /// A daemon over temp dirs whose only tool is an empty `claude` (the holder is fake: nothing
    /// is run).
    fn daemon() -> (Arc<Daemon>, tempfile::TempDir) {
        daemon_with(|_| {})
    }

    /// [`daemon`] with `tweak` applied to its config first.
    fn daemon_with(tweak: impl FnOnce(&mut Config)) -> (Arc<Daemon>, tempfile::TempDir) {
        let dir = tempfile::Builder::new()
            .prefix("femmed-u-")
            .tempdir_in("/tmp")
            .unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("claude"), "").unwrap();
        let mut cfg = Config::from_vars([("HOME".to_string(), dir.path().display().to_string())]);
        cfg.state_dir = dir.path().join("state");
        cfg.runtime_dir = dir.path().join("rt");
        cfg.tool_path = Some(bin.display().to_string());
        tweak(&mut cfg);
        (Daemon::open(cfg).unwrap(), dir)
    }

    /// The session's row and its (empty) attach state go into the store, as `open_session` does.
    fn insert_row(d: &Daemon, s: &Session) {
        d.write(|tx, _| {
            tx.insert_session(s)?;
            tx.set_agent_state(s.id, 0, &Saved::default().json())
        })
        .unwrap();
    }

    /// An actor for session `SID` in `mode` over a fake holder. The session has no row in the
    /// store until [`Rig::row`].
    struct Rig {
        d: Arc<Daemon>,
        a: Actor,
        fake: FakeHolder,
        mode: Mode,
        _dir: tempfile::TempDir,
    }

    impl Rig {
        async fn new(mode: Mode) -> Rig {
            Rig::over(mode, daemon()).await
        }

        async fn over(mode: Mode, (d, dir): (Arc<Daemon>, tempfile::TempDir)) -> Rig {
            let fake = FakeHolder::start(&d, SID, false);
            let holder = Holder::connect(&d.sessions.dirs, SID).await.unwrap();
            let s = session_row(SID, mode, SessionStatus::Starting);
            let a = Actor::new(&d, &s, holder, 0, 0, Saved::default());
            Rig {
                d,
                a,
                fake,
                mode,
                _dir: dir,
            }
        }

        fn row(&self) {
            let s = session_row(SID, self.mode, SessionStatus::Starting);
            insert_row(&self.d, &s);
        }

        fn item(&self, id: &str) -> Item {
            let got = self.d.store.read(|c| store_items::get_item(c, SID, id));
            got.unwrap().unwrap()
        }
    }

    /// The driver of a daemon that finds a codex running: the chat's `epoch`th.
    fn attached(epoch: u32) -> Box<dyn Driver> {
        let mut driver = driver_for(Agent::Codex);
        let attach = femme_agents::Attach {
            agent_sid: Some("t1".into()),
            epoch,
            ..Default::default()
        };
        driver.attach(&Launch::default(), &attach, &mut Out::default());
        driver
    }

    /// An idle Codex chat whose process runs on account 1, on a box that has moved to account 2.
    async fn codex_rig() -> Rig {
        codex_over(Rig::new(Mode::Headless).await).await
    }

    async fn codex_over(mut rig: Rig) -> Rig {
        use crate::codex_accounts::tests::login;
        rig.row();
        let exp = chrono::Utc::now().timestamp() + 5 * 86_400;
        let auth = |n: u32| {
            let (acc, rt, mail) = (
                format!("acc-{n}"),
                format!("rt-{n}"),
                format!("{n}@example.test"),
            );
            login(&acc, &rt, exp, &mail, "2026-12-01T00:00:00Z")
        };
        {
            let ca = &rig.d.codex_accounts;
            let mut st = ca.load();
            ca.adopt_new(&mut st, &auth(1)).unwrap();
            ca.adopt_new(&mut st, &auth(2)).unwrap();
            st.book.active = Some(2);
        }
        rig.a.agent = Agent::Codex;
        rig.a.driver = attached(1);
        rig.a.live = true;
        rig.a.saved.account = Some("1#acc-1".into());
        rig.a.saved.codex = codex_account::Logins::kept();
        rig
    }

    /// The agent prints `v`.
    async fn says(rig: &mut Rig, v: Value) {
        let line = v.to_string();
        let events = rig.a.driver.on_line(0, line.as_bytes(), &mut rig.a.out);
        rig.a.flush().await;
        rig.a.apply(&rig.d, Src::Line(0), events).await;
    }

    /// What codex says of its turn, as the chat's loop takes it.
    async fn codex_turn(rig: &mut Rig, method: &str, status: &str) {
        let turn = json!({"id": "u1", "status": status});
        let v = json!({"method": method, "params": {"threadId": "t1", "turn": turn}});
        says(rig, v).await;
    }

    /// The turn that runs ends at a usage limit.
    async fn limit(rig: &mut Rig) {
        let e = json!({"message": "usage limit", "codexErrorInfo": "usageLimitExceeded"});
        let p = json!({"threadId": "t1", "turnId": "u1", "willRetry": false, "error": e});
        says(rig, json!({"method": "error", "params": p})).await;
        codex_turn(rig, "turn/completed", "failed").await;
    }

    async fn codex_answers(rig: &mut Rig, request: u64, yes: bool) {
        let v = if yes {
            json!({"id": request, "result": {}})
        } else {
            json!({"id": request, "error": {"code": -32600, "message": "no"}})
        };
        says(rig, v).await;
    }

    async fn send(rig: &mut Rig, text: &str) {
        let how = PromptHow::Queue;
        rig.a.driver.prompt(text, how, &mut rig.a.out).unwrap();
        rig.a.flush().await;
    }

    /// The requests codex was sent since the last look: the text of a message, `login` for a login.
    fn asked(rig: &Rig) -> Vec<String> {
        let sent = rig.fake.take_stdin();
        let name = |v: &Value| match v["method"].as_str()? {
            "turn/start" => Some(v["params"]["input"][0]["text"].as_str()?.to_owned()),
            "account/login/start" => Some("login".to_owned()),
            _ => None,
        };
        sent.iter().filter_map(name).collect()
    }

    /// The login the process has not answered.
    fn open(rig: &Rig) -> Option<u64> {
        rig.a.saved.codex.request()
    }

    /// The chat's lines of the daemon's own.
    fn lines(rig: &Rig) -> String {
        let kinds = [ItemKind::Event];
        let all = rig
            .d
            .store
            .read(|c| store_items::newest_of(c, SID, &kinds, 50));
        let all = all.unwrap().into_iter().map(|i| i.preview);
        all.collect::<Vec<_>>().join("\n")
    }

    fn limited(rig: &Rig, n: u32) -> bool {
        let st = rig.d.codex_accounts.load();
        st.book.find(n).unwrap().limited_until.is_some()
    }

    /// A turn that began on account 1 used it up after the box had moved to account 2, with two more
    /// messages waiting: account 1 is the one that is out, and once codex has said yes to account 2 the
    /// message that failed goes out again, once, then the others in their order.
    #[tokio::test]
    async fn a_usage_limit_sends_that_message_again_then_the_waiting_ones() {
        let mut rig = codex_rig().await;
        for text in ["A", "B"] {
            send(&mut rig, text).await;
        }
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        limit(&mut rig).await;
        assert_eq!((limited(&rig, 1), limited(&rig, 2)), (true, false));
        send(&mut rig, "C").await;
        assert_eq!(asked(&rig), ["A", "login"]);
        // on neither before codex says so, and nothing is said of a switch
        assert_eq!(rig.a.saved.account, None);
        assert!(!lines(&rig).contains("switched"), "{}", lines(&rig));
        let request = open(&rig).unwrap();
        codex_answers(&mut rig, request, true).await;
        assert_eq!(rig.a.saved.account.as_deref(), Some("2#acc-2"));
        assert!(lines(&rig).contains("switched to account 2; retrying"));
        assert_eq!(asked(&rig), ["A"]);
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        codex_turn(&mut rig, "turn/completed", "completed").await;
        assert_eq!(asked(&rig), ["B"]);
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        codex_turn(&mut rig, "turn/completed", "completed").await;
        assert_eq!(asked(&rig), ["C"]);
    }

    /// Both accounts are out, with A, B and C given: all three wait.
    async fn all_out() -> Rig {
        all_out_with(codex_rig().await, ["A", "B", "C"]).await
    }

    async fn all_out_with(mut rig: Rig, texts: [&str; 3]) -> Rig {
        for text in texts {
            send(&mut rig, text).await;
        }
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        limit(&mut rig).await;
        let request = open(&rig).unwrap();
        codex_answers(&mut rig, request, true).await;
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        limit(&mut rig).await;
        assert!(limited(&rig, 1) && limited(&rig, 2));
        assert_eq!(asked(&rig), [texts[0], "login", texts[0]]);
        assert_eq!(kept(&rig), texts);
        rig
    }

    fn kept(rig: &Rig) -> Vec<String> {
        let held = rig.a.driver.held_prompts();
        held.into_iter().map(|h| h.text).collect()
    }

    /// The reset of account `n` came, long after its limit.
    fn has_room(rig: &mut Rig, n: u32) {
        rested(rig, n);
        reads_room(rig, n);
    }

    /// The pause after account `n` failed is over.
    fn rested(rig: &mut Rig, n: u32) {
        let rest = rig.a.account_rest.get_mut(&format!("{n}#acc-{n}"));
        rest.unwrap().until = Instant::now();
    }

    /// The usage reading of account `n` says that it may run.
    fn reads_room(rig: &Rig, n: u32) {
        let ca = &rig.d.codex_accounts;
        ca.load().book.find_mut(n).unwrap().limited_until = None;
        ca.gives_room(n);
    }

    /// Codex runs the turns it is asked for, one after the other: what they were.
    async fn runs_all(rig: &mut Rig) -> Vec<String> {
        let mut all = Vec::new();
        loop {
            let next = asked(rig);
            assert!(next.len() < 2, "one after the other: {next:?}");
            let Some(one) = next.into_iter().next() else {
                return all;
            };
            all.push(one);
            codex_turn(rig, "turn/started", "inProgress").await;
            codex_turn(rig, "turn/completed", "completed").await;
        }
    }

    /// Every account is out: what waits is kept, and the chat says how much and until when. When one has
    /// room it all goes out by itself, in its order, each once.
    #[tokio::test]
    async fn with_every_account_out_the_messages_wait_and_then_go_by_themselves() {
        let mut rig = all_out().await;
        assert!(
            lines(&rig).contains("every account is out of usage: 3 messages wait until"),
            "{}",
            lines(&rig)
        );
        // a look too early changes nothing
        rig.a.account_sync(&rig.d).await;
        assert_eq!(asked(&rig), [] as [&str; 0]);
        assert_eq!(kept(&rig), ["A", "B", "C"]);
        has_room(&mut rig, 1);
        rig.a.account_look = Some(Instant::now());
        rig.a.on_timer(&rig.d).await;
        assert_eq!(asked(&rig), ["login"]);
        let request = open(&rig).unwrap();
        codex_answers(&mut rig, request, true).await;
        assert_eq!(rig.a.saved.account.as_deref(), Some("1#acc-1"));
        assert_eq!(runs_all(&mut rig).await, ["A", "B", "C"]);
        assert!(kept(&rig).is_empty() && rig.a.account_look.is_none());
        assert!(!lines(&rig).lines().any(is_wait_line), "{}", lines(&rig));
    }

    /// The next limit comes after the first of them: the rest waits again, in its order.
    #[tokio::test]
    async fn a_limit_after_the_first_makes_the_rest_wait_again() {
        let mut rig = all_out().await;
        has_room(&mut rig, 2);
        rig.a.account_sync(&rig.d).await;
        assert_eq!(asked(&rig), ["A"], "the process is on account 2 already");
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        codex_turn(&mut rig, "turn/completed", "completed").await;
        assert_eq!(asked(&rig), ["B"]);
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        limit(&mut rig).await;
        assert_eq!(asked(&rig), [] as [&str; 0]);
        assert_eq!(kept(&rig), ["B", "C"]);
        assert!(lines(&rig).contains("2 messages wait until"));
    }

    /// The daemon ends while they wait: the next one keeps them, sends none of them and lets them go in
    /// their order when there is room.
    #[tokio::test]
    async fn waiting_messages_outlive_the_daemon() {
        let mut rig = all_out().await;
        let row = rig.d.store.read(|c| sessions::agent_state(c, SID));
        let saved: Saved = serde_json::from_str(&row.unwrap().unwrap().1).unwrap();
        rig.a.driver = attached(2);
        rig.a.out = Out::default();
        rig.a.resend = saved.held.clone();
        // sent to stop the turn of then
        rig.a.resend[1].how = PromptHow::InterruptThenSend;
        rig.a.saved = saved;
        (rig.a.account_gen, rig.a.account_look) = (None, None);
        rig.a.account_begin(&rig.d);
        rig.a.send_held(&rig.d).await;
        assert_eq!(kept(&rig), ["A", "B", "C"]);
        assert_ne!(rig.d.session(SID).unwrap().status, SessionStatus::Working);
        rig.a.account_sync(&rig.d).await;
        assert_eq!(asked(&rig), [] as [&str; 0]);
        has_room(&mut rig, 2);
        rig.a.account_sync(&rig.d).await;
        // a new daemon gives the process its login when nothing waits any more
        assert_eq!(runs_all(&mut rig).await, ["A", "B", "C", "login"]);
    }

    /// Codex itself ends while they wait: the next process gets none of them before there is room.
    #[tokio::test]
    async fn waiting_messages_outlive_the_process() {
        let mut rig = all_out().await;
        std::fs::write(rig._dir.path().join("bin/codex"), "").unwrap();
        // codex had taken A, both times: the attached driver's first request and its third
        for n in [1, 3] {
            let v = json!({"id": (1_u64 << 32) + n, "result": {"turn": {"id": "u1"}}});
            says(&mut rig, v).await;
        }
        assert_eq!(kept(&rig), ["A", "B", "C"]);
        rig.a.agent_exited(&rig.d, 1).await;
        if rig.a.restart_at.take().is_some() {
            rig.a.restart(&rig.d).await;
        }
        assert!(rig.a.live && rig.a.driver.waits());
        assert_eq!(kept(&rig), ["A", "B", "C"]);
        assert!(rig.a.account_look.is_some(), "it looks for an account");
        assert_eq!(asked(&rig), [] as [&str; 0]);
        assert_eq!(lines(&rig).lines().filter(|l| is_wait_line(l)).count(), 1);
    }

    /// A chat gives up while messages wait: every one shows as not sent, also the one Codex had read
    /// before the limit, and nothing says any more that they wait.
    #[tokio::test]
    async fn a_chat_that_gives_up_says_so_of_all_that_waited() {
        let mut rig = codex_rig().await;
        for text in ["A", "B"] {
            let mut s = rig.d.session(SID).unwrap();
            // the rig's row is a Claude chat's, which goes by an id
            s.agent = Agent::Codex;
            rig.d.save_prompt(&s, text, Some(Id::new())).unwrap();
            send(&mut rig, text).await;
        }
        let rows = |rig: &Rig| {
            let kinds = [ItemKind::UserMessage];
            let all = rig
                .d
                .store
                .read(|c| store_items::newest_of(c, SID, &kinds, 9));
            let mut all = all.unwrap();
            all.sort_by_key(|i| i.seq);
            let of = |i: Item| (i.preview, i.status);
            all.into_iter().map(of).collect::<Vec<_>>()
        };
        let both = |s| vec![("A".to_owned(), s), ("B".to_owned(), s)];
        for text in ["first", "second"] {
            codex_turn(&mut rig, "turn/started", "inProgress").await;
            let item = json!({"type": "userMessage", "id": text, "content": [{"type": "text", "text": "A"}]});
            let p = json!({"threadId": "t1", "turnId": "u1", "item": item});
            says(&mut rig, json!({"method": "item/completed", "params": p})).await;
            assert_eq!(rows(&rig)[0].1, ItemStatus::Completed, "{:?}", rows(&rig));
            limit(&mut rig).await;
            if let Some(request) = open(&rig) {
                codex_answers(&mut rig, request, true).await;
            }
        }
        assert_eq!(kept(&rig), ["A", "B"]);
        assert_eq!(rows(&rig)[..2], both(ItemStatus::Pending));
        // one with the same words, read in an earlier turn, is not taken for it
        let began = rig.a.account_turn_at;
        let unread = |rig: &Rig, since| {
            let wrote = rig
                .d
                .write_items(|tx, _, out| sent::unread(tx, SID, "old", since, out));
            wrote.unwrap();
            rows(rig).into_iter().find(|r| r.0 == "old").unwrap().1
        };
        let mut old = item(ItemKind::UserMessage, ItemStatus::Completed, "old");
        old.body = Some(json!({"text": "old", "op": "x", "read_at": began - 1}).to_string());
        (old.item_id, old.seq) = ("old".into(), 1000);
        rig.d.write_items(|tx, _, _| tx.put_item(&old)).unwrap();
        assert_eq!(unread(&rig, began), ItemStatus::Completed);
        assert_eq!(unread(&rig, began - 1), ItemStatus::Pending);
        rig.a.fail(&rig.d, "it would not start").await;
        assert_eq!(rows(&rig)[..2], both(ItemStatus::Failed));
        assert!(!lines(&rig).lines().any(is_wait_line), "{}", lines(&rig));
    }

    /// The user's new message is tried at once. Failed, it is kept behind the others; answered, there is
    /// room and the others follow. One from another chat waits, and the line counts it.
    #[tokio::test]
    async fn the_users_new_message_is_tried_while_others_wait() {
        let mut rig = all_out().await;
        let from_chat = "[from FEMME chat ab12cd; answer with: femmed send ab12cd \"<text>\"]\nX";
        rig.a
            .prompt(&rig.d, from_chat, PromptHow::Queue, None)
            .await
            .unwrap();
        assert_eq!(asked(&rig), [] as [&str; 0]);
        assert!(
            lines(&rig).contains("4 messages wait until"),
            "{}",
            lines(&rig)
        );
        assert_eq!(lines(&rig).lines().filter(|l| is_wait_line(l)).count(), 1);

        // sent to go before the rest, it is still the one that is tried
        rig.a
            .prompt(&rig.d, "D", PromptHow::InterruptThenSend, None)
            .await
            .unwrap();
        assert_eq!(asked(&rig), ["D"]);
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        limit(&mut rig).await;
        assert_eq!(asked(&rig), [] as [&str; 0]);
        assert_eq!(kept(&rig), ["A", "B", "C", from_chat, "D"]);
        assert!(lines(&rig).contains("5 messages wait until"));

        rig.a
            .prompt(&rig.d, "E", PromptHow::Queue, None)
            .await
            .unwrap();
        assert_eq!(
            runs_all(&mut rig).await,
            ["E", "A", "B", "C", from_chat, "D"]
        );
    }

    /// Codex refuses the login for the account that has room: they wait on, none is spent.
    #[tokio::test]
    async fn a_refused_switch_leaves_the_messages_waiting() {
        let mut rig = all_out().await;
        has_room(&mut rig, 1);
        rig.a.account_sync(&rig.d).await;
        assert_eq!(asked(&rig), ["login"]);
        let request = open(&rig).unwrap();
        codex_answers(&mut rig, request, false).await;
        assert_eq!(kept(&rig), ["A", "B", "C"]);
        assert!(rig.a.account_look.is_some(), "another look comes");
        // not at once, though the account has room, and it is said once
        let said = |rig: &Rig| lines(rig).matches("refused the account switch").count();
        assert_eq!((asked(&rig), said(&rig)), (vec![], 1));
        rig.a.account_sync(&rig.d).await;
        assert_eq!(asked(&rig), [] as [&str; 0]);
        // the pause is over, and it is refused again
        rested(&mut rig, 1);
        rig.a.account_sync(&rig.d).await;
        assert_eq!(asked(&rig), ["login"]);
        let request = open(&rig).unwrap();
        codex_answers(&mut rig, request, false).await;
        assert_eq!((asked(&rig), said(&rig)), (vec![], 1));
        assert!(!lines(&rig).contains("could not switch"), "{}", lines(&rig));
        // the account the process is on gets room: that will do, and the box stays on 1
        has_room(&mut rig, 2);
        rig.a.account_sync(&rig.d).await;
        assert_eq!(runs_all(&mut rig).await[..3], ["A", "B", "C"]);
        assert_eq!(
            rig.d.codex_accounts.active_key().as_deref(),
            Some("1#acc-1")
        );
    }

    /// The box and the chat are on account 2, which reads as if it had room and fails: it does not hide
    /// account 1 once that has room. And an account that is signed in anew is tried at once.
    #[tokio::test]
    async fn an_account_that_rests_does_not_hide_the_other() {
        let mut rig = all_out().await;
        assert_eq!(
            rig.d.codex_accounts.active_key().as_deref(),
            Some("2#acc-2")
        );
        reads_room(&rig, 2);
        rig.a.account_sync(&rig.d).await;
        assert_eq!(asked(&rig), [] as [&str; 0], "it rests");
        has_room(&mut rig, 1);
        rig.a.account_sync(&rig.d).await;
        assert_eq!(asked(&rig), ["login"]);
        let request = open(&rig).unwrap();
        codex_answers(&mut rig, request, true).await;
        assert_eq!(runs_all(&mut rig).await[..3], ["A", "B", "C"]);

        let mut rig = all_out().await;
        reads_room(&rig, 2);
        let ca = rig.d.codex_accounts.clone();
        *ca.load().signed.entry(2).or_default() += 1;
        rig.a.account_sync(&rig.d).await;
        assert_eq!(runs_all(&mut rig).await[..3], ["A", "B", "C"]);
    }

    /// A chat says that a message of its waits for an account from the limit until the message has run: on
    /// its way to another account, waiting, on its try, behind others once there is room, and in the next
    /// daemon. Not before and after.
    #[tokio::test]
    async fn a_chat_says_that_a_message_waits_for_an_account() {
        let mut rig = codex_rig().await;
        send(&mut rig, "A").await;
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        assert_eq!(rig.a.account_waits(&rig.d), None, "it is answered now");
        limit(&mut rig).await;
        assert!(rig.a.account_waits(&rig.d).is_some(), "on its way");
        let request = open(&rig).unwrap();
        codex_answers(&mut rig, request, true).await;
        assert_eq!(rig.a.account_waits(&rig.d), None, "it runs on the other");
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        limit(&mut rig).await;
        assert_eq!(kept(&rig), ["A"]);
        let when = rig.a.account_waits(&rig.d).unwrap();
        assert!(when.contains(" UTC on "), "{when}");
        assert!(lines(&rig).contains(&when), "as its line says");

        let saved = rig.a.saved.json();
        let next: Saved = serde_json::from_str(&saved).unwrap();
        assert!(next.codex.waits(), "the next daemon knows");

        rig.a
            .prompt(&rig.d, "B", PromptHow::Queue, None)
            .await
            .unwrap();
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        assert!(rig.a.account_waits(&rig.d).is_some(), "on its try");
        assert_eq!(asked(&rig), ["A", "login", "A", "B"]);
        codex_turn(&mut rig, "turn/completed", "completed").await;
        assert_eq!(runs_all(&mut rig).await, ["A"]);
        assert_eq!(rig.a.account_waits(&rig.d), None);

        // the first of three runs, two are behind it; then one that waits for a process
        let mut rig = all_out().await;
        has_room(&mut rig, 2);
        rig.a.account_sync(&rig.d).await;
        assert_eq!(asked(&rig), ["A"]);
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        assert!(!rig.a.saved.codex.waits());
        assert_eq!(rig.a.account_waits(&rig.d).as_deref(), Some(""));
        codex_turn(&mut rig, "turn/completed", "completed").await;
        assert_eq!(runs_all(&mut rig).await, ["B", "C"]);
        rig.a.resend = vec![HeldPrompt {
            text: "D".into(),
            how: PromptHow::Queue,
            queued_at_ms: 1,
            id: None,
        }];
        assert_eq!(rig.a.account_waits(&rig.d).as_deref(), Some(""));
        rig.a.resend.clear();
        assert_eq!(rig.a.account_waits(&rig.d), None);
    }

    /// With no process to ask, a Codex chat is said to wait, unless it is closed or gave up; a chat of
    /// another agent never.
    #[tokio::test]
    async fn a_codex_chat_nobody_can_ask_is_said_to_wait() {
        let rig = codex_rig().await;
        for (agent, status, waits) in [
            (Agent::Codex, SessionStatus::Idle, Some("")),
            (Agent::Codex, SessionStatus::Interrupted, Some("")),
            (Agent::Codex, SessionStatus::Failed, None),
            (Agent::Codex, SessionStatus::Closed, None),
            (Agent::Claude, SessionStatus::Idle, None),
        ] {
            let set = |s: &mut Session| (s.agent, s.status) = (agent, status);
            rig.d.update(SID, set).unwrap();
            assert!(rig.d.sessions.head(SID).is_none());
            let says = rig.d.waits_for_account(SID).await;
            assert_eq!(says.as_deref(), waits, "{agent:?} {status:?}");
        }
    }

    /// The user holds account 1 by hand and Codex refuses its login here: the box and his hold stay, his
    /// messages go out on no other account, and the line says why. Once the hold ends they do.
    #[tokio::test]
    async fn an_account_the_user_picked_is_not_left_for_one_chat() {
        let mut rig = all_out().await;
        has_room(&mut rig, 1);
        has_room(&mut rig, 2);
        let ca = rig.d.codex_accounts.clone();
        ca.switch(1).await.unwrap();
        rig.a.account_sync(&rig.d).await;
        assert_eq!(asked(&rig), ["login"]);
        let request = open(&rig).unwrap();
        codex_answers(&mut rig, request, false).await;
        for _ in 0..3 {
            rig.a.account_sync(&rig.d).await;
        }
        // his next message waits too
        rig.a
            .prompt(&rig.d, "D", PromptHow::Queue, None)
            .await
            .unwrap();
        assert_eq!(asked(&rig), [] as [&str; 0]);
        assert_eq!(kept(&rig), ["A", "B", "C", "D"]);
        assert_eq!(ca.active_key().as_deref(), Some("1#acc-1"));
        assert_eq!(ca.picked().map(|p| p.0), Some(1));
        let says = "account 1, picked by hand, does not work in this chat now: 4 messages wait";
        assert!(lines(&rig).contains(says), "{}", lines(&rig));

        ca.load().book.hold = None;
        rig.a.account_sync(&rig.d).await;
        assert_eq!(runs_all(&mut rig).await[..4], ["A", "B", "C", "D"]);
        assert!(!lines(&rig).lines().any(is_wait_line), "{}", lines(&rig));
    }

    /// An account whose reading says it may run, while Codex refuses its turns: tried again after pauses
    /// that get longer, not every time the reading says so.
    #[tokio::test]
    async fn an_account_that_fails_again_is_left_alone_for_longer() {
        let mut rig = all_out().await;
        let key = "2#acc-2";
        for (n, minutes) in [2, 5, 15, 30, 30].into_iter().enumerate() {
            let rest = &rig.a.account_rest[key];
            let (until, times) = (rest.until, rest.times);
            let pause = until - Instant::now();
            let whole = Duration::from_secs(minutes * 60);
            assert!(
                times == n + 1 && pause <= whole && pause > whole / 2,
                "{pause:?}"
            );
            reads_room(&rig, 2);
            rig.a.account_sync(&rig.d).await;
            assert_eq!(asked(&rig), [] as [&str; 0], "it rests");
            // the pause is over
            rig.a.account_rest.get_mut(key).unwrap().until = Instant::now();
            rig.a.account_sync(&rig.d).await;
            assert_eq!(asked(&rig), ["A"]);
            codex_turn(&mut rig, "turn/started", "inProgress").await;
            limit(&mut rig).await;
            assert_eq!(kept(&rig), ["A", "B", "C"]);
        }
        // never past the reset that was said
        let soon = chrono::Utc::now().timestamp() + 20;
        let ca = rig.d.codex_accounts.clone();
        ca.load().book.find_mut(2).unwrap().limited_until = Some(soon);
        rig.a.account_rests(&rig.d, key);
        assert!(rig.a.account_rest[key].until <= Instant::now() + Duration::from_secs(20));
        rig.a.account_rest.get_mut(key).unwrap().until = Instant::now();
        reads_room(&rig, 2);
        rig.a.account_sync(&rig.d).await;
        assert_eq!(runs_all(&mut rig).await, ["A", "B", "C"]);
        assert!(
            rig.a.account_rest.is_empty(),
            "a turn that ends well forgets it"
        );
    }

    /// Codex says no to the switch, or nothing: the chat says so, the message is not sent again, and what
    /// waited goes on once. A yes that comes later sends nothing.
    #[tokio::test]
    async fn a_usage_limit_without_a_switch_lets_the_waiting_messages_go() {
        for silent in [false, true] {
            let mut rig = codex_rig().await;
            for text in ["A", "B"] {
                send(&mut rig, text).await;
            }
            codex_turn(&mut rig, "turn/started", "inProgress").await;
            limit(&mut rig).await;
            let request = open(&rig).unwrap();
            assert_eq!(asked(&rig), ["A", "login"]);
            if silent {
                rig.a.account_overdue(&rig.d).await;
            } else {
                codex_answers(&mut rig, request, false).await;
            }
            assert!(
                lines(&rig).contains("was not sent again"),
                "{}",
                lines(&rig)
            );
            assert_eq!(asked(&rig), ["B"]);
            codex_turn(&mut rig, "turn/started", "inProgress").await;
            if silent {
                // in the middle of B's turn: B's limit is not account 2's
                codex_answers(&mut rig, request, true).await;
                assert_eq!(rig.a.saved.account.as_deref(), Some("2#acc-2"));
                assert_eq!(asked(&rig), [] as [&str; 0], "A does not go after B");
                limit(&mut rig).await;
                assert!(!limited(&rig, 2));
            } else {
                assert_eq!(rig.a.saved.account.as_deref(), Some("1#acc-1"));
                codex_turn(&mut rig, "turn/completed", "completed").await;
                assert_eq!(asked(&rig), [] as [&str; 0]);
            }
        }
    }

    /// Not answered in time: the chat goes on, its account is not known, and no second login goes out
    /// until the answer comes, also after a daemon restart. Then the box's account is looked at again.
    #[tokio::test]
    async fn a_login_without_an_answer_is_the_only_one() {
        let mut rig = codex_rig().await;
        rig.a.account_sync(&rig.d).await;
        let request = open(&rig).unwrap();
        rig.a.account_overdue(&rig.d).await;
        assert!(rig.a.account_late.is_none());
        assert_eq!(rig.a.saved.account, None);
        assert_eq!(asked(&rig), ["login"]);
        // the box moves on
        rig.d.codex_accounts.switch(1).await.unwrap();
        rig.a.account_sync(&rig.d).await;
        assert_eq!(open(&rig), Some(request));
        // the next daemon, on the same process
        let saved: Saved = serde_json::from_str(&rig.a.saved.json()).unwrap();
        rig.a.saved = saved;
        rig.a.driver = attached(2);
        rig.a.account_gen = None;
        rig.a.account_begin(&rig.d);
        assert!(rig.a.account_late.is_none(), "it was given up before");
        rig.a.account_sync(&rig.d).await;
        assert_eq!(asked(&rig), [] as [&str; 0]);
        codex_answers(&mut rig, request + 7, true).await;
        assert_eq!(rig.a.saved.account, None, "another request's answer");
        codex_answers(&mut rig, request, true).await;
        let next = open(&rig).expect("the box is on another account by now");
        assert_ne!(next, request);
        assert_eq!(asked(&rig), ["login"]);
        codex_answers(&mut rig, next, true).await;
        assert_eq!(rig.a.saved.account.as_deref(), Some("1#acc-1"));
        assert_eq!(asked(&rig), [] as [&str; 0]);
    }

    /// The box moves from account 2 to 1 between the reading of 2's tokens and their going out: they count
    /// as 2's, and 1's go out next.
    #[tokio::test]
    async fn a_login_overtaken_by_the_box_is_followed_by_the_next() {
        let mut rig = codex_rig().await;
        let two = rig.d.codex_accounts.active_tokens().await.unwrap();
        rig.d.codex_accounts.switch(1).await.unwrap();
        rig.a.account_give(&rig.d, &two).await.unwrap();
        let first = open(&rig).unwrap();
        codex_answers(&mut rig, first, true).await;
        let next = open(&rig).expect("the box is on account 1");
        assert_ne!(next, first);
        // that one refused: it is on 2
        codex_answers(&mut rig, next, false).await;
        assert_eq!(rig.a.saved.account.as_deref(), Some("2#acc-2"));
        assert_eq!(asked(&rig), ["login", "login"]);
    }

    /// The daemon ends while a login is unanswered: the next one knows of it, and the answer codex gave
    /// meanwhile counts.
    #[tokio::test]
    async fn an_answer_given_while_no_daemon_was_there_counts() {
        let mut rig = codex_rig().await;
        rig.a.account_sync(&rig.d).await;
        let request = open(&rig).unwrap();
        rig.a.driver = attached(2);
        rig.a.account_begin(&rig.d);
        assert!(rig.a.account_late.is_some(), "it does not wait for ever");
        rig.a.replay_until = Some(1);
        rig.a.account_overdue(&rig.d).await;
        assert!(
            rig.a.account_late.is_some(),
            "not before the replay is through"
        );
        codex_answers(&mut rig, request, true).await;
        assert_eq!(rig.a.saved.account.as_deref(), Some("2#acc-2"));
        assert_eq!(open(&rig), None);
    }

    /// The store takes no chat's state, or takes it again.
    fn refuse_state(rig: &Rig, refuse: bool) {
        let sql = if refuse {
            "CREATE TRIGGER no_state BEFORE INSERT ON agent_state
             BEGIN SELECT RAISE(ABORT, 'refused'); END"
        } else {
            "DROP TRIGGER no_state"
        };
        rig.d.write(|tx, _| Ok(tx.execute_batch(sql)?)).unwrap();
    }

    /// The next daemon finds the chat's process, with what the store has.
    fn next_daemon(rig: &mut Rig) {
        let row = rig.d.store.read(|c| sessions::agent_state(c, SID));
        rig.a.saved = serde_json::from_str(&row.unwrap().unwrap().1).unwrap();
        rig.a.driver = attached(2);
        rig.a.out = Out::default();
        (rig.a.account_gen, rig.a.account_late) = (None, None);
        rig.a.account_begin(&rig.d);
    }

    /// A switch that could not be written down does not go out, not later either: the process stays on
    /// the account it has, for this daemon and the next, and what waited goes on once.
    #[tokio::test]
    async fn a_switch_that_is_not_saved_is_not_sent() {
        let mut rig = codex_rig().await;
        rig.a.save_state(&rig.d);
        for text in ["A", "B"] {
            send(&mut rig, text).await;
        }
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        refuse_state(&rig, true);
        limit(&mut rig).await;
        assert!(
            lines(&rig).contains("the account could not be switched"),
            "{}",
            lines(&rig)
        );
        assert_eq!(asked(&rig), ["A", "B"]);
        assert_eq!(open(&rig), None);
        assert_eq!(rig.a.saved.account.as_deref(), Some("1#acc-1"));
        assert!(rig.a.account_late.is_none() && rig.a.recover.is_none());

        next_daemon(&mut rig);
        assert_eq!(open(&rig), None);
        assert_eq!(rig.a.saved.account.as_deref(), Some("1#acc-1"));
        refuse_state(&rig, false);
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        assert_eq!(asked(&rig), [] as [&str; 0]);
        codex_turn(&mut rig, "turn/completed", "completed").await;
        assert_eq!(asked(&rig), ["login"], "B once, and now the switch");
        let request = open(&rig).unwrap();
        codex_answers(&mut rig, request, true).await;
        assert_eq!(rig.a.saved.account.as_deref(), Some("2#acc-2"));
        assert_eq!(asked(&rig), [] as [&str; 0]);
    }

    /// The same for an idle chat: its next message goes out at once, on the account it has.
    #[tokio::test]
    async fn an_idle_switch_that_is_not_saved_holds_no_message() {
        let mut rig = codex_rig().await;
        refuse_state(&rig, true);
        rig.a.account_sync(&rig.d).await;
        send(&mut rig, "A").await;
        assert_eq!(asked(&rig), ["A"]);
        assert_eq!(open(&rig), None);
        assert_eq!(rig.a.saved.account.as_deref(), Some("1#acc-1"));
    }

    /// No process starts while the store still says which account the last one was on: the next daemon
    /// would take the new one for that.
    #[tokio::test]
    async fn no_process_starts_under_the_last_ones_account() {
        let mut rig = codex_rig().await;
        std::fs::write(rig._dir.path().join("bin/codex"), "").unwrap();
        rig.a.save_state(&rig.d);
        let spawned = |rig: &Rig| {
            let asked = rig.fake.asked();
            let spawns = |r: &&HolderReq| matches!(r, HolderReq::SpawnAgent { .. });
            asked.iter().filter(spawns).count()
        };
        rig.a.live = false;
        refuse_state(&rig, true);
        let e = rig.a.spawn_process(&rig.d, None).await.unwrap_err();
        assert!(e.contains("could not be saved"), "{e}");
        assert_eq!(spawned(&rig), 0);
        assert!(!rig.a.live);
        refuse_state(&rig, false);
        rig.a.spawn_process(&rig.d, None).await.unwrap();
        assert_eq!(spawned(&rig), 1);
        next_daemon(&mut rig);
        assert_eq!(rig.a.saved.account, None);
    }

    /// A process of a daemon from before the record: it may have a login unanswered that nobody knows of.
    /// It is given none, no account is blamed for its limit, and it gets no tokens of a guessed one.
    #[tokio::test]
    async fn a_process_from_before_the_record_gets_no_login() {
        let mut rig = codex_rig().await;
        rig.a.saved.codex = Default::default();
        rig.a.account_begin(&rig.d);
        assert_eq!(rig.a.saved.account, None);
        rig.a.account_access = Some("refused".into());
        rig.a.account_tokens_wanted(&rig.d, "7").await;
        assert_eq!(rig.a.account_access.as_deref(), Some("refused"));
        for text in ["A", "B"] {
            send(&mut rig, text).await;
        }
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        limit(&mut rig).await;
        assert!(!limited(&rig, 1) && !limited(&rig, 2));
        assert!(lines(&rig).contains("starts anew"), "{}", lines(&rig));
        assert_eq!(asked(&rig), ["A", "B"]);
    }

    /// Codex says idle between two turns: with the next message on its way no switch goes out. A message
    /// codex starts no turn for does not hold it up.
    #[tokio::test]
    async fn a_switch_waits_for_a_message_on_its_way_and_not_for_a_refused_one() {
        let mut rig = codex_rig().await;
        send(&mut rig, "A").await;
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        send(&mut rig, "B").await;
        codex_turn(&mut rig, "turn/completed", "completed").await;
        assert_eq!(rig.a.driver.status(), AgentStatus::Idle);
        assert_eq!(asked(&rig), ["A", "B"]);
        // the attached driver's second request
        let b = (1 << 32) + 2;
        codex_answers(&mut rig, b, false).await;
        assert_eq!(asked(&rig), ["login"]);
    }

    /// Asked for tokens in the middle of a turn, while no daemon was there: the next one answers.
    #[tokio::test]
    async fn a_token_request_from_a_restart_is_answered() {
        for working in [true, false] {
            let mut rig = codex_rig().await;
            // known, so the stored one is given and ChatGPT is not asked
            rig.a.account_access = Some("refused".into());
            rig.a.replay_until = Some(1);
            if working {
                codex_turn(&mut rig, "turn/started", "inProgress").await;
            }
            let asked = AgentEvent::TokensWanted {
                request: "7".into(),
            };
            rig.a.apply(&rig.d, Src::Line(0), vec![asked]).await;
            assert_eq!(rig.a.account_asked.as_deref(), Some("7"));
            rig.a.end_replay(&rig.d).await;
            assert_eq!(rig.a.account_asked, None);
            // the answer's token is what the process has now
            let given = rig.a.account_access.as_deref() != Some("refused");
            assert!(given, "in the turn, or with the switch of an idle one");
            assert_eq!(open(&rig).is_none(), working);
        }
    }

    /// A refresh that takes long holds the accounts: the chat's message goes out in time on the account
    /// it has, a token request gets a no, a limit says so, and the switch comes when it can.
    #[tokio::test]
    async fn a_slow_refresh_holds_no_chat_up() {
        let mut rig = codex_rig().await;
        send(&mut rig, "A").await;
        send(&mut rig, "B").await;
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        let ca = rig.d.codex_accounts.clone();
        let op = ca.ops.lock().await;
        tokio::time::pause();
        let began = Instant::now();
        limit(&mut rig).await;
        rig.a.account_access = Some("refused".into());
        rig.a.account_tokens_wanted(&rig.d, "7").await;
        assert_eq!(rig.a.account_access.as_deref(), Some("refused"));
        assert!(began.elapsed() < Duration::from_secs(20), "8 s each");
        assert_eq!(rig.a.saved.account.as_deref(), Some("1#acc-1"));
        assert_eq!(open(&rig), None, "no switch yet");
        tokio::time::resume();
        drop(op);
        assert!(lines(&rig).contains("send the message again in a moment"));
        assert_eq!(asked(&rig), ["A", "B"]);
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        codex_turn(&mut rig, "turn/completed", "completed").await;
        assert_eq!(asked(&rig), ["login"]);
    }

    /// A process starts on the box's login; whose that is, is known only when it stayed the same until
    /// the thread was there.
    #[tokio::test]
    async fn a_started_process_is_on_the_box_login_that_did_not_move() {
        let mut rig = codex_rig().await;
        let file = rig.d.cfg.home.join(".codex/auth.json");
        let box_on = |rig: &Rig, n: u32| {
            let of = format!("codex-accounts/{n}/auth.json");
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::copy(rig.d.cfg.state_dir.join(of), &file).unwrap();
        };
        box_on(&rig, 2);
        drop(rig.a.account_start(&rig.d).await.unwrap());
        assert_eq!(rig.a.saved.account, None);
        rig.a.account_started(&rig.d).await;
        assert_eq!(rig.a.saved.account.as_deref(), Some("2#acc-2"));
        // moved meanwhile, as by a login in a terminal
        drop(rig.a.account_start(&rig.d).await.unwrap());
        box_on(&rig, 1);
        rig.a.account_started(&rig.d).await;
        assert_eq!(rig.a.saved.account, None);
        // no login at first, account 1's when the thread is there
        std::fs::remove_file(&file).unwrap();
        drop(rig.a.account_start(&rig.d).await.unwrap());
        box_on(&rig, 1);
        rig.a.account_started(&rig.d).await;
        assert_eq!(rig.a.saved.account, None);
    }

    /// What the CLI prints for a turn that is one assistant message: its lines, newline ended.
    fn turn_lines(mid: &str, text: &str) -> String {
        [
            json!({"type": "assistant", "message": {"id": mid, "content": [{"type": "text", "text": text}]}}),
            json!({"type": "result", "subtype": "success", "stop_reason": "end_turn", "duration_ms": 5}),
        ]
        .iter()
        .map(|l| format!("{l}\n"))
        .collect()
    }

    #[tokio::test]
    async fn a_commit_the_store_refused_is_made_again_with_the_next_one_and_the_offset_waits_for_it(
    ) {
        let mut rig = Rig::new(Mode::Headless).await;
        let (first, second) = (turn_lines("m1", "one"), turn_lines("m2", "two"));
        // The session has no row: the store refuses every write (a foreign key), as a store that
        // fails would.
        rig.a.ingest(&rig.d, 0, Bytes::from(first.clone())).await;
        assert_eq!(
            rig.a.committed, 0,
            "no offset for items that are not stored"
        );
        assert_eq!(
            rig.a.pending_puts.len(),
            3,
            "the turn's start (nobody prompted it), the message and the turn's end wait"
        );

        rig.row();
        let at = first.len() as u64;
        rig.a.ingest(&rig.d, at, Bytes::from(second.clone())).await;
        let (items, committed) = rig
            .d
            .store
            .read(|c| {
                Ok((
                    store_items::page_items(c, SID, None, 100)?,
                    sessions::spool_committed(c, SID)?,
                ))
            })
            .unwrap();
        let said: Vec<String> = items
            .iter()
            .rev()
            .filter(|i| i.kind == ItemKind::AssistantMessage)
            .map(|i| {
                body_value(&rig.d.store, i)["text"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(said, ["one", "two"], "the first turn is not lost");
        assert_eq!(
            items.iter().filter(|i| i.kind == ItemKind::TurnEnd).count(),
            2
        );
        assert_eq!(committed, (first.len() + second.len()) as u64);
        assert!(rig.a.pending_puts.is_empty());
    }

    #[tokio::test]
    async fn the_session_row_goes_out_before_the_items_when_work_starts_and_after_them_when_it_ends(
    ) {
        let mut rig = Rig::new(Mode::Headless).await;
        rig.row();
        let mut start = turn(StopReason::EndTurn);
        let end = start.split_off(2);

        rig.a.apply(&rig.d, Src::Line(0), start).await;
        let row = rig.d.session(SID).unwrap();
        assert_eq!(row.status, SessionStatus::Working);
        let message = rig.item("m1");
        assert!(
            row.rev < message.rev,
            "a client sees `working` before the turn's first item: row {} item {}",
            row.rev,
            message.rev
        );

        rig.a.apply(&rig.d, Src::Line(100), end).await;
        let row = rig.d.session(SID).unwrap();
        assert_eq!(
            (row.status, row.attention),
            (SessionStatus::Idle, Attention::Done)
        );
        let last = rig.item("d100-1");
        assert!(
            last.rev < row.rev,
            "and never `done` before its last: item {} row {}",
            last.rev,
            row.rev
        );
    }

    /// A process an older daemon started has no name: it gets one as this daemon picks it up, at once
    /// where the read marks look for it, and keeps it under the next.
    #[tokio::test]
    async fn a_process_without_a_name_is_given_one_for_good() {
        let rig = Rig::new(Mode::Headless).await;
        rig.row();
        let name = || rig.d.store.read(|c| Ok(sent::run_of(c, SID))).unwrap();
        assert_eq!(name(), None);
        let s = session_row(SID, Mode::Headless, SessionStatus::Idle);
        let mut names = Vec::new();
        for _ in 0..2 {
            let holder = Holder::connect(&rig.d.sessions.dirs, SID).await.unwrap();
            reattach(&rig.d, &s, holder).await.unwrap();
            names.push(name().expect("saved at once"));
        }
        assert_eq!(names[0], names[1]);
    }

    /// A holder that says nothing for long: its chat is called interrupted, and is itself again when
    /// the holder answers after all (idle here: this agent has printed no turn).
    #[tokio::test]
    async fn a_chat_whose_holder_answers_late_is_taken_over() {
        let (d, _dir) = daemon();
        let s = session_row(SID, Mode::Headless, SessionStatus::Working);
        insert_row(&d, &s);
        let path = d.sessions.dirs.socket(SID);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        let lost = Duration::from_millis(50);
        let me = Arc::downgrade(&d);
        let job = tokio::spawn(crate::session::take_over::take_over(me, s, true, lost));
        while d.session(SID).unwrap().status != SessionStatus::Interrupted {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(d.sessions.head(SID).is_none());

        let _fake = FakeHolder::over(listener, SID, false);
        job.await.unwrap();
        assert_eq!(d.session(SID).unwrap().status, SessionStatus::Idle);
        assert!(d.sessions.head(SID).is_some(), "it takes messages again");
    }

    /// A terminal whose holder answers late is as it was, or as its hooks said in the meantime: a turn
    /// that ended is not at work again.
    #[tokio::test]
    async fn a_terminal_whose_holder_answers_late_keeps_what_its_hooks_said() {
        let was = (SessionStatus::Working, Attention::None);
        let ended = (SessionStatus::Idle, Attention::Done);
        for (said, want) in [(None, was), (Some(ended), ended)] {
            let (d, _dir) = daemon();
            let s = session_row(SID, Mode::Tui, was.0);
            insert_row(&d, &s);
            let path = d.sessions.dirs.socket(SID);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let listener = UnixListener::bind(&path).unwrap();
            let lost = Duration::from_millis(50);
            let me = Arc::downgrade(&d);
            let job = tokio::spawn(crate::session::take_over::take_over(me, s, false, lost));
            while d.session(SID).unwrap().status != SessionStatus::Interrupted {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            if let Some(said) = said {
                d.update(SID, |s| (s.status, s.attention) = said).unwrap();
            }
            let fake = FakeHolder::over(listener, SID, false);
            fake.info.lock().unwrap().panes = vec![HolderPane {
                no: MAIN,
                pid: 2,
                alive: true,
                exit: None,
                cols: 80,
                rows: 24,
                title: String::new(),
            }];
            job.await.unwrap();
            let row = d.session(SID).unwrap();
            assert_eq!((row.status, row.attention), want);
            assert!(d.sessions.forget(SID).is_some(), "it is attached");
        }
    }

    /// Closed while its holder was silent: it stays closed, and nobody drives it.
    #[tokio::test]
    async fn a_chat_closed_before_its_holder_answers_stays_closed() {
        let (d, _dir) = daemon();
        let s = session_row(SID, Mode::Headless, SessionStatus::Working);
        insert_row(&d, &s);
        let path = d.sessions.dirs.socket(SID);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        d.write(|tx, now| tx.close_session(SID, now)).unwrap();
        let _fake = FakeHolder::over(listener, SID, false);
        let me = Arc::downgrade(&d);
        let lost = Duration::from_secs(60);
        crate::session::take_over::take_over(me, s, true, lost).await;
        let row = d.store.read(|c| sessions::get_session(c, SID));
        assert_eq!(row.unwrap().unwrap().status, SessionStatus::Closed);
        assert!(d.sessions.head(SID).is_none());
    }

    /// The org hears that a lead's chat gave up: the message that waited there says so.
    #[tokio::test]
    async fn a_message_waiting_in_a_leads_chat_that_gives_up_says_so() {
        let mut rig = Rig::new(Mode::Headless).await;
        rig.row();
        let op = femme_proto::OpId::new();
        crate::org::seated(&rig.d, SID, &op.to_string());
        let body = json!({ "text": "hi", "op": op.to_string(), "echo": "e1" });
        let row = Item {
            ts: now_ms(),
            body: Some(body.to_string()),
            ..item(ItemKind::UserMessage, ItemStatus::Pending, "hi")
        };
        rig.d.write(|tx, _| tx.put_item(&row)).unwrap();
        let talk = || crate::org::view(&rig.d)["talks"].to_string();
        assert!(talk().contains("waiting"), "{}", talk());
        rig.a.fail(&rig.d, "gone").await;
        let talk = crate::org::view(&rig.d)["talks"].to_string();
        assert!(talk.contains("it did not get the message"), "{talk}");
        assert!(!talk.contains("waiting"), "{talk}");
    }

    /// A chat that gave up, asleep or awake, is tried once more by a message, a lead's is not: its
    /// message has a button for that. Nothing else tries.
    #[tokio::test]
    async fn a_message_to_a_lead_that_gave_up_does_not_try_again() {
        for (lead, asleep) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut rig = Rig::new(Mode::Headless).await;
            rig.row();
            if lead {
                crate::org::seated(&rig.d, SID, "op");
            }
            rig.a.saved.asleep = asleep;
            rig.a.fail(&rig.d, "it did not start").await;
            rig.a.wake(&rig.d).await;
            assert!(rig.a.failed, "only a message tries");
            let r = rig.a.prompt(&rig.d, "hi", PromptHow::Queue, None).await;
            let failed = rig.d.session(SID).unwrap().status == SessionStatus::Failed;
            // a process can start by now
            assert_eq!((r.is_err(), failed), (lead, lead), "{r:?}");
            let why = r.err().map(|e| e.to_string());
            assert_eq!(why.as_deref(), lead.then_some(LEAD_STOPPED));
            assert_eq!(rig.a.saved.asleep, lead && asleep);
            assert_eq!(rig.a.failed, lead);
        }
    }

    /// Claude's task list is the session's, a task keeps the time it was first seen, and the
    /// tasks go with the process: a restart starts with none.
    #[tokio::test]
    async fn the_background_tasks_are_the_sessions_until_the_agent_exits() {
        let mut rig = Rig::new(Mode::Headless).await;
        rig.row();
        rig.a.spawn_process(&rig.d, None).await.unwrap();
        let task = |id: &str| BgTask {
            task_id: id.into(),
            task_type: "local_bash".into(),
            description: "Save a room snapshot".into(),
            since: 0,
        };
        let list = |ids: &[&str]| {
            vec![AgentEvent::BackgroundTasks(
                ids.iter().map(|i| task(i)).collect(),
            )]
        };
        rig.a
            .apply(&rig.d, Src::Line(0), list(&["bzt5ke571"]))
            .await;
        let first = rig.d.session(SID).unwrap().bg_tasks;
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].task_id, "bzt5ke571");
        assert!(first[0].since > 0, "stamped by the daemon");

        tokio::time::sleep(Duration::from_millis(5)).await;
        rig.a
            .apply(&rig.d, Src::Line(100), list(&["bzt5ke571", "b2"]))
            .await;
        let both = rig.d.session(SID).unwrap().bg_tasks;
        assert_eq!(both.len(), 2);
        assert_eq!(both[0], first[0], "a task listed again keeps its time");
        assert!(both[1].since > first[0].since);

        // someone waits for a task's output when the agent dies: answered, not left hanging
        let (reply, mut answer) = oneshot::channel();
        rig.a.tails.push(("b2".into(), reply));
        rig.a.agent_exited(&rig.d, -9).await;
        assert!(rig.d.session(SID).unwrap().bg_tasks.is_empty());
        assert!(
            answer.try_recv().is_err(),
            "the asker hears the actor let go"
        );
    }

    /// The output of a task goes to who asked for that task; no output is `NotFound`.
    #[tokio::test]
    async fn a_tasks_output_goes_to_its_asker() {
        let mut rig = Rig::new(Mode::Headless).await;
        rig.row();
        let (r1, mut a1) = oneshot::channel();
        let (r2, mut a2) = oneshot::channel();
        rig.a.tails.push(("t1".into(), r1));
        rig.a.tails.push(("t2".into(), r2));
        let out = |id: &str, output: Option<&str>| AgentEvent::TaskOutput {
            task_id: id.into(),
            output: output.map(str::to_owned),
            truncated: false,
        };
        let events = vec![out("t2", Some("tick 1\ntick 2")), out("t1", None)];
        rig.a.apply(&rig.d, Src::Line(0), events).await;
        assert_eq!(a2.try_recv().unwrap(), Ok(("tick 1\ntick 2".into(), false)));
        assert_eq!(a1.try_recv().unwrap(), Err(CoreError::NotFound));
        assert!(rig.a.tails.is_empty());
    }

    /// Claude's MCP servers go to who asked for that list (plain, or after a reconnect); the list
    /// nobody asked for (an `init`) answers nobody.
    #[tokio::test]
    async fn the_mcp_servers_go_to_who_asked() {
        let mut rig = Rig::new(Mode::Headless).await;
        rig.row();
        let (r1, mut plain) = oneshot::channel();
        let (r2, mut after) = oneshot::channel();
        rig.a.mcp_waits.push((String::new(), r1));
        rig.a.mcp_waits.push(("claude.ai Notion".into(), r2));
        let list = |status: &str, asked: Option<&str>| AgentEvent::McpServers {
            servers: vec![McpServer {
                name: "claude.ai Notion".into(),
                status: status.into(),
                wanted: true,
            }],
            asked: asked.map(str::to_owned),
        };
        let events = vec![list("pending", None)];
        rig.a.apply(&rig.d, Src::Line(0), events).await;
        assert!(plain.try_recv().is_err() && after.try_recv().is_err());
        let events = vec![
            list("connected", Some("claude.ai Notion")),
            list("needs-auth", Some("")),
        ];
        rig.a.apply(&rig.d, Src::Line(1), events).await;
        assert_eq!(after.try_recv().unwrap().unwrap()[0].status, "connected");
        assert_eq!(plain.try_recv().unwrap().unwrap()[0].status, "needs-auth");
        assert!(rig.a.mcp_waits.is_empty());
    }

    /// A `/model` that waited for a restart goes out as the control request with the exact id,
    /// as `prompt` sends it, not as the typed command (before Claude Code 2.1.321 the CLI's own
    /// `fable` was Fable 5.1).
    #[tokio::test]
    async fn a_held_model_switch_is_sent_again_as_set_model() {
        let mut rig = Rig::new(Mode::Headless).await;
        rig.row();
        rig.a.spawn_process(&rig.d, None).await.unwrap();
        rig.a.live = true;
        let held = |text: &str| HeldPrompt {
            text: text.into(),
            how: PromptHow::Queue,
            queued_at_ms: 0,
            id: None,
        };
        rig.a.resend = vec![held("/model fable"), held("/effort high")];
        rig.a.send_held(&rig.d).await;
        let written: Vec<u8> = rig
            .fake
            .asked()
            .into_iter()
            .filter_map(|r| match r {
                HolderReq::AgentWrite(b) => Some(b),
                _ => None,
            })
            .flatten()
            .collect();
        let written = String::from_utf8(written).unwrap();
        assert!(
            written.contains(r#""model":"claude-fable-5-2","subtype":"set_model""#),
            "{written}"
        );
        assert!(!written.contains("/model fable"), "{written}");
        // the other one is a prompt as before: held until the agent answers `initialize`
        let held: Vec<_> = rig.a.driver.held_prompts();
        assert_eq!(held.len(), 1, "{held:?}");
        assert_eq!(held[0].text, "/effort high");
    }

    /// The CLI's own compaction was refused: the turn is stopped, Haiku compacts at xhigh, the
    /// chat goes back to its own model, the turn is resumed, and a message sent meanwhile waits.
    #[tokio::test]
    async fn a_refused_compaction_runs_on_haiku_and_the_turn_goes_on_after_it() {
        use super::recompact::RESUME;
        let mut rig = Rig::new(Mode::Headless).await;
        rig.row();
        rig.a.spawn_process(&rig.d, None).await.unwrap();
        rig.a.live = true;
        let written = |rig: &Rig| {
            let b: Vec<u8> = rig
                .fake
                .asked()
                .into_iter()
                .filter_map(|r| match r {
                    HolderReq::AgentWrite(b) => Some(b),
                    _ => None,
                })
                .flatten()
                .collect();
            String::from_utf8(b).unwrap()
        };
        let held = |rig: &Rig| -> Vec<String> {
            let h = rig.a.driver.held_prompts();
            h.into_iter().map(|h| h.text).collect()
        };
        // as `recompact_start` leaves it (this driver has not started: it would not interrupt)
        rig.a.recompact = Some(Recompact {
            step: Step::Stopping,
            model: None,
            effort: None,
            command: "/compact".into(),
            id: None,
            resume: true,
            compacted: false,
        });

        rig.a.recompact_step(&rig.d).await;
        assert!(
            written(&rig).contains(r#""model":"haiku","subtype":"set_model""#),
            "{}",
            written(&rig)
        );
        assert_eq!(held(&rig), ["/effort xhigh"]);
        // sent between two steps: it must not run on Haiku
        let how = PromptHow::Queue;
        rig.a.prompt(&rig.d, "hello", how, None).await.unwrap();
        rig.a.recompact_step(&rig.d).await;
        assert_eq!(held(&rig), ["/effort xhigh", "/compact"]);
        // the row has no effort to go back to: the turn goes on at once, then the message
        rig.a.recompact_step(&rig.d).await;
        assert!(rig.a.recompact.is_none());
        assert_eq!(held(&rig), ["/effort xhigh", "/compact", RESUME, "hello"]);
        let ours = |h: &HeldPrompt| h.id.as_deref().is_some_and(sent::is_ours);
        let marks: Vec<bool> = rig.a.driver.held_prompts().iter().map(ours).collect();
        assert_eq!(marks, [true, true, true, false], "FEMME's own words say so");
        // a turn that ends with no compaction running sends nothing
        rig.a.recompact_step(&rig.d).await;
        assert_eq!(held(&rig).len(), 4);
        // a typed one takes the same steps with the user's own words, and resumes nothing
        rig.a
            .update(&rig.d, None, |s| s.model = Some("claude-opus-5-6".into()));
        let typed = "/compact keep the plan";
        rig.a.prompt(&rig.d, typed, how, None).await.unwrap();
        assert!(is_compact(typed) && !is_compact("/compacted") && !is_compact("compact"));
        // (the prompt ran the Haiku step already) the step that sends the typed command: Working
        rig.a.recompact_step(&rig.d).await;
        assert_eq!(rig.d.session(SID).unwrap().status, SessionStatus::Working);
        // the way back; neither the row nor the settings name an effort: the CLI's default
        rig.a.recompact_step(&rig.d).await;
        // its last step sends nothing: the chat is idle, not Working forever
        rig.a.recompact_step(&rig.d).await;
        assert!(rig.a.recompact.is_none());
        assert_eq!(held(&rig)[4..], ["/effort xhigh", typed, "/effort auto"]);
        let marks: Vec<bool> = rig.a.driver.held_prompts().iter().map(ours).collect();
        assert_eq!(marks[4..], [true, false, true], "the command is the user's");
        assert_eq!(rig.d.session(SID).unwrap().status, SessionStatus::Idle);
    }

    /// A stop while the chat changes engines cannot reach the message that waits for the new one: it
    /// says so, and the message stays. With none waiting there is nothing to say.
    #[tokio::test]
    async fn a_stop_during_a_move_says_that_it_did_not_stop() {
        let mut rig = Rig::over(Mode::Headless, daemon()).await;
        rig.row();
        let spec = crate::models::resolve("antigravity", None).unwrap();
        rig.a.moving = Some((spec, Instant::now() + Duration::from_secs(9)));
        assert_eq!(rig.a.interrupt().await, Ok(()));
        rig.a
            .prompt(&rig.d, "hello", PromptHow::Queue, None)
            .await
            .unwrap();
        let r = rig.a.interrupt().await;
        assert_eq!(r, Err(CoreError::Conflict(MOVING.into())));
        assert_eq!(rig.a.resend.len(), 1);
    }

    /// A rig whose chat may be restarted for a new Claude Code at once (no quiet time asked): its
    /// process runs 2.1.330 and has ended a turn, and the box's `claude` says 2.1.331.
    async fn upgradable(idle_secs: u64) -> Rig {
        let cfg = |cfg: &mut Config| cfg.upgrade_idle = Duration::from_secs(idle_secs);
        let mut rig = Rig::over(Mode::Headless, daemon_with(cfg)).await;
        rig.row();
        let claude = rig._dir.path().join("bin/claude");
        crate::testutil::write_tool(&claude, "#!/bin/sh\necho '2.1.331 (Claude Code)'\n");
        rig.a.spawn_process(&rig.d, None).await.unwrap();
        // the process was started before the install: its init says the older version
        let init = json!({"type":"system","subtype":"init","session_id":"conv-1",
            "model":"claude-haiku-5-5","claude_code_version":"2.1.330"});
        let lines = format!("{init}\n{}", turn_lines("m1", "one"));
        rig.a.ingest(&rig.d, 0, Bytes::from(lines)).await;
        rig
    }

    fn closed_stdin(rig: &Rig) -> usize {
        let asked = rig.fake.asked();
        let closes = asked
            .iter()
            .filter(|r| matches!(r, HolderReq::AgentCloseStdin));
        closes.count()
    }

    /// The stdin of an idle chat on an older Claude Code is closed; its exit is then a restart on
    /// the same conversation with one row, and a prompt sent in between runs on the new process.
    #[tokio::test]
    async fn an_upgrade_restart_resumes_the_conversation_and_keeps_a_prompt_sent_meanwhile() {
        let mut rig = upgradable(0).await;
        assert_eq!(rig.d.session(SID).unwrap().status, SessionStatus::Idle);
        assert_eq!(rig.a.running(), Some("2.1.330"));
        rig.a.upgrade_check(&rig.d).await;
        assert_eq!(closed_stdin(&rig), 1);
        assert_eq!(
            rig.a.upgrading,
            Some(("2.1.330".to_owned(), "2.1.331".to_owned()))
        );
        // not asked twice while it ends
        rig.a.upgrade_check(&rig.d).await;
        assert_eq!(closed_stdin(&rig), 1);

        rig.a
            .prompt(&rig.d, "meanwhile", PromptHow::Queue, None)
            .await
            .unwrap();
        rig.a.agent_exited(&rig.d, 0).await;
        assert!(rig.a.live && rig.a.restart_at.is_none(), "started at once");
        assert!(rig.a.restarted_at.is_none(), "not a crash");
        let spawns: Vec<_> = rig
            .fake
            .asked()
            .into_iter()
            .filter_map(|r| match r {
                HolderReq::SpawnAgent { cmd, env, .. } => Some((cmd, env)),
                _ => None,
            })
            .collect();
        assert_eq!(spawns.len(), 2);
        assert!(
            spawns[1].0.contains(&"--resume=conv-1".to_string()),
            "{spawns:?}"
        );
        // by then the box may be signed in to another account: Claude Code 2.1.341 would refuse
        assert!(
            spawns[1].1.contains(&(
                "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG".to_owned(),
                "1".to_owned()
            )),
            "{spawns:?}"
        );
        // the prompt: once, with the new process (which holds it until `initialize` is answered)
        let waiting: Vec<_> = rig
            .a
            .driver
            .held_prompts()
            .into_iter()
            .chain(rig.a.resend.clone())
            .collect();
        assert_eq!(waiting.len(), 1, "{waiting:?}");
        assert_eq!(waiting[0].text, "meanwhile");
        let items = rig
            .d
            .store
            .read(|c| store_items::page_items(c, SID, None, 100))
            .unwrap();
        let rows: Vec<String> = items
            .iter()
            .filter(|i| i.kind == ItemKind::Event)
            .map(|i| {
                body_value(&rig.d.store, i)["text"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .filter(|t| t.starts_with("Claude Code"))
            .collect();
        assert_eq!(rows, ["Claude Code 2.1.330 → 2.1.331"]);
        // the new process runs the installed version: nothing more to do
        assert_eq!(rig.a.running(), Some("2.1.331"));
        rig.a.upgrade_check(&rig.d).await;
        assert_eq!(closed_stdin(&rig), 1);
    }

    /// What a restart would lose, or interrupt, keeps the chat on its old version for now.
    #[tokio::test]
    async fn a_chat_that_is_busy_or_would_lose_something_is_not_restarted_for_an_upgrade() {
        let bg = BgTask {
            task_id: "t1".into(),
            task_type: "local_bash".into(),
            description: "sleep".into(),
            since: 0,
        };
        let goal = |state| Goal {
            condition: "done".into(),
            state,
            reason: None,
        };
        type Row = Box<dyn Fn(&mut Session)>;
        let rows: Vec<(&str, Row)> = vec![
            ("working", Box::new(|s| s.status = SessionStatus::Working)),
            ("starting", Box::new(|s| s.status = SessionStatus::Starting)),
            (
                "blocked on a question",
                Box::new(|s| {
                    s.status = SessionStatus::Blocked;
                    s.attention = Attention::Blocked;
                }),
            ),
            (
                "a background task",
                Box::new(move |s| s.bg_tasks = vec![bg.clone()]),
            ),
            (
                "a goal set",
                Box::new(move |s| s.goal = Some(goal(GoalState::Active))),
            ),
            (
                "a goal not met",
                Box::new(move |s| s.goal = Some(goal(GoalState::NotMet))),
            ),
        ];
        for (what, change) in rows {
            let mut rig = upgradable(0).await;
            assert!(
                rig.a.restartable(&rig.d, rig.d.cfg.upgrade_idle),
                "{what}: before"
            );
            rig.d.update(SID, |s| change(s)).unwrap();
            rig.a.upgrade_check(&rig.d).await;
            assert_eq!(closed_stdin(&rig), 0, "{what}");
        }
        // an achieved goal is nothing to lose
        let rig = upgradable(0).await;
        rig.d
            .update(SID, |s| s.goal = Some(goal(GoalState::Met)))
            .unwrap();
        assert!(rig.a.restartable(&rig.d, rig.d.cfg.upgrade_idle));

        // what the agent's own lines say: a wakeup asked for, a scheduled task made
        for (tool, input) in [
            (
                "ScheduleWakeup",
                json!({"delaySeconds": 1800, "prompt": "look"}),
            ),
            ("CronCreate", json!({"cron": "0 9 * * *", "prompt": "look"})),
        ] {
            let mut rig = upgradable(0).await;
            let call = json!({"type":"assistant","message":{"id":"m2","content":[
                {"type":"tool_use","id":"toolu_1","name":tool,"input":input}]}});
            let end = json!({"type":"result","subtype":"success","stop_reason":"end_turn"});
            let at = rig.a.recv_end;
            rig.a
                .ingest(&rig.d, at, Bytes::from(format!("{call}\n{end}\n")))
                .await;
            assert_eq!(rig.a.driver.status(), AgentStatus::Idle, "{tool}");
            rig.a.upgrade_check(&rig.d).await;
            assert_eq!(closed_stdin(&rig), 0, "{tool}");
        }
        // a scheduled task made before the daemon restarted is in the saved state
        let mut rig = upgradable(0).await;
        rig.a.cron = true;
        assert!(!rig.a.restartable(&rig.d, rig.d.cfg.upgrade_idle));

        // a turn running, a prompt held, a turn that ended under the threshold ago
        let mut rig = upgradable(0).await;
        let at = rig.a.recv_end;
        let open = json!({"type":"assistant","message":{"id":"m3","content":[{"type":"text","text":"so"}]}});
        rig.a
            .ingest(&rig.d, at, Bytes::from(format!("{open}\n")))
            .await;
        rig.d
            .update(SID, |s| s.status = SessionStatus::Idle)
            .unwrap();
        assert!(
            !rig.a.restartable(&rig.d, rig.d.cfg.upgrade_idle),
            "the driver is in a turn"
        );
        let mut rig = upgradable(0).await;
        rig.a.resend = vec![HeldPrompt {
            text: "later".into(),
            how: PromptHow::Queue,
            queued_at_ms: 0,
            id: None,
        }];
        assert!(
            !rig.a.restartable(&rig.d, rig.d.cfg.upgrade_idle),
            "a prompt waits"
        );
        let mut rig = upgradable(3600).await;
        rig.a.upgrade_check(&rig.d).await;
        assert_eq!(closed_stdin(&rig), 0, "quiet for a moment only");

        // on the installed version already, and an agent that is not Claude
        let mut rig = upgradable(0).await;
        rig.a.version = Some("2.1.331".into());
        rig.a.driver = driver_for(Agent::Claude);
        rig.a.upgrade_check(&rig.d).await;
        assert_eq!(closed_stdin(&rig), 0, "the same version");
        let mut rig = upgradable(0).await;
        rig.a.agent = Agent::Pi;
        rig.a.upgrade_check(&rig.d).await;
        assert_eq!(closed_stdin(&rig), 0, "pi");
    }

    #[tokio::test]
    async fn a_message_the_last_daemon_saved_and_never_handed_over_is_not_received() {
        for asleep in [false, true] {
            let mut rig = Rig::new(Mode::Headless).await;
            rig.row();
            let s = rig.d.session(SID).unwrap();
            let save = |text: &str| rig.d.save_prompt(&s, text, None).unwrap().unwrap();
            let (lost, held) = (save("lost"), save("held"));
            rig.a.resend = vec![HeldPrompt {
                text: "held".into(),
                how: PromptHow::Queue,
                queued_at_ms: 0,
                id: held.echo,
            }];
            rig.a.saved.asleep = asleep;
            rig.a.end_replay(&rig.d).await;
            let status = |id: &str| {
                let row = rig.d.store.read(|c| store_items::get_item(c, SID, id));
                row.unwrap().unwrap().status
            };
            assert_eq!(
                status(&lost.item_id),
                ItemStatus::Failed,
                "asleep: {asleep}"
            );
            assert_eq!(status(&held.item_id), ItemStatus::Pending);
        }
    }

    /// A chat that was starting when the daemon stopped, with a message saved: `reattach` as at the
    /// next start. Taking it up again ends the one before, as another restart does.
    async fn taken_up(d: &Arc<Daemon>) {
        let s = d.session(SID).unwrap();
        let holder = Holder::connect(&d.sessions.dirs, SID).await.unwrap();
        reattach(d, &s, holder).await.unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    fn first_word() -> Value {
        json!({"type": "control_response", "response": {"subtype": "success", "request_id": "init", "response": {}}})
    }

    fn young() -> (Arc<Daemon>, tempfile::TempDir, FakeHolder, Item) {
        let (d, dir) = daemon();
        let fake = FakeHolder::start(&d, SID, false);
        insert_row(
            &d,
            &session_row(SID, Mode::Headless, SessionStatus::Starting),
        );
        let s = d.session(SID).unwrap();
        let row = d.save_prompt(&s, "lost", None).unwrap().unwrap();
        let row = item_of(&d, &row.item_id);
        (d, dir, fake, row)
    }

    fn item_of(d: &Daemon, id: &str) -> Item {
        let got = d.store.read(|c| store_items::get_item(c, SID, id));
        got.unwrap().unwrap()
    }

    /// What a starting process was given may still be read: it is judged a moment after the first
    /// word, not before.
    #[tokio::test]
    async fn a_message_to_a_chat_still_starting_is_judged_after_its_first_word() {
        let (d, _dir, fake, row) = young();
        let status = || item_of(&d, &row.item_id).status;
        taken_up(&d).await;
        tokio::time::sleep(JUDGE * 2).await;
        assert_eq!(status(), ItemStatus::Pending, "it has said nothing");
        fake.says(&first_word());
        tokio::time::sleep(JUDGE / 2).await;
        assert_eq!(status(), ItemStatus::Pending, "it may be about to read");
        tokio::time::sleep(JUDGE).await;
        assert_eq!(status(), ItemStatus::Failed, "it rests and never had it");
    }

    #[tokio::test]
    async fn a_second_restart_does_not_judge_a_chat_still_starting_either() {
        let (d, _dir, fake, row) = young();
        let status = || item_of(&d, &row.item_id).status;
        taken_up(&d).await;
        taken_up(&d).await;
        tokio::time::sleep(JUDGE * 2).await;
        assert_eq!(status(), ItemStatus::Pending, "silent over two restarts");
        fake.says(&first_word());
        tokio::time::sleep(JUDGE / 4).await;
        // and one between its first word and the judgement
        taken_up(&d).await;
        assert_eq!(status(), ItemStatus::Pending);
        tokio::time::sleep(JUDGE * 2).await;
        assert_eq!(status(), ItemStatus::Failed);
    }

    #[tokio::test]
    async fn a_message_a_starting_chat_reads_is_read_once_and_never_judged() {
        let (d, _dir, fake, row) = young();
        let body: Value = serde_json::from_str(row.body.as_deref().unwrap()).unwrap();
        taken_up(&d).await;
        assert_eq!(item_of(&d, &row.item_id).status, ItemStatus::Pending);
        fake.says(&first_word());
        fake.says(&json!({"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": "lost"}]},
            "parent_tool_use_id": null, "uuid": body["echo"], "isReplay": true}));
        tokio::time::sleep(JUDGE * 2).await;
        assert_eq!(item_of(&d, &row.item_id).status, ItemStatus::Completed);
    }

    /// The daemon ended in the middle of a compaction on Haiku with one message in line and one
    /// saved that nobody had: the steps go on, the second is not received, and the first goes out
    /// once, after the last step.
    #[tokio::test]
    async fn a_restart_in_a_compaction_settles_the_lost_message_and_sends_the_held_one_once() {
        let mut rig = Rig::new(Mode::Headless).await;
        rig.row();
        rig.a.live = true;
        let s = rig.d.session(SID).unwrap();
        let save = |text: &str| rig.d.save_prompt(&s, text, None).unwrap().unwrap();
        let (lost, held) = (save("lost"), save("held"));
        rig.a.resend = vec![HeldPrompt {
            text: "held".into(),
            how: PromptHow::Queue,
            queued_at_ms: 0,
            id: held.echo,
        }];
        rig.a.recompact = Some(Recompact {
            step: Step::Effort,
            model: None,
            effort: None,
            command: "/compact".into(),
            id: None,
            resume: false,
            compacted: false,
        });
        rig.a.end_replay(&rig.d).await;
        let step = rig.a.recompact.as_ref().map(|r| r.step);
        assert_eq!(step, Some(Step::Compacting), "the steps go on");
        assert_eq!(rig.item(&lost.item_id).status, ItemStatus::Failed);
        assert_eq!(rig.item(&held.item_id).status, ItemStatus::Pending);
        // what the agent was given, in order, and what its driver keeps for after that turn
        let given = |rig: &Rig| -> Vec<String> {
            let mut all = Vec::new();
            for r in rig.fake.asked() {
                let HolderReq::AgentWrite(b) = r else {
                    continue;
                };
                for l in String::from_utf8(b).unwrap().lines() {
                    let l: Value = serde_json::from_str(l).unwrap();
                    let said = &l["message"]["content"];
                    let said = said.as_str().or_else(|| said[0]["text"].as_str());
                    all.extend(said.filter(|_| l["type"] == "user").map(str::to_owned));
                }
            }
            all.extend(rig.a.driver.held_prompts().into_iter().map(|h| h.text));
            all
        };
        assert_eq!(given(&rig), ["/compact"], "it would run on Haiku");

        rig.a.recompact_step(&rig.d).await;
        assert!(rig.a.recompact.is_none());
        assert_eq!(given(&rig), ["/compact", "held"]);
        assert!(rig.a.resend.is_empty());
        assert_eq!(rig.item(&held.item_id).status, ItemStatus::Pending);
    }

    /// What the agent of `rig` was given: its lines.
    fn given(rig: &Rig) -> String {
        let writes = rig.fake.asked().into_iter().filter_map(|r| match r {
            HolderReq::AgentWrite(b) => Some(b),
            _ => None,
        });
        String::from_utf8(writes.flatten().collect()).unwrap()
    }

    fn stops(rig: &Rig) -> usize {
        given(rig).matches(r#""subtype":"interrupt""#).count()
    }

    /// A Claude chat in a compaction on Haiku whose `step` is written and has not begun: its uuid.
    async fn at_step(step: Step, id: Option<String>) -> (Rig, Value) {
        let mut rig = Rig::new(Mode::Headless).await;
        rig.row();
        rig.a.spawn_process(&rig.d, None).await.unwrap();
        rig.a.live = true;
        says(&mut rig, json!({"type": "control_response", "response": {"subtype": "success", "request_id": "femme-init", "response": {}}})).await;
        let before = match step {
            Step::Restoring => Step::Compacting,
            Step::Compacting => Step::Effort,
            _ => Step::Stopping,
        };
        rig.a.recompact = Some(Recompact {
            step: before,
            model: None,
            effort: Some("high".into()),
            command: "/compact".into(),
            id,
            resume: true,
            compacted: false,
        });
        rig.a.recompact_step(&rig.d).await;
        assert_eq!(rig.a.recompact.as_ref().unwrap().step, step);
        let all = given(&rig);
        let mut lines = all
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap());
        let last = lines.rfind(|v| v["type"] == "user").unwrap();
        (rig, last["uuid"].clone())
    }

    async fn begins(rig: &mut Rig, uuid: &Value) {
        for state in ["queued", "started"] {
            says(
                rig,
                json!({"type": "command_lifecycle", "command_uuid": uuid, "state": state}),
            )
            .await;
        }
    }

    /// Claude begins a turn by itself, and its first block stays open.
    async fn thinks(rig: &mut Rig) {
        let event =
            |e: Value| json!({"type": "stream_event", "event": e, "parent_tool_use_id": null});
        for e in [
            json!({"type": "message_start", "message": {"id": "m1", "model": "claude-haiku-5-5", "usage": {}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "so"}}),
        ] {
            says(rig, event(e)).await;
        }
    }

    /// A turn nobody asked for begins before the `/compact` that is on its way. It is stopped, its
    /// open block is closed by its result, and that does not stop the `/compact`.
    #[tokio::test]
    async fn the_end_of_a_stopped_turn_does_not_stop_the_compaction_after_it() {
        let (mut rig, uuid) = at_step(Step::Compacting, None).await;
        thinks(&mut rig).await;
        assert_eq!(stops(&rig), 1, "it would work on Haiku");
        says(
            &mut rig,
            json!({"type": "result", "subtype": "error_during_execution", "is_error": true}),
        )
        .await;
        assert!(!rig.a.driver.stopping());
        begins(&mut rig, &uuid).await;
        assert_eq!(stops(&rig), 1, "the compaction was stopped");
        assert!(rig.a.recompact.as_ref().unwrap().resume);
    }

    /// Such a turn is stopped by us, and by the user before its end: the work does not go on after the
    /// compaction, also when the end closes an open block.
    #[tokio::test]
    async fn the_end_of_a_stopped_turn_does_not_take_back_the_users_stop() {
        let (mut rig, _) = at_step(Step::Compacting, None).await;
        thinks(&mut rig).await;
        assert!(rig.a.recompact.as_ref().unwrap().resume);
        rig.a.interrupt().await.unwrap();
        assert!(!rig.a.recompact.as_ref().unwrap().resume);
        // Claude closes what is open before the result, in the order of fixtures/claude/interrupt.jsonl
        let block = json!({"type": "thinking", "thinking": "so"});
        let of = |role: &str, block: Value| json!({"type": role, "message": {"id": "m1", "role": role, "content": [block]}, "parent_tool_use_id": null});
        let text = json!({"type": "text", "text": "[Request interrupted by user]"});
        let stop = json!({"type": "content_block_stop", "index": 0});
        for line in [
            of("assistant", block),
            of("user", text),
            json!({"type": "stream_event", "event": stop, "parent_tool_use_id": null}),
        ] {
            says(&mut rig, line).await;
            assert!(rig.a.turn && !rig.a.recompact.as_ref().unwrap().resume);
        }
        says(
            &mut rig,
            json!({"type": "result", "subtype": "error_during_execution", "is_error": true}),
        )
        .await;
        assert!(!rig.a.recompact.as_ref().unwrap().resume);
    }

    /// The user's stop while a step's command is on its way: the work does not go on afterwards,
    /// and the step runs. Their own `/compact` is theirs to stop, and so is a step that runs.
    #[tokio::test]
    async fn a_stop_between_the_steps_of_a_compaction_leaves_the_way_back() {
        for (step, id, before) in [
            (Step::Effort, None, 0),
            (Step::Compacting, None, 0),
            (Step::Compacting, Some("mine".to_owned()), 1),
            (Step::Restoring, None, 0),
        ] {
            let (mut rig, uuid) = at_step(step, id).await;
            rig.a.interrupt().await.unwrap();
            assert!(!rig.a.recompact.as_ref().unwrap().resume);
            begins(&mut rig, &uuid).await;
            assert_eq!(stops(&rig), before, "{step:?}");
            rig.a.interrupt().await.unwrap();
            assert_eq!(stops(&rig), before + 1, "{step:?} runs");
        }
    }

    #[tokio::test]
    async fn a_prompt_the_dead_agent_dropped_is_forgotten_when_the_terminal_takes_over() {
        let mut rig = Rig::new(Mode::Headless).await;
        rig.row();
        rig.a.spawn_process(&rig.d, None).await.unwrap();
        // the agent has not answered `initialize`: the driver holds the prompt back
        rig.a
            .prompt(&rig.d, "second", PromptHow::Queue, None)
            .await
            .unwrap();
        assert_eq!(rig.a.driver.held_prompts().len(), 1);
        // it dies: the prompt is dropped and kept for the restart, two seconds away
        rig.a.agent_exited(&rig.d, -9).await;
        let kept: Vec<_> = rig.a.resend.iter().map(|h| h.text.as_str()).collect();
        assert_eq!(kept, ["second"]);
        assert!(rig.a.restart_at.is_some());

        // the terminal takes over before it: there is no next headless process for it
        let (reply, mut answer) = oneshot::channel();
        rig.a.takeover(&rig.d, Mode::Tui, reply).await;
        assert_eq!(answer.try_recv().unwrap(), Ok(()));
        assert!(rig.a.resend.is_empty());
        assert!(rig.a.restart_at.is_none());
        let state = rig.d.store.read(|c| sessions::agent_state(c, SID));
        let saved: Saved = serde_json::from_str(&state.unwrap().unwrap().1).unwrap();
        assert!(
            saved.held.is_empty(),
            "nothing is saved for a restart either"
        );
    }

    #[tokio::test]
    async fn a_lost_exit_of_the_agent_is_taken_from_the_holders_report_when_events_were_missed() {
        use broadcast::error::RecvError;
        let mut rig = Rig::new(Mode::Headless).await;
        rig.row();
        rig.a.spawn_process(&rig.d, None).await.unwrap();
        let (reply, mut answer) = oneshot::channel();
        rig.a.takeover(&rig.d, Mode::Tui, reply).await;
        assert!(matches!(rig.a.machine.phase, Phase::StoppingAgent { .. }));

        // events were missed, but the holder still has the agent: nothing to take
        rig.a.on_holder(&rig.d, Err(RecvError::Lagged(300))).await;
        assert!(matches!(rig.a.machine.phase, Phase::StoppingAgent { .. }));
        // it is gone, and the event that said so was among them
        rig.fake.info.lock().unwrap().agent = Some(agent(false, Some(0)));
        rig.a.on_holder(&rig.d, Err(RecvError::Lagged(300))).await;
        assert_eq!(rig.a.machine.phase, Phase::Tui);
        assert_eq!(
            answer.try_recv().unwrap(),
            Ok(()),
            "the takeover is through"
        );
    }

    #[tokio::test]
    async fn a_lost_exit_of_the_terminal_is_taken_from_the_holders_report_when_events_were_missed()
    {
        use broadcast::error::RecvError;
        let mut rig = Rig::new(Mode::Tui).await;
        rig.row();
        {
            let mut info = rig.fake.info.lock().unwrap();
            info.agent = None;
            info.panes = vec![HolderPane {
                no: MAIN,
                pid: 2,
                alive: false,
                exit: Some(0),
                cols: 80,
                rows: 24,
                title: String::new(),
            }];
        }
        rig.a.on_holder(&rig.d, Err(RecvError::Lagged(300))).await;
        assert_eq!(rig.a.machine.phase, Phase::Headless, "the terminal ended");
        assert!(rig.a.live, "the agent runs headless again");
        assert!(rig
            .fake
            .asked()
            .iter()
            .any(|r| matches!(r, HolderReq::SpawnAgent { .. })));
    }

    #[tokio::test]
    async fn a_headless_session_the_daemon_cannot_reattach_is_marked_interrupted() {
        let (d, _dir) = daemon();
        let (broken, healthy) = (Id(8), Id(9));
        for sid in [broken, healthy] {
            insert_row(
                &d,
                &session_row(sid, Mode::Headless, SessionStatus::Working),
            );
        }
        // the first answers its hello and then refuses connections: its spool cannot be read
        let _first = FakeHolder::start(&d, broken, true);
        let _second = FakeHolder::start(&d, healthy, false);
        d.reconcile().await;

        let row = d.session(broken).unwrap();
        assert_eq!(
            (row.status, row.attention),
            (SessionStatus::Interrupted, Attention::None)
        );
        assert!(d.sessions.head(broken).is_none(), "no actor drives it");
        assert!(
            d.sessions.head(healthy).is_some(),
            "the other is reattached as usual"
        );
        assert_ne!(
            d.session(healthy).unwrap().status,
            SessionStatus::Interrupted
        );
    }

    #[test]
    fn the_screen_shows_what_an_open_item_has_streamed_so_far() {
        let mut open = item(ItemKind::AssistantMessage, ItemStatus::InProgress, "");
        open.item_id = "m1:0".into();
        let items = vec![
            (
                item(ItemKind::UserMessage, ItemStatus::Completed, "hi"),
                json!({"text": "hi"}),
            ),
            (open, Value::Null),
        ];
        let streams = HashMap::from([("m1:0".to_string(), "tick 1\ntick 2".to_string())]);
        assert_eq!(render(&items, &streams), "> hi\ntick 1\ntick 2\n");
    }

    #[test]
    fn a_body_past_the_blob_cap_is_stored_cut_with_its_marker_and_a_replay_leaves_it_as_it_is() {
        let (store, sid) = store_with_session();
        let huge = json!({"text": "x".repeat(store_items::BLOB_MAX + 10_000)});
        let write = || {
            vec![Put::Done(new_item(
                sid,
                "m1".into(),
                ItemKind::AssistantMessage,
                ItemStatus::Completed,
                Some(&huge),
                2,
            ))]
        };
        let stored = apply_puts(&store, sid, write());
        assert_eq!(stored.len(), 1);
        let hash = stored[0].blob_hash.expect("a blob");
        let blob = String::from_utf8(store.get_blob(&hash).unwrap().unwrap()).unwrap();
        assert!(blob.ends_with(store_items::TRUNCATED), "cut, and says so");
        assert!(
            blob.len() <= store_items::BLOB_MAX && blob.len() > store_items::BLOB_MAX - 100,
            "cut at the cap: {} bytes",
            blob.len()
        );
        // Replayed, it is the same text again. (It is written again, as `same` says it must be
        // for a body past the cap: that is not asserted, only that nothing else changes.)
        let again = apply_puts(&store, sid, write());
        assert!(again.iter().all(|i| i.blob_hash == Some(hash)));
        let after = store
            .read(|c| store_items::get_item(c, sid, "m1"))
            .unwrap()
            .unwrap();
        assert_eq!((after.blob_hash, after.ts), (Some(hash), 2));
    }

    /// Chat `SID`, called `fix-ci` and started by chat `parent`, and chat `BOSS` with the handle
    /// `boss01`; `org` says who they are. The pushes come out of the receiver.
    async fn org_rig(
        parent: Option<Sid>,
        org: impl FnOnce(&mut crate::org::State),
    ) -> (Rig, std::sync::mpsc::Receiver<Value>) {
        let (base, rx) = crate::notify::tests::stub();
        let made = daemon_with(|c| {
            c.ntfy_topic = "owner".into();
            c.ntfy_url = base;
        });
        let rig = Rig::over(Mode::Headless, made).await;
        let row = |sid, handle: &str, label: &str| Session {
            handle: handle.into(),
            label: Some(label.into()),
            ..session_row(sid, Mode::Headless, SessionStatus::Idle)
        };
        let chat = Session {
            parent,
            ..row(SID, "work01", "fix-ci")
        };
        insert_row(&rig.d, &chat);
        insert_row(&rig.d, &row(BOSS, "boss01", "FEMME"));
        rig.d.org.change(org);
        (rig, rx)
    }

    const BOSS: Sid = Id(8);

    /// The chat reads `asked` and answers it: what the phone is told, if anything.
    async fn told(
        rig: &mut Rig,
        rx: &std::sync::mpsc::Receiver<Value>,
        asked: &str,
    ) -> Option<String> {
        answers(rig, rx, asked, "done").await
    }

    /// [`told`] of a chat that answers `answer`.
    async fn answers(
        rig: &mut Rig,
        rx: &std::sync::mpsc::Receiver<Value>,
        asked: &str,
        answer: &str,
    ) -> Option<String> {
        let uuid = format!("u{}", rig.a.recv_end);
        reads(rig, rx, &uuid, asked, answer).await
    }

    /// The chat reads `asked`, which FEMME wrote itself, and answers `answer`.
    async fn goes_on(
        rig: &mut Rig,
        rx: &std::sync::mpsc::Receiver<Value>,
        asked: &str,
        answer: &str,
    ) -> Option<String> {
        reads(rig, rx, &sent::our_id(), asked, answer).await
    }

    async fn reads(
        rig: &mut Rig,
        rx: &std::sync::mpsc::Receiver<Value>,
        uuid: &str,
        asked: &str,
        answer: &str,
    ) -> Option<String> {
        let at = rig.a.recv_end;
        let id = format!("m{at}");
        let read = json!({"type": "user", "isReplay": true, "uuid": uuid,
            "message": {"role": "user", "content": asked}});
        let lines = format!("{read}\n{}", turn_lines(&id, answer));
        rig.a.ingest(&rig.d, at, Bytes::from(lines)).await;
        pushed(rx)
    }

    fn pushed(rx: &std::sync::mpsc::Receiver<Value>) -> Option<String> {
        let push = rx.recv_timeout(Duration::from_millis(700)).ok()?;
        Some(push["message"].as_str().unwrap().to_owned())
    }

    fn seat(st: &mut crate::org::State, sid: Sid) {
        let p = st.people.iter_mut().find(|p| p.id == "femme").unwrap();
        p.seats[0].sid = Some(sid);
    }

    /// Every account is out: the phone hears it once, whatever else is sent then, and once more when a
    /// message of the user's own goes on. Of other chats' messages it hears nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_outage_is_told_once_and_that_it_is_over() {
        const PEER: &str =
            "[from FEMME chat peer01; answer with: femmed send peer01 \"<text>\"]\nnews";
        for (texts, over) in [(["A", PEER, "C"], true), ([PEER; 3], false)] {
            let (base, rx) = crate::notify::tests::stub();
            let made = daemon_with(|c| {
                c.ntfy_topic = "owner".into();
                c.ntfy_url = base;
            });
            let rig = codex_over(Rig::over(Mode::Headless, made).await).await;
            let mut rig = all_out_with(rig, texts).await;
            let told = pushed(&rx).unwrap();
            assert!(told.starts_with("Every account is out of usage"), "{told}");
            send(&mut rig, PEER).await;
            rig.a.account_sync(&rig.d).await;
            assert_eq!(
                pushed(&rx),
                None,
                "told already, and no turn failed for good"
            );
            has_room(&mut rig, 2);
            rig.a.account_sync(&rig.d).await;
            let told = pushed(&rx);
            assert_eq!(told.is_some_and(|t| t.contains("your message")), over);
            assert_eq!(pushed(&rx), None);
            // the limit's failures were told to nobody, so this is the first one
            codex_turn(&mut rig, "turn/started", "inProgress").await;
            codex_turn(&mut rig, "turn/completed", "failed").await;
            let told = pushed(&rx);
            assert!(told.is_some_and(|t| t.starts_with("failed")));
        }
    }

    /// A switch that is refused before it begins, while the turn's end is still being read: the failure is
    /// told once, not by the refusal and by the chat's row.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_switch_refused_at_once_is_told_once() {
        const PEER: &str =
            "[from FEMME chat peer01; answer with: femmed send peer01 \"<text>\"]\nnews";
        for texts in [&["A"][..], &["A", "B"], &[PEER]] {
            let (base, rx) = crate::notify::tests::stub();
            let made = daemon_with(|c| {
                c.ntfy_topic = "owner".into();
                c.ntfy_url = base;
            });
            let mut rig = codex_over(Rig::over(Mode::Headless, made).await).await;
            // a process of an older FEMME is given no account
            rig.a.saved.codex = Default::default();
            for text in texts {
                send(&mut rig, text).await;
            }
            codex_turn(&mut rig, "turn/started", "inProgress").await;
            limit(&mut rig).await;
            assert!(lines(&rig).contains("was not sent again"));
            assert!(pushed(&rx).is_some_and(|t| t.starts_with("failed")));
            assert_eq!(pushed(&rx), None, "{texts:?}");
            // the next turn's failure is another one
            if texts.len() == 1 {
                send(&mut rig, "again").await;
            }
            codex_turn(&mut rig, "turn/started", "inProgress").await;
            codex_turn(&mut rig, "turn/completed", "failed").await;
            assert!(pushed(&rx).is_some_and(|t| t.starts_with("failed")));
            assert_eq!(pushed(&rx), None, "{texts:?}");
        }
    }

    /// A chat that crashed while its messages waited does not keep the outage open: the next one is told.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_crashed_chat_holds_no_outage_open() {
        for (status, told) in [(SessionStatus::Idle, false), (SessionStatus::Crashed, true)] {
            let (base, rx) = crate::notify::tests::stub();
            let made = daemon_with(|c| {
                c.ntfy_topic = "owner".into();
                c.ntfy_url = base;
            });
            let rig = codex_over(Rig::over(Mode::Headless, made).await).await;
            let other = Session {
                handle: "other1".into(),
                ..session_row(BOSS, Mode::Headless, status)
            };
            insert_row(&rig.d, &other);
            rig.d.codex_accounts.still_out(BOSS);
            let _rig = all_out_with(rig, ["A", "B", "C"]).await;
            assert_eq!(pushed(&rx).is_some(), told, "{status:?}");
        }
    }

    /// A message that was to go again on another account and does not is told as failed after all.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_message_that_is_given_up_is_told() {
        for silent in [false, true] {
            let (base, rx) = crate::notify::tests::stub();
            let made = daemon_with(|c| {
                c.ntfy_topic = "owner".into();
                c.ntfy_url = base;
            });
            let mut rig = codex_over(Rig::over(Mode::Headless, made).await).await;
            send(&mut rig, "A").await;
            codex_turn(&mut rig, "turn/started", "inProgress").await;
            limit(&mut rig).await;
            let request = open(&rig).unwrap();
            assert_eq!(pushed(&rx), None, "it may still go");
            if silent {
                rig.a.account_overdue(&rig.d).await;
            } else {
                codex_answers(&mut rig, request, false).await;
            }
            assert!(pushed(&rx).is_some_and(|t| t.starts_with("failed")));
            assert_eq!(pushed(&rx), None);
        }
    }

    /// A turn that failed while no daemon was there is as failed as any other.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_failure_while_the_daemon_was_away_is_told_as_one() {
        let (mut rig, rx) = org_rig(None, |_| ()).await;
        let failed = json!({"type": "result", "subtype": "error_during_execution",
            "is_error": true, "result": "it broke", "duration_ms": 5});
        let told = away(&mut rig, &rx, "fix it", &format!("{failed}\n")).await;
        assert_eq!(told.as_deref(), Some("failed (fix-ci)"));
    }

    /// Chat `sid` can be written to.
    fn with_pane(rig: &Rig, sid: Sid) {
        rig.d
            .write(|tx, _| {
                tx.upsert_pane(&femme_proto::state::Pane {
                    id: femme_proto::PaneId { sid, no: MAIN },
                    rev: 0,
                    kind: femme_proto::state::PaneKind::Agent,
                    title: String::new(),
                })
            })
            .unwrap();
    }

    /// Its manager cannot be reached: the phone hears of the failure, wherever the worker is by the time
    /// that is known, unless the user has looked at it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_failure_no_manager_takes_is_pushed() {
        use {Attention as A, SessionStatus as S};
        let failed = Some("failed (fix-ci)".to_owned());
        for (row, out, told) in [
            (Some((S::Idle, A::Done)), false, &failed),
            (Some((S::Working, A::None)), false, &failed),
            (Some((S::Starting, A::None)), false, &failed),
            (Some((S::Idle, A::None)), false, &None),
            // the manager waits for an account too, and nobody knows until when
            (None, true, &failed),
        ] {
            let (mut rig, rx) = org_rig(None, |st| {
                seat(st, BOSS);
                st.filed.insert(SID, "femme".into());
            })
            .await;
            let d = Arc::downgrade(&rig.d);
            let on = move |_: String, _, _| {
                let Some((status, attention)) = row else {
                    return Ok(());
                };
                let d = d.upgrade().unwrap();
                d.update(SID, |s| (s.status, s.attention) = (status, attention))
                    .unwrap();
                Err(CoreError::NotFound)
            };
            let boss = Head::stand_in(on, || Ok(()), Default::default(), Default::default());
            rig.d.sessions.set_head(BOSS, boss);
            with_pane(&rig, BOSS);
            if out {
                rig.d.codex_accounts.still_out(BOSS);
            }
            let peer =
                "[from FEMME chat boss01; answer with: femmed send boss01 \"<text>\"]\nfix it";
            let asked = json!({"type": "user", "isReplay": true, "uuid": "u1",
                "message": {"role": "user", "content": peer}});
            let end = json!({"type": "result", "subtype": "error_during_execution",
                "is_error": true, "result": "it broke", "duration_ms": 5});
            restarted(&mut rig).await;
            let at = rig.a.recv_end;
            let lines = Bytes::from(format!("{asked}\n{end}\n"));
            rig.a.ingest(&rig.d, at, lines).await;
            assert_eq!(&pushed(&rx), told, "{row:?}");
            if row.is_some_and(|r| r.0 == S::Working) {
                // what it does next is news of its own
                rig.d.notifier.attention(SID, "fix-ci", A::Done);
                assert_eq!(pushed(&rx).as_deref(), Some("finished (fix-ci)"));
            }
        }
    }

    /// The daemon ends while a message waits for a switch, or the chat gives up while some wait for an
    /// account: they are lost, and the phone hears it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_message_lost_with_the_daemon_or_its_chat_is_told() {
        const PEER: &str =
            "[from FEMME chat peer01; answer with: femmed send peer01 \"<text>\"]\nnews";
        let rig_and_pushes = || async {
            let (base, rx) = crate::notify::tests::stub();
            let made = daemon_with(|c| {
                c.ntfy_topic = "owner".into();
                c.ntfy_url = base;
            });
            (codex_over(Rig::over(Mode::Headless, made).await).await, rx)
        };
        let failed = |t: Option<String>| t.is_some_and(|t| t.starts_with("failed"));
        let (mut rig, rx) = rig_and_pushes().await;
        send(&mut rig, "A").await;
        codex_turn(&mut rig, "turn/started", "inProgress").await;
        limit(&mut rig).await;
        assert_eq!(pushed(&rx), None, "it may still go");
        rig.a.account_cut_off(&rig.d);
        assert_eq!(pushed(&rx), None, "the same daemon still knows it");
        rig.a.saved = serde_json::from_str(&rig.a.saved.json()).unwrap();
        (rig.a.recover, rig.a.driver) = (None, attached(1));
        for told in [true, false] {
            rig.a.end_replay(&rig.d).await;
            assert_eq!(failed(pushed(&rx)), told, "once");
        }
        assert!(lines(&rig).contains("send the message again"));

        for texts in [["A", PEER, "C"], [PEER; 3]] {
            let (rig, rx) = rig_and_pushes().await;
            let mut rig = all_out_with(rig, texts).await;
            assert!(pushed(&rx).unwrap().starts_with("Every account"));
            rig.a.fail(&rig.d, "Codex does not start").await;
            assert!(failed(pushed(&rx)));
        }
    }

    /// The worker cannot tell its manager that it failed: FEMME does, and the phone hears nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_managers_chat_reads_that_its_worker_failed() {
        let (mut rig, rx) = org_rig(None, |st| {
            seat(st, BOSS);
            st.filed.insert(SID, "femme".into());
        })
        .await;
        let read = Arc::new(std::sync::Mutex::new(Vec::new()));
        let on = {
            let read = read.clone();
            move |text: String, _, _| {
                read.lock().unwrap().push(text);
                Ok(())
            }
        };
        let boss = Head::stand_in(on, || Ok(()), Default::default(), Default::default());
        rig.d.sessions.set_head(BOSS, boss);
        with_pane(&rig, BOSS);
        let peer = "[from FEMME chat boss01 \"FEMME\"; answer with: femmed send boss01 \"<text>\"]\nfix it";
        // the user hears of their own; their manager does not know of it by that
        let own = Some("failed (fix-ci)".to_owned());
        for (text, told) in [("and?", own), (peer, None), (peer, None)] {
            restarted(&mut rig).await;
            let at = rig.a.recv_end;
            let asked = json!({"type": "user", "isReplay": true, "uuid": format!("u{at}"),
                "message": {"role": "user", "content": text}});
            let failed = json!({"type": "result", "subtype": "error_during_execution",
                "is_error": true, "result": "it broke", "duration_ms": 5});
            let lines = Bytes::from(format!("{asked}\n{failed}\n"));
            rig.a.ingest(&rig.d, at, lines).await;
            assert_eq!(pushed(&rx), told);
        }
        let read = read.lock().unwrap();
        assert_eq!(read.len(), 1, "{read:?}");
        assert!(read[0].starts_with("(FEMME: your worker fix-ci (work01) could not go on"));
    }

    /// A worker at its limit: whoever writes to it, the phone hears of it once, and not that it finished.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_chat_that_goes_on_failing_is_told_once() {
        async fn fails(rig: &mut Rig, asked: &str) {
            let at = rig.a.recv_end;
            let read = json!({"type": "user", "isReplay": true, "uuid": format!("u{at}"),
                "message": {"role": "user", "content": asked}});
            let failed = json!({"type": "result", "subtype": "error_during_execution",
                "is_error": true, "result": "limit", "duration_ms": 5});
            let lines = Bytes::from(format!("{read}\n{failed}\n"));
            rig.a.ingest(&rig.d, at, lines).await;
        }
        let (mut rig, rx) = org_rig(None, |st| {
            seat(st, BOSS);
            st.filed.insert(SID, "femme".into());
        })
        .await;
        let boss = "[from FEMME chat boss01 \"FEMME\"; answer with: femmed send boss01 \"<text>\"]\nfix it";
        let peer = "[from FEMME chat peer01; answer with: femmed send peer01 \"<text>\"]\nnews";
        let failed = Some("failed (fix-ci)".to_owned());
        // each as far from the one before as the phone's pause between two pushes
        for (asked, told) in [
            (boss, &failed),
            (boss, &None),
            (peer, &None),
            ("and?", &failed),
        ] {
            restarted(&mut rig).await;
            fails(&mut rig, asked).await;
            assert_eq!(&pushed(&rx), told, "{asked}");
        }
        restarted(&mut rig).await;
        answers(&mut rig, &rx, boss, "done").await;
        restarted(&mut rig).await;
        fails(&mut rig, peer).await;
        assert_eq!(pushed(&rx), failed, "it had worked in between");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_workers_finished_is_its_managers_news() {
        let (mut rig, rx) = org_rig(None, |st| {
            seat(st, BOSS);
            st.filed.insert(SID, "femme".into());
        })
        .await;
        let boss = "[from FEMME chat boss01 \"FEMME\"; answer with: femmed send boss01 \"<text>\"]\nfix it";
        let peer =
            "[from FEMME chat peer01; answer with: femmed send peer01 \"<text>\"]\nthe answer";
        let finished = Some("finished (fix-ci)".to_owned());

        assert_eq!(
            told(&mut rig, &rx, boss).await,
            None,
            "the manager tells the user"
        );
        assert_eq!(
            told(&mut rig, &rx, peer).await,
            None,
            "still the manager's work"
        );
        assert_eq!(
            told(&mut rig, &rx, "and the docs?").await,
            finished,
            "the user's own"
        );
        assert_eq!(
            told(&mut rig, &rx, peer).await,
            finished,
            "still the user's work"
        );
        assert_eq!(told(&mut rig, &rx, boss).await, None);

        // what needs the user goes out all the same
        rig.a
            .update(&rig.d, Some("Which?"), |s| s.attention = Attention::Blocked);
        assert_eq!(pushed(&rx).as_deref(), Some("needs you: Which?"));
        rig.a
            .update(&rig.d, None, |s| s.attention = Attention::None);
        rig.a.ending = Ending::Asks;
        rig.a
            .update(&rig.d, None, |s| s.attention = Attention::Done);
        assert_eq!(pushed(&rx).as_deref(), Some("asks you (fix-ci)"));

        // not a turn that may have asked, nor a question of a turn that wrote to its manager
        let mut ends = |ending, wrote: Option<(&str, Sid)>| {
            rig.a
                .update(&rig.d, None, |s| s.attention = Attention::None);
            // the user looks in between, or a second question within the hour is not pushed
            rig.d.notifier.answered(SID);
            if let Some(from) = wrote {
                crate::org::waiting::wrote(&rig.d, from.0, from.1);
            }
            rig.a.ending = ending;
            rig.a
                .update(&rig.d, None, |s| s.attention = Attention::Done);
            pushed(&rx)
        };
        assert_eq!(ends(Ending::Unsure, None), None);
        assert_eq!(
            ends(Ending::Unread, None),
            finished,
            "the router was silent"
        );
        let asks = Some("asks you (fix-ci)".to_owned());
        assert_eq!(
            ends(Ending::Asks, Some((peer, BOSS))),
            asks,
            "another chat's"
        );
        let own = "[from FEMME chat work01 \"fix-ci\"; answer with: femmed send work01 \"<text>\"]\nA or B?";
        let to_peer = ends(Ending::Asks, Some((own, Id(77))));
        assert_eq!(to_peer, asks, "to a chat that is not its manager");
        assert_eq!(ends(Ending::Asks, Some((own, BOSS))), None);

        // the next turn wrote to nobody, and in the user's own work both go out
        assert_eq!(told(&mut rig, &rx, boss).await, None);
        assert!(!rig.d.wrote.lock().unwrap().contains_key("work01"));
        let own_work = answers(&mut rig, &rx, "and the docs?", "Shall I push it?").await;
        assert_eq!(own_work, finished, "it may ask");
        crate::org::waiting::wrote(&rig.d, own, BOSS);
        rig.a
            .update(&rig.d, None, |s| s.attention = Attention::None);
        rig.a.ending = Ending::Asks;
        rig.a
            .update(&rig.d, None, |s| s.attention = Attention::Done);
        assert_eq!(pushed(&rx), asks);
    }

    /// The next daemon takes the chat over: it knows only what is saved.
    async fn restarted(rig: &mut Rig) {
        (rig.a.waiting, rig.a.ending) = (Default::default(), Ending::Finished);
        rig.a.end_replay(&rig.d).await;
    }

    /// A turn that runs from its message to its end while no daemon is there: what the next one tells
    /// the phone.
    async fn while_away(
        rig: &mut Rig,
        rx: &std::sync::mpsc::Receiver<Value>,
        asked: &str,
        answer: &str,
    ) -> Option<String> {
        let turn = turn_lines(&format!("m{}", rig.a.recv_end), answer);
        away(rig, rx, asked, &turn).await
    }

    /// [`while_away`] of a turn whose lines are `turn`.
    async fn away(
        rig: &mut Rig,
        rx: &std::sync::mpsc::Receiver<Value>,
        asked: &str,
        turn: &str,
    ) -> Option<String> {
        rig.d
            .update(SID, |s| {
                (s.status, s.attention) = (SessionStatus::Working, Attention::None);
            })
            .unwrap();
        // the next daemon has told the phone nothing yet
        rig.d.notifier.attention(SID, "", Attention::None);
        (rig.a.waiting, rig.a.ending) = (Default::default(), Ending::Finished);
        let at = rig.a.recv_end;
        let read = json!({"type": "user", "isReplay": true, "uuid": format!("u{at}"),
            "message": {"role": "user", "content": asked}});
        let lines = format!("{read}\n{turn}");
        rig.a.replay_until = Some(at + lines.len() as u64);
        rig.a.ingest(&rig.d, at, Bytes::from(lines)).await;
        rig.a.replay_check(&rig.d).await;
        assert!(rig.a.replay_until.is_none(), "the replay is through");
        pushed(rx)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_a_worker_did_while_the_daemon_was_away_is_told_as_if_it_had_been_there() {
        let peer =
            "[from FEMME chat peer01; answer with: femmed send peer01 \"<text>\"]\nthe answer";
        let boss = "[from FEMME chat boss01; answer with: femmed send boss01 \"<text>\"]\nfix it";
        let finished = Some("finished (fix-ci)".to_owned());
        let worker = |st: &mut crate::org::State| {
            seat(st, BOSS);
            st.filed.insert(SID, "femme".into());
        };
        let (mut rig, rx) = org_rig(None, worker).await;
        assert_eq!(told(&mut rig, &rx, boss).await, None);
        assert_eq!(while_away(&mut rig, &rx, peer, "done").await, None);
        let asks = while_away(&mut rig, &rx, peer, "Shall I push it?").await;
        assert_eq!(asks, finished, "no router: it may ask");
        assert!(rig.a.waiting.manager());
        let own = while_away(&mut rig, &rx, "and the docs?", "done").await;
        assert!(!rig.a.waiting.manager());
        assert_eq!(own, finished, "the user's own words");
        assert_eq!(while_away(&mut rig, &rx, boss, "done").await, None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_restart_in_a_managers_turn_does_not_hide_who_began_it() {
        let report =
            "[from FEMME chat work02; answer with: femmed send work02 \"<text>\"]\nit is out";
        let finished = Some("finished (fix-ci)".to_owned());
        let (mut rig, rx) = org_rig(None, |st| seat(st, SID)).await;
        assert_eq!(
            told(&mut rig, &rx, report).await,
            finished,
            "the hour's one"
        );

        // the lines of a turn before the restart and after it
        async fn over(
            rig: &mut Rig,
            rx: &std::sync::mpsc::Receiver<Value>,
            before: &[&str],
        ) -> Option<String> {
            for text in before {
                let at = rig.a.recv_end;
                let read = json!({"type": "user", "isReplay": true, "uuid": format!("u{at}"),
                    "message": {"role": "user", "content": text}});
                rig.a
                    .ingest(&rig.d, at, Bytes::from(format!("{read}\n")))
                    .await;
            }
            let at = rig.a.recv_end;
            let lines = turn_lines(&format!("m{at}"), "done");
            let (says, ends) = lines.split_once('\n').unwrap();
            rig.a
                .ingest(&rig.d, at, Bytes::from(format!("{says}\n")))
                .await;
            restarted(rig).await;
            let at = rig.a.recv_end;
            rig.a.ingest(&rig.d, at, Bytes::from(ends.to_owned())).await;
            pushed(rx)
        }
        assert_eq!(over(&mut rig, &rx, &[report]).await, None);
        assert_eq!(over(&mut rig, &rx, &["and the docs?"]).await, finished);
        assert_eq!(over(&mut rig, &rx, &[]).await, finished, "not known");
        // two of the user's wait behind a turn and begin the next two, whatever is read in those
        let queued = [report, "the docs", "and the site"];
        assert_eq!(over(&mut rig, &rx, &queued).await, finished);
        assert_eq!(over(&mut rig, &rx, &[]).await, finished, "the docs");
        assert_eq!(over(&mut rig, &rx, &[report]).await, finished, "the site");
        // the report may have waited too; after that turn nothing does
        assert_eq!(over(&mut rig, &rx, &[]).await, finished);
        assert_eq!(over(&mut rig, &rx, &[report]).await, None);
        // at rest over the restart: what comes next is known
        restarted(&mut rig).await;
        assert_eq!(told(&mut rig, &rx, report).await, None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_restart_does_not_make_a_worker_the_users() {
        let peer =
            "[from FEMME chat peer01; answer with: femmed send peer01 \"<text>\"]\nthe answer";
        let boss = "[from FEMME chat boss01; answer with: femmed send boss01 \"<text>\"]\nfix it";
        let finished = Some("finished (fix-ci)".to_owned());
        let worker = |st: &mut crate::org::State| {
            seat(st, BOSS);
            st.filed.insert(SID, "femme".into());
        };
        let (mut rig, rx) = org_rig(None, worker).await;
        assert_eq!(told(&mut rig, &rx, boss).await, None);
        restarted(&mut rig).await;
        assert_eq!(told(&mut rig, &rx, peer).await, None, "the manager's work");

        // what may be a question still comes through while the router is silent, and so does a turn
        // that fails
        restarted(&mut rig).await;
        let asks = answers(&mut rig, &rx, peer, "Shall I push it?").await;
        assert_eq!(asks, finished, "it may ask");
        restarted(&mut rig).await;
        let failed = json!({"type": "result", "subtype": "error_during_execution",
            "is_error": true, "result": "it broke", "duration_ms": 5});
        let read = json!({"type": "user", "isReplay": true, "uuid": "u-failed",
            "message": {"role": "user", "content": peer}});
        let at = rig.a.recv_end;
        let lines = Bytes::from(format!("{read}\n{failed}\n"));
        rig.a.ingest(&rig.d, at, lines).await;
        assert!(pushed(&rx).is_some(), "a failed turn");
        restarted(&mut rig).await;
        assert_eq!(told(&mut rig, &rx, peer).await, finished, "it had failed");

        // what the user asked for stays the user's
        assert_eq!(told(&mut rig, &rx, boss).await, None);
        assert_eq!(told(&mut rig, &rx, "and the docs?").await, finished);
        restarted(&mut rig).await;
        assert_eq!(told(&mut rig, &rx, peer).await, finished);

        // the task a chat was started with has no sender in it
        let (mut rig, rx) = org_rig(Some(BOSS), |st| seat(st, BOSS)).await;
        assert_eq!(told(&mut rig, &rx, "Build the thing.").await, None);
        restarted(&mut rig).await;
        assert_eq!(told(&mut rig, &rx, peer).await, None);
    }

    /// A message the user sent before an offer to move, and the agent read after it: once it is
    /// answered, a `go` of theirs is for what the agent said to it.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_the_agent_reads_after_an_offer_closes_it_for_words() {
        let peer = "[from FEMME chat peer01; answer with: femmed send peer01 \"<text>\"]\nnews";
        // the app puts the last one behind a message whose effort suggestion was taken
        let all = [
            ("and the docs?", true),
            (peer, false),
            ("/effort medium", false),
        ];
        for (text, closed) in all {
            let (mut rig, rx) = org_rig(None, |_| {}).await;
            let offer = json!({"from": SID.to_string(), "to": "desk", "why": "it is theirs"});
            let (status, _) =
                crate::org::call(&rig.d, "POST", "/api/org/move", &offer.to_string()).await;
            assert_eq!(status, 200);
            // the turn of the offer ends
            told(&mut rig, &rx, peer).await;
            assert!(crate::org::word::open(&rig.d, SID).is_some());
            tokio::time::sleep(Duration::from_millis(5)).await;
            told(&mut rig, &rx, text).await;
            let open = crate::org::word::open(&rig.d, SID);
            assert_eq!(open.is_none(), closed, "{text}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_question_that_waits_is_answered_by_the_users_words_alone() {
        let peer = "[from FEMME chat peer01; answer with: femmed send peer01 \"<text>\"]\nnews";
        for (text, goes_out) in [("yes, push it", false), (peer, true)] {
            let (mut rig, rx) = org_rig(None, |_| {}).await;
            let here = &rig.d.notifier.here;
            let now = std::time::Instant::now();
            let shows = json!({"sid": SID.to_string(), "front": true});
            here.came(7);
            here.says(7, serde_json::from_value(shows).unwrap(), now);
            here.wrote(7, SID, now);
            rig.a.ending = Ending::Asks;
            rig.a
                .update(&rig.d, None, |s| s.attention = Attention::Done);
            assert_eq!(pushed(&rx), None, "it waits");
            told(&mut rig, &rx, text).await;
            // they leave
            rig.d.notifier.here.gone(7);
            let said = rx.recv_timeout(Duration::from_secs(3)).is_ok();
            assert_eq!(said, goes_out, "{text}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_worker_femme_compacted_is_still_its_managers() {
        let boss = "[from FEMME chat boss01; answer with: femmed send boss01 \"<text>\"]\nfix it";
        let note = "<task-notification>done</task-notification>";
        let worker = |st: &mut crate::org::State| {
            seat(st, BOSS);
            st.filed.insert(SID, "femme".into());
        };
        let (mut rig, rx) = org_rig(None, worker).await;
        assert_eq!(told(&mut rig, &rx, boss).await, None);
        for step in ["/effort xhigh", "/compact", "/effort high", RESUME] {
            assert_eq!(goes_on(&mut rig, &rx, step, "done").await, None, "{step}");
        }
        restarted(&mut rig).await;
        assert_eq!(told(&mut rig, &rx, note).await, None, "after a restart too");
        assert_eq!(told(&mut rig, &rx, note).await, None);
        // the lines an older daemon wrote had no mark: they are known side by side
        for step in ["/effort xhigh", "/compact", "/effort high", RESUME] {
            told(&mut rig, &rx, step).await;
        }
        restarted(&mut rig).await;
        assert_eq!(told(&mut rig, &rx, note).await, None, "unmarked ones");
        // the user can type each of them
        let typed = Some("finished (fix-ci)".to_owned());
        assert_eq!(told(&mut rig, &rx, RESUME).await, typed);
        restarted(&mut rig).await;
        assert_eq!(told(&mut rig, &rx, note).await, typed, "their work now");

        // what the user asked for stays theirs over a compaction
        let finished = Some("finished (fix-ci)".to_owned());
        assert_eq!(told(&mut rig, &rx, "and the docs?").await, finished);
        assert_eq!(goes_on(&mut rig, &rx, RESUME, "done").await, finished);
        restarted(&mut rig).await;
        assert_eq!(goes_on(&mut rig, &rx, RESUME, "done").await, finished);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_compaction_and_a_restart_in_the_users_waiting_turn_leave_it_theirs() {
        let report =
            "[from FEMME chat work02; answer with: femmed send work02 \"<text>\"]\nit is out";
        let finished = Some("finished (fix-ci)".to_owned());
        let (mut rig, rx) = org_rig(None, |st| seat(st, SID)).await;
        assert_eq!(told(&mut rig, &rx, report).await, finished, "the hour's");
        async fn feed(rig: &mut Rig, lines: String) {
            let at = rig.a.recv_end;
            rig.a.ingest(&rig.d, at, Bytes::from(lines)).await;
        }
        let read = |uuid: &str, text: &str| {
            let line = json!({"type": "user", "isReplay": true, "uuid": uuid,
                "message": {"role": "user", "content": text}});
            format!("{line}\n")
        };
        // sent into a running turn, it begins the next one, which the compaction stops
        feed(&mut rig, read("u-docs", "and the docs?")).await;
        told(&mut rig, &rx, report).await;
        feed(&mut rig, turn_lines("m-cut", "on it")).await;
        pushed(&rx);
        for step in ["/effort xhigh", "/compact", "/effort high"] {
            assert_eq!(goes_on(&mut rig, &rx, step, "ok").await, None);
        }
        let lines = turn_lines("m-docs", "done");
        let (says, ends) = lines.split_once('\n').unwrap();
        let goes_on = read(&sent::our_id(), RESUME);
        feed(&mut rig, format!("{goes_on}{says}\n")).await;
        restarted(&mut rig).await;
        feed(&mut rig, ends.to_owned()).await;
        assert_eq!(pushed(&rx), finished);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_compaction_the_user_typed_is_theirs() {
        let boss = "[from FEMME chat boss01; answer with: femmed send boss01 \"<text>\"]\nfix it";
        let note = "<task-notification>done</task-notification>";
        let finished = Some("finished (fix-ci)".to_owned());
        let nobodys = |_: &mut crate::org::State| {};
        let worker = |st: &mut crate::org::State| {
            seat(st, BOSS);
            st.filed.insert(SID, "femme".into());
        };
        let own = org_rig(None, nobodys).await;
        let of_boss = org_rig(None, worker).await;
        for (mut rig, rx) in [own, of_boss] {
            told(&mut rig, &rx, boss).await;
            // FEMME's steps stand around it, and the command keeps the user's id
            assert_eq!(goes_on(&mut rig, &rx, "/effort xhigh", "ok").await, None);
            assert_eq!(told(&mut rig, &rx, "/compact").await, finished);
            assert_eq!(goes_on(&mut rig, &rx, "/effort high", "ok").await, None);
            assert_eq!(told(&mut rig, &rx, note).await, finished);
            restarted(&mut rig).await;
            assert_eq!(told(&mut rig, &rx, note).await, finished, "after a restart");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_steps_of_a_compaction_are_no_news() {
        let (mut rig, rx) = org_rig(None, |st| seat(st, SID)).await;
        let finished = Some("finished (fix-ci)".to_owned());
        assert_eq!(told(&mut rig, &rx, "and the docs?").await, finished);
        for step in ["/effort xhigh", "/compact", "/effort high"] {
            // a question mark: without a router, the turn may ask
            let said = goes_on(&mut rig, &rx, step, "Set it. Better?").await;
            assert_eq!(said, None, "{step}");
        }
        let said = goes_on(&mut rig, &rx, RESUME, "Shall I push it?").await;
        assert_eq!(said, finished, "the turn that goes on may ask");
        // nor do they use up the hour's one
        let report =
            "[from FEMME chat work02; answer with: femmed send work02 \"<text>\"]\nit is out";
        assert_eq!(told(&mut rig, &rx, report).await, finished);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_manager_woken_by_a_workers_report_has_news_for_the_user() {
        let report =
            "[from FEMME chat work02; answer with: femmed send work02 \"<text>\"]\nit is out";
        let finished = Some("finished (fix-ci)".to_owned());
        let (mut rig, rx) = org_rig(None, |st| seat(st, SID)).await;
        // the report that closes a job goes out, and does not use the hour up
        const DONE: &str = "DONE: it is on the site.";
        assert_eq!(answers(&mut rig, &rx, report, DONE).await, finished);
        assert_eq!(told(&mut rig, &rx, report).await, finished);

        // once an hour: the next report is silent, and so is a background result
        assert_eq!(told(&mut rig, &rx, report).await, None);
        let note = "<task-notification>done</task-notification>";
        assert_eq!(told(&mut rig, &rx, note).await, None);
        // the user's own turn is not, nor one that answers them after they chose to stay, nor one
        // that may ask
        let stays = "(FEMME: the user stays here. Answer their last message yourself.)";
        assert_eq!(told(&mut rig, &rx, stays).await, finished);
        // nor the report that closes a job
        assert_eq!(answers(&mut rig, &rx, report, DONE).await, finished);
        assert_eq!(told(&mut rig, &rx, "and the docs?").await, finished);
        assert_eq!(told(&mut rig, &rx, report).await, None);
        rig.a
            .update(&rig.d, None, |s| s.attention = Attention::None);
        rig.a.ending = Ending::Unsure;
        rig.a
            .update(&rig.d, None, |s| s.attention = Attention::Done);
        assert_eq!(pushed(&rx), finished);

        // a chat that is nobody's, and a worker whose manager has no chat yet: nobody else tells
        let boss = "[from FEMME chat boss01; answer with: femmed send boss01 \"<text>\"]\nfix it";
        let (mut rig, rx) = org_rig(None, |_| {}).await;
        assert_eq!(told(&mut rig, &rx, boss).await, finished);
        let filed = |st: &mut crate::org::State| {
            st.filed.insert(SID, "femme".into());
        };
        let (mut rig, rx) = org_rig(None, filed).await;
        assert_eq!(told(&mut rig, &rx, boss).await, finished);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_spawned_workers_first_task_is_its_managers() {
        let (mut rig, rx) = org_rig(Some(BOSS), |st| seat(st, BOSS)).await;
        assert_eq!(told(&mut rig, &rx, "Build the thing.").await, None);
        let finished = Some("finished (fix-ci)".to_owned());
        assert_eq!(
            told(&mut rig, &rx, "And now this.").await,
            finished,
            "typed by the user"
        );

        // the user types into its very first turn
        let (mut rig, rx) = org_rig(Some(BOSS), |st| seat(st, BOSS)).await;
        let task = json!({"type": "user", "isReplay": true, "uuid": "u0",
            "message": {"role": "user", "content": "Build the thing."}});
        rig.a
            .ingest(&rig.d, 0, Bytes::from(format!("{task}\n")))
            .await;
        assert_eq!(told(&mut rig, &rx, "In blue, please.").await, finished);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn claudes_push_call_is_sent_to_the_phone_once() {
        let (base, rx) = crate::notify::tests::stub();
        let n = crate::notify::Notifier::new(Some("owner".into())).with_base(base);
        let call = |id: &str| AgentEvent::ItemUpdated {
            id: id.into(),
            body: json!({"name": "PushNotification", "call_id": id,
                "input": {"message": "tests green", "status": "proactive"}}),
        };
        let mut done = HashMap::new();
        // the call opens without its input: nothing to send yet
        let opened = [AgentEvent::ItemStarted {
            id: "t1".into(),
            kind: ItemKind::ToolCall,
            preview: "PushNotification".into(),
            parent: None,
        }];
        forward_pushes(&n, SID, || "fix-ci".into(), &opened, &mut done, false).await;
        assert!(done.is_empty());

        let mut events = vec![call("t1")];
        forward_pushes(&n, SID, || "fix-ci".into(), &events, &mut done, false).await;
        stamp_pushes(&mut events, &done);
        let got = crate::notify::tests::drain(&rx);
        assert_eq!(got.len(), 1);
        assert_eq!(got["owner"]["title"], "fix-ci");
        assert_eq!(got["owner"]["message"], "tests green");
        let AgentEvent::ItemUpdated { body, .. } = &events[0] else {
            unreachable!()
        };
        assert_eq!(body["push"], "sent");

        // the same call again (its task state, its end): not pushed again, the outcome stays on it
        let mut again = vec![
            call("t1"),
            AgentEvent::ItemCompleted {
                id: "t1".into(),
                kind: ItemKind::ToolCall,
                status: ItemStatus::Completed,
                body: json!({"name": "PushNotification", "call_id": "t1",
                    "input": {"message": "tests green", "status": "proactive"}}),
                parent: None,
            },
        ];
        forward_pushes(&n, SID, || "fix-ci".into(), &again, &mut done, false).await;
        stamp_pushes(&mut again, &done);
        assert!(crate::notify::tests::drain(&rx).is_empty());
        let AgentEvent::ItemCompleted { body, .. } = &again[1] else {
            unreachable!()
        };
        assert_eq!(body["push"], "sent");

        // another tool's call is nobody's push
        let other = [AgentEvent::ItemUpdated {
            id: "t2".into(),
            body: json!({"name": "Bash", "call_id": "t2", "input": {"message": "x"}}),
        }];
        forward_pushes(&n, SID, || "fix-ci".into(), &other, &mut done, false).await;
        assert!(crate::notify::tests::drain(&rx).is_empty());

        // no topic and no phone: the reason is the outcome
        let none = crate::notify::Notifier::new(None);
        let mut events = vec![call("t3")];
        forward_pushes(&none, SID, || "fix-ci".into(), &events, &mut done, false).await;
        stamp_pushes(&mut events, &done);
        let AgentEvent::ItemUpdated { body, .. } = &events[0] else {
            unreachable!()
        };
        assert_eq!(body["push"], "no phone registered");
    }

    #[test]
    fn a_push_is_titled_by_the_sessions_label_or_its_folder() {
        let mut s = session_row(SID, Mode::Headless, SessionStatus::Working);
        s.cwd = "/home/u/femme".into();
        assert_eq!(push_title(&s), "femme");
        s.label = Some("fix-ci".into());
        assert_eq!(push_title(&s), "fix-ci");
    }
}
