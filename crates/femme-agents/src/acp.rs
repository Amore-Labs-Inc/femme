//! The Agent Client Protocol driver both ACP agents share: Antigravity (`agy acp`, [`crate::agy`])
//! and opencode (`opencode acp`, [`crate::opencode`]). ACP is newline-delimited JSON-RPC 2.0 on
//! stdio (<https://agentclientprotocol.com>). [`AcpDriver`] holds the protocol; a [`Flavor`] says
//! what differs per agent: the program, the name in messages, and how a model or mode is switched
//! (agy's `session/set_model` and `session/set_mode`, opencode's `session/set_config_option`).
//! Findings in the "Antigravity" and "Opencode" sections of `NOTES.md`.
//!
//! # Process and session
//!
//! [`Driver::on_start`] writes `initialize` and, without waiting for its answer, `session/new`
//! (or `session/resume` with [`Launch::resume`], the ACP `sessionId`, or `session/fork` with
//! [`Launch::fork_from`] and no `resume`: a copy of that session). The session response makes
//! the driver ready: [`AgentEvent::Started`] with the session id and the current model (agy's
//! `models.currentModelId`, else the `model` config option's `currentValue`), then the model
//! switch when the launch names another model (agy does not keep a session's model: a resumed
//! session is back on the default), then, for a flavor with config options, the launch's effort
//! as the `effort` option when the agent offers that value; once the agent has answered those,
//! the first held prompt. ACP agents serve requests concurrently (agy's log showed a prompt
//! written right behind a `set_model` start before the switch), so a prompt never goes out while
//! a model, mode or effort switch is unanswered: it is held until the answer. `session/resume`
//! replays nothing, so the daemon's transcript never gets the history twice. When the agent
//! cannot resume the session the driver tries `session/load`, whose history arrives as
//! `session/update` notifications before its response (mapped like live ones, ids from their
//! offsets), and when that fails too it says so in an `Event` and starts a new session.
//!
//! # Turns
//!
//! One `session/prompt` request is one FEMME turn; its response ends it (`stopReason`
//! `end_turn` -> `EndTurn`, `max_tokens`/`max_turn_requests` -> `MaxTokens`, `cancelled` ->
//! `Interrupted`, anything else -> `Other`; a JSON-RPC error -> `Error(message)`; `usage` ->
//! [`Usage`], `inputTokens` being the uncached part). ACP says nothing when a turn starts and
//! does not echo the prompt, so right after every `session/prompt` the driver sends a **marker**:
//! a request for a method no agent has, `_femme/mark`, whose id is
//! `<prompt request id>:turn:<prompt text>`. The agent answers it at once with error -32601 and the
//! same id, which puts the turn's start and the prompt's text into the spool: the marker's answer
//! opens the turn (`TurnStarted`, `Status(Working)`) and becomes the prompt's `UserMessage` echo.
//! A replay after a daemon restart reads the same lines and gets the same turn back. Content that
//! comes before the marker's answer opens the turn itself; the echo follows with the marker.
//!
//! # Items
//!
//! | ACP | item |
//! |---|---|
//! | marker answer (above) | `UserMessage` `o<offset>` |
//! | `user_message_chunk` (history of `session/load`, a scheduled prompt; a prompt of ours said back is ignored) | `UserMessage` `o<offset of its first chunk>` |
//! | `agent_message_chunk`, `agent_thought_chunk` | `AssistantMessage`, `Thinking` `o<offset of the first chunk>`: consecutive chunks of one kind are one item |
//! | `tool_call`, `tool_call_update` | `ToolCall` with the agent's `toolCallId` (`name`, `rawInput`); at `completed`/`failed` also `ToolResult` `<toolCallId>:result` |
//! | `tool_call` named `ask_question` (agy) | `QuestionAsked` per question, id = `toolCallId` (`<toolCallId>#<n>` when it asks several) |
//! | `session/request_permission` (agent request) | `QuestionAsked`, id `<toolCallId>:perm` |
//! | `plan` | `Plan` `o<offset of the turn's first plan>`, updated in place |
//! | `usage_update` | [`AgentEvent::Context`] (`used`, window `size`) |
//! | `available_commands_update` | [`AgentEvent::Commands`] |
//! | `current_mode_update` | [`AgentEvent::PermissionMode`] |
//! | failed requests, resume fallbacks | `Event` `o<offset>` |
//!
//! No events: `session_info_update` (a title), `config_option_update` (the options after a switch:
//! [`AgentEvent::ModelChanged`] comes from the answer to the switch request). Unknown updates
//! become [`AgentEvent::Raw`]. Other agent requests (`fs/*`, `terminal/*`: the driver advertises
//! neither) are refused with -32601, also when replayed.
//!
//! # Prompts
//!
//! ACP runs one prompt at a time and has no mid-turn input (opencode answers a second
//! `session/prompt` with "Session already has an active ACP prompt"). While a turn runs (or a
//! prompt is written and not answered, or the session is not ready), `Queue` is held here and sent
//! when the turn ends, one turn per prompt; `InterruptThenSend` is held in front and the turn
//! cancelled; `Steer` is [`Error::Unsupported`] (idle, it is a plain prompt; before the session is
//! ready it is held). [`Driver::interrupt`] is the `session/cancel` notification (the agent fails
//! the running tool and answers the prompt with `cancelled`); open permission requests are
//! answered `cancelled` first, as ACP asks. Held prompts are kept by an interrupt.
//!
//! # Questions
//!
//! agy's `ask_question` tool does not ask the client anything: agy prints the question as
//! assistant text and ends the turn with the tool call left `pending`, and the user's next prompt
//! is the answer. So each question becomes a [`AgentEvent::QuestionAsked`] (the status goes
//! `Blocked`, also after the turn ends), and [`Driver::answer`] sends the answer as a prompt: the
//! option's label (`Options`: the labels joined with ", "; `Text`: the text; several questions in
//! one call: one `question: answer` line each, sent once all are answered). `Cancel` sends
//! nothing. A plain prompt sent while questions are open answers them: they complete `Answered`
//! with its text. Permission requests (`session/request_permission`) take the option by index or
//! label, `Cancel` is the `cancelled` outcome. One whose tool call carries `rawInput.questions`
//! (Qwen Code's `ask_user_question`) asks those instead, and once all are answered allows it with
//! `answers` (`{"0": "<label>"}`) beside the outcome. `QuestionResolved` for an answer comes with the
//! next line, as in Pi; a question nobody answered (the turn was interrupted, the agent exited)
//! completes `Failed` with a reason.
//!
//! # Daemon restart (re-attach)
//!
//! [`Driver::attach`] takes the committed offset, the session id, the model and the answers
//! given, and the spool is replayed. The driver's request ids are `f<n>` for the first process and
//! `f<epoch>-<n>` after a re-attach ([`Attach::epoch`]); responses to requests of an earlier
//! incarnation are ignored, except the two kinds a replay needs: a marker answer (it opens the
//! turn, whatever its epoch) and the answer to the prompt of the open turn (it ends it). A
//! re-attached driver without a session id takes it from a replayed session response. Answers in
//! [`Attach::answers`] keep a replayed question from being asked again.

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use femme_proto::rpc::{Answer, PromptHow};
use femme_proto::state::{Agent, ItemKind, ItemStatus, Question, Usage};
use serde_json::{json, Value};

