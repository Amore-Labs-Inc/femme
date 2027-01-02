//! `femmed`'s command line: `serve` (the daemon), `proxy` (the SSH fallback transport), `hook`
//! (agent status from PTY mode), and `enroll` / `devices` (which desktops may connect).
//!
//! - `femmed proxy`: `ssh -T host femmed proxy` turns the SSH channel into a byte pipe to the
//!   daemon's unix socket ([`config::sock_path`]); the client speaks the same frames over it as
//!   over QUIC.
//! - `femmed open`: asks the daemon for a headless Claude session in this directory and prints its id
//!   (`--resume <uuid>`: an existing conversation; `--fork`: a copy of it).
//!   A bare `claude` typed in a FEMME shell pane runs it (`server/claude-shim.sh`).
//! - `femmed show <file> [caption]`: run by the agent inside a session, puts the file in the
//!   transcript for the user to see (a screenshot of its work, say); the daemon keeps a copy.
//!   A video goes as it is when the phone can play it (MP4/MOV, H.264/HEVC); one in a container the
//!   phone cannot open (WebM, MKV, ...) is converted to an MP4 first, and one over a blob's size is
//!   an animated GIF.
//! - `femmed mcp`: the daemon's chats as a stdio MCP server for Claude Code ([`crate::mcp`]).
//! - `femmed hook <agent> <event> [PAYLOAD]`: what a PTY-mode agent runs to report its status
//!   (Claude `--settings` hooks, Codex `-c notify=[...]`, the pi extension). It wraps the agent's
//!   JSON in an envelope ([`hook_envelope`]) and posts it to the compat layer's loopback-only
//!   `/internal/hook` ([`post_hook`]). It always exits 0: a Claude hook that exits 2 blocks the
//!   tool call and feeds its stderr to the model.
//! - `femmed enroll --name <dev> --spki <sha256 hex>` registers a desktop (the SSH login is the root
//!   of trust) and prints what it pins; `femmed devices` lists them and `femmed devices revoke
//!   <id|name>` refuses one from its next connection on ([`crate::front::admin`]).
//!
//! stdout is `proxy`'s data channel: diagnostics go to stderr.

use std::io::{self, IsTerminal};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use clap::builder::NonEmptyStringValueParser;
use clap::{Parser, Subcommand};
use femme_proto::rpc::{KeyOp, Req, Resp};
use femme_proto::state::{Agent, Mode};
use femme_transport::DeviceIdentity;
use serde_json::{Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpStream, UnixStream};
use ulid::Ulid;

use crate::config::{self, Config};
use crate::spawn::chat;

/// How long `femmed hook` waits for the agent to write its JSON and close stdin.
const STDIN_WAIT: Duration = Duration::from_secs(2);
/// How long `femmed hook` waits for the daemon to accept the connection.
const CONNECT_WAIT: Duration = Duration::from_secs(2);
/// The whole of `femmed hook`, stdin included: a hook must never hang its agent.
const HOOK_BUDGET: Duration = Duration::from_secs(5);
/// How long a hook keeps trying a daemon that refuses connections: a restart (every deploy) is a
/// second or two, and a status lost in that gap would leave the session stale until the next hook.
const RETRY_WINDOW: Duration = Duration::from_secs(3);
/// How long `femmed open` waits for the daemon to create the session (it starts the agent first).
const ANSWER_WAIT: Duration = Duration::from_secs(20);

/// `femmed`'s command line.
#[derive(Debug, Parser)]
#[command(
    name = "femmed",
    version,
    about = "The FEMME daemon",
    propagate_version = true
)]
pub struct Cli {
    /// The subcommand to run.
    #[command(subcommand)]
    pub command: Command,
}

/// `femmed`'s subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the daemon.
    Serve,
    /// Run a daemon for this machine's own sessions, reachable only on `<state>/femmed.sock`
    /// (what the desktop spawns on the laptop): no HTTP, QUIC, pushes or issue worker.
    Local {
        /// Its state dir: store, hooks, spools and the socket (default
        /// `$XDG_STATE_HOME/femme-local`, else `~/.local/state/femme-local`).
        #[arg(long)]
        state: Option<std::path::PathBuf>,
    },
    /// Relay stdin and stdout to the daemon's local socket (the SSH fallback: `ssh -T host femmed proxy`).
    Proxy,
    /// Start a headless Claude session in the daemon, in `--cwd` (default: here), and print its id.
    Open {
        /// The directory to start in (with `--resume`: the conversation's own, by default).
        #[arg(long, value_parser = NonEmptyStringValueParser::new())]
        cwd: Option<String>,
        /// Go on with an existing Claude conversation: its uuid (`~/.claude/projects/*/<uuid>.jsonl`).
        #[arg(long, value_parser = NonEmptyStringValueParser::new())]
        resume: Option<String>,
        /// Start as a copy of the `--resume` conversation, which goes on untouched; without
        /// `--resume`, inside a FEMME chat, a copy of that chat.
        #[arg(long)]
        fork: bool,
        /// The session's first message.
        #[arg(long, value_parser = NonEmptyStringValueParser::new())]
        prompt: Option<String>,
    },
    /// Start a chat per `--model` on one task, from inside a chat: they are listed under it in
    /// the sidebar and stay when they are done. Prints `<id> <model>` for each; `wait` reads them.
    Spawn {
        /// A model by the name it is said: "opus 5.5 max", "subq savant", "gemini 4 neon",
        /// "deepseek". Its last word may be the effort. Once per chat to start.
        #[arg(long = "model", required = true, value_parser = NonEmptyStringValueParser::new())]
        models: Vec<String>,
        /// The effort of every chat (low, medium, high, xhigh, max), over one in a model's name.
        /// Default: each harness's own.
        #[arg(long, value_parser = NonEmptyStringValueParser::new())]
        effort: Option<String>,
        /// The directory the chats start in (default: here; a manager's own folder needs it named).
        /// With `--local`: a folder on the laptop (default: this same path, when it is there).
        #[arg(long, value_parser = NonEmptyStringValueParser::new())]
        cwd: Option<String>,
        /// Start the chats on the user's laptop: its files, its programs, its own sign-ins. Use it
        /// when the work may or can only run there. It needs FEMME open on the laptop; when the
        /// laptop cannot be reached it fails and starts nothing, here neither. Name such a chat by its
        /// id afterwards: a label that a chat here has too means the one here.
        #[arg(long)]
        local: bool,
        /// What each chat is asked: its first message.
        #[arg(value_parser = NonEmptyStringValueParser::new())]
        task: String,
    },
    /// List the open chats: id, handle, agent, status, folder, label, model.
    Chats,
    /// Print the latest messages of a chat (its id, handle or label).
    Read {
        chat: String,
        /// How many recent items.
        #[arg(long, default_value_t = 20)]
        limit: u16,
    },
    /// Send a chat a message, from inside another chat: any harness. It is delivered after the
    /// chat's current turn, and says which chat it is from.
    Send {
        /// The chat: its id, handle or label.
        chat: String,
        #[arg(value_parser = NonEmptyStringValueParser::new())]
        text: String,
        /// Stop the chat's current turn and deliver the message at once.
        #[arg(long)]
        now: bool,
    },
    /// Stop a chat's current turn (as Esc does); the chat stays open.
    Stop { chat: String },
    /// Close a chat: its agent is ended and not restarted.
    Close { chat: String },
    /// Name the chat this runs in, as the sidebar shows it.
    Rename { name: String },
    /// Keep an eye on another chat, from inside a chat: a message wakes you when its turn ends, when
    /// it fails, stops without an answer, runs out of tokens or waits for an answer. Without a
    /// chat: list your watches.
    ///
    /// It lasts until `femmed unwatch`, over compactions and restarts, and the user sees it above the
    /// message box. Use this to look after a chat ("keep track of it", "take over if it fails"); use
    /// `femmed wait` for the one answer you need to go on.
    ///
    /// A wake is news: do not answer each one with `femmed send` to the watched chat, which would start
    /// its next turn and wake you again. For a chat with a repeating task use `--only-trouble`.
    Watch {
        /// The chat: its id, handle or label.
        chat: Option<String>,
        /// Why, in a few words: it comes back to you with every message, and the user sees it.
        #[arg(long)]
        note: Option<String>,
        /// Leave out the turns that end well: only what went wrong, and questions.
        #[arg(long)]
        only_trouble: bool,
    },
    /// End a watch of this chat's (`femmed watch` lists them).
    Unwatch { chat: String },
    /// Print the answer of each chat (ids from `spawn`) as its turn ends, then end. It does not
    /// outlive this command: to look after a chat for longer, use `femmed watch`.
    Wait {
        #[arg(required = true)]
        ids: Vec<String>,
        /// Give up after this many seconds, naming the chats still working (run it again on them).
        #[arg(long, default_value_t = 540)]
        timeout: u64,
    },
    /// Serve the daemon's chats to Claude Code as a stdio MCP server (`ssh -T host femmed mcp`).
    Mcp {
        /// Serve one guest only: their own chats, in `~/guests/<name>` (`docs/guests.md`).
        #[arg(long)]
        guest: Option<String>,
    },
    /// Show the user a file (a screenshot, a chart) in the transcript, from inside a session.
    Show {
        /// The file to show.
        file: std::path::PathBuf,
        /// A line to go with it.
        caption: Option<String>,
    },
    /// Report a PTY-mode agent's status to the daemon (Claude hooks, Codex notify, the pi extension).
    Hook {
        /// The agent reporting.
        #[arg(value_parser = ["claude", "codex", "pi"])]
        agent: String,
        /// The event, as the agent's config names it (`Stop`, `PreToolUse`, `agent-turn-complete`, ...).
        #[arg(value_parser = NonEmptyStringValueParser::new())]
        event: String,
        /// The event's JSON when the agent passes it as the last argument (Codex `notify`); stdin is then not read.
        payload: Option<String>,
    },
    /// Let a desktop connect: record its key and print what it pins (`fingerprint=... quic_port=... host=...`).
    Enroll {
        /// What to call the device in `femmed devices`.
        #[arg(long, value_parser = NonEmptyStringValueParser::new())]
        name: String,
        /// SHA-256 of the device certificate's public key, 64 hex digits (the desktop shows it on first run).
        #[arg(long)]
        spki: String,
    },
    /// Let a phone connect: enroll it under a new token and print the QR code the app scans.
    Pair {
        /// What to call the phone in `femmed devices`.
        #[arg(long, default_value = "phone", value_parser = NonEmptyStringValueParser::new())]
        name: String,
    },
    /// List the enrolled devices, or revoke one.
    Devices {
        /// What to do with them (default: list).
        #[command(subcommand)]
        cmd: Option<DevicesCmd>,
    },
    /// How much each feature was used, and from which device: messages, `/` commands, model
    /// switches, terminals, pull request actions and the rest, most used first.
    Usage {
        /// How many days back the table goes.
        #[arg(long, default_value_t = 30)]
        days: u64,
    },
    /// The router's side of a Claude Code hook: reads the hook's JSON on stdin and, for a subagent
    /// about to start, prints the model and effort it should run on. Never fails.
    Route {
        /// `spawn` (before an `Agent` call), `launched` (after it) or `done` (the subagent ended).
        /// `hint` is not a hook: it reads `{"text": "<a draft>", "model": ..., "effort": ...}`
        /// and prints how the router reads the draft and what it would suggest; `asks` reads
        /// `{"text": "<an answer>"}` and prints how likely it ends by asking the user.
        #[arg(value_parser = ["spawn", "launched", "done", "hint", "asks"])]
        event: String,
    },
    /// The subscriptions that run now (from the bank, ChatGPT and Claude), what they cost a
    /// month, and AWS spend: the daemon's last read (`/api/subscriptions`).
    Subs {
        #[command(subcommand)]
        cmd: Option<SubsCmd>,
    },
    /// What the router did with the subagents it saw, and how fast each setting ran; then every
    /// engine's models ranked by output speed (`crate::throughput`).
    Speed {
        /// How many days back the table goes.
        #[arg(long, default_value_t = 30)]
        days: u64,
        /// First reads those days' model calls from the transcripts Claude Code, Codex and pi keep,
        /// for chats from before FEMME timed them. Running it again adds nothing.
        #[arg(long)]
        backfill: bool,
    },
    /// What the ratings say about the router's picks: labels the turns that can be labelled,
    /// moves a kind's effort when enough of them say so, and prints what it found. The daemon
    /// runs this once a day.
    Learn,
    /// The Exposure team board: with no more words, the open tasks (`--all` adds the done
    /// ones). Needs an Exposure admin key in `EXPOSURE_API_KEY` or `~/.config/exposure/key`.
    Team {
        /// Also list the tasks that are done.
        #[arg(long)]
        all: bool,
        #[command(subcommand)]
        cmd: Option<TeamCmd>,
    },
    /// The org chart: with no more words, who there is, what each owns and the chats filed there.
    Org {
        #[command(subcommand)]
        cmd: Option<crate::org::cli::OrgCmd>,
    },
    /// The user's own notes on the chat this runs in, and its manager's: with no more words, a list.
    /// Run it only when the user refers to their notes. It reads and never writes.
    Notes {
        #[command(subcommand)]
        cmd: Option<crate::notes::cli::NotesCmd>,
    },
    /// Puts a question to a guest's gateway chat (the one their femme MCP `ask` reaches) and
    /// prints its answer: how Exposure Instinct hands on a teammate's WhatsApp message.
    Ask {
        /// The guest (`docs/guests.md`).
        #[arg(long)]
        guest: String,
        /// Where it came from, told to the chat (`on WhatsApp: ...`).
        #[arg(long, default_value = "through the femme MCP")]
        via: String,
        /// How long to wait for the answer, in seconds.
        #[arg(long, default_value_t = 240)]
        wait: u64,
        /// The message; read from stdin when left out.
        text: Option<String>,
    },
    /// The key vault: with no more words, the API keys the user stored (name and what each is
    /// for, never the value). `femmed keys run NAME -- <command>` uses one.
    Keys {
        #[command(subcommand)]
        cmd: Option<KeysCmd>,
    },
    /// The user's apps, wherever they run: with no more words, the ones in use in the last 30
    /// days (id, status, where, why it counts, its domain). `femmed apps show <id>` is one app.
    Apps {
        /// Also list the apps that are not in use.
        #[arg(long)]
        all: bool,
        /// Look at the machines now, not at what was found in the last minute.
        #[arg(long)]
        fresh: bool,
        /// Print JSON.
        #[arg(long)]
        json: bool,
        /// List only the apps that have no admin CLI.
        #[arg(long)]
        no_admin: bool,
        #[command(subcommand)]
        cmd: Option<AppsCmd>,
    },
}

