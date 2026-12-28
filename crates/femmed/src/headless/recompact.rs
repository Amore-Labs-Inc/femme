//! A Claude chat's compaction on Haiku, and the way back to the chat's own model and effort.
//!
//! The CLI fixes a turn's model when the turn starts, so it takes steps, each a turn of its own:
//! stop the turn, Haiku and `/effort xhigh`, `/compact`, the chat's model and `/effort <its own>`,
//! then the stopped turn goes on. Three rules keep a chat from staying on Haiku:
//!
//! * A step waits until nothing is left to run ([`Actor::nothing_runs`]). A message the CLI already
//!   had in its queue runs first, on the chat's model.
//! * The steps are part of the saved state ([`super::Saved`]): a new daemon goes on with them.
//! * The row's model is what the user chose. An agent found on Haiku without that is brought back
//!   when its turn ends ([`Actor::takes_model`]), wherever it came from.

use femme_agents::AgentStatus;
use femme_proto::rpc::PromptHow;
use femme_proto::state::{Agent, Attention, ItemKind, SessionStatus};
use serde::{Deserialize, Serialize};

use super::{as_id, backfill, is_gateway, known_effort, Actor, HeldPrompt, Phase, Put};
use crate::daemon::Daemon;
use crate::sent;

/// The model a Claude chat is compacted on: it writes a summary about twice as fast as the others.
const COMPACT_MODEL: &str = "haiku";
pub(crate) const COMPACT_EFFORT: &str = "/effort xhigh";

/// What the chat is told once it is compacted: the turn the compaction stopped goes on.
pub(crate) const RESUME: &str = "Continue from where you left off.";

/// A Claude chat being compacted on Haiku, and what it goes back to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Recompact {
    pub(super) step: Step,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    /// What compacts: `/compact`, or the user's own with what the summary should stress.
    pub(super) command: String,
    /// The user's message id of that command, when it is theirs.
    pub(super) id: Option<String>,
    /// The CLI's own compaction stopped a turn: it goes on afterwards.
    pub(super) resume: bool,
    /// The CLI compacted by itself before the first step: nothing is left to do on Haiku.
    pub(super) compacted: bool,
}

/// What the CLI is doing for [`Recompact`]; the next one starts when nothing runs any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Step {
    /// The turn whose compaction was refused is being interrupted.
    Stopping,
    /// On Haiku, `/effort xhigh`.
    Effort,
    /// `/compact`.
    Compacting,
    /// Back on the chat's model, `/effort <the chat's>`.
    Restoring,
}

impl Recompact {
    /// Whether the agent is on the chat's own model in this step.
    fn on_own_model(&self) -> bool {
        matches!(self.step, Step::Stopping | Step::Restoring)
    }

    /// Whether what this step gave the agent is FEMME's own, not a `/compact` the user typed.
    pub(super) fn own_command(&self) -> bool {
        match self.step {
            Step::Stopping => false,
            Step::Compacting => self.id.is_none(),
            Step::Effort | Step::Restoring => true,
        }
    }

    /// Whether `h` is one of the steps' own commands, not a message to the chat.
    fn sent(&self, h: &HeldPrompt) -> bool {
        let back = self.effort.as_ref().map(|e| format!("/effort {e}"));
        // an older daemon wrote them without an id
        let ours = h.id.as_deref().is_none_or(sent::is_ours);
        (ours && (h.text == COMPACT_EFFORT || Some(&h.text) == back.as_ref()))
            || ((h.id == self.id || self.id.is_none() && ours) && h.text == self.command)
    }
}

/// A typed `/compact`, with or without what the summary should stress.
pub(super) fn is_compact(text: &str) -> bool {
    let t = text.trim();
    t == "/compact" || t.starts_with("/compact ")
}

/// The effort a chat goes back to: its own, else the one Claude's settings give a chat started
/// without any (read before `/effort xhigh`, should that ever write there), else the CLI's default.
pub(super) fn own_effort(d: &Daemon, row: Option<String>) -> String {
    known_effort(row)
        .or_else(|| {
            let text = std::fs::read_to_string(d.cfg.home.join(".claude/settings.json")).ok()?;
            let settings: serde_json::Value = serde_json::from_str(&text).ok()?;
            known_effort(settings["effortLevel"].as_str().map(str::to_owned))
        })
        .unwrap_or_else(|| "auto".to_owned())
}

fn is_haiku(model: &str) -> bool {
    model.contains("haiku")
}

impl Actor {
    /// Nothing runs and nothing waits in the CLI's queue or the driver's.
    fn nothing_runs(&self) -> bool {
        self.driver.status() == AgentStatus::Idle && self.driver.held_prompts().is_empty()
    }