mod compaction;
mod questions;
mod updates;
mod wire;

use self::wire::{
    config, done, note, offers, perm_reply, split_marker, stop_reason, str_of, text_body,
    unanswered, usage,
};
use crate::common::{self, Offsets, Stop};
use crate::items::{self, body};
use crate::{
    AgentEvent, AgentStatus, Attach, Driver, DropReason, Error, HeldPrompt, Launch, Out, Spawn,
    StopReason,
};

/// The method of the turn marker (see the module docs): no agent has such a method, so it
/// answers -32601.
pub const MARK: &str = "_femme/mark";

/// What differs between the ACP agents. Implemented by unit types: [`crate::agy::Agy`],
/// [`crate::opencode::Opencode`].
pub trait Flavor: std::fmt::Debug + Default + Send + 'static {
    /// Which agent this is.
    const AGENT: Agent;
    /// Its name in the messages the driver writes into the transcript ("agy did not ...").
    const NAME: &'static str;
    /// The `Error::State` once the process has exited.
    const EXITED: &'static str;
    /// The `Error::State` of a mode switch before the session is ready.
    const NOT_STARTED: &'static str;
    /// The model, mode and effort are session config options (`session/set_config_option`),
    /// not `session/set_model` / `session/set_mode`.
    const CONFIG: bool;
    /// It does not say when it compacts its conversation (see [`compaction`]).
    const COMPACTS_SILENTLY: bool = false;
    /// It puts a notice into the chat when it compacted by itself (see [`compaction`]).
    const COMPACTION_NOTICE: bool = false;
    /// The headless command line.
    fn spawn(l: &Launch) -> Spawn;
    /// The agent's own TUI on the same session.
    fn tui(l: &Launch) -> Option<Spawn>;
}

/// How many finished prompt ids the driver remembers, so a marker answer that comes after its
/// prompt's answer does not open a turn.
const DONE_KEPT: usize = 16;

/// After this long a stop is said again to an agent that has shown nothing since.
const STOP_AGAIN: Duration = Duration::from_millis(500);

/// So long after a cancel that may be left over the next prompt is written: agy 1.6.4 now and then
/// takes one that comes just before a prompt for that prompt (two cancels 15 ms apart, the next
/// prompt at the answer to the first: 13 of 106 cancelled; 250 ms after the last cancel: 0 of 104).
const SETTLE: Duration = Duration::from_millis(250);

/// Driver for an ACP agent of flavor `F` (see the module docs).
#[derive(Debug, Default)]
pub struct AcpDriver<F: Flavor> {
    flavor: std::marker::PhantomData<F>,
    off: Offsets,
    next_line: u64,
    status: AgentStatus,
    launch: Launch,
    sid: Option<String>,
    model: Option<String>,
    /// A model to set once the session is ready (the launch's, or a `set_model` made before).
    want_model: Option<String>,
    /// The launch's effort, set once the session is ready if the agent offers it (`CONFIG` only).
    want_effort: Option<String>,
    version: Option<String>,
    /// The session response arrived: prompts can go out.
    ready: bool,
    /// `attach` ran on this instance.
    attached: bool,
    /// The process exited: every call that would write is refused.
    exited: bool,
    epoch: u32,
    next_req: u64,
    /// Our requests whose response is due, by id.
    pending: BTreeMap<String, Req>,
    /// Prompt ids whose response arrived, newest last.
    done: VecDeque<String>,
    /// `session/load` is answering: its updates are history.
    loading: bool,
    turn: Option<Turn>,
    /// The agent showed something of the prompt written last: it works on it.
    said: bool,
    /// The texts of the last two prompts written: agy says one back now and then.
    asked: [Option<String>; 2],
    /// How many cancels went out since that prompt, and when the last one did.
    cancels: u32,
    cancelled_at: Option<Instant>,
    /// More cancels went out than the prompt's end used up: the next prompt waits for
    /// [`Driver::wake`], due [`SETTLE`] after the last one.
    settling: bool,
    /// The user's stop, by the id of the prompt it is meant for.
    stop: Stop<String>,
    compaction: compaction::Compaction,
    queue: VecDeque<HeldPrompt>,
    /// The text item being streamed.
    text: Option<Text>,
    tools: BTreeMap<String, Tool>,
    /// The turn's plan item: id and text.
    plan: Option<(String, String)>,
    /// Open questions by request id.
    questions: BTreeMap<String, Ask>,
    /// Events to put in front of the next line's (answers and cancels need a line to report on).
    later: Vec<AgentEvent>,
    /// Every answer given (or handed over by `attach`) with the offset of its question's line.
    // ponytail: kept for the life of the driver, a few bytes per question.
    given: BTreeMap<String, (u64, Answer)>,
}