/// What `femmed apps` does besides listing.
#[derive(Debug, Subcommand)]
pub enum AppsCmd {
    /// One app: where it runs, its domains, the names of its environment variables, its admin
    /// CLI if it has one, and the notes kept about it.
    Show {
        id: String,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// The notes kept about an app, for whoever works on it next. With no more words, prints
    /// them.
    Notes {
        id: String,
        /// Replaces the notes.
        #[arg(long, conflicts_with = "append")]
        set: Option<String>,
        /// Adds a line to the notes.
        #[arg(long)]
        append: Option<String>,
    },
    /// Changes fields of an app's manifest: `femmed apps edit stalwart admin.cli=stalwart-cli`.
    Edit {
        id: String,
        /// `field=value`: title, org, group, kind, admin.cli, admin.where, admin.service,
        /// repo.path, repo.github, health.url, source.type, source.host, source.name.
        #[arg(required = true)]
        fields: Vec<String>,
    },
    /// Writes an empty manifest for an app discovery does not find.
    New { id: String },
    /// Writes a manifest for every app that was found and has none.
    Adopt,
    /// What discovery could not reach or match.
    Doctor,
    /// Runs a command inside the app's production container (as root unless `--user`), or on
    /// its host for a service. What it prints comes back with every secret FEMME knows replaced
    /// by `[its name]`. One word after `--` is a shell line, several are a program and its
    /// arguments: `femmed apps exec exposure-ai -- 'ls /app | head'`.
    Exec {
        id: String,
        /// For a compose app: the service to go into.
        #[arg(long, default_value = "")]
        service: String,
        /// The user to run as inside the container (default: root).
        #[arg(long)]
        user: Option<String>,
        /// The command, after `--`.
        #[arg(last = true, required = true)]
        cmd: Vec<String>,
    },
    /// Runs the app's admin CLI (the one its manifest names) with these arguments. An app
    /// without one says so.
    Admin {
        id: String,
        /// The arguments, after `--`.
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// The app's logs, with the secrets taken out.
    Logs {
        id: String,
        /// How many of the last lines.
        #[arg(long, default_value_t = 100)]
        tail: u32,
        /// Only since then: `1h`, `30m`, `2026-12-17`.
        #[arg(long)]
        since: Option<String>,
        /// Keep printing as lines come.
        #[arg(long, short)]
        follow: bool,
        /// For a compose app: the service whose logs.
        #[arg(long, default_value = "")]
        service: String,
    },
    /// An app's environment variables as the vault holds them: names, and values only where
    /// they are not secrets. `set`, `rm`, `undo` and `sync` change them and write them to
    /// Dokploy; `run` uses them for a command here.
    Env {
        id: String,
        #[command(subcommand)]
        cmd: Option<EnvCmd>,
    },
    /// The apps' secrets as a whole: `import` takes every Dokploy app's environment into the
    /// vault (Dokploy is only read).
    Secrets {
        #[command(subcommand)]
        cmd: SecretsCmd,
    },
    /// A Dokploy app's domains. With no more words, lists them; `add` gives it one (with a
    /// certificate), `rm` takes one away.
    Domains {
        id: String,
        #[command(subcommand)]
        cmd: Option<DomainCmd>,
    },
    /// Deploys a Dokploy app: its source is fetched and built.
    Deploy { id: String },
    /// Builds and starts a Dokploy app again from the source it has.
    Redeploy { id: String },
    /// Restarts an app: a Dokploy app with its environment as saved, a container, a service,
    /// a machine (a reboot).
    Restart { id: String },
    /// Stops an app.
    Stop { id: String },
    /// Starts an app that is stopped.
    Start { id: String },
    /// What happened to the apps lately: deployed, down, up, made, removed, env changed.
    Events {
        /// How many of the newest to print.
        #[arg(long, default_value_t = 30)]
        last: usize,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
}

/// What `femmed apps domains <id>` does besides listing.
#[derive(Debug, Subcommand)]
pub enum DomainCmd {
    /// Gives the app a domain.
    Add {
        host: String,
        /// The port of the app the domain goes to.
        #[arg(long)]
        port: Option<u16>,
        /// For a compose app: the service that gets it.
        #[arg(long)]
        service: Option<String>,
    },
    /// Takes a domain from the app.
    Rm { host: String },
}

/// What `femmed apps env <id>` does besides listing.
#[derive(Debug, Subcommand)]
pub enum EnvCmd {
    /// Sets a variable and applies it. The value is read from stdin (never an argument),
    /// unless it comes from elsewhere without being shown: `--from-key`, `--from`, `--generate`.
    Set {
        name: String,
        /// Take the value of this key of the vault (`femmed keys`).
        #[arg(long, conflicts_with_all = ["from", "generate"])]
        from_key: Option<String>,
        /// Take the value of another app's variable: `app:NAME`.
        #[arg(long, conflicts_with = "generate")]
        from: Option<String>,
        /// Make a new random secret of this many bytes.
        #[arg(long)]
        generate: Option<u64>,
        /// Mark it a secret: its value is never shown to an agent.
        #[arg(long, conflicts_with = "plain")]
        secret: bool,
        /// Mark it plain: its value is shown. For a variable that is a secret now, only the
        /// user does this, in the desktop or the phone.
        #[arg(long)]
        plain: bool,
        /// Write it to Dokploy without restarting or rebuilding the app.
        #[arg(long)]
        no_deploy: bool,
    },
    /// Removes a variable.
    Rm {
        name: String,
        /// Write it to Dokploy without restarting or rebuilding the app.
        #[arg(long)]
        no_deploy: bool,
    },
    /// Marks a variable a secret: its value is no longer shown. The other way is the user's,
    /// in the desktop or the phone.
    Secret { name: String },
    /// Puts back the values from before the last change.
    Undo,
    /// Writes what the vault changed to Dokploy. A variable changed on both sides waits for
    /// `--pull` (Dokploy's value wins) or `--push` (the vault's).
    Sync {
        #[arg(long, conflicts_with = "push")]
        pull: bool,
        #[arg(long)]
        push: bool,
    },
    /// Runs a command on this machine with the app's variables in its environment; what it
    /// prints comes back without the secrets.
    Run {
        /// The command, after `--`.
        #[arg(last = true, required = true)]
        cmd: Vec<String>,
    },
}

/// What `femmed apps secrets` does.
#[derive(Debug, Subcommand)]
pub enum SecretsCmd {
    /// Takes the environment of every Dokploy app into the vault. Dokploy is only read.
    Import,
}

/// What `femmed keys` does besides listing.
#[derive(Debug, Subcommand)]
pub enum KeysCmd {
    /// Runs a command with keys in its environment, each under its own name (`$GROQ_KEY`). Its
    /// output comes back with any key's value replaced by `[NAME]`.
    Run {
        /// The key, or several with commas (`A,B`).
        keys: String,
        /// The command and its arguments, after `--`.
        #[arg(last = true, required = true)]
        cmd: Vec<String>,
    },
    /// Stores a key, its value read from stdin (or replaces one with the same name).
    Add {
        /// Its name, an environment variable's (`GROQ_KEY`).
        name: String,
        /// What it is for.
        #[arg(long, default_value = "")]
        about: String,
    },
    /// Deletes a key.
    Rm { name: String },
}

/// What `femmed subs` changes.
#[derive(Debug, Subcommand)]
pub enum SubsCmd {
    /// Sets what no source can tell about one subscription (its price, the card that pays it);
    /// kept across reads.
    Set {
        /// Its id, or a word of its name or detail only it has (`claude`, `varrochannel`).
        which: String,
        /// What it costs each period, in `--currency`.
        #[arg(long)]
        price: Option<f64>,
        /// `USD`, `EUR`, `TRY`, ...
        #[arg(long)]
        currency: Option<String>,
        /// What pays it (`Mercury ••6965`).
        #[arg(long)]
        paid_by: Option<String>,
        /// How often it renews, when the source does not say (a yearly team plan).
        #[arg(long, value_parser = ["monthly", "yearly"])]
        period: Option<String>,
    },
}

/// What `femmed team` changes.
#[derive(Debug, Subcommand)]
pub enum TeamCmd {
    /// A new task, yours unless `--for` names someone.
    Add {
        /// The task, in a few words.
        title: String,
        #[command(flatten)]
        fields: TeamFields,
    },
    /// Changes a task, named by the start of its id as `femmed team` lists it.
    Set {
        /// The start of the task's id.
        id: String,
        /// A new title.
        #[arg(long)]
        title: Option<String>,
        #[command(flatten)]
        fields: TeamFields,
    },
}

/// What a task can be given.
#[derive(Debug, clap::Args)]
pub struct TeamFields {
    /// Whose it is: `onur`, `cem` or `dora`.
    #[arg(long = "for")]
    assignee: Option<String>,
    /// `todo`, `in_progress` or `done`.
    #[arg(long, value_parser = ["todo", "in_progress", "done"])]
    status: Option<String>,
    /// When it is due, `YYYY-MM-DD`; `none` takes the date away.
    #[arg(long)]
    due: Option<String>,
    /// A link to what came out of it.
    #[arg(long)]
    output: Option<String>,
    /// More about it.
    #[arg(long)]
    notes: Option<String>,
}

impl TeamFields {
    /// The fields named, as the board's API takes them.
    fn json(self, title: Option<String>) -> serde_json::Value {
        let due = self.due.map(|d| match d.as_str() {
            "none" => serde_json::Value::Null,
            _ => serde_json::Value::String(d),
        });
        let mut v = serde_json::Map::new();
        let mut put = |k: &str, x: Option<serde_json::Value>| {
            if let Some(x) = x {
                v.insert(k.to_owned(), x);
            }
        };
        put("title", title.map(Into::into));
        put("assignee", self.assignee.map(Into::into));
        put("status", self.status.map(Into::into));
        put("due_date", due);
        put("output_url", self.output.map(Into::into));
        put("description", self.notes.map(Into::into));
        serde_json::Value::Object(v)
    }
}

/// What `femmed devices` does.
#[derive(Debug, Subcommand)]
pub enum DevicesCmd {
    /// One line per device (the default).
    List,
    /// Refuse a device's connections from now on (open ones end on their own).
    Revoke {
        /// The device's id, or its name when no other device has it.
        #[arg(value_parser = NonEmptyStringValueParser::new())]
        device: String,
    },
}

/// `femmed serve` until the daemon's wiring exists: this crate cannot build a real
/// [`crate::core::Core`]. The wiring replaces this with building its `Core` and calling
/// [`crate::serve`]. Exits 2.
/// `femmed serve`: logs to the journal (under systemd) or stderr, opens the store, imports the old
/// board's files once when `FEMMED=2`, and serves until SIGTERM. Exits 1 with the reason otherwise.
async fn serve_daemon() -> anyhow::Result<()> {
    init_logs(true);
    let cfg = Config::load();
    let daemon = crate::daemon::Daemon::open(cfg.clone())?;
    if cfg.replaces_board {
        let report = daemon.import_board()?;
        tracing::info!(?report, "old board files");
    }
    crate::org::furnish(&daemon);
    daemon.reconcile().await;
    crate::org::started(&daemon);
    daemon.notifier.send_late();
    // Before the worker starts anything: a port that is taken must stop the daemon, not half-start it.
    // Held to the end of `serve`; dropping it closes the listeners and removes the socket.
    let front = crate::front::serve_front(daemon.clone()).await?;
    tokio::spawn(crate::worker::run(std::sync::Arc::downgrade(&daemon)));
    tokio::spawn(crate::headless::seed_commands(std::sync::Arc::downgrade(
        &daemon,
    )));
    tokio::spawn(crate::daemon::Daemon::retain_daily(
        std::sync::Arc::downgrade(&daemon),
    ));
    // the router's ratings are read once a day
    tokio::spawn(crate::router::learn::daily(cfg.clone()));
    // guests' chats compact themselves when quiet
    tokio::spawn(crate::guest::compactor(cfg.clone()));
    // the apps are looked at every two minutes; one that goes down is a push
    let told = daemon.clone();
    let tell = move |title, line| told.notifier.push(title, line, 4);
    tokio::spawn(crate::apps::poll(
        cfg.home.clone(),
        cfg.state_dir.clone(),
        tell,
    ));
    crate::serve_with(daemon, cfg, Some(front.gate())).await
}

/// Logs at `info` (or `RUST_LOG`) to stderr, or to the journal when `journal` and systemd gave us
/// one.
fn init_logs(journal: bool) {
    use tracing_subscriber::prelude::*;
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let registry = tracing_subscriber::registry().with(filter);
    match tracing_journald::layer() {
        Ok(journald) if journal && std::env::var_os("JOURNAL_STREAM").is_some() => {
            registry.with(journald).init()
        }
        _ => registry
            .with(tracing_subscriber::fmt::layer().with_writer(io::stderr))
            .init(),
    }
}

/// `femmed local`: the daemon core on its own store in `state` ([`config::local_state_dir`] when
/// `None`), served on [`config::local_sock_path`] only, until SIGTERM or SIGINT; then the socket
/// file goes. Sessions' holders outlive it, as under `serve`, and the next start reattaches them.
/// Besides the socket, `/internal/hook` alone on a loopback port ([`hook_listener`]), which its
/// sessions get as `HTTP_BIND` (and the socket as `FEMME_SOCK`) so their `femmed hook`, `show` and
/// `open` reach this daemon. No board import, board API, QUIC, phone pushes, issue worker,
/// headless seeding or retention.
async fn serve_local(state: Option<std::path::PathBuf>) -> anyhow::Result<()> {
    init_logs(false);
    // Before the socket exists: whoever sees it may stop us at once, and must find us listening.
    use tokio::signal::unix::{signal, SignalKind};
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let state = match state {
        Some(s) => s,
        None => {
            let home = std::env::var_os("HOME")
                .map(std::path::PathBuf::from)
                .unwrap_or_default();
            config::local_state_dir(std::env::var("XDG_STATE_HOME").ok().as_deref(), &home)
        }
    };
    let mut cfg = Config::load().local(state);
    std::fs::create_dir_all(&cfg.state_dir)?;
    let hooks = hook_listener(&cfg.state_path("hook-port")).await?;
    cfg.http_bind = hooks.local_addr()?.to_string();
    let daemon = crate::daemon::Daemon::open(cfg)?;
    crate::org::furnish(&daemon);
    daemon.reconcile().await;
    crate::org::started(&daemon);
    daemon.notifier.send_late();
    let app = crate::compat::hook_router(daemon.clone())
        .into_make_service_with_connect_info::<std::net::SocketAddr>();
    let http = tokio::spawn(async move { axum::serve(hooks, app).await });
    tracing::info!(bind = %daemon.cfg.http_bind, "hook door up");
    let sock = config::local_sock_path(&daemon.cfg.state_dir);
    let front =
        crate::front::serve_sock(daemon.clone(), sock, crate::front::Waits::default()).await?;
    tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
    tracing::info!("stopping");
    http.abort();
    // The front holds the daemon weakly: it lives until here, then the socket goes.
    drop(front);
    drop(daemon);
    Ok(())
}

/// `femmed local`'s hook door: loopback, on the port of its last run (kept in `remember`) when
/// that is free, so the sessions it reattaches, which hold the old `HTTP_BIND`, still reach it;
/// else a new ephemeral port, remembered for next time.
async fn hook_listener(remember: &Path) -> anyhow::Result<tokio::net::TcpListener> {
    use tokio::net::TcpListener;
    let last = std::fs::read_to_string(remember)
        .ok()
        .and_then(|p| p.trim().parse::<u16>().ok())
        .filter(|p| *p != 0);
    if let Some(port) = last {
        if let Ok(l) = TcpListener::bind(("127.0.0.1", port)).await {
            return Ok(l);
        }
    }
    let l = TcpListener::bind("127.0.0.1:0").await?;
    let _ = std::fs::write(remember, l.local_addr()?.port().to_string());
    Ok(l)
}

/// The SSH fallback transport: connects to the daemon's socket `sock`, copies `input` to it and
/// it to `output`, byte for byte. EOF on `input` only closes our sending side (the daemon's answer
/// to `printf req | ssh host femmed proxy` still arrives); the copy ends when the daemon hangs up
/// or on an I/O error, then `output` is flushed. A connect error names the socket and keeps its
/// kind (`NotFound`: no daemon; `ConnectionRefused`: a stale socket file).
pub async fn proxy<R, W>(sock: &Path, mut input: R, mut output: W) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut stream = UnixStream::connect(sock).await.map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("cannot connect to {}: {e}", sock.display()),
        )
    })?;
    let (mut rd, mut wr) = stream.split();
    let ended = {
        let mut from_daemon = std::pin::pin!(tokio::io::copy(&mut rd, &mut output));
        let to_daemon = std::pin::pin!(async {
            tokio::io::copy(&mut input, &mut wr).await?;
            wr.shutdown().await // our EOF reaches the daemon; its answer still comes
        });
        tokio::select! {
            r = &mut from_daemon => r.map(drop),
            r = to_daemon => match r {
                Ok(()) => (&mut from_daemon).await.map(drop),
                Err(e) => Err(e),
            },
        }
    };
    let flushed = output.flush().await;
    ended.and(flushed)
}

