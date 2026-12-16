//! Desktop ↔ daemon control protocol (`ctrl` stream, priority 5; `events` stream, priority 3).
//! Resume = a new connection + `Hello` with cursors. There is no ack/replay layer: state is
//! rev-based, terminals are frame-based, requests are deduped by `OpId`.

use serde::{Deserialize, Serialize};

use crate::state::{Agent, IssueStatus, Item, McpServer, Mode, Row};
use crate::{OpId, PaneId, Sid};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Cursors {
    /// Daemon database epoch; a mismatch means "forget everything".
    pub epoch: u64,
    /// Highest rev held for the global scope (sessions, panes, issues).
    pub global_rev: Option<u64>,
    /// Highest item rev held per session the client has open.
    pub sessions: Vec<(Sid, u64)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Scope {
    /// Sessions, panes and issues.
    Global,
    /// Transcript items of one session.
    Session(Sid),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum C2S {
    Hello {
        proto: u16,
        client_instance: u128,
        cursors: Cursors,
    },
    Req {
        op: OpId,
        req: Req,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PromptHow {
    /// Run after the current turn.
    Queue,
    /// Inject into the running turn.
    Steer,
    InterruptThenSend,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub name: String,
    /// Uploaded first via `Req::Upload`.
    pub blob: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Answer {
    Option(u16),
    Options(Vec<u16>),
    Text(String),
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IssueField {
    Repo(String),
    Title(String),
    Body(String),
    Status(IssueStatus),
    Note(Option<String>),
    PrUrl(Option<String>),
    /// The session working the issue: the daemon's own link (`None` unlinks).
    Session(Option<Sid>),
    /// When a paused issue may resume, unix ms (`None` clears).
    ResumeAt(Option<i64>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Req {
    /// Rows with rev > `after` (or everything when `None`), then live changes.
    Subscribe {
        scope: Scope,
        after: Option<u64>,
    },
    Unsubscribe {
        scope: Scope,
    },
    TranscriptPage {
        sid: Sid,
        before_seq: u64,
        limit: u16,
    },
    BlobGet {
        hash: [u8; 32],
    },
    SessionCreate {
        cwd: String,
        agent: Agent,
        mode: Mode,
        label: Option<String>,
        name: Option<String>,
        prompt: Option<String>,
        /// The agent's model (`None`: its default). A Claude model that names its maker
        /// (`deepseek/deepseek-v4.1-flash-ultrafast`) runs through OpenGateway.
        model: Option<String>,
        /// An existing conversation of the agent's to go on with (Claude: the uuid of
        /// `~/.claude/projects/*/<uuid>.jsonl`): the session resumes it and its transcript shows
        /// what it holds. `Conflict` while another Claude has it open.
        #[serde(default)]
        resume: Option<String>,
        /// With `resume`: start as a copy of that conversation (Claude's `--fork-session`) instead
        /// of taking it over. The original goes on untouched, open elsewhere or not; the copy
        /// gets the model and effort of the session that holds the original.
        #[serde(default)]
        fork: bool,
        /// Reasoning effort to start at (`low` ... `max`), where the agent takes one; `None` is
        /// the agent's own default.
        #[serde(default)]
        effort: Option<String>,
        /// The chat this one is spawned from ([`crate::state::Session::parent`]).
        #[serde(default)]
        parent: Option<Sid>,
    },
    SessionClose {
        sid: Sid,
    },
    Prompt {
        sid: Sid,
        text: String,
        attachments: Vec<Attachment>,
        how: PromptHow,
    },
    Interrupt {
        sid: Sid,
    },
    /// Moves the task the turn waits for (a Bash command or a subagent; the tool call
    /// `tool_use_id`, or every foreground task with `None`) to the background, as Ctrl+B does in
    /// Claude's TUI: the turn goes on and the task's end comes later as an event. `Busy` when
    /// nothing runs in the foreground.
    Background {
        sid: Sid,
        tool_use_id: Option<String>,
    },
    AnswerQuestion {
        sid: Sid,
        request_id: String,
        answer: Answer,
    },
    Takeover {
        sid: Sid,
        to: Mode,
    },
    SetModel {
        sid: Sid,
        model: String,
    },
    PaneOpen {
        sid: Sid,
    },
    PaneClose {
        pane: PaneId,
    },
    IssueCreate {
        repo: String,
        title: String,
        body: String,
    },
    /// Per-field merge: 409 only when a changed field moved past `base_rev`.
    IssuePatch {
        id: u64,
        base_rev: u64,
        fields: Vec<IssueField>,
    },
    IssueDelete {
        id: u64,
    },
    /// Opens a `bulk` stream for the bytes; `Resp::UploadStream` names it.
    Upload {
        name: String,
        len: u64,
    },
    FsList {
        sid: Sid,
        path: String,
    },
    FsRead {
        sid: Sid,
        path: String,
    },
    /// Writes `data` at `offset` of the file `path` names (the path rules of `FsRead`), in pieces
    /// of at most [`MAX_FS_WRITE`] bytes: the first piece (`offset` 0) makes `<name>.part`, the
    /// one that reaches `total` renames it into place. A name already taken gets a ` (2)` suffix
    /// unless `replace`; with `replace`, `was` (the sha256 of the file as it was read) refuses the
    /// write with `Conflict` when the file changed meanwhile. Answered with `Resp::FsWritten`.
    FsWrite {
        sid: Sid,
        path: String,
        offset: u64,
        total: u64,
        data: Vec<u8>,
        replace: bool,
        was: Option<[u8; 32]>,
    },
    /// A folder as a zip archive (the path rules of `FsRead`, the size cap of `FsRead` on the
    /// archive): `Resp::FsData` holds the bytes.
    FsZip {
        sid: Sid,
        path: String,
    },
    /// The folders inside `path`, for picking a project's folder before any session runs there:
    /// `~` and a relative path mean the home folder, and the folder must lie under it. With
    /// `make` a missing folder is created first. Answered with `Resp::Folders`.
    Folders {
        path: String,
        make: bool,
    },
    /// One call of the web app's JSON API (`/api/accounts`, `/api/keys`, …) made by the daemon
    /// on the desktop's behalf, as the owner: the accounts overlay shows what the board shows.
    /// `method` is GET, POST or DELETE; `body` is the JSON to send (empty for none).
    ///
    /// One path is the daemon's own and never reaches the web app: `POST /api/usage` with a
    /// feature's name as the body (plain text, a few words) says the person used something only
    /// the client knows of, a switch in its menu or a panel it opened, for the daemon's usage log
    /// (`femmed usage`). Answered with status 204; a daemon older than that refuses the path, so
    /// a client sends it and ignores the answer.
    BoardApi {
        method: String,
        path: String,
        body: String,
    },
    /// Stores `data` as a blob and answers its hash: what a `Prompt` attachment names. At most
    /// [`MAX_BLOB_PUT`] bytes.
    BlobPut {
        name: String,
        data: Vec<u8>,
    },
    /// The per-account rotation caps (percent of the 5-hour and the 7-day window at which the
    /// box moves off an account); accounts without one use the box's `CAP` / `FABLE_CAP`.
    Caps,
    /// Sets (or with both `None`, clears) an account's caps. `account` is cswap's number.
    SetCap {
        account: u32,
        five_hour: Option<u8>,
        weekly: Option<u8>,
    },
    /// What the daemon is: its version and the commit the box was deployed from.
    ServerInfo,
    /// The `/` commands a Claude session takes (from the last `claude` that started, plus
    /// FEMME's own `btw`). Answered with `Resp::Commands`.
    Commands,
    /// The session's next permission mode, the way Shift+Tab steps through them in Claude.
    CyclePermission {
        sid: Sid,
    },
    /// Renames the session for the lists (`label`; `None` clears it).
    SessionLabel {
        sid: Sid,
        label: Option<String>,
    },
    /// `femmed show`: the agent shows the user a file. The blob (a `BlobPut`) is saved beside the
    /// session's uploads and an assistant item with `caption` and an `Attached:` line is appended.
    Show {
        sid: Sid,
        name: String,
        blob: [u8; 32],
        caption: String,
    },
    /// The box repo's open pull requests (`gh pr list`). Answered with `Resp::Prs`.
    Prs,
    /// A pull request's demo video, `Pr::video` (a file in `<state>/pr-videos`). Answered with
    /// `Resp::Blob`.
    PrVideo {
        name: String,
    },
    /// Squash-merges the pull request into main; the box's deploy timer then ships it. One that
    /// conflicts with main is merged once Claude has resolved it (`Pr::merging`): `Resp::Ok` either way.
    PrMerge {
        number: u64,
    },
    /// Closes the pull request without merging and deletes its branch.
    PrClose {
        number: u64,
    },
    /// Starts a Claude chat (label `fix #<number>`) in a worktree of the pull request's branch that
    /// merges main in, resolves the conflicts, tests and pushes. Answered with `Resp::Session`; a
    /// fix already running for it is answered with that one.
    PrFix {
        number: u64,
    },
    /// Reads (`on: None`) or sets whether a merge from FEMME starts a fix for every
    /// `claude-update/*` pull request it leaves conflicting. Answered with `Resp::PrAutoFix`.
    PrAutoFix {
        on: Option<bool>,
    },
    /// Gives the agent again a message it did not get (a `UserMessage` in `Failed`, see
    /// [`ItemKind::UserMessage`](crate::state::ItemKind::UserMessage)). The message stays where
    /// it is in the transcript and waits again.
    Resend {
        sid: Sid,
        item_id: String,
    },
    /// The session whose agent is the Claude conversation `agent_sid` (`femmed show` finds its own
    /// chat by the process it runs under). Answered with `Resp::Session`, `NotFound` for none.
    SessionOf {
        agent_sid: String,
    },
    /// Asks for pushes to this phone: `token` is where they go (an ntfy topic for `Ntfy`), `rules`
    /// which ones. The registration belongs to the calling device, one token per device: a new
    /// token replaces the device's old one, and a revoked device gets none. `Apns` and `Fcm` are
    /// answered `Unsupported` until their relay exists. Answered with `Resp::Ok`.
    PushRegister {
        platform: PushPlatform,
        token: String,
        rules: PushRules,
    },
    /// Stops the pushes to `token` (the caller's own registration). `Resp::Ok`, also when there
    /// was none.
    PushUnregister {
        token: String,
    },
    /// Esc right after sending, before the agent has shown any reply: takes the session's newest
    /// message back. The turn is stopped, the agent forgets the message and what it did for it,
    /// and the message's rows leave the transcript. Answered with `Resp::TakenBack` (the text, for
    /// the input it goes back into), or with `Resp::Ok` when the turn could only be interrupted
    /// (not a Claude session, or Claude did not give the message up): then it is `Interrupt`.
    TakeBack {
        sid: Sid,
    },
    /// Stops the background task `task_id` of a headless Claude session (one of
    /// [`Session::bg_tasks`](crate::state::Session::bg_tasks)), as `x` does in Claude's `/tasks`.
    /// Its end comes as an event and the next task list no longer has it.
    TaskStop {
        sid: Sid,
        task_id: String,
    },
    /// The end of a background shell's or Monitor's output (Claude's last 8 KiB). Answered with
    /// `Resp::TaskOutput`; `NotFound` when Claude has no such task.
    TaskOutput {
        sid: Sid,
        task_id: String,
    },
    /// Claude Code's own conversations on the daemon's machine
    /// (`~/.claude/projects/*/<uuid>.jsonl`) that no open session holds: the ones run in a
    /// terminal, and those of closed chats. Newest first, at most `limit`. Answered with
    /// `Resp::Conversations`; `SessionCreate.resume` goes on with one.
    Conversations {
        limit: u16,
    },
    /// The same for pi's own sessions (`~/.pi/agent/sessions/*/<time>_<id>.jsonl`): what the
    /// deepseek and inkling chats ran on, listed as `Conversation` (`uuid` is pi's session id).
    /// Answered with `Resp::PiConversations`; a headless `Agent::Pi` `SessionCreate.resume` goes
    /// on with one.
    PiConversations {
        limit: u16,
    },
    /// The MCP servers of a headless Claude session as its `claude` has them now (the terminal's
    /// `/mcp`, which `claude -p` does not have). Answered with `Resp::Mcp`.
    McpStatus {
        sid: Sid,
    },
    /// Starts the sign-in of the claude.ai connector `server` (as the session's `claude` names it,
    /// `claude.ai Google Drive`): runs `claude mcp login "<server>" --no-browser` as the chat's
    /// `claude` would run and answers with the claude.ai page that authorizes it
    /// (`Resp::McpSignIn.url`). Any other server needs a redirect URL pasted back, which FEMME does
    /// not do: the answer is the command to run (`Resp::McpSignIn.command`).
    McpSignIn {
        sid: Sid,
        server: String,
    },
    /// Has the session's `claude` connect to `server` again (the terminal's `/mcp reconnect`),
    /// after a sign-in. Answered with `Resp::Mcp`: the servers as they are after it.
    McpReconnect {
        sid: Sid,
        server: String,
    },
    /// Ends an idle headless Claude session's process; it starts again on the same conversation
    /// and reads its MCP servers anew: for a connector that still needs sign-in after a reconnect.
    /// `Busy` while the session works or waits for an answer.
    McpRestart {
        sid: Sid,
    },
    /// The chat models OpenGateway serves now, each with whether the key on the daemon's machine
    /// may call it: what the `+` menu's `opengateway…` lists. Answered with `Resp::GatewayModels`;
    /// a pi `SessionCreate` on `opengateway/<id>` starts a chat on a usable one.
    GatewayModels,
    /// Reads (`on: None`) or sets whether, while a Fable chat runs, accounts whose Fable weekly is
    /// spent are held out of rotation (`server/fable-cap.sh`). On unless switched off. Answered
    /// with `Resp::FableHold`.
    FableHold {
        on: Option<bool>,
    },
    /// The key vault (`docs/keys.md`): API keys stored sealed on the daemon's machine, which agents
    /// use by name (`femmed keys run`) without the value entering their context. No request ever
    /// answers with a value. Answered with `Resp::Keys`, the list after the change.
    Keys(KeyOp),
    /// The user's Google mail and calendar (`docs/google.md`), through the daemon's own Google
    /// sign-in. Answered with `Resp::Google`.
    Google(GoogleOp),
}

/// What `Req::Google` does. Several Google accounts may be signed in; `account` is one's address.
/// Times are ms since the epoch.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub enum GoogleOp {
    /// Answered with `GoogleResp::Status`.
    Status,
    /// Starts a sign-in: the page to open in a browser, which sends the browser back to
    /// `redirect` (a `http://127.0.0.1:<port>` the app listens on) with `?code=..&state=..`.
    /// Answered with `GoogleResp::SignInUrl`.
    SignInUrl { redirect: String },
    /// Finishes it with what the browser came back with: adds that account (or renews it).
    /// Answered with `GoogleResp::Status`.
    SignIn { code: String, state: String },
    /// Forgets one account's sign-in. Answered with `GoogleResp::Status`.
    SignOut { account: String },
    /// The newest mails of one account matching a Gmail search (`in:inbox` when empty), `page`
    /// from the last answer's `next`. Answered with `GoogleResp::Mails`.
    Mails {
        account: String,
        query: String,
        page: Option<String>,
    },
    /// One mail whole. Answered with `GoogleResp::Mail`.
    Mail { account: String, id: String },
    /// Answered with `GoogleResp::Done`.
    MailAct {
        account: String,
        id: String,
        act: MailAct,
    },
    /// Sends a mail from `account`; `reply_to` (a mail's id) threads it as a reply. Answered with
    /// `GoogleResp::Done`.
    Send {
        account: String,
        to: String,
        subject: String,
        body: String,
        reply_to: Option<String>,
    },
    /// The events of every account's calendars shown in Google Calendar that touch `[from, to)`,
    /// in start order; an event on several of them comes once. Answered with
    /// `GoogleResp::Events`.
    Events { from: i64, to: i64 },
    /// Answers an invitation. Answered with `GoogleResp::Done`.
    Rsvp {
        account: String,
        calendar: String,
        event: String,
        answer: Rsvp,
    },
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum MailAct {
    Archive,
    Read,
    Unread,
    Star,
    Unstar,
    Trash,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rsvp {
    Yes,
    No,
    Maybe,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GoogleResp {
    /// `configured`: the vault has `GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET`; `accounts`:
    /// the addresses signed in, in the order they were added.
    Status {
        configured: bool,
        accounts: Vec<String>,
    },
    SignInUrl {
        url: String,
    },
    Mails {
        mails: Vec<MailHead>,
        next: Option<String>,
    },
    Mail {
        head: MailHead,
        to: String,
        cc: String,
        /// The plain-text part, or the HTML part reduced to text.
        text: String,
    },
    Events(Vec<CalEvent>),
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailHead {
    /// The signed-in account it was read from: what `Mail`, `MailAct` and a reply take.
    pub account: String,
    pub id: String,
    pub thread: String,
    /// `Name <address>` as the mail has it.
    pub from: String,
    pub subject: String,
    pub snippet: String,
    pub date: i64,
    pub unread: bool,
    pub starred: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalEvent {
    /// The signed-in account it was read through: what `Rsvp` takes.
    pub account: String,
    pub calendar: String,
    /// The calendar's name, and its colour as `#rrggbb`.
    pub calendar_name: String,
    pub color: String,
    pub id: String,
    pub title: String,
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
    pub location: String,
    /// A video call link (Meet or one in the location), if any.
    pub call: Option<String>,
    /// The user's own answer when invited; `None` when they are not a guest (their own event).
    pub rsvp: Option<Rsvp>,
    /// The organiser's address.
    pub organizer: String,
}

/// What `Req::Keys` does. Its `Debug` leaves the value out: requests are logged.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub enum KeyOp {
    List,
    /// Adds a key, or replaces the value and description of the one with that name. A name is an
    /// environment variable's: `[A-Z_][A-Z0-9_]*`.
    Put {
        name: String,
        about: String,
        value: String,
    },
    Remove {
        name: String,
    },
}

impl std::fmt::Debug for KeyOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeyOp::List => f.write_str("List"),
            KeyOp::Put { name, about, .. } => f
                .debug_struct("Put")
                .field("name", name)
                .field("about", about)
                .finish_non_exhaustive(),
            KeyOp::Remove { name } => f.debug_struct("Remove").field("name", name).finish(),
        }
    }
}

/// One key of the vault, as `Resp::Keys` lists it: never its value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyInfo {
    pub name: String,
    /// What it is for, as the person who added it wrote.
    pub about: String,
    /// When it was put, in ms since the epoch.
    pub added: i64,
}

/// Where a phone's pushes are delivered.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum PushPlatform {
    /// ntfy.sh: the token is the topic the phone subscribes to.
    Ntfy,
    Apns,
    Fcm,
}

/// Which attention changes a registration is pushed.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct PushRules {
    /// "needs you": a session became blocked.
    pub blocked: bool,
    /// "finished": a session's turn ended.
    pub done: bool,
    /// Claude's own message: what it chose to tell you with its `PushNotification` tool. Absent
    /// on the wire (an older phone): allowed.
    #[serde(default = "yes")]
    pub claude: bool,
    /// Sessions never pushed.
    pub muted: Vec<Sid>,
    /// Hours `[from, to)` of the box's local time with no pushes, e.g. `(23, 7)`; it may wrap
    /// midnight. `from == to` is never quiet.
    pub quiet: Option<(u8, u8)>,
}

fn yes() -> bool {
    true
}

/// One open pull request, as `Resp::Prs` lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pr {
    pub number: u64,
    pub title: String,
    pub branch: String,
    pub author: String,
    pub url: String,
    /// The description, Markdown.
    pub body: String,
    pub additions: u64,
    pub deletions: u64,
    /// The demo video's file name, for `PrVideo`, when `<state>/pr-videos` has one for the branch.
    pub video: Option<String>,
    /// Whether it merges into main cleanly: `Some(false)` when it conflicts, `None` while GitHub
    /// has not worked it out yet.
    #[serde(default)]
    pub mergeable: Option<bool>,
    /// The live `fix #<number>` chat working on it (`PrFix`).
    #[serde(default)]
    pub fixing: Option<Sid>,
    /// A `PrMerge` asked while it conflicted is running: Claude merges main in, resolves, tests and
    /// pushes, then it is merged (and deployed) without anyone clicking again.
    #[serde(default)]
    pub merging: bool,
}

/// One conversation of Claude Code's own (or of pi's), as `Resp::Conversations` (or
/// `Resp::PiConversations`) lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    /// The uuid of `~/.claude/projects/*/<uuid>.jsonl`: what `SessionCreate.resume` takes.
    pub uuid: String,
    /// The folder it runs in.
    pub cwd: String,
    /// Its title as Claude Code wrote it, else the start of its first message; empty when it has
    /// neither.
    pub title: String,
    /// When its transcript was last written, in ms since the epoch.
    pub modified: i64,
    /// A Claude process on that machine has it open (a terminal): `SessionCreate` takes it only
    /// as a copy (`fork`) until that process exits.
    pub open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsEntry {
    pub name: String,
    pub dir: bool,
    pub len: u64,
}

/// The most a `BlobPut` carries: one attachment (a phone video, a PDF), sent whole. The transport
/// cuts every stream into 16 KiB chunks by priority, so a big one does not hold up keystrokes.
pub const MAX_BLOB_PUT: usize = 64 << 20;
// A `BlobPut` of that size, with its name and envelope, must fit in one frame.
const _: () = assert!(MAX_BLOB_PUT + (1 << 20) <= crate::codec::MAX_FRAME);
/// The most one `FsWrite` carries: a transfer goes in pieces of this.
pub const MAX_FS_WRITE: usize = 4 << 20;

/// One account's rotation caps, in percent of the window; `None` means the box's default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountCap {
    /// cswap's account number.
    pub account: u32,
    pub five_hour: Option<u8>,
    pub weekly: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Resp {
    Ok,
    Session(Sid),
    Pane(PaneId),
    Page {
        items: Vec<Item>,
        next_before: Option<u64>,
    },
    Blob(Vec<u8>),
    Issue(u64),
    UploadStream(u64),
    FsEntries(Vec<FsEntry>),
    FsData(Vec<u8>),
    /// An `FsWrite` landed: the path written (relative, as asked, with the suffix a taken name
    /// got), the bytes of it so far, and whether the file is whole (renamed into place).
    FsWritten {
        path: String,
        written: u64,
        done: bool,
    },
    /// The answer to `Folders`: the folder as an absolute path, and the names of the folders in it.
    Folders {
        path: String,
        names: Vec<String>,
    },
    /// The web app's answer to `BoardApi`: its HTTP status and body (JSON, or an error text).
    BoardApi {
        status: u16,
        body: String,
    },
    /// The hash `BlobPut` stored under.
    BlobHash([u8; 32]),
    Caps(Vec<AccountCap>),
    ServerInfo {
        version: String,
        /// `<state>/deployed`: the commit the box runs, when the file is there.
        deployed: Option<String>,
    },
    /// The answer to `Commands`: names without the leading `/`.
    Commands {
        names: Vec<String>,
    },
    Prs(Vec<Pr>),
    /// Whether merges start fixes for the pull requests they leave conflicting.
    PrAutoFix(bool),
    /// The answer to `TakeBack` when the message came back: its text.
    TakenBack {
        text: String,
    },
    /// The tail of a background task's output; `truncated` when there was more before it.
    TaskOutput {
        output: String,
        truncated: bool,
    },
    /// The answer to `Conversations`.
    Conversations(Vec<Conversation>),
    /// The answer to `PiConversations`.
    PiConversations(Vec<Conversation>),
    /// The answer to `McpStatus` and `McpReconnect`.
    Mcp {
        servers: Vec<McpServer>,
    },
    /// The answer to `McpSignIn`: the page to open, or for a server FEMME cannot sign in to, the
    /// command to run in a terminal.
    McpSignIn {
        url: Option<String>,
        command: Option<String>,
    },
    /// The answer to `GatewayModels`: the usable ones first.
    GatewayModels(Vec<GatewayModel>),
    /// Whether Fable-spent accounts are held out of rotation while a Fable chat runs.
    FableHold(bool),
    /// The answer to `Keys`, by name.
    Keys(Vec<KeyInfo>),
    Google(GoogleResp),
}

/// One chat model of OpenGateway's catalogue, as `Resp::GatewayModels` lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayModel {
    /// `maker/model`, as the gateway names it (`z-ai/glm-5.3-flash-ultrafast`).
    pub id: String,
    /// The key on the daemon's machine may call it. The catalogue is public; a key's plan covers
    /// some of it.
    pub usable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrCode {
    Bad,
    NotFound,
    Conflict,
    Busy,
    Unauthorized,
    Unsupported,
    Internal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Err {
    pub code: ErrCode,
    pub msg: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum S2C {
    Welcome {
        proto: u16,
        server_version: String,
        epoch: u64,
    },
    Resp {
        op: OpId,
        result: Result<Resp, Err>,
    },
    /// Rows newer than the subscriber's cursor; `rev` is the highest rev included. `reset`: the
    /// cursor could not be honoured (older than the tombstone horizon, or ahead of the database),
    /// so `rows` are the scope's full set and the subscriber drops its copy of the scope before
    /// applying them; a scope the daemon no longer has (a purged session) comes as an empty reset.
    /// Only the first message of a backlog carries it.
    Changes {
        scope: Scope,
        rev: u64,
        rows: Vec<Row>,
        reset: bool,
    },
    /// Streaming text of an in-progress item (never persisted as such).
    Delta {
        sid: Sid,
        item_id: String,
        offset: u32,
        text: String,
    },
    /// The backlog was too big to inline: a `bulk` stream carries it in 256-row chunks.
    SnapshotOnBulk {
        scope: Scope,
        rev: u64,
        stream: u64,
    },
}

/// What a transport stream carries. The side that opens a QUIC or SSH-mux stream sends this as the
/// first frame (postcard, same framing as every other frame) so the acceptor can route the stream.
/// Stream priorities hang off the kind (plan §3 rule 1): `Term` 10, `Ctrl` 5, `Events` 3, `Bulk` −10.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StreamKind {
    /// Request/response control channel: `C2S` up, `S2C` down.
    Ctrl,
    /// Server push of replicated state: `S2C::Changes` / `S2C::Delta`.
    Events,
    /// One attached terminal pane: `TermUp` up, `TermDown` down.
    Term(PaneId),
    /// A bulk transfer (upload, snapshot, blob); the id comes from `Resp::UploadStream` or
    /// `S2C::SnapshotOnBulk`.
    Bulk(u64),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_register_in_json_and_postcard() {
        let sid = crate::Id::new();
        let req = Req::PushRegister {
            platform: PushPlatform::Ntfy,
            token: "femme-abc".into(),
            rules: PushRules {
                blocked: true,
                done: false,
                claude: true,
                muted: vec![sid],
                quiet: Some((23, 7)),
            },
        };
        let json = serde_json::to_value(&req).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"PushRegister": {"platform": "Ntfy", "token": "femme-abc",
                "rules": {"blocked": true, "done": false, "claude": true, "muted": [sid.to_string()], "quiet": [23, 7]}}})
        );
        assert_eq!(serde_json::from_value::<Req>(json).unwrap(), req);
        // an older phone's rules have no `claude`: allowed
        let old: PushRules =
            serde_json::from_str(r#"{"blocked":true,"done":false,"muted":[],"quiet":null}"#)
                .unwrap();
        assert!(old.claude);
        let bytes = postcard::to_stdvec(&req).unwrap();
        assert_eq!(postcard::from_bytes::<Req>(&bytes).unwrap(), req);
    }
}