/// A request we sent.
#[derive(Debug, Clone)]
enum Req {
    Init,
    Session(SessionHow),
    Prompt(HeldPrompt),
    Model(String),
    Mode(String),
    Effort(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionHow {
    New,
    Resume,
    Load,
    /// `session/fork`: a copy of [`Launch::fork_from`], under an id the agent gives it.
    Fork,
}

/// The running turn.
#[derive(Debug, Clone)]
struct Turn {
    /// Id of the `session/prompt` request it answers.
    pid: String,
    /// The marker's answer has been seen (the echo is out).
    echoed: bool,
    /// What its requests said they used, for an agent whose answer to the prompt does not (Qwen Code).
    usage: Option<Usage>,
}

#[derive(Debug, Clone)]
struct Text {
    id: String,
    kind: ItemKind,
    text: String,
}

#[derive(Debug, Clone)]
struct Tool {
    name: String,
    input: Value,
    done: bool,
}

/// An open question.
#[derive(Debug, Clone)]
struct Ask {
    q: Question,
    /// Offset of the line that asked it.
    offset: u64,
    kind: AskKind,
}

#[derive(Debug, Clone)]
enum AskKind {
    /// A question of the `ask_question` call `call`; `answer` once given (`None` inside = cancel).
    Tool {
        call: String,
        answer: Option<Option<String>>,
    },
    /// A `session/request_permission`: its JSON-RPC id and the option ids, in order.
    Perm { rpc_id: Value, ids: Vec<String> },
    /// Question `index` of a permission request that carries questions (Qwen Code's
    /// `ask_user_question`): once all of `call`'s are answered, the request is answered `allow`
    /// with `answers` (`{"0": "<label>"}`); `answer` as in `Tool`.
    PermAsk {
        rpc_id: Value,
        allow: String,
        call: String,
        index: usize,
        answer: Option<Option<String>>,
    },
}

impl AskKind {
    /// The JSON-RPC id of the permission request this answers, if it is one.
    fn perm_rpc(&self) -> Option<&Value> {
        match self {
            AskKind::Perm { rpc_id, .. } | AskKind::PermAsk { rpc_id, .. } => Some(rpc_id),
            AskKind::Tool { .. } => None,
        }
    }
}

impl<F: Flavor> AcpDriver<F> {
    /// A driver for one ACP agent process (fresh, or re-attached after a daemon restart).
    pub fn new() -> Self {
        Self::default()
    }

    fn busy(&self) -> bool {
        self.turn.is_some() || self.pending.values().any(|r| matches!(r, Req::Prompt(_)))
    }

    /// A model, mode or effort switch is unanswered. ACP agents serve requests concurrently,
    /// so a prompt written behind one can start before the switch: it waits. So it does while a
    /// cancel that is left over could hit it ([`Self::settling`]).
    fn switching(&self) -> bool {
        self.settling
            || self
                .pending
                .values()
                .any(|r| matches!(r, Req::Model(_) | Req::Mode(_) | Req::Effort(_)))
    }

    /// Write a request with the next id (`f<n>`, `f<epoch>-<n>` after a re-attach).
    fn send(&mut self, out: &mut Out, method: &str, params: Value, req: Req) -> String {
        self.next_req += 1;
        let id = match self.epoch {
            0 => format!("f{}", self.next_req),
            e => format!("f{e}-{}", self.next_req),
        };
        out.line(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        self.pending.insert(id.clone(), req);
        id
    }

    fn sid_or_empty(&self) -> String {
        self.sid.clone().unwrap_or_default()
    }

    fn send_session(&mut self, how: SessionHow, out: &mut Out) {
        let mut p = json!({"cwd": self.launch.cwd, "mcpServers": []});
        let method = match how {
            SessionHow::New => "session/new",
            SessionHow::Resume => "session/resume",
            SessionHow::Load => "session/load",
            SessionHow::Fork => "session/fork",
        };
        match how {
            SessionHow::New => {}
            SessionHow::Fork => p["sessionId"] = json!(self.launch.fork_from),
            SessionHow::Resume | SessionHow::Load => p["sessionId"] = json!(self.sid_or_empty()),
        }
        self.loading = how == SessionHow::Load;
        self.send(out, method, p, Req::Session(how));
    }

    fn send_model(&mut self, model: &str, out: &mut Out) {
        let req = Req::Model(model.to_owned());
        if F::CONFIG {
            self.send_config("model", model, req, out);
        } else {
            let p = json!({"sessionId": self.sid_or_empty(), "modelId": model});
            self.send(out, "session/set_model", p, req);
        }
    }

    fn send_config(&mut self, id: &str, value: &str, req: Req, out: &mut Out) {
        let p = json!({"sessionId": self.sid_or_empty(), "configId": id, "value": value});
        self.send(out, "session/set_config_option", p, req);
    }

    fn send_prompt(&mut self, h: HeldPrompt, out: &mut Out) {
        let p =
            json!({"sessionId": self.sid_or_empty(), "prompt": [{"type": "text", "text": h.text}]});
        let text = h.text.clone();
        self.said = false;
        self.cancels = 0;
        self.remember(&text);
        let pid = self.send(out, "session/prompt", p, Req::Prompt(h));
        out.line(&json!({"jsonrpc": "2.0", "id": format!("{pid}:turn:{text}"), "method": MARK}));
    }

    /// Cancel the running turn: open permission requests are answered `cancelled` first.
    fn send_cancel(&mut self, out: &mut Out) {
        let perms: Vec<String> = self
            .questions
            .iter()
            .filter(|(_, a)| a.kind.perm_rpc().is_some())
            .map(|(id, _)| id.clone())
            .collect();
        let mut replied = Vec::new();
        for id in perms {
            if let Some(a) = self.questions.remove(&id) {
                if let Some(rpc_id) = a.kind.perm_rpc() {
                    // one reply a request, however many questions it carried
                    if !replied.contains(rpc_id) {
                        out.line(&perm_reply(rpc_id, json!({"outcome": "cancelled"})));
                        replied.push(rpc_id.clone());
                    }
                }
                self.off.item_close(&id);
                self.later.push(unanswered(&a.q, "interrupted"));
                self.later
                    .push(AgentEvent::QuestionResolved { request_id: id });
            }
        }
        out.line(&json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": self.sid_or_empty()}}));
        self.cancels += 1;
        self.cancelled_at = Some(Instant::now());
    }

    /// Cancel the prompt that was written. ACP agents serve requests concurrently: a cancel before
    /// the prompt's work has begun can hit nothing (agy 1.6.4: right behind the prompt it is lost,
    /// 20 ms later it hits), and they do not say when it has. So it is said again when the work
    /// shows, and until then every [`STOP_AGAIN`] ([`Driver::wake`]).
    fn stop_turn(&mut self, out: &mut Out) {
        self.send_cancel(out);
        let written = |(id, r): (&String, &Req)| matches!(r, Req::Prompt(_)).then(|| id.clone());
        self.stop = match self.pending.iter().find_map(written) {
            Some(pid) if !self.said => Stop::Early(pid),
            _ => Stop::Told,
        };
    }

    /// `text` is the last prompt written. A driver made after a daemon restart learns it from the
    /// marker it replays.
    fn remember(&mut self, text: &str) {
        if self.asked[1].as_deref() != Some(text) {
            self.asked = [self.asked[1].take(), Some(text.to_owned())];
        }
    }

    /// agy now and then says a prompt back, also a stopped one when the next is already written. Its
    /// row is made from the marker, and it is no sign that the next one's work has begun. A prompt
    /// the agent runs by itself is a message of its own: Qwen Code names the `source` of one.
    fn is_ours(&self, update: &Value, text: &str) -> bool {
        update["_meta"]["source"].is_null()
            && self.asked.iter().flatten().any(|p| p.trim() == text.trim())
    }

    /// The agent is not ready for the first prompt of the queue.
    fn starting(&self) -> bool {
        !self.ready || (!self.busy() && self.switching())
    }

    /// Send the next held prompt once the agent is idle.
    fn flush(&mut self, out: &mut Out) {
        if self.ready && !self.exited && !self.busy() && !self.switching() {
            if let Some(h) = self.queue.pop_front() {
                self.send_prompt(h, out);
                if self.stop == Stop::Front {
                    self.stop_turn(out);
                }
            }
        }
    }

    fn update_status(&mut self, ev: &mut Vec<AgentEvent>) {
        let new = if !self.questions.is_empty() {
            AgentStatus::Blocked
        } else if self.turn.is_some() || (self.settling && !self.queue.is_empty()) {
            AgentStatus::Working
        } else {
            AgentStatus::Idle
        };
        common::set_status(&mut self.status, new, ev);
    }

    // -- turns ----------------------------------------------------------------------------------

    fn begin_turn(&mut self, offset: u64, pid: &str, ev: &mut Vec<AgentEvent>) {
        if self.turn.is_some() || self.done.iter().any(|d| d == pid) {
            return;
        }
        self.turn = Some(Turn {
            pid: pid.to_owned(),
            echoed: false,
            usage: None,
        });
        self.off.turn_begin(offset);
        ev.push(AgentEvent::TurnStarted);
        self.update_status(ev);
    }

    /// Content arrived: it belongs to the prompt written last, whose turn opens here if its marker
    /// has not been answered yet.
    fn content(&mut self, offset: u64, ev: &mut Vec<AgentEvent>) {
        self.said |= !self.loading;
        if self.turn.is_some() || self.loading {
            return;
        }
        let pid = self
            .pending
            .iter()
            .find(|(_, r)| matches!(r, Req::Prompt(_)))
            .map(|(id, _)| id.clone());
        if let Some(pid) = pid {
            self.begin_turn(offset, &pid, ev);
        }
    }

    /// The marker of the prompt `pid` was answered: its turn opens (unless content opened it) and
    /// the prompt's echo goes out.
    fn on_marker(&mut self, offset: u64, pid: &str, text: &str, ev: &mut Vec<AgentEvent>) {
        self.remember(text);
        if self.done.iter().any(|d| d == pid) {
            return;
        }
        match &self.turn {
            Some(t) if t.pid != pid || t.echoed => return,
            _ => {}
        }
        // a prompt is the answer to every question the agent left open
        let open: Vec<String> = self
            .questions
            .iter()
            .filter(|(_, a)| matches!(a.kind, AskKind::Tool { .. }))
            .map(|(id, _)| id.clone())
            .collect();
        for id in open {
            if let Some(a) = self.questions.remove(&id) {
                self.off.item_close(&id);
                let ans = Answer::Text(text.to_owned());
                self.given.insert(id.clone(), (a.offset, ans.clone()));
                let item = items::QuestionItem {
                    q: a.q,
                    answered: Some(ans),
                    reason: None,
                };
                ev.push(done(
                    &id,
                    ItemKind::Question,
                    ItemStatus::Answered,
                    body(&item),
                ));
                ev.push(AgentEvent::QuestionResolved { request_id: id });
            }
        }
        self.begin_turn(offset, pid, ev);
        self.echo(offset, text, ev);
        self.update_status(ev);
    }

    /// The `UserMessage` echo of the open turn's prompt, once.
    fn echo(&mut self, offset: u64, text: &str, ev: &mut Vec<AgentEvent>) {
        match self.turn.as_mut() {
            Some(t) if !t.echoed => t.echoed = true,
            _ => return,
        }
        self.close_text(ev);
        ev.push(done(
            &format!("o{offset}"),
            ItemKind::UserMessage,
            ItemStatus::Completed,
            body(&items::UserMessage {
                text: text.to_owned(),
            }),
        ));
        self.compact_turn(offset, text, ev);
    }

    /// The answer to the prompt `pid` (ours or an earlier incarnation's).
    fn on_prompt_done(
        &mut self,
        offset: u64,
        pid: &str,
        v: &Value,
        ev: &mut Vec<AgentEvent>,
        out: &mut Out,
    ) {
        let held = match self.pending.remove(pid) {
            Some(Req::Prompt(h)) => Some(h),
            _ => None,
        };
        let err = v.get("error").map(|e| match str_of(e, "message") {
            "" => e.to_string(),
            m => m.to_owned(),
        });
        // the answer uses up one cancel at most: another one may still be on its way
        let used = str_of(&v["result"], "stopReason") == "cancelled";
        self.settling = self.cancels > u32::from(used);
        let open = self.turn.as_ref().is_some_and(|t| t.pid == pid);
        match (open, err, held) {
            (false, Some(e), held) => {
                // refused before it started: no turn to end
                ev.push(note(
                    offset,
                    format!("{} did not take the prompt: {e}", F::NAME),
                ));
                if let Some(h) = held {
                    ev.push(AgentEvent::PromptDropped {
                        text: h.text,
                        how: h.how,
                        reason: DropReason::Refused(e),
                        id: h.id,
                    });
                }
            }
            (false, None, None) => {}
            (open, err, held) => {
                if !open {
                    // it ran without a line on the way (no marker answer, no content)
                    self.begin_turn(offset, pid, ev);
                    if let Some(h) = &held {
                        self.echo(offset, &h.text, ev);
                    }
                }
                let stop = match err {
                    Some(e) => StopReason::Error(e),
                    None => stop_reason(str_of(&v["result"], "stopReason")),
                };
                self.end_turn(stop, usage(&v["result"]["usage"]), ev);
            }
        }
        self.done.push_back(pid.to_owned());
        while self.done.len() > DONE_KEPT {
            self.done.pop_front();
        }
        self.stop = Stop::None;
        self.flush(out);
    }

    fn end_turn(&mut self, stop: StopReason, usage: Option<Usage>, ev: &mut Vec<AgentEvent>) {
        self.compact_turn_over(ev);
        self.close_turn_items(ev);
        if let Some(turn) = self.turn.take() {
            ev.push(AgentEvent::TurnEnded {
                stop,
                usage: usage.or(turn.usage),
                duration_ms: None,
            });
            self.off.turn_end();
        }
        self.update_status(ev);
    }

    /// What a turn leaves open when it ends: text and plan complete, tool calls still running
    /// fail, permission requests die (`ask_question` questions outlive the turn).
    fn close_turn_items(&mut self, ev: &mut Vec<AgentEvent>) {
        self.close_text(ev);
        self.close_plan(ItemStatus::Completed, ev);
        let calls: Vec<String> = self
            .tools
            .iter()
            .filter(|(_, t)| !t.done)
            .map(|(id, _)| id.clone())
            .collect();
        for id in calls {
            self.fail_tool(&id, ev);
        }
        // permission requests die with the turn; ask_question questions outlive it
        let perms: Vec<String> = self
            .questions
            .iter()
            .filter(|(_, a)| a.kind.perm_rpc().is_some())
            .map(|(id, _)| id.clone())
            .collect();
        for id in perms {
            self.drop_question(&id, "the turn ended", ev);
        }
        self.tools.clear();
    }

    // -- responses ------------------------------------------------------------------------------

    fn on_response(&mut self, offset: u64, v: &Value, ev: &mut Vec<AgentEvent>, out: &mut Out) {
        let id = match &v["id"] {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        if let Some((pid, text)) = split_marker(&id) {
            return self.on_marker(offset, pid, text, ev);
        }
        if self.turn.as_ref().is_some_and(|t| t.pid == id)
            || matches!(self.pending.get(&id), Some(Req::Prompt(_)))
        {
            return self.on_prompt_done(offset, &id, v, ev, out);
        }
        let err = v.get("error").map(|e| str_of(e, "message").to_owned());
        match self.pending.remove(&id) {
            Some(Req::Init) => match err {
                Some(e) => ev.push(note(offset, format!("{} initialize failed: {e}", F::NAME))),
                None => {
                    let ver = str_of(&v["result"]["agentInfo"], "version");
                    if !ver.is_empty() {
                        self.version = Some(ver.to_owned());
                    }
                }
            },
            Some(Req::Session(how)) => self.on_session(offset, how, v, err, ev, out),
            Some(Req::Model(m)) => {
                match err {
                    Some(e) => ev.push(note(
                        offset,
                        format!("{} did not switch to {m}: {e}", F::NAME),
                    )),
                    None => {
                        self.model = Some(m.clone());
                        ev.push(AgentEvent::ModelChanged(m));
                    }
                }
                self.flush(out);
            }
            Some(Req::Mode(mode)) => {
                match err {
                    Some(e) => ev.push(note(
                        offset,
                        format!("{} did not change mode: {e}", F::NAME),
                    )),
                    // agy confirms with a `current_mode_update`, a config option only here
                    None if F::CONFIG => ev.push(AgentEvent::PermissionMode(mode)),
                    None => {}
                }
                self.flush(out);
            }
            Some(Req::Effort(level)) => {
                if let Some(e) = err {
                    let why = format!("{} did not set the effort to {level}: {e}", F::NAME);
                    ev.push(note(offset, why));
                }
                self.flush(out);
            }
            Some(Req::Prompt(_)) => {} // handled above
            None => {
                if self.attached && !self.ready && v["result"]["sessionId"].is_string() {
                    // a session response of an earlier incarnation, for a driver that does not
                    // know the session yet (the daemon died in the handshake)
                    self.on_session(offset, SessionHow::New, v, None, ev, out);
                } else if self.turn.is_none() && v["result"]["stopReason"].is_string() {
                    // the end of a turn whose start the replay did not read (it began at a
                    // question asked in it): close what the turn left, as its end would have
                    self.close_turn_items(ev);
                }
            }
        }
    }

    fn on_session(
        &mut self,
        offset: u64,
        how: SessionHow,
        v: &Value,
        err: Option<String>,
        ev: &mut Vec<AgentEvent>,
        out: &mut Out,
    ) {
        self.loading = false;
        if let Some(e) = err {
            match how {
                SessionHow::Resume => self.send_session(SessionHow::Load, out),
                SessionHow::Load => {
                    ev.push(note(
                        offset,
                        format!(
                            "{} could not resume session {}: {e}. Started a new session.",
                            F::NAME,
                            self.sid_or_empty()
                        ),
                    ));
                    self.sid = None;
                    self.send_session(SessionHow::New, out);
                }
                SessionHow::New => {
                    ev.push(note(
                        offset,
                        format!("{} could not start a session: {e}", F::NAME),
                    ));
                }
                // no new session in its place: it would be a chat without the history
                SessionHow::Fork => {
                    ev.push(note(
                        offset,
                        format!("{} could not fork the session: {e}", F::NAME),
                    ));
                }
            }
            return;
        }
        let r = &v["result"];
        let sid = match str_of(r, "sessionId") {
            "" => self.sid_or_empty(),
            s => s.to_owned(),
        };
        if sid.is_empty() {
            return ev.push(AgentEvent::Raw(v.clone()));
        }
        // agy says `models`, opencode has the model among its config options
        let current = match (str_of(&r["models"], "currentModelId"), config(r, "model")) {
            ("", None) => None,
            ("", Some(o)) => Some(str_of(o, "currentValue").to_owned()).filter(|m| !m.is_empty()),
            (m, _) => Some(m.to_owned()),
        };
        self.close_text(ev); // the end of a loaded history
        self.sid = Some(sid.clone());
        self.model.clone_from(&current);
        self.ready = true;
        self.off.item_close(HANDSHAKE);
        ev.push(AgentEvent::Started {
            agent_sid: sid,
            model: current.clone(),
        });
        let mode = match (str_of(&r["modes"], "currentModeId"), config(r, "mode")) {
            ("", Some(o)) => str_of(o, "currentValue"),
            (m, _) => m,
        };
        if !mode.is_empty() {
            ev.push(AgentEvent::PermissionMode(mode.to_owned()));
        }
        if let Some(m) = self
            .want_model
            .take()
            .filter(|m| Some(m) != current.as_ref())
        {
            self.send_model(&m, out);
        }
        // the effort only when the agent offers that level, and it is not the current one
        let effort = config(r, "effort");
        if let Some(level) = self
            .want_effort
            .take()
            .filter(|l| effort.is_some_and(|o| str_of(o, "currentValue") != l && offers(o, l)))
        {
            self.send_config("effort", &level, Req::Effort(level.clone()), out);
        }
        self.flush(out);
    }

    // -- session updates ------------------------------------------------------------------------

    // -- questions ------------------------------------------------------------------------------

    /// One parsed stdout line.
    fn line(&mut self, offset: u64, line: &[u8], ev: &mut Vec<AgentEvent>, out: &mut Out) {
        let v = match common::parse(line) {
            Some(v) if v.is_object() => v,
            Some(v) => {
                ev.push(AgentEvent::Raw(v));
                return;
            }
            None if line.iter().all(u8::is_ascii_whitespace) => return,
            None => {
                ev.push(common::raw_text(line));
                return;
            }
        };
        let method = str_of(&v, "method");
        let has_id = v.get("id").is_some_and(|i| !i.is_null());
        match (method, has_id) {
            ("", true) => self.on_response(offset, &v, ev, out),
            ("session/update", false) => self.on_update(offset, &v, ev),
            ("session/request_permission", true) => self.on_permission(offset, &v, ev),
            (m, true) => {
                // an agent request we do not serve: refuse it, or the agent waits forever
                out.line(&json!({"jsonrpc": "2.0", "id": v["id"], "error": {"code": -32601, "message": format!("FEMME does not serve {m}")}}));
                ev.push(AgentEvent::Raw(v));
            }
            _ => ev.push(AgentEvent::Raw(v)),
        }
    }
}

/// The holder-of-the-handshake key in [`Offsets`]: the replay has to start before the session
/// response until it has been seen.
const HANDSHAKE: &str = "\u{0}handshake";

impl<F: Flavor> Driver for AcpDriver<F> {
    fn agent(&self) -> Agent {
        F::AGENT
    }

    fn spawn(&self, l: &Launch) -> Spawn {
        F::spawn(l)
    }

    fn tui(&self, l: &Launch) -> Option<Spawn> {
        F::tui(l)
    }

    fn on_start(&mut self, l: &Launch, out: &mut Out) {
        self.launch = l.clone();
        self.want_model = l.model.clone().filter(|m| !m.is_empty());
        self.want_effort = l.effort.clone().filter(|e| F::CONFIG && !e.is_empty());
        self.sid = l.resume.clone().filter(|r| !r.is_empty());
        self.off.item_open(HANDSHAKE, self.next_line);
        self.send(
            out,
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
                "clientInfo": {"name": "femme", "version": "1"},
            }),
            Req::Init,
        );
        // a copy of another session (both agents answer `session/fork` with the copy's id;
        // opencode's keeps the model, agy's is set after it like any session's)
        let how = match (&self.sid, &l.fork_from) {
            (Some(_), _) => SessionHow::Resume,
            (None, Some(_)) => SessionHow::Fork,
            (None, None) => SessionHow::New,
        };
        self.send_session(how, out);
    }

    fn attach(&mut self, l: &Launch, a: &Attach, _out: &mut Out) {
        self.launch = l.clone();
        self.attached = true;
        self.epoch = a.epoch.max(1);
        self.off.start_at(a.resume_offset);
        self.next_line = a.resume_offset;
        self.sid.clone_from(&a.agent_sid);
        self.model.clone_from(&a.model);
        self.ready = a.agent_sid.is_some();
        if !self.ready {
            self.off.item_open(HANDSHAKE, a.resume_offset);
            self.want_model = l.model.clone().filter(|m| !m.is_empty());
        }
        self.given = a
            .answers
            .iter()
            .map(|(id, ans)| (id.clone(), (a.resume_offset, ans.clone())))
            .collect();
    }

    fn on_line(&mut self, offset: u64, line: &[u8], out: &mut Out) -> Vec<AgentEvent> {
        self.off.seen(offset, line);
        self.next_line = offset.saturating_add(line.len() as u64).saturating_add(1);
        let mut ev = std::mem::take(&mut self.later);
        self.line(offset, line, &mut ev, out);
        if self.said && matches!(self.stop, Stop::Early(_)) {
            self.stop_turn(out);
        }
        // answers and cancels reported in front of this line may have changed the status
        self.update_status(&mut ev);
        ev
    }

    fn prompt(&mut self, text: &str, how: PromptHow, out: &mut Out) -> Result<(), Error> {
        if self.exited {
            return Err(Error::State(F::EXITED));
        }
        let h = common::held(text, how);
        if self.starting() {
            self.stop.hold(&mut self.queue, h, true);
            return Ok(());
        }
        if !self.busy() {
            self.send_prompt(h, out);
            return Ok(());
        }
        match how {
            // An ACP agent takes no second prompt while one runs (opencode says it can and then
            // refuses it): a message meant for the running turn waits for its end instead of
            // being thrown back at the person who typed it.
            PromptHow::Steer | PromptHow::Queue => common::hold(&mut self.queue, h),
            PromptHow::InterruptThenSend => {
                common::hold(&mut self.queue, h);
                self.stop_turn(out);
            }
        }
        Ok(())
    }

    /// `session/cancel` (open permission requests answered `cancelled` first). Before the session is
    /// ready the first held prompt is cancelled once it is written. Idle: `Ok`, nothing written.
    /// Held prompts stay.
    fn interrupt(&mut self, out: &mut Out) -> Result<(), Error> {
        if self.exited {
            return Err(Error::State(F::EXITED));
        }
        if self.ready && self.busy() {
            self.stop_turn(out);
        } else if self.starting() && !self.queue.is_empty() {
            self.stop = Stop::Front;
        }
        Ok(())
    }

    /// `ask_question`: the answer goes out as a prompt (see the module docs). A permission
    /// request: an option by index (`Option`, one-element `Options`) or label (`Text`); `Cancel`
    /// is the `cancelled` outcome.
    fn answer(&mut self, request_id: &str, answer: &Answer, out: &mut Out) -> Result<(), Error> {
        self.answer_question(request_id, answer, out)
    }

    /// `session/set_model {modelId}` (agy: `gemini-3.8-flash-low`, ... from `agy models`) or the
    /// `model` config option (opencode: `provider/model`, `subq/subq-savant-1.4`); confirmed by
    /// [`AgentEvent::ModelChanged`]. Before the session is ready it is sent once it is.
    fn set_model(&mut self, model: &str, out: &mut Out) -> Result<(), Error> {
        if self.exited {
            return Err(Error::State(F::EXITED));
        }
        let model = model.trim();
        if model.is_empty() {
            return Err(Error::Bad("empty model id".into()));
        }
        if self.ready {
            self.send_model(model, out);
        } else {
            self.want_model = Some(model.to_owned());
        }
        Ok(())
    }

    /// `session/set_mode` (agy: `default`, `accept-edits`, `plan`; confirmed by agy's
    /// `current_mode_update`) or the `mode` config option (opencode: `build`, `plan`; confirmed by
    /// its answer). Either way the confirmation is [`AgentEvent::PermissionMode`].
    fn set_permission_mode(&mut self, mode: &str, out: &mut Out) -> Result<(), Error> {
        if self.exited {
            return Err(Error::State(F::EXITED));
        }
        if !self.ready {
            return Err(Error::State(F::NOT_STARTED));
        }
        let req = Req::Mode(mode.to_owned());
        if F::CONFIG {
            self.send_config("mode", mode, req, out);
        } else {
            let p = json!({"sessionId": self.sid_or_empty(), "modeId": mode});
            self.send(out, "session/set_mode", p, req);
        }
        Ok(())
    }

    fn resume_offset(&self) -> u64 {
        self.off.resume()
    }

    fn wake_at(&self) -> Option<Instant> {
        let after = match self.stop {
            _ if self.settling => SETTLE,
            Stop::Early(_) => STOP_AGAIN,
            _ => return None,
        };
        self.cancelled_at.map(|t| t + after)
    }

    fn wake(&mut self, out: &mut Out) -> Vec<AgentEvent> {
        let mut ev = Vec::new();
        if std::mem::take(&mut self.settling) {
            self.flush(out);
            // the message that waited may be gone
            if !self.busy() {
                self.update_status(&mut ev);
            }
        } else if matches!(self.stop, Stop::Early(_)) {
            self.send_cancel(out);
        }
        ev
    }

    fn stopping(&self) -> bool {
        self.stop.holds()
    }

    fn held_prompts(&self) -> Vec<HeldPrompt> {
        self.queue.iter().cloned().collect()
    }

    fn pending_answers(&self) -> Vec<(String, Answer)> {
        let floor = self.off.resume();
        self.given
            .iter()
            .filter(|(_, (at, _))| *at >= floor)
            .map(|(id, (_, a))| (id.clone(), a.clone()))
            .collect()
    }

    fn agent_session_id(&self) -> Option<&str> {
        self.sid.as_deref().filter(|_| self.ready)
    }

    fn status(&self) -> AgentStatus {
        self.status
    }

    fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    fn on_exit(&mut self, code: Option<i32>) -> Vec<AgentEvent> {
        let mut ev = std::mem::take(&mut self.later);
        self.exited = true;
        self.stop = Stop::None;
        self.settling = false;
        let ids: Vec<String> = self.questions.keys().cloned().collect();
        for id in ids {
            let why = format!("{} exited", F::NAME);
            self.drop_question(&id, &why, &mut ev);
        }
        if let Some(t) = self.text.take() {
            self.off.item_close(&t.id);
            ev.push(done(
                &t.id,
                t.kind,
                ItemStatus::Failed,
                text_body(t.kind, t.text),
            ));
        }
        self.close_plan(ItemStatus::Failed, &mut ev);
        let calls: Vec<String> = self
            .tools
            .iter()
            .filter(|(_, t)| !t.done)
            .map(|(id, _)| id.clone())
            .collect();
        for id in calls {
            self.fail_tool(&id, &mut ev);
        }
        self.compact_turn_over(&mut ev);
        let open = self.turn.take().map(|t| t.pid);
        if open.is_some() {
            ev.push(AgentEvent::TurnEnded {
                stop: StopReason::Interrupted,
                usage: None,
                duration_ms: None,
            });
            self.off.turn_end();
        }
        self.tools.clear();
        self.update_status(&mut ev);
        let exited = |h: HeldPrompt| AgentEvent::PromptDropped {
            text: h.text,
            how: h.how,
            reason: DropReason::Exited,
            id: h.id,
        };
        // written and never begun (the open turn's prompt was read: it is not dropped)
        for (id, r) in std::mem::take(&mut self.pending) {
            if let Req::Prompt(h) = r {
                if open.as_deref() != Some(id.as_str()) {
                    ev.push(exited(h));
                }
            }
        }
        for (i, h) in std::mem::take(&mut self.queue).into_iter().enumerate() {
            let text = format!("Not sent, {} exited: {}", F::NAME, h.text);
            ev.push(exited(h));
            ev.push(done(
                &format!("o{}:unsent{i}", self.next_line),
                ItemKind::Event,
                ItemStatus::Completed,
                body(&items::Event {
                    text,
                    ..Default::default()
                }),
            ));
        }
        ev.push(AgentEvent::Exited { code });
        ev
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Request ids: `f<n>` for a fresh process, `f<epoch>-<n>` after a re-attach.
    #[test]
    fn request_ids_carry_the_epoch() {
        let mut d = AcpDriver::<crate::agy::Agy>::new();
        let mut out = Out::default();
        d.on_start(&Launch::default(), &mut out);
        let ids: Vec<Value> = out
            .lines()
            .iter()
            .map(|l| serde_json::from_str::<Value>(l).unwrap()["id"].clone())
            .collect();
        assert_eq!(ids, [json!("f1"), json!("f2")]);
        let mut d = AcpDriver::<crate::agy::Agy>::new();
        let mut out = Out::default();
        d.attach(
            &Launch::default(),
            &Attach {
                agent_sid: Some("s".into()),
                epoch: 3,
                ..Attach::default()
            },
            &mut out,
        );
        assert!(out.stdin.is_empty());
        d.set_model("m", &mut out).unwrap();
        assert!(out.lines()[0].contains("\"f3-1\""));
    }
}