/// The JSON `femmed hook` posts: the agent's own JSON object (its `session_id`,
/// `hook_event_name`, `transcript_path`, ... untouched) with `agent`, `event` and `sid` set,
/// overwriting the agent's fields of those names. A payload that is not a JSON object becomes
/// `{"text": <payload, trailing whitespace trimmed>}`; an empty one gives just our three fields.
pub fn hook_envelope(agent: &str, event: &str, sid: &str, payload: &str) -> Value {
    let mut base = match serde_json::from_str::<Value>(payload) {
        Ok(Value::Object(map)) => map,
        _ if payload.trim().is_empty() => Map::new(),
        _ => Map::from_iter([("text".to_owned(), Value::from(payload.trim_end()))]),
    };
    for (key, value) in [("agent", agent), ("event", event), ("sid", sid)] {
        base.insert(key.to_owned(), Value::from(value));
    }
    Value::Object(base)
}

/// POSTs `body` to `http://<addr>/internal/hook` and returns the response's status code. Only
/// `Host`, `Content-Type`, `Content-Length` and `Connection: close` are sent: the route is
/// loopback-only and refuses anything that looks proxied (`X-Forwarded-For`, `Forwarded`,
/// `X-Real-IP`). Connecting gives up after 2 s; the caller bounds the rest.
pub async fn post_hook(addr: &str, body: &Value) -> io::Result<u16> {
    // ponytail: hand-written HTTP/1.1 for one loopback POST per tool call (no client setup to pay
    // for); use hyper's client if this ever needs TLS, redirects or a response body.
    let connect = tokio::time::timeout(CONNECT_WAIT, TcpStream::connect(addr));
    let mut stream = connect
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "connect timed out"))??;
    let body = body.to_string();
    let request = format!(
        "POST /internal/hook HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await?;
    // The status line is all we need; the cap keeps a peer that is not HTTP from feeding us forever.
    let mut line = Vec::new();
    BufReader::new(stream)
        .take(256)
        .read_until(b'\n', &mut line)
        .await?;
    std::str::from_utf8(&line)
        .ok()
        .and_then(|l| l.strip_prefix("HTTP/1."))
        .and_then(|l| l.split(' ').nth(1))
        .and_then(|code| code.trim().parse().ok())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("not an HTTP response: {:?}", String::from_utf8_lossy(&line)),
            )
        })
}

