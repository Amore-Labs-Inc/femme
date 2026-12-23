//! Replicated state: sessions, panes, transcript items, issues. Every row has a monotonic `rev`
//! (one counter per daemon). Clients subscribe with the highest rev they hold and receive rows
//! with a higher rev; deletes are tombstones.

use serde::{Deserialize, Serialize};

use crate::{PaneId, Sid};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Agent {
    Shell,
    Claude,
    Codex,
    Pi,
    /// Google's Antigravity CLI (`agy`), driven over its Agent Client Protocol server (`agy acp`).
    Antigravity,
    /// opencode, driven over its Agent Client Protocol server (`opencode acp`). Appended: postcard
    /// numbers variants in order.
    Opencode,
    /// Qwen Code on Exposure Inference (`exposure-qwen --acp`, installed by exposureai.org's
    /// `install-qwen.sh`), driven over the Agent Client Protocol. Appended like the others.
    Qwen,
}

/// How the agent runs: headless (stream-json pipes, structured transcript) or in a PTY (its own TUI).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Mode {
    Headless,
    Tui,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SessionStatus {
    Starting,
    Idle,
    Working,
    /// Waiting on a question for the user.
    Blocked,
    Paused,
    /// Daemon found the session's holder gone (e.g. after a reboot).
    Interrupted,
    Crashed,
    Failed,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Attention {
    #[default]
    None,
    Blocked,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub id: Sid,
    /// Short unique handle used in compat ids (`w<handle>:p<no>`) and URLs.
    pub handle: String,
    pub rev: u64,
    /// Name an API key or the board gave it (`/api/agents/{name}`).
    pub name: Option<String>,
    /// `board`, `issue:<n>`, `key:<name>`.
    pub owner: String,
    pub agent: Agent,
    pub mode: Mode,
    pub cwd: String,
    pub label: Option<String>,
    /// The agent's own session/thread id (`claude --resume`, Codex thread id).
    pub agent_sid: Option<String>,
    pub model: Option<String>,
    pub status: SessionStatus,
    pub attention: Attention,
    /// Unix ms.
    pub created: i64,
    pub closed: Option<i64>,
    /// Claude's permission mode (`manual`, `acceptEdits`, `plan`, `auto`, `bypassPermissions`,
    /// ...), when known.
    pub permission: Option<String>,
    /// The agent's context window, once it reported one (Claude: every assistant message says
    /// what the call read, the turn's result how big the window is). The composer's XP bar.
    pub context: Option<Context>,
    /// How hard Claude thinks (`low` ... `max`), when the daemon set it or `/effort` changed it.
    pub effort: Option<String>,
    /// Claude's `/goal`, while one is set or was just judged: the condition and the checker's
    /// last verdict. `None` when the session never had one, or the next prompt after `Met`.
    pub goal: Option<Goal>,
    /// Claude's live background work (2.1.327): the shells, Monitors and agents that go on
    /// running across turns, as its last `background_tasks_changed` listed them. Empty when the
    /// agent process is not running.
    #[serde(default)]
    pub bg_tasks: Vec<BgTask>,
    /// The chat that spawned this one (`femmed spawn`, `Req::SessionCreate.parent`): the sidebar
    /// lists it under that chat. Set when the session is made and never changed.
    #[serde(default)]
    pub parent: Option<Sid>,
}

/// One background task of a Claude session, as `system/background_tasks_changed` lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BgTask {
    pub task_id: String,
    /// `local_bash`, `local_agent`, `monitor_*`, ...
    pub task_type: String,
    pub description: String,
    /// Unix ms when the daemon first saw the task listed (0 from a driver).
    #[serde(default)]
    pub since: i64,
}

/// One MCP server of a Claude session, as `system/init` and the `mcp_status` control request list
/// it. Only what a client shows: the server's `config` (it can hold keys) never leaves the daemon.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServer {
    /// As Claude names it: `claude.ai Google Drive`, `context7`, `plugin:x:y`.
    pub name: String,
    /// `connected`, `needs-auth`, `failed`, `pending`, `disabled`.
    pub status: String,
    /// The chat tried to use it while it needed sign-in (a failed call, or Claude said so).
    #[serde(default)]
    pub wanted: bool,
}