    /// The CLI's own compaction was refused by our hook ([`femme_agents::AgentEvent::CompactBlocked`]):
    /// stop the turn, so the steps can run.
    pub(super) async fn recompact_start(&mut self, d: &Daemon) {
        let Ok(row) = d.session(self.sid) else { return };
        // with no model to come back to, the CLI compacts by itself: the hook lets its next try through
        let model = as_id(row.model);
        if self.recompact.is_some()
            || self.agent != Agent::Claude
            || model.is_none()
            || is_gateway(model.as_deref())
        {
            return;
        }
        if let Err(e) = self.driver.interrupt(&mut self.out) {
            // the hook lets the CLI's next try through
            tracing::warn!(sid = %self.sid, %e, "a turn to compact on Haiku was not stopped");
            return;
        }
        // saved before the interrupt goes out: a daemon that ends now still knows the way back
        self.recompact = Some(Recompact {
            step: Step::Stopping,
            model,
            effort: Some(own_effort(d, row.effort)),
            command: "/compact".to_owned(),
            id: None,
            // a turn the user stopped in the same moment stays stopped
            resume: !self.stopped,
            compacted: false,
        });
        self.commit(d, Vec::new()).await;
        self.flush().await;
    }

    /// A turn ended or the agent went idle: the next step of a compaction, or the way back for an
    /// agent found on Haiku. Not while anything still runs or waits: that would run on Haiku.
    pub(super) async fn recompact_next(&mut self, d: &Daemon) {
        // nothing for a process that has ended: its last lines are only read
        if !self.live || !self.nothing_runs() {
            return;
        }
        if self.recompact.is_some() {
            self.recompact_step(d).await;
        } else if self.astray {
            self.bring_back(d).await;
        }
    }

    /// The next step of a compaction on Haiku.
    pub(super) async fn recompact_step(&mut self, d: &Daemon) {
        let Some(mut r) = self.recompact.take() else {
            return;
        };
        let sent = match r.step {
            Step::Stopping if r.compacted => Ok(None),
            Step::Stopping => self
                .driver
                .set_model(COMPACT_MODEL, &mut self.out)
                .and_then(|()| self.own_prompt(COMPACT_EFFORT))
                .map(|()| Some(Step::Effort)),
            Step::Effort => match &r.id {
                Some(id) => {
                    let out = &mut self.out;
                    self.driver
                        .prompt_with_id(id, &r.command, PromptHow::Queue, out)
                }
                None => self.own_prompt(&r.command),
            }
            .map(|()| Some(Step::Compacting)),
            Step::Compacting => self.send_back(&r),
            Step::Restoring => Ok(None),
        };
        let next = match sent {
            Ok(next) => next,
            Err(e) => {
                tracing::warn!(sid = %self.sid, %e, step = ?r.step, "a step of the compaction on Haiku was not sent");
                self.send_back(&r).unwrap_or_else(|e| {
                    tracing::warn!(sid = %self.sid, %e, "not back on the chat's model: tried again when a turn ends");
                    self.astray = true;
                    None
                })
            }
        };
        // the work the refused compaction interrupted goes on, then what was sent meanwhile
        let done = next.is_none();
        // Working only while a prompt is out: a last step that sent nothing leaves the chat idle
        let mut busy = !done;
        if let Some(step) = next {
            r.step = step;
            self.recompact = Some(r);
        } else if r.resume {
            match self.own_prompt(RESUME) {
                Ok(()) => busy = true,
                Err(e) => {
                    tracing::warn!(sid = %self.sid, %e, "the turn was not resumed after its compaction")
                }
            }
        }
        self.flush().await;
        self.update(d, None, |s| {
            s.status = if busy {
                SessionStatus::Working
            } else {
                SessionStatus::Idle
            };
            s.attention = Attention::None;
        });
        self.commit(d, Vec::new()).await;
        if done {
            self.send_held(d).await;
        }
    }

    /// Asks for the chat's own model and effort. The step it leads to: none when there is no
    /// effort to go back to.
    fn send_back(&mut self, r: &Recompact) -> Result<Option<Step>, femme_agents::Error> {
        if let Some(m) = &r.model {
            self.driver.set_model(m, &mut self.out)?;
        }
        let Some(e) = &r.effort else { return Ok(None) };
        self.own_prompt(&format!("/effort {e}"))?;
        Ok(Some(Step::Restoring))
    }

    /// Gives the agent `text` as FEMME's own words ([`sent::is_ours`]).
    fn own_prompt(&mut self, text: &str) -> Result<(), femme_agents::Error> {
        let (id, how) = (sent::our_id(), PromptHow::Queue);
        self.driver.prompt_with_id(&id, text, how, &mut self.out)
    }