/// `femmed hook` without the process around it. Without a `sid` (unset or empty `FEMME_SID`: a
/// human's shell, the old herdr setup) it does nothing. Otherwise the payload is `payload`, else
/// `stdin` read until EOF for at most 2 s (then whatever was read so far), and the envelope goes to
/// the daemon at `cfg.http_bind`, all within 5 s, trying again for [`RETRY_WINDOW`] while the
/// daemon refuses connections (a restart). Never fails: a failure is one
/// `femmed hook: ...` line on stderr; success prints nothing.
pub async fn run_hook(
    agent: &str,
    event: &str,
    payload: Option<&str>,
    cfg: &Config,
    sid: Option<&str>,
    mut stdin: impl AsyncRead + Unpin,
) {
    let Some(sid) = sid.filter(|s| !s.is_empty()) else {
        return;
    };
    let sent = tokio::time::timeout(HOOK_BUDGET, async {
        let text = match payload {
            Some(p) => p.to_owned(),
            None => {
                let mut buf = Vec::new();
                // On timeout `buf` keeps what was read: an agent that never closes stdin still reports.
                let _ = tokio::time::timeout(STDIN_WAIT, stdin.read_to_end(&mut buf)).await;
                String::from_utf8_lossy(&buf).into_owned()
            }
        };
        let (body, t0) = (
            hook_envelope(agent, event, sid, &text),
            tokio::time::Instant::now(),
        );
        loop {
            match post_hook(&cfg.http_bind, &body).await {
                Err(e)
                    if e.kind() == io::ErrorKind::ConnectionRefused
                        && t0.elapsed() < RETRY_WINDOW =>
                {
                    tokio::time::sleep(Duration::from_millis(200)).await
                }
                sent => break sent,
            }
        }
    })
    .await;
    let url = format!("http://{}/internal/hook", cfg.http_bind);
    match sent {
        Ok(Ok(status)) if (200..300).contains(&status) => {}
        Ok(Ok(status)) => eprintln!("femmed hook: {url} answered {status}"),
        Ok(Err(e)) => eprintln!("femmed hook: cannot post to {url}: {e}"),
        Err(_) => eprintln!("femmed hook: no answer from {url} within {HOOK_BUDGET:?}"),
    }
}