/// A `/goal` of a Claude session (2.1.319+): a Stop hook keeps Claude working until a checker
/// judges `condition` met. The transcript on disk says each verdict as a `goal_status` line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Goal {
    pub condition: String,
    pub state: GoalState,
    /// What the checker said on its last verdict (`NotMet`, `Met`).
    pub reason: Option<String>,
}

/// How the reason of a goal starts that only its own limit ended ("or stop after 20 turns", a
/// budget; Claude Code 2.1.354 writes `"met":true,"unfinished":true`). The state stays `Met` (the
/// goal is over) and no variant is added, so an app older than the daemon still decodes it and
/// shows a truthful reason.
pub const GOAL_STOPPED: &str = "Stopped at its own limit, not met: ";

impl Goal {
    /// The goal is over because its own limit ran out, not because the condition was met.
    pub fn stopped_short(&self) -> bool {
        self.state == GoalState::Met && self.said() != self.reason.as_deref()
    }

    /// The checker's reason as it gave it, without [`GOAL_STOPPED`].
    pub fn said(&self) -> Option<&str> {
        let r = self.reason.as_deref()?;
        Some(r.strip_prefix(GOAL_STOPPED).unwrap_or(r))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GoalState {
    /// Set, no verdict yet (or Claude is working on after a `NotMet`).
    Active,
    /// The checker said no; Claude goes on.
    NotMet,
    /// The checker said yes: `Goal achieved`.
    Met,
    /// `/goal clear`.
    Cleared,
}

/// How full an agent's context window is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Context {
    /// Tokens the latest model call read: the conversation so far (input, cache read and cache
    /// write).
    pub used: u64,
    /// The window in tokens; 0 until the agent said (Claude: at the end of the first turn).
    pub window: u64,
    /// Times the conversation was compacted. The XP bar's level is one more than this.
    pub compactions: u32,
    /// Tokens at which the agent compacts by itself (Claude: its `autoCompactWindow` minus its
    /// buffer), far below `window` when the user lowered it. `None` until the agent said.
    #[serde(default)]
    pub compact_at: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PaneKind {
    /// The agent's TUI (TUI mode only).
    Agent,
    Shell,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pane {
    pub id: PaneId,
    pub rev: u64,
    pub kind: PaneKind,
    pub title: String,
}

/// Transcript item kinds. Bodies are JSON (see [`Item::body`]), shaped per kind by `femme-agents`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ItemKind {
    /// What the user said. A prompt sent from a client is stored before the agent gets it, with
    /// `op` (the `Req::Prompt`'s op id) in its body: `Pending` while the agent has not echoed it,
    /// `Completed` with `read_at` (unix ms) once it has, `Failed` when the agent did not get it
    /// (`Req::Resend` gives it again). The echo itself is then an `Event` at the point the agent
    /// read it, its body's `read` naming this item. A message typed in the agent's own terminal
    /// is its echo, `Completed`, without `op` or `read_at`.
    UserMessage,
    /// A message another Claude Code session on this machine sent (SendMessage), not the user's.
    PeerMessage,
    AssistantMessage,
    Thinking,
    ToolCall,
    ToolResult,
    Question,
    Plan,
    /// Status/system events shown inline (model change, interrupt, rate limit, …).
    Event,
    TurnStart,
    TurnEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ItemStatus {
    InProgress,
    Completed,
    Failed,
    /// Question awaiting an answer.
    Pending,
    Answered,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub sid: Sid,
    /// Agent-assigned id when it has one, else a ULID.
    pub item_id: String,
    /// Order within the session.
    pub seq: u64,
    pub rev: u64,
    pub kind: ItemKind,
    pub status: ItemStatus,
    /// First ~512 bytes of the text, for list rows and the phone board.
    pub preview: String,
    /// JSON body, inline when ≤ 4 KiB; else `blob_hash` is set and the client fetches on expand.
    pub body: Option<String>,
    pub blob_hash: Option<[u8; 32]>,
    /// Unix ms.
    pub ts: i64,
    /// Set on a subagent's items: the id of the tool call (Agent) that spawned it. The main
    /// transcript shows items without one; a subagent view shows the items with its id.
    pub parent: Option<String>,
}

/// A question an agent asks the user (AskUserQuestion, plan approval, Codex `requestUserInput`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub request_id: String,
    pub prompt: String,
    pub options: Vec<String>,
    pub multi: bool,
    /// Free text allowed (an "Other" answer).
    pub free_text: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

/// Issue statuses as the board stores them today (`STATUSES` in board/src/main.rs), same order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum IssueStatus {
    Open,
    Working,
    Waiting,
    Paused,
    Pr,
    Done,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    pub id: u64,
    pub rev: u64,
    pub repo: String,
    pub title: String,
    pub body: String,
    pub status: IssueStatus,
    pub pr_url: Option<String>,
    pub note: Option<String>,
    pub session: Option<Sid>,
    /// Unix ms; set when paused for a rate limit.
    pub resume_at: Option<i64>,
    pub created: i64,
    pub updated: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Entity {
    Session,
    Pane,
    Item,
    Issue,
}

/// One replicated row, as carried by `S2C::Changes`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
// a session row is the big one and most rows are sessions: a box would be one more allocation
// per row for every match on it to unwrap
#[allow(clippy::large_enum_variant)]
pub enum Row {
    Session(Session),
    Pane(Pane),
    Item(Item),
    Issue(Issue),
    /// `id` is the entity's id as text (session ULID, `sid:no`, `sid/item_id`, issue number).
    Tombstone {
        entity: Entity,
        id: String,
        rev: u64,
    },
}

impl Row {
    pub fn rev(&self) -> u64 {
        match self {
            Row::Session(s) => s.rev,
            Row::Pane(p) => p.rev,
            Row::Item(i) => i.rev,
            Row::Issue(i) => i.rev,
            Row::Tombstone { rev, .. } => *rev,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Goal` and `GoalState` as apps built before 2.1.354's ending read them.
    #[derive(Debug, PartialEq, Deserialize)]
    struct OldGoal {
        condition: String,
        state: OldGoalState,
        reason: Option<String>,
    }

    #[derive(Debug, PartialEq, Deserialize)]
    enum OldGoalState {
        Active,
        NotMet,
        Met,
        Cleared,
    }

    #[test]
    fn a_goal_stopped_at_its_limit_is_met_on_the_wire_and_says_so_in_its_reason() {
        let goal = |state, reason: Option<String>| Goal {
            condition: "c".into(),
            state,
            reason,
        };
        let stopped = goal(
            GoalState::Met,
            Some(format!("{GOAL_STOPPED}2 turns ran out")),
        );
        assert!(stopped.stopped_short());
        assert_eq!(stopped.said(), Some("2 turns ran out"));
        let met = goal(GoalState::Met, Some("done".into()));
        assert!(!met.stopped_short());
        assert_eq!(met.said(), Some("done"));
        assert!(!goal(GoalState::Met, None).stopped_short());
        // only an ending is one: the same words on a goal still pursued are the checker's own
        assert!(!goal(GoalState::NotMet, stopped.reason.clone()).stopped_short());

        // an app older than the daemon decodes it: no fifth variant, the same three fields
        let old: OldGoal = postcard::from_bytes(&postcard::to_stdvec(&stopped).unwrap()).unwrap();
        assert_eq!(old.state, OldGoalState::Met);
        assert_eq!(old.reason, stopped.reason);
        for (i, s) in [
            GoalState::Active,
            GoalState::NotMet,
            GoalState::Met,
            GoalState::Cleared,
        ]
        .into_iter()
        .enumerate()
        {
            // exhaustive: a new variant fails to compile here before it breaks an old app
            match s {
                GoalState::Active | GoalState::NotMet | GoalState::Met | GoalState::Cleared => {}
            }
            assert_eq!(postcard::to_stdvec(&s).unwrap(), [i as u8]);
        }
    }
}