    /// The agent is on Haiku and nobody asked for it: back to the row's model and effort, as the
    /// last step of a compaction does it.
    async fn bring_back(&mut self, d: &Daemon) {
        self.astray = false;
        let Ok(row) = d.session(self.sid) else { return };
        let model = as_id(row.model);
        if model.is_none() || is_gateway(model.as_deref()) {
            return;
        }
        tracing::warn!(sid = %self.sid, model = ?model, "the chat was on Haiku unasked: back to its own model");
        self.event(
            d,
            &format!(
                "This chat was left on Haiku and nobody asked for it: back on {}",
                model.as_deref().unwrap_or_default()
            ),
        );
        self.recompact = Some(Recompact {
            step: Step::Compacting,
            model,
            effort: Some(own_effort(d, row.effort)),
            command: String::new(),
            id: None,
            resume: false,
            compacted: true,
        });
        self.recompact_step(d).await;
    }

    /// Whether the row follows the model the agent says it is on. Not during the steps (Haiku is on
    /// for the compaction alone), and not to a Haiku nobody asked for: that one is brought back.
    pub(super) fn takes_model(&mut self, d: &Daemon, model: &str) -> bool {
        if self.recompact.is_some() {
            return false;
        }
        // a display name was never given to the agent: nothing to come back to
        let row = d.session(self.sid).ok().and_then(|s| s.model);
        let row = as_id(row);
        self.astray = is_haiku(model)
            && !self.haiku_asked
            && self.agent == Agent::Claude
            && self.machine.phase == Phase::Headless
            && row.is_some_and(|m| !is_haiku(&m));
        // an answer to an earlier pick leaves a Haiku picked after it asked for
        if is_haiku(model) && !self.astray {
            self.haiku_asked = false;
        }
        !self.astray
    }

    /// Something of its own started while Haiku is on (a background task ended, a scheduled fire):
    /// it is stopped as soon as it answers, and the work goes on after the steps. The steps'
    /// commands are prompts, so no turn of theirs is one of these.
    pub(super) async fn recompact_guard(&mut self, started: bool, puts: &[Put]) {
        let mut answers = false;
        self.unasked &= !started;
        for p in puts {
            let (Put::Start(i) | Put::Done(i)) = p else {
                continue;
            };
            self.unasked |= i.kind == ItemKind::TurnStart;
            answers |= i.parent.is_none()
                && matches!(
                    i.kind,
                    ItemKind::ToolCall | ItemKind::AssistantMessage | ItemKind::Thinking
                );
        }
        if !(self.unasked && answers) {
            return;
        }
        let stopped = self.stopped;
        let Some(r) = self.recompact.as_mut().filter(|r| !r.on_own_model()) else {
            return;
        };
        // Its end closes what was open, too. That is no new beginning: a stop now would be for the
        // step on its way, and the user may have said meanwhile that the work does not go on.
        if !self.turn {
            return;
        }
        // the last block of a turn the user stopped still comes before its end
        r.resume |= !stopped;
        if let Err(e) = self.driver.interrupt(&mut self.out) {
            tracing::warn!(sid = %self.sid, %e, "a turn that began on Haiku was not stopped");
        }
        self.flush().await;
    }

    /// A chat an older daemon left on Haiku, its row too: its own model again, when the transcript
    /// proves it ([`backfill::stranded`]). The agent follows when nothing runs.
    pub(super) async fn recompact_heal(&mut self, d: &Daemon) {
        let Ok(row) = d.session(self.sid) else { return };
        let (Some(model), Some(uuid)) = (row.model, row.agent_sid) else {
            return;
        };
        if self.agent != Agent::Claude
            || self.machine.phase != Phase::Headless
            || self.recompact.is_some()
            || !is_haiku(&model)
        {
            return;
        }
        let home = d.cfg.home.clone();
        let found = tokio::task::spawn_blocking(move || backfill::stranded(&home, &uuid)).await;
        let Ok(Some((own, effort))) = found else {
            return;
        };
        self.update(d, None, |s| {
            s.model = Some(own);
            s.effort = effort.or(s.effort.take());
        });
        self.astray = true;
    }

    /// The user picked `model`. During the steps it is what they go back to; `true`: it is not to be
    /// asked for now, the agent is on Haiku for the summary.
    pub(super) fn picked_model(&mut self, d: &Daemon, model: &str) -> bool {
        self.haiku_asked = is_haiku(model);
        let Some(r) = &mut self.recompact else {
            return false;
        };
        r.model = Some(model.to_owned());
        let later = !r.on_own_model();
        self.update(d, None, |s| s.model = Some(model.to_owned()));
        later
    }

    /// The process is gone, and the steps with it: the next one starts on the row's model and
    /// effort, and gets the chat's messages but none of the steps' commands.
    pub(super) fn recompact_drop(&mut self, r: Option<Recompact>) {
        self.astray = false;
        if let Some(r) = r {
            self.resend.retain(|h| !r.sent(h));
        }
    }

    /// A new daemon has caught up with the agent: the steps go on where they were. The messages
    /// that wait are sent after them.
    pub(super) async fn recompact_attached(&mut self, d: &Daemon) {
        self.recompact_heal(d).await;
        if let Some(r) = &self.recompact {
            self.resend.retain(|h| !r.sent(h));
        }
        self.recompact_next(d).await;
    }
}