/// Runs a parsed command line on the real stdin, stdout and environment (`FEMME_SID`,
/// [`Config::load`], [`config::sock_path`]). tokio reads stdin on a blocking thread that cannot be
/// cancelled, so the caller must not wait for the runtime's blocking threads once this returns
/// (`main` uses `Runtime::shutdown_background`), or `proxy` and `hook` hang on a stdin that is
/// still open.
pub async fn run(cli: Cli) -> ExitCode {
    match cli.command {
        Command::Serve => match serve_daemon().await {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("femmed serve: {e:#}");
                ExitCode::FAILURE
            }
        },
        Command::Local { state } => match serve_local(state).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("femmed local: {e:#}");
                ExitCode::FAILURE
            }
        },
        Command::Proxy => match proxy(
            &config::sock_path(),
            tokio::io::stdin(),
            tokio::io::stdout(),
        )
        .await
        {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("femmed proxy: {e}");
                ExitCode::FAILURE
            }
        },
        Command::Open {
            cwd,
            resume,
            fork,
            prompt,
        } => finish("open", open(cwd, resume, fork, prompt).await),
        Command::Show { file, caption } => finish("show", show(&file, caption).await),
        Command::Spawn {
            models,
            effort,
            cwd,
            local,
            task,
        } => finish(
            "spawn",
            crate::spawn::spawn(models, effort, cwd, local, task).await,
        ),
        Command::Chats => finish("chats", chat("list_chats", serde_json::json!({})).await),
        Command::Read { chat: c, limit } => {
            let args = serde_json::json!({"chat": c, "limit": limit});
            finish("read", chat("read_chat", args).await)
        }
        Command::Send { chat: c, text, now } => {
            let args = serde_json::json!({"chat": c, "text": text, "now": now});
            finish("send", chat("send_message", args).await)
        }
        Command::Stop { chat: c } => finish(
            "stop",
            chat("stop_chat", serde_json::json!({"chat": c})).await,
        ),
        Command::Rename { name } => finish("rename", crate::spawn::rename(&name).await),
        Command::Close { chat: c } => finish(
            "close",
            chat("close_chat", serde_json::json!({"chat": c})).await,
        ),
        Command::Watch {
            chat,
            note,
            only_trouble,
        } => {
            let set = crate::org::watch::cli::watch(chat, note, only_trouble).await;
            finish("watch", set)
        }
        Command::Unwatch { chat } => finish("unwatch", crate::org::watch::cli::unwatch(chat).await),
        Command::Wait { ids, timeout } => {
            let limit = Duration::from_secs(timeout);
            finish("wait", crate::spawn::wait(ids, limit).await)
        }
        Command::Mcp { guest } => match crate::mcp::run(guest).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("femmed mcp: {e}");
                ExitCode::FAILURE
            }
        },
        Command::Hook {
            agent,
            event,
            payload,
        } => {
            let sid = std::env::var("FEMME_SID").ok();
            // Agents pipe their JSON. A terminal on stdin is a person (or a misconfigured hook):
            // reading it would eat their keystrokes for 2 s.
            let stdin: Box<dyn AsyncRead + Unpin> = if io::stdin().is_terminal() {
                Box::new(tokio::io::empty())
            } else {
                Box::new(tokio::io::stdin())
            };
            run_hook(
                &agent,
                &event,
                payload.as_deref(),
                &Config::load(),
                sid.as_deref(),
                stdin,
            )
            .await;
            ExitCode::SUCCESS
        }
        Command::Enroll { name, spki } => finish(
            "enroll",
            crate::front::admin::enroll(&Config::load(), &name, &spki),
        ),
        Command::Pair { name } => finish("pair", crate::front::admin::pair(&Config::load(), &name)),
        Command::Devices {
            cmd: None | Some(DevicesCmd::List),
        } => finish("devices", crate::front::admin::devices(&Config::load())),
        Command::Devices {
            cmd: Some(DevicesCmd::Revoke { device }),
        } => finish(
            "devices",
            crate::front::admin::revoke(&Config::load(), &device),
        ),
        Command::Usage { days } => finish("usage", crate::usage::print(&Config::load(), days)),
        Command::Route { event } => {
            let mut text = Vec::new();
            if !io::stdin().is_terminal() {
                // On timeout `text` keeps what was read, as in `hook`.
                let _ = tokio::time::timeout(STDIN_WAIT, tokio::io::stdin().read_to_end(&mut text))
                    .await;
            }
            let text = String::from_utf8_lossy(&text);
            if let Some(answer) = crate::router::hook(&event, &Config::load(), &text).await {
                println!("{answer}");
            }
            ExitCode::SUCCESS
        }
        Command::Learn => finish("learn", crate::router::learn::run(&Config::load()).await),
        Command::Ask {
            guest,
            via,
            wait,
            text,
        } => {
            let text = match text {
                Some(t) => t,
                None => match crate::keys::read_value() {
                    Ok(t) => t,
                    Err(e) => return finish("ask", Err(e.into())),
                },
            };
            let wait = std::time::Duration::from_secs(wait);
            finish("ask", crate::mcp::ask_as(&guest, text, &via, wait).await)
        }
        Command::Keys { cmd } => {
            let dir = Config::load().state_dir;
            let op = match cmd {
                Some(KeysCmd::Run { keys, cmd }) => {
                    let names: Vec<String> =
                        keys.split(',').map(|k| k.trim().to_string()).collect();
                    return crate::keys::run(&dir, &names, &cmd);
                }
                Some(KeysCmd::Add { name, about }) => match crate::keys::read_value() {
                    Ok(value) => KeyOp::Put { name, about, value },
                    Err(e) => return finish("keys add", Err(e.into())),
                },
                Some(KeysCmd::Rm { name }) => KeyOp::Remove { name },
                None => KeyOp::List,
            };
            match crate::keys::apply(&dir, op) {
                Ok(list) if list.is_empty() => {
                    println!("No keys. The user adds them in the FEMME app (Keys panel).");
                    ExitCode::SUCCESS
                }
                Ok(list) => {
                    for k in list {
                        let about = if k.about.is_empty() {
                            "(no description)"
                        } else {
                            &k.about
                        };
                        println!("{}  {}", k.name, about);
                    }
                    ExitCode::SUCCESS
                }
                Err(m) => {
                    eprintln!("femmed keys: {m}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Apps {
            all,
            fresh,
            json,
            no_admin,
            cmd,
        } => {
            use crate::apps::{Ask, What};
            let cfg = Config::load();
            // What runs where the app runs prints as it goes and ends with its own status.
            let inside = match cmd {
                Some(AppsCmd::Exec {
                    id,
                    service,
                    user,
                    cmd,
                }) => Ok((id, service, What::Exec { cmd, user })),
                Some(AppsCmd::Admin { id, args }) => Ok((id, String::new(), What::Admin { args })),
                Some(AppsCmd::Logs {
                    id,
                    tail,
                    since,
                    follow,
                    service,
                }) => Ok((
                    id,
                    service,
                    What::Logs {
                        tail,
                        since,
                        follow,
                    },
                )),
                other => Err(other),
            };
            let cmd = match inside {
                Ok((id, service, what)) => {
                    return crate::apps::run_in(&cfg.home, &cfg.state_dir, &id, &service, what)
                        .await;
                }
                Err(Some(AppsCmd::Env {
                    id,
                    cmd: Some(EnvCmd::Run { cmd }),
                })) => return crate::apps::env_run(&cfg.state_dir, &id, &cmd),
                Err(other) => other,
            };
            let ask = match cmd {
                None if no_admin => Ask::NoAdmin { all },
                None => Ask::List { all, fresh, json },
                Some(AppsCmd::Show { id, json }) => Ask::Show { id, json },
                Some(AppsCmd::Notes { id, set, append }) => Ask::Notes { id, set, append },
                Some(AppsCmd::Edit { id, fields }) => Ask::Edit { id, fields },
                Some(AppsCmd::New { id }) => Ask::New { id },
                Some(AppsCmd::Adopt) => Ask::Adopt,
                Some(AppsCmd::Doctor) => Ask::Doctor,
                Some(AppsCmd::Events { last, json }) => Ask::Events { last, json },
                Some(AppsCmd::Env { id, cmd: None }) => Ask::Env { id },
                Some(AppsCmd::Env { id, cmd: Some(cmd) }) => match cmd {
                    EnvCmd::Set {
                        name,
                        from_key,
                        from,
                        generate,
                        secret,
                        plain,
                        no_deploy,
                    } => {
                        let mut how = serde_json::json!({"name": name, "deploy": !no_deploy});
                        if secret || plain {
                            how["secret"] = secret.into();
                        }
                        match (from_key, from, generate) {
                            (Some(key), _, _) => how["from_key"] = key.into(),
                            (_, Some(from), _) => how["from"] = from.into(),
                            (_, _, Some(n)) => how["generate"] = n.into(),
                            // The value comes on stdin, so that it is never an argument.
                            _ => match crate::keys::read_value() {
                                Ok(value) => {
                                    // A line as `echo` ends it is the value without its end.
                                    how["value"] = value.trim_end_matches(['\n', '\r']).into();
                                }
                                Err(e) => return finish("apps env set", Err(e.into())),
                            },
                        }
                        Ask::EnvSet { id, how }
                    }
                    EnvCmd::Rm { name, no_deploy } => Ask::EnvRm {
                        id,
                        name,
                        deploy: !no_deploy,
                    },
                    EnvCmd::Secret { name } => Ask::EnvSecret { id, name },
                    EnvCmd::Undo => Ask::EnvUndo { id },
                    EnvCmd::Sync { pull, push } => Ask::EnvSync {
                        id,
                        side: match (pull, push) {
                            (true, _) => Some("pull"),
                            (_, true) => Some("push"),
                            _ => None,
                        },
                    },
                    EnvCmd::Run { .. } => unreachable!("handled above"),
                },
                Some(AppsCmd::Secrets {
                    cmd: SecretsCmd::Import,
                }) => Ask::Import,
                Some(AppsCmd::Domains { id, cmd }) => Ask::Domains {
                    id,
                    change: cmd.map(|cmd| match cmd {
                        DomainCmd::Add {
                            host,
                            port,
                            service,
                        } => (
                            true,
                            serde_json::json!({"host": host, "port": port, "service": service}),
                        ),
                        DomainCmd::Rm { host } => (false, serde_json::json!({"host": host})),
                    }),
                },
                Some(AppsCmd::Deploy { id }) => Ask::Act {
                    id,
                    action: "deploy",
                },
                Some(AppsCmd::Redeploy { id }) => Ask::Act {
                    id,
                    action: "redeploy",
                },
                Some(AppsCmd::Restart { id }) => Ask::Act {
                    id,
                    action: "restart",
                },
                Some(AppsCmd::Stop { id }) => Ask::Act { id, action: "stop" },
                Some(AppsCmd::Start { id }) => Ask::Act {
                    id,
                    action: "start",
                },
                Some(AppsCmd::Exec { .. } | AppsCmd::Admin { .. } | AppsCmd::Logs { .. }) => {
                    unreachable!("handled above")
                }
            };
            match crate::apps::cli(&cfg.home, &cfg.state_dir, ask).await {
                Ok(text) => {
                    println!("{text}");
                    ExitCode::SUCCESS
                }
                Err(why) => {
                    eprintln!("femmed apps: {why}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Org { cmd } => finish("org", crate::org::cli::run(cmd).await),
        Command::Notes { cmd } => finish("notes", crate::notes::cli::run(cmd).await),
        Command::Team { all, cmd } => {
            let ask = match cmd {
                None => crate::team::Ask::List { all },
                Some(TeamCmd::Add { title, fields }) => crate::team::Ask::Add {
                    title,
                    fields: fields.json(None),
                },
                Some(TeamCmd::Set { id, title, fields }) => crate::team::Ask::Set {
                    id,
                    fields: fields.json(title),
                },
            };
            match crate::team::cli(&Config::load().home, ask).await {
                Ok(text) => {
                    println!("{text}");
                    ExitCode::SUCCESS
                }
                Err(why) => {
                    eprintln!("femmed team: {why}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Subs {
            cmd:
                Some(SubsCmd::Set {
                    which,
                    price,
                    currency,
                    paid_by,
                    period,
                }),
        } => {
            let fields = serde_json::json!({"amount": price, "currency": currency, "paid_by": paid_by, "period": period});
            match crate::subs::set_override(
                &Config::load().state_path("subscriptions.json"),
                &which,
                &fields,
            ) {
                Ok(text) => {
                    println!("{text}");
                    ExitCode::SUCCESS
                }
                Err(why) => {
                    eprintln!("femmed subs set: {why}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Subs { cmd: None } => {
            match crate::subs::print(&Config::load().state_path("subscriptions.json")) {
                Ok(text) => {
                    println!("{text}");
                    ExitCode::SUCCESS
                }
                Err(why) => {
                    eprintln!("femmed subs: {why}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Speed { days, backfill } => {
            let cfg = Config::load();
            let since = chrono::Utc::now().timestamp_millis() - days as i64 * 86_400_000;
            let db = cfg.state_dir.join("femme.db");
            if backfill {
                match crate::throughput::backfill::run(&db, &cfg.home, since) {
                    Ok(found) => {
                        for (engine, (calls, new)) in found {
                            println!("{engine}: {calls} calls in its transcripts, {new} new");
                        }
                    }
                    Err(e) => {
                        eprintln!("femmed speed: {e}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            let r = crate::router::speed::print(&cfg, days);
            match crate::throughput::read(&db, since) {
                Ok((turns, calls)) => {
                    println!("\nEvery model, by the tokens it writes a second from its first to its last");
                    println!("({days} days; ~ is worked out from transcripts):");
                    for l in crate::throughput::lines(&crate::throughput::board(&turns, &calls)) {
                        println!("{l}");
                    }
                }
                Err(e) => eprintln!("femmed speed: the store: {e}"),
            }
            finish("speed", r)
        }
    }
}

/// `femmed open`: asks the daemon, over the socket `femmed proxy` connects to, for a headless Claude
/// session in `cwd` (default: here, or the resumed conversation's folder) and returns its id. The
/// desktop lists the session like any other. `fork`: a copy of the resumed conversation, or, with
/// none named, of the one this process runs in ("fork yourself"): the Claude above it, else the
/// FEMME chat it runs in, whatever engine runs that (the copy is a chat on the same engine).
async fn open(
    cwd: Option<String>,
    resume: Option<String>,
    fork: bool,
    prompt: Option<String>,
) -> anyhow::Result<String> {
    let mut agent = Agent::Claude;
    // the folder of a chat of another engine: its conversation is no file to read it from
    let mut chat_cwd = None;
    let resume = match resume {
        None if fork => match own_conversation(&home_dir()?) {
            Some(uuid) => Some(uuid),
            None => {
                let own = crate::spawn::own_chat().await.ok_or_else(|| {
                    anyhow::anyhow!(
                        "--fork: no --resume <uuid>, and this process runs in no chat to copy"
                    )
                })?;
                agent = own.agent;
                chat_cwd = Some(own.cwd);
                Some(own.agent_sid.ok_or_else(|| {
                    anyhow::anyhow!("--fork: this chat has no conversation to copy yet")
                })?)
            }
        },
        r => r,
    };
    let cwd = match (cwd.or(chat_cwd), &resume) {
        (Some(cwd), _) => cwd,
        (None, Some(uuid)) => {
            let home = Config::load().home;
            crate::headless::backfill::cwd_of(&home, uuid).ok_or_else(|| {
                anyhow::anyhow!("{uuid}: no transcript of it under ~/.claude/projects")
            })?
        }
        (None, None) => std::env::current_dir()?.to_string_lossy().into_owned(),
    };
    // The client would wait out ANSWER_WAIT for a daemon that is not there; the shim falls back at once.
    let sock = config::sock_path();
    anyhow::ensure!(sock.exists(), "no daemon at {}", sock.display());
    let mut proxy = tokio::process::Command::new(std::env::current_exe()?);
    proxy.arg("proxy");
    let mut cfg =
        femme_client::Config::new(DeviceIdentity::generate("femmed open"), Ulid::generate());
    cfg.ssh_command = Some(proxy);
    let client = femme_client::Client::start(cfg);
    let req = Req::SessionCreate {
        cwd,
        agent,
        mode: Mode::Headless,
        label: None,
        name: None,
        prompt,
        model: None,
        resume,
        fork,
        effort: None,
        parent: None,
    };
    match client.request_timeout(req, ANSWER_WAIT).await? {
        Resp::Session(sid) => Ok(sid.to_string()),
        other => anyhow::bail!("unexpected answer {other:?}"),
    }
}

/// `femmed show <file> [caption]`, run by the agent inside a session (`FEMME_SID` names it): uploads
/// the file as a blob and asks the daemon to show it, over the socket like `open`. The daemon
/// keeps a copy beside the session's uploads, so the file may go afterwards.
async fn show(file: &Path, caption: Option<String>) -> anyhow::Result<String> {
    let env_sid: Option<femme_proto::Sid> =
        std::env::var("FEMME_SID").ok().and_then(|s| s.parse().ok());
    // A video the phone can't open (WebM, MKV, AVI, VP9 ...: iOS's player takes MP4/MOV with
    // H.264/HEVC and AAC/MP3) is converted to an MP4 first; the desktop plays both. One too big for
    // a blob goes as an animated GIF instead (gpui animates a GIF from memory, not a WebP).
    let too_big =
        std::fs::metadata(file).is_ok_and(|m| m.len() as usize > femme_proto::rpc::MAX_BLOB_PUT);
    let mut temp: Vec<std::path::PathBuf> = Vec::new();
    let mut src = file.to_path_buf();
    if is_video(file) && !too_big && !plays_on_ios(file).await {
        let mp4 = to_mp4(file).await?;
        if let Some(dir) = mp4.parent() {
            temp.push(dir.to_path_buf());
        }
        let fits = std::fs::metadata(&mp4)
            .is_ok_and(|m| m.len() as usize <= femme_proto::rpc::MAX_BLOB_PUT);
        if fits {
            src = mp4;
        }
    }
    let gif = if is_video(&src)
        && std::fs::metadata(&src).is_ok_and(|m| m.len() as usize > femme_proto::rpc::MAX_BLOB_PUT)
    {
        Some(to_gif(&src).await?)
    } else {
        None
    };
    let file = gif.as_deref().unwrap_or(&src);
    let read = std::fs::read(file).map_err(|e| anyhow::anyhow!("{}: {e}", file.display()));
    if let Some(dir) = gif.as_deref().and_then(Path::parent) {
        temp.push(dir.to_path_buf());
    }
    for dir in &temp {
        let _ = std::fs::remove_dir_all(dir);
    }
    let data = read?;
    anyhow::ensure!(
        data.len() <= femme_proto::rpc::MAX_BLOB_PUT,
        "{} is {} bytes, the most is {}",
        file.display(),
        data.len(),
        femme_proto::rpc::MAX_BLOB_PUT
    );
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let sock = config::sock_path();
    anyhow::ensure!(sock.exists(), "no daemon at {}", sock.display());
    let mut proxy = tokio::process::Command::new(std::env::current_exe()?);
    proxy.arg("proxy");
    let mut cfg =
        femme_client::Config::new(DeviceIdentity::generate("femmed show"), Ulid::generate());
    cfg.ssh_command = Some(proxy);
    let client = femme_client::Client::start(cfg);
    // The chat is the one whose Claude this process runs under; a `FEMME_SID` is only for a
    // process with no Claude above it (2026-11-09: an agent that guessed the id from the newest
    // uploads folder showed its pictures in another chat).
    let own = own_conversation(&home_dir()?);
    let sid = match &own {
        Some(conv) => match client
            .request_timeout(
                Req::SessionOf {
                    agent_sid: conv.clone(),
                },
                ANSWER_WAIT,
            )
            .await
        {
            Ok(Resp::Session(sid)) => Some(sid),
            _ => None,
        },
        None => None,
    };
    let sid = match (sid, env_sid) {
        (Some(sid), Some(env)) if sid != env => {
            eprintln!("femmed show: FEMME_SID={env} ignored, this process runs in chat {sid}");
            sid
        }
        (Some(sid), _) => sid,
        (None, Some(env)) => env,
        (None, None) => anyhow::bail!(
            "not inside a FEMME session (no Claude above this process in a FEMME chat, no FEMME_SID)"
        ),
    };
    let put = Req::BlobPut {
        name: name.clone(),
        data,
    };
    let blob = match client.request_timeout(put, ANSWER_WAIT).await? {
        Resp::BlobHash(hash) => hash,
        other => anyhow::bail!("unexpected answer {other:?}"),
    };
    let req = Req::Show {
        sid,
        name: name.clone(),
        blob,
        caption: caption.unwrap_or_default(),
    };
    match client.request_timeout(req, ANSWER_WAIT).await? {
        Resp::Ok => Ok(format!("shown {name}")),
        other => anyhow::bail!("unexpected answer {other:?}"),
    }
}

pub(crate) fn home_dir() -> anyhow::Result<std::path::PathBuf> {
    std::env::var_os("HOME")
        .map(Into::into)
        .ok_or_else(|| anyhow::anyhow!("no HOME"))
}

/// This process and its ancestors, nearest first, from `/proc/<pid>/stat`.
fn ancestors() -> Vec<u32> {
    let mut out = Vec::new();
    let mut pid = std::process::id();
    while pid > 1 && out.len() < 64 {
        out.push(pid);
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            break;
        };
        // "pid (comm) state ppid ...": the comm may hold spaces, so cut after its ')'
        let Some(rest) = stat.rsplit_once(')').map(|(_, r)| r) else {
            break;
        };
        let Some(ppid) = rest.split_whitespace().nth(1).and_then(|p| p.parse().ok()) else {
            break;
        };
        pid = ppid;
    }
    out
}

/// The conversation of the nearest Claude Code above this process: Claude writes
/// `~/.claude/sessions/<pid>.json` with its `sessionId` (the mirror reads the same files).
pub(crate) fn own_conversation(home: &Path) -> Option<String> {
    let dir = home.join(".claude/sessions");
    ancestors().into_iter().find_map(|pid| {
        let bytes = std::fs::read(dir.join(format!("{pid}.json"))).ok()?;
        let v: Value = serde_json::from_slice(&bytes).ok()?;
        v["sessionId"].as_str().map(str::to_owned)
    })
}

/// Whether the phone's own player opens a file: `format` is ffprobe's container names, `video` and
/// `audio` its codecs (`None`: no such stream). iOS takes MP4/MOV with H.264/HEVC video and AAC or
/// MP3 sound; WebM, MKV, AVI and VP8/VP9/AV1 do not open there.
fn ios_playable(format: &str, video: Option<&str>, audio: Option<&str>) -> bool {
    let container = format.split(',').any(|f| f == "mp4" || f == "mov");
    let video_ok = matches!(video, Some("h264") | Some("hevc"));
    let audio_ok = matches!(audio, None | Some("aac") | Some("mp3"));
    container && video_ok && audio_ok
}

/// What a video may be: a file of its own, in a container that holds its pictures. ffmpeg goes by what
/// is in a file, not by its name, and would ask for the addresses in a playlist called `clip.mp4`. The
/// desktop has the same in `video.rs`.
const ONLY: [&str; 4] = [
    "-protocol_whitelist",
    "file",
    "-format_whitelist",
    "mov,matroska,avi,mpegts,mpeg,flv,ogg,asf",
];

/// `ffmpeg` or `ffprobe`, for a file that may be anything.
fn video_tool(name: &str) -> tokio::process::Command {
    let mut tool = tokio::process::Command::new(name);
    tool.args(["-v", "error"])
        .args(ONLY)
        .stdin(std::process::Stdio::null());
    tool
}

/// Why ffmpeg made nothing of `file`, for the agent that wanted to show it.
fn not_converted(file: &Path, stderr: &[u8]) -> anyhow::Error {
    let (file, said) = (file.display(), String::from_utf8_lossy(stderr));
    // The versions of ffmpeg refuse the same file in different words.
    let no_video = [
        "not on whitelist",
        "Invalid data found when processing input",
    ];
    if no_video.iter().any(|w| said.contains(w)) {
        return anyhow::anyhow!(
            "{file} is not shown: it is not a video that can be opened. It is damaged, or another kind \
             of file by a video's name, such as a playlist, which is not followed."
        );
    }
    anyhow::anyhow!("ffmpeg could not convert {file}: {}", said.trim())
}

/// [`ios_playable`] for the streams of `file`, from ffprobe. A file ffprobe cannot read is not.
async fn plays_on_ios(file: &Path) -> bool {
    let Ok(out) = video_tool("ffprobe")
        .args([
            "-show_entries",
            "stream=codec_type,codec_name:format=format_name",
            "-of",
            "json",
        ])
        .arg(file)
        .output()
        .await
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let Ok(v) = serde_json::from_slice::<Value>(&out.stdout) else {
        return false;
    };
    let format = v["format"]["format_name"].as_str().unwrap_or("");
    let stream = |kind: &str| -> Option<&str> {
        v["streams"]
            .as_array()?
            .iter()
            .find(|s| s["codec_type"].as_str() == Some(kind))?["codec_name"]
            .as_str()
    };
    ios_playable(format, stream("video"), stream("audio"))
}

/// `file` as an MP4 the phone plays: H.264 (yuv420p, for the widest support) and AAC, index at the
/// front so it starts before it is all downloaded. In a temporary folder; the caller removes it.
async fn to_mp4(file: &Path) -> anyhow::Result<std::path::PathBuf> {
    let dir = std::env::temp_dir().join(format!("femmed-show-mp4-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let out = dir.join(format!("{stem}.mp4"));
    let ran = video_tool("ffmpeg")
        .args(["-y", "-i"])
        .arg(file)
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-crf",
            "22",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-b:a",
            "128k",
            "-movflags",
            "+faststart",
        ])
        .arg(&out)
        .output()
        .await
        .map_err(|e| anyhow::anyhow!("a video needs ffmpeg: {e}"))?;
    if !ran.status.success() {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(not_converted(file, &ran.stderr));
    }
    Ok(out)
}

/// A video `femmed show` turns into an animated GIF, by its extension.
fn is_video(file: &Path) -> bool {
    file.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "mp4" | "mov" | "webm" | "mkv" | "avi" | "m4v"
        )
    })
}

/// The most frames a shown video keeps: ~180 MB decoded in the desktop at 640x360.
const FRAMES: f64 = 200.;

/// `file` as a silent, looping animated GIF named `<stem>.gif` in a temporary folder, small
/// enough to go up as one blob: each try is smaller until one fits. The desktop holds every
/// frame decoded (640x360 RGBA is ~0.9 MB), so a clip is at most [`FRAMES`] frames: a longer one
/// plays at a lower rate. The caller removes its folder; a failed try removes it here.
// ponytail: the first minute only, no sound; a real player when someone needs audio or length
async fn to_gif(file: &Path) -> anyhow::Result<std::path::PathBuf> {
    let dir = std::env::temp_dir().join(format!("femmed-show-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let made = gif_in(file, &dir).await;
    if made.is_err() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    made
}

async fn gif_in(file: &Path, dir: &Path) -> anyhow::Result<std::path::PathBuf> {
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let out = dir.join(format!("{stem}.gif"));
    let probe = video_tool("ffprobe")
        .args(["-show_entries", "format=duration", "-of", "csv=p=0"])
        .arg(file)
        .output()
        .await
        .map_err(|e| anyhow::anyhow!("a video needs ffmpeg: {e}"))?;
    let seconds: f64 = String::from_utf8_lossy(&probe.stdout)
        .trim()
        .parse()
        .unwrap_or(60.);
    let fps = (FRAMES / seconds.clamp(1., 60.)).clamp(2., 15.);
    for width in [640, 480, 360] {
        let ran = video_tool("ffmpeg")
            .args(["-y", "-t", "60", "-i"])
            .arg(file)
            .args([
                "-vf",
                &format!(
                    "fps={fps:.2},scale='min({width},iw)':-2:flags=lanczos,split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle"
                ),
                "-an",
                "-loop",
                "0",
            ])
            .arg(&out)
            .output()
            .await
            .map_err(|e| anyhow::anyhow!("a video needs ffmpeg: {e}"))?;
        if !ran.status.success() {
            return Err(not_converted(file, &ran.stderr));
        }
        if std::fs::metadata(&out)?.len() as usize <= femme_proto::rpc::MAX_BLOB_PUT {
            return Ok(out);
        }
    }
    anyhow::bail!(
        "{} is too long to show even small; cut it shorter",
        file.display()
    )
}

/// Prints an admin command's line, or why it failed.
fn finish(what: &str, out: anyhow::Result<String>) -> ExitCode {
    match out {
        Ok(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("femmed {what}: {e:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ios_playable, plays_on_ios, to_gif, to_mp4, video_tool};

    #[tokio::test]
    async fn a_playlist_that_is_called_a_video_is_refused_and_not_followed() {
        if video_tool("ffmpeg").arg("-version").output().await.is_err() {
            return;
        }
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let at = format!("http://{}/a.mp4", server.local_addr().unwrap());
        let dash = format!(
            r#"<?xml version="1.0"?><MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static"
            mediaPresentationDuration="PT5S" profiles="urn:mpeg:dash:profile:isoff-on-demand:2011">
            <Period><AdaptationSet mimeType="video/mp4"><Representation id="1" bandwidth="1" width="9"
            height="9" codecs="avc1.42c00d"><BaseURL>{at}</BaseURL><SegmentBase indexRange="0-9"/>
            </Representation></AdaptationSet></Period></MPD>"#
        );
        let hls = format!("#EXTM3U\n#EXT-X-TARGETDURATION:5\n#EXTINF:5,\n{at}\n#EXT-X-ENDLIST\n");
        let concat = format!("ffconcat version 1.0\nfile {at}\n");
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip.mp4");
        for list in [dash, hls, concat] {
            std::fs::write(&clip, list).unwrap();
            // Who asks that server waits for an answer that never comes.
            let wait = std::time::Duration::from_secs(20);
            let plays = tokio::time::timeout(wait, plays_on_ios(&clip)).await;
            assert_eq!(plays, Ok(false));
            for made in [to_mp4(&clip).await, to_gif(&clip).await] {
                let said = made.unwrap_err().to_string();
                assert!(said.contains("is not a video that can be opened"), "{said}");
            }
        }
        let asked = server.accept().map(|_| ()).map_err(|e| e.kind());
        assert_eq!(asked, Err(std::io::ErrorKind::WouldBlock));

        // A real one is converted as before.
        let real = dir.path().join("real.mkv");
        let drawn = tokio::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=s=64x48:d=1"])
            .args(["-c:v", "mpeg4"])
            .arg(&real)
            .status()
            .await;
        assert!(drawn.unwrap().success());
        for made in [to_mp4(&real).await, to_gif(&real).await] {
            let made = made.unwrap();
            assert!(std::fs::metadata(&made).unwrap().len() > 0);
            std::fs::remove_dir_all(made.parent().unwrap()).unwrap();
        }
    }

    #[test]
    fn a_phone_plays_mp4_h264_aac_and_not_webm() {
        assert!(ios_playable(
            "mov,mp4,m4a,3gp,3g2,mj2",
            Some("h264"),
            Some("aac")
        ));
        assert!(ios_playable("mov,mp4,m4a,3gp,3g2,mj2", Some("hevc"), None));
        assert!(ios_playable(
            "mov,mp4,m4a,3gp,3g2,mj2",
            Some("h264"),
            Some("mp3")
        ));
        assert!(!ios_playable("matroska,webm", Some("vp9"), Some("opus")));
        assert!(!ios_playable("matroska,webm", Some("h264"), Some("aac")));
        assert!(!ios_playable(
            "mov,mp4,m4a,3gp,3g2,mj2",
            Some("h264"),
            Some("opus")
        ));
        assert!(!ios_playable("avi", Some("mpeg4"), Some("mp3")));
    }

    use std::path::PathBuf;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use clap::CommandFactory;
    use serde_json::json;
    use tokio::io::{duplex, ReadBuf};
    use tokio::net::{TcpListener, UnixListener};
    use tokio::time::{timeout, Instant};

    use super::*;

    const OK: &str = "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n";

    fn cfg(addr: &str) -> Config {
        Config::from_vars([("HTTP_BIND".to_owned(), addr.to_owned())])
    }

    async fn listener() -> (TcpListener, String) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        (listener, addr)
    }

    /// Accepts one connection, reads one whole request (head, then `Content-Length` bytes of
    /// body), writes `answer` verbatim and hangs up. Returns (head, body).
    async fn serve_one(listener: TcpListener, answer: &'static str) -> (String, Vec<u8>) {
        let (conn, _) = listener.accept().await.unwrap();
        let mut conn = BufReader::new(conn);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert_ne!(
                conn.read_line(&mut head).await.unwrap(),
                0,
                "EOF inside the head: {head:?}"
            );
        }
        let len = head
            .lines()
            .find_map(|l| l.strip_prefix("Content-Length: "))
            .expect("Content-Length")
            .parse()
            .unwrap();
        let mut body = vec![0; len];
        conn.read_exact(&mut body).await.unwrap();
        conn.get_mut().write_all(answer.as_bytes()).await.unwrap();
        (head, body)
    }

    /// A stdin that must never be read.
    struct Untouchable;

    impl AsyncRead for Untouchable {
        fn poll_read(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            panic!("stdin must not be read")
        }
    }

    // ---- command line ----------------------------------------------------------------------------

    #[test]
    fn command_line() {
        Cli::command().debug_assert();
        let cli = Cli::try_parse_from([
            "femmed",
            "hook",
            "codex",
            "agent-turn-complete",
            r#"{"type":"agent-turn-complete"}"#,
        ])
        .unwrap();
        let Command::Hook {
            agent,
            event,
            payload,
        } = cli.command
        else {
            panic!("{cli:?}")
        };
        assert_eq!(
            (agent.as_str(), event.as_str(), payload.as_deref()),
            (
                "codex",
                "agent-turn-complete",
                Some(r#"{"type":"agent-turn-complete"}"#)
            )
        );
        let cli = Cli::try_parse_from(["femmed", "hook", "claude", "Stop"]).unwrap();
        assert!(matches!(cli.command, Command::Hook { payload: None, .. }));
        assert!(matches!(
            Cli::try_parse_from(["femmed", "proxy"]).unwrap().command,
            Command::Proxy
        ));
        assert!(matches!(
            Cli::try_parse_from(["femmed", "serve"]).unwrap().command,
            Command::Serve
        ));
        let spki = "ab".repeat(32);
        let Command::Enroll { name, spki: got } =
            Cli::try_parse_from(["femmed", "enroll", "--name", "laptop", "--spki", &spki])
                .unwrap()
                .command
        else {
            panic!("enroll")
        };
        assert_eq!((name.as_str(), got.as_str()), ("laptop", spki.as_str()));
        assert!(matches!(
            Cli::try_parse_from(["femmed", "devices"]).unwrap().command,
            Command::Devices { cmd: None }
        ));
        assert!(matches!(
            Cli::try_parse_from(["femmed", "devices", "list"])
                .unwrap()
                .command,
            Command::Devices {
                cmd: Some(DevicesCmd::List)
            }
        ));
        let Command::Devices {
            cmd: Some(DevicesCmd::Revoke { device }),
        } = Cli::try_parse_from(["femmed", "devices", "revoke", "laptop"])
            .unwrap()
            .command
        else {
            panic!("revoke")
        };
        assert_eq!(device, "laptop");
        for bad in [
            &["femmed", "hook", "nosuchagent", "x"][..],
            &["femmed", "hook", "pi", ""],
            &["femmed", "hook", "claude"],
            &["femmed", "enroll", "--name", "x"],
            &["femmed", "enroll", "--name", "", "--spki", "ab"],
            &["femmed", "devices", "revoke"],
            &["femmed"],
        ] {
            assert!(Cli::try_parse_from(bad).is_err(), "{bad:?}");
        }
    }

    // ---- hook_envelope ---------------------------------------------------------------------------

    #[test]
    fn envelope_keeps_the_agents_object_and_ours_win() {
        let payload = r#"{"session_id":"abc","hook_event_name":"Stop","transcript_path":"/t.jsonl","agent":"spoofed","event":"x","sid":"other"}"#;
        assert_eq!(
            hook_envelope("claude", "Stop", "s1", payload),
            json!({"session_id": "abc", "hook_event_name": "Stop", "transcript_path": "/t.jsonl", "agent": "claude", "event": "Stop", "sid": "s1"})
        );
    }

    #[test]
    fn envelope_wraps_anything_else_as_text() {
        for (payload, text) in [
            ("[1,2]\n", "[1,2]"),
            ("\"x\"", "\"x\""),
            ("7", "7"),
            ("turn done \r\n", "turn done"),
            ("{\"cut\":", "{\"cut\":"),
        ] {
            assert_eq!(
                hook_envelope("codex", "e", "s", payload),
                json!({"text": text, "agent": "codex", "event": "e", "sid": "s"}),
                "{payload:?}"
            );
        }
    }

    #[test]
    fn envelope_of_nothing_is_just_ours() {
        for payload in ["", " \n\t"] {
            assert_eq!(
                hook_envelope("pi", "agent_end", "s9", payload),
                json!({"agent": "pi", "event": "agent_end", "sid": "s9"})
            );
        }
    }

    // ---- post_hook -------------------------------------------------------------------------------

    #[tokio::test]
    async fn post_hook_sends_a_bare_request_and_returns_the_status() {
        for (answer, code) in [
            ("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n", 200),
            (
                "HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\n\r\nforbidden",
                403,
            ),
        ] {
            let (listener, addr) = listener().await;
            let server = tokio::spawn(serve_one(listener, answer));
            // Non-ASCII, so a character count would be a wrong Content-Length.
            let body = json!({"agent": "claude", "event": "Stop", "sid": "s1", "text": "é ü 😀"});
            assert_eq!(post_hook(&addr, &body).await.unwrap(), code);
            let (head, got) = server.await.unwrap();
            let content_length = format!("Content-Length: {}", body.to_string().len());
            let host = format!("Host: {addr}");
            assert_eq!(
                head.lines().collect::<Vec<_>>(),
                [
                    "POST /internal/hook HTTP/1.1",
                    &host,
                    "Content-Type: application/json",
                    &content_length,
                    "Connection: close",
                    ""
                ]
            );
            assert_eq!(serde_json::from_slice::<Value>(&got).unwrap(), body);
        }
    }

    #[tokio::test]
    async fn post_hook_refuses_what_is_not_http() {
        for answer in ["SSH-2.0-OpenSSH_9.6\r\n", ""] {
            let (listener, addr) = listener().await;
            tokio::spawn(serve_one(listener, answer));
            let err = post_hook(&addr, &json!({})).await.unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{err}");
        }
    }

    // ---- run_hook --------------------------------------------------------------------------------

    #[tokio::test]
    async fn hook_without_a_sid_sends_nothing_and_reads_nothing() {
        let (listener, addr) = listener().await;
        for sid in [None, Some("")] {
            run_hook("claude", "Stop", None, &cfg(&addr), sid, Untouchable).await;
            run_hook(
                "codex",
                "agent-turn-complete",
                Some("{}"),
                &cfg(&addr),
                sid,
                Untouchable,
            )
            .await;
        }
        // run_hook has returned: a connection it made would already wait in the backlog.
        assert!(
            timeout(Duration::from_millis(200), listener.accept())
                .await
                .is_err(),
            "run_hook connected without a sid"
        );
    }

    #[tokio::test]
    async fn hook_payload_argument_is_posted_and_stdin_is_not_read() {
        let (listener, addr) = listener().await;
        let server = tokio::spawn(serve_one(listener, OK));
        let payload = r#"{"type":"agent-turn-complete","turn-id":"t1"}"#;
        run_hook(
            "codex",
            "agent-turn-complete",
            Some(payload),
            &cfg(&addr),
            Some("s1"),
            Untouchable,
        )
        .await;
        let (head, body) = server.await.unwrap();
        assert!(
            head.starts_with("POST /internal/hook HTTP/1.1\r\n"),
            "{head:?}"
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({"type": "agent-turn-complete", "turn-id": "t1", "agent": "codex", "event": "agent-turn-complete", "sid": "s1"})
        );
    }

    #[tokio::test]
    async fn hook_reads_stdin_to_eof() {
        let (listener, addr) = listener().await;
        let server = tokio::spawn(serve_one(listener, OK));
        let (mut agent, stdin) = duplex(1024);
        agent
            .write_all(b"{\"session_id\":\"abc\"}\n")
            .await
            .unwrap();
        drop(agent);
        let start = Instant::now();
        run_hook("claude", "Stop", None, &cfg(&addr), Some("s1"), stdin).await;
        assert!(
            start.elapsed() < STDIN_WAIT,
            "waited for the stdin timeout although stdin was closed: {:?}",
            start.elapsed()
        );
        let (_, body) = server.await.unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({"session_id": "abc", "agent": "claude", "event": "Stop", "sid": "s1"})
        );
    }

    #[tokio::test]
    async fn hook_sends_what_it_read_when_stdin_never_closes() {
        let (listener, addr) = listener().await;
        let server = tokio::spawn(serve_one(listener, OK));
        let (mut agent, stdin) = duplex(1024);
        agent.write_all(br#"{"session_id":"abc"}"#).await.unwrap(); // and keeps stdin open
        let start = Instant::now();
        run_hook("claude", "Stop", None, &cfg(&addr), Some("s1"), stdin).await;
        let took = start.elapsed();
        assert!(
            took >= STDIN_WAIT - Duration::from_millis(50) && took < HOOK_BUDGET,
            "{took:?}"
        );
        let (_, body) = server.await.unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({"session_id": "abc", "agent": "claude", "event": "Stop", "sid": "s1"})
        );
        drop(agent);
    }

    #[tokio::test(start_paused = true)]
    async fn hook_with_the_daemon_down_keeps_trying_for_the_retry_window_then_returns() {
        let dead = listener().await.1; // bound, then dropped: nothing listens there
        let cfg = cfg(&dead);
        let start = Instant::now();
        run_hook("pi", "agent_end", Some("{}"), &cfg, Some("s1"), Untouchable).await;
        let took = start.elapsed();
        assert!(
            took >= RETRY_WINDOW && took < RETRY_WINDOW + Duration::from_secs(1),
            "{took:?}"
        );
    }

    #[tokio::test]
    async fn hook_reaches_a_daemon_that_comes_up_during_the_retry_window() {
        let (listener, addr) = listener().await;
        drop(listener); // down now; the hook starts, then the daemon binds the same port
        let cfg = cfg(&addr);
        let hook = tokio::spawn(async move {
            run_hook("claude", "Stop", Some("{}"), &cfg, Some("s1"), Untouchable).await
        });
        tokio::time::sleep(Duration::from_millis(500)).await;
        let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut head = vec![0; 64];
        let n = conn.read(&mut head).await.unwrap();
        assert!(head[..n].starts_with(b"POST /internal/hook HTTP/1.1\r\n"));
        conn.write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
            .await
            .unwrap();
        timeout(Duration::from_secs(5), hook)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn hook_gives_up_on_a_daemon_that_never_answers() {
        // The kernel completes the handshake and buffers the request; nobody ever answers. The
        // paused clock jumps to the next timer as soon as the runtime idles.
        let (listener, addr) = listener().await;
        let start = Instant::now();
        run_hook(
            "claude",
            "Stop",
            Some("{}"),
            &cfg(&addr),
            Some("s1"),
            Untouchable,
        )
        .await;
        assert!(
            start.elapsed() <= HOOK_BUDGET + Duration::from_millis(10),
            "{:?}",
            start.elapsed()
        );
        drop(listener);
    }

    // ---- proxy -----------------------------------------------------------------------------------

    /// A daemon stand-in on `<dir>/femmed.sock` that echoes every connection back.
    fn echo_daemon(dir: &Path) -> PathBuf {
        let sock = dir.join("femmed.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        tokio::spawn(async move {
            while let Ok((mut conn, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let (mut r, mut w) = conn.split();
                    let _ = tokio::io::copy(&mut r, &mut w).await;
                });
            }
        });
        sock
    }

    #[tokio::test]
    async fn proxy_round_trips_bytes_until_input_ends() {
        let dir = tempfile::tempdir().unwrap();
        let sock = echo_daemon(dir.path());
        let (mut client_in, proxy_in) = duplex(64 * 1024);
        let (proxy_out, mut client_out) = duplex(64 * 1024);
        let relay = tokio::spawn(async move { proxy(&sock, proxy_in, proxy_out).await });
        let mut sent = b"\x00\xff\xfe not utf-8: \xc3\x28 and no newline".to_vec();
        sent.extend((0..1u32 << 20).map(|i| (i % 251) as u8)); // and 1 MiB more
        let writer = {
            let sent = sent.clone();
            tokio::spawn(async move {
                client_in.write_all(&sent).await.unwrap();
                client_in
            })
        };
        let mut got = vec![0; sent.len()];
        client_out.read_exact(&mut got).await.unwrap();
        assert!(got == sent, "the bytes came back changed");
        drop(writer.await.unwrap()); // EOF on the proxy's input
        timeout(Duration::from_secs(5), relay)
            .await
            .expect("proxy must return on input EOF")
            .unwrap()
            .unwrap();
        let mut rest = Vec::new();
        client_out.read_to_end(&mut rest).await.unwrap();
        assert!(rest.is_empty());
    }

    #[tokio::test]
    async fn proxy_delivers_the_answer_after_input_eof() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("femmed.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        tokio::spawn(async move {
            let (mut conn, _) = listener.accept().await.unwrap();
            let mut req = Vec::new();
            conn.read_to_end(&mut req).await.unwrap(); // our EOF reached the daemon
            assert_eq!(req, b"req");
            conn.write_all(b"answer").await.unwrap();
        });
        let (mut client_in, proxy_in) = duplex(1024);
        let (proxy_out, mut client_out) = duplex(1024);
        client_in.write_all(b"req").await.unwrap();
        drop(client_in); // `printf req | ssh host femmed proxy`
        timeout(Duration::from_secs(5), proxy(&sock, proxy_in, proxy_out))
            .await
            .expect("proxy must return when the daemon hangs up")
            .unwrap();
        let mut got = Vec::new();
        client_out.read_to_end(&mut got).await.unwrap();
        assert_eq!(got, b"answer");
    }

    #[tokio::test]
    async fn proxy_returns_when_the_daemon_hangs_up() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("femmed.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        tokio::spawn(async move {
            let (mut conn, _) = listener.accept().await.unwrap();
            conn.write_all(b"bye\xff").await.unwrap();
        }); // `conn` dropped: the daemon hangs up
        let (_client_in, proxy_in) = duplex(1024); // the client keeps its side open
        let (proxy_out, mut client_out) = duplex(1024);
        timeout(Duration::from_secs(5), proxy(&sock, proxy_in, proxy_out))
            .await
            .expect("proxy must return when the daemon hangs up")
            .unwrap();
        let mut got = Vec::new();
        client_out.read_to_end(&mut got).await.unwrap();
        assert_eq!(got, b"bye\xff");
    }

    #[tokio::test]
    async fn proxy_without_a_daemon_names_the_socket() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("femmed.sock");
        let err = proxy(&sock, tokio::io::empty(), tokio::io::sink())
            .await
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound, "{err}");
        assert!(
            err.to_string()
                .starts_with(&format!("cannot connect to {}: ", sock.display())),
            "{err}"
        );
        // A stale socket file (the daemon died without unlinking it).
        drop(std::os::unix::net::UnixListener::bind(&sock).unwrap());
        let err = proxy(&sock, tokio::io::empty(), tokio::io::sink())
            .await
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::ConnectionRefused, "{err}");
    }

    #[test]
    fn the_ancestors_start_here_and_climb_to_the_parent() {
        let a = ancestors();
        assert_eq!(a[0], std::process::id());
        assert_eq!(a[1], std::os::unix::process::parent_id());
    }

    #[test]
    fn the_conversation_is_the_nearest_claude_above() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".claude/sessions")).unwrap();
        assert_eq!(own_conversation(dir.path()), None);
        let me = std::process::id();
        let f = dir.path().join(format!(".claude/sessions/{me}.json"));
        std::fs::write(&f, r#"{"pid":1,"sessionId":"conv-1","kind":"interactive"}"#).unwrap();
        assert_eq!(own_conversation(dir.path()).as_deref(), Some("conv-1"));
    }
}
