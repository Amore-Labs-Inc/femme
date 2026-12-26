//! `femmed mcp`: a stdio MCP server for Claude Code, so a Claude anywhere (the laptop's, through
//! `ssh -T box femmed mcp`; see `plugin/claude`) can see and drive the box's chats: list them,
//! read one, start one, send one a message. It is a client of the daemon over its socket, like
//! `femmed open`.
//!
//! The same tools are commands for an agent of any harness, which all have a shell
//! (`femmed chats`, `read`, `send`, `stop`, `close`: `crate::spawn::chat`): how a chat talks to
//! another chat, whatever runs in either.
//!
//! The protocol is JSON-RPC 2.0, one message per line on stdin/stdout. Only what Claude Code needs
//! for tools is answered: `initialize`, `ping`, `tools/list`, `tools/call`; notifications get no
//! answer, any other request `-32601`.
//! ponytail: hand-rolled, four methods; take an MCP crate when resources or prompts are wanted.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use femme_client::{Client, Event};
use femme_proto::rpc::{PromptHow, Req, Resp, Scope};
use femme_proto::state::{Agent, ItemKind, Mode, Row, Session};
use femme_proto::Sid;
use femme_transport::DeviceIdentity;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Notify;
use ulid::Ulid;

use crate::config;

/// How long a tool waits for the daemon.
const WAIT: Duration = Duration::from_secs(20);
/// How long `ask` waits for the answer before it says to read it later.
const ASK_WAIT: Duration = Duration::from_secs(240);

const INSTRUCTIONS: &str = "FEMME runs Claude Code, Codex and Pi agents on the user's own server \
(the box), where they keep working after the laptop closes; the user follows them in the FEMME \
desktop and phone apps. Use these tools when the user asks about their agents or chats on the box, \
wants work started there, or wants to hand a running agent a message. Chats are named by id (or the \
short handle list_chats shows).";

const GUEST_INSTRUCTIONS: &str = "FEMME runs Claude Code agents on the team's server (the box). \
The user has a gateway chat there: an agent with the team's resources (the Exposure team board, \
the other agents and code on the box) that remembers the conversation. Use `ask` to put a question \
or a task to it and get its answer; the other tools list, read, start, message, stop or close the \
user's own chats on the box. Chats are named by id or the short handle list_chats shows.";

/// The daemon's sessions, kept current from the `Global` scope.
#[derive(Default)]
struct Chats {
    by_id: HashMap<Sid, Session>,
    /// The first rows came.
    loaded: bool,
}

/// A client of the daemon that follows its list of sessions: what the tools run on. `name` is
/// the device it says it is.
pub(crate) async fn connect(name: &str) -> anyhow::Result<Server> {
    let sock = config::sock_path();
    anyhow::ensure!(sock.exists(), "no FEMME daemon at {}", sock.display());
    let mut proxy = tokio::process::Command::new(std::env::current_exe()?);
    proxy.arg("proxy");
    let mut cfg = femme_client::Config::new(DeviceIdentity::generate(name), Ulid::generate());
    cfg.ssh_command = Some(proxy);
    let client = Client::start(cfg);

    let chats = Arc::new(Mutex::new(Chats::default()));
    let loaded = Arc::new(Notify::new());
    let mut events = client.events();
    {
        let (chats, loaded) = (chats.clone(), loaded.clone());
        tokio::spawn(async move {
            while let Some(ev) = events.recv().await {
                let mut c = chats.lock().unwrap_or_else(|e| e.into_inner());
                match ev {
                    Event::Reset {
                        scope: Scope::Global,
                    } => c.by_id.clear(),
                    Event::Changes {
                        scope: Scope::Global,
                        rows,
                        ..
                    } => {
                        for row in rows {
                            match row {
                                Row::Session(s) => {
                                    c.by_id.insert(s.id, s);
                                }
                                Row::Tombstone { id, .. } => {
                                    if let Ok(sid) = id.parse() {
                                        c.by_id.remove(&sid);
                                    }
                                }
                                _ => {}
                            }
                        }
                        c.loaded = true;
                        loaded.notify_waiters();
                    }
                    _ => {}
                }
            }
        });
    }
    client
        .subscribe(Scope::Global)
        .await
        .map_err(|e| anyhow::anyhow!("subscribe: {e}"))?;

    Ok(Server {
        client,
        chats,
        loaded,
        guest: None,
    })
}

/// Runs the server until stdin closes. `guest`: only that guest's own chats ([`crate::guest`]).
/// `femmed ask`: puts `text` to guest `name`'s gateway chat, the one their femme MCP `ask` uses,
/// and returns its answer (`docs/guests.md`). Exposure Instinct sends a teammate's WhatsApp
/// messages this way.
pub async fn ask_as(name: &str, text: String, via: &str, wait: Duration) -> anyhow::Result<String> {
    let mut srv = connect(&format!("femmed ask {name}")).await?;
    let name =
        crate::guest::name(name).ok_or_else(|| anyhow::anyhow!("not a guest name: {name:?}"))?;
    srv.guest = Some(crate::guest::dir(&config::Config::load().home, name));
    srv.ask(text, via, wait).await
}

pub async fn run(guest: Option<String>) -> anyhow::Result<()> {
    let mut srv = connect("femmed mcp").await?;
    if let Some(name) = guest {
        let name = crate::guest::name(&name)
            .ok_or_else(|| anyhow::anyhow!("not a guest name: {name:?}"))?;
        srv.guest = Some(crate::guest::dir(&config::Config::load().home, name));
    }
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    while let Some(line) = lines.next_line().await? {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = msg.get("id").cloned() else {
            continue; // a notification
        };
        let method = msg["method"].as_str().unwrap_or("");
        let reply = match srv.handle(method, &msg["params"]).await {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
            }
        };
        let mut text = reply.to_string();
        text.push('\n');
        out.write_all(text.as_bytes()).await?;
        out.flush().await?;
    }
    Ok(())
}

pub(crate) struct Server {
    pub(crate) client: Client,
    chats: Arc<Mutex<Chats>>,
    loaded: Arc<Notify>,
    /// A guest's folder: only the chats in it are seen, and new ones start there.
    guest: Option<std::path::PathBuf>,
}

impl Server {
    async fn handle(&self, method: &str, params: &Value) -> Result<Value, (i64, String)> {
        match method {
            "initialize" => Ok(json!({
                // the client's own version, which every one of these four methods fits
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "femme", "version": env!("CARGO_PKG_VERSION")},
                "instructions": if self.guest.is_some() { GUEST_INSTRUCTIONS } else { INSTRUCTIONS },
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": match self.guest {
                Some(_) => guest_tools(),
                None => {
                    // The user's own server also has the apps (never a guest's).
                    let mut all = tools();
                    if let Some(list) = all.as_array_mut() {
                        list.extend(crate::apps::mcp::tools());
                    }
                    all
                }
            }})),
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or("");
                let args = &params["arguments"];
                Ok(match self.call(name, args).await {
                    Ok(text) => json!({"content": [{"type": "text", "text": text}]}),
                    Err(e) => {
                        json!({"content": [{"type": "text", "text": e.to_string()}], "isError": true})
                    }
                })
            }
            _ => Err((-32601, format!("method not found: {method}"))),
        }
    }

    /// Whether the chat in `cwd` is one this server may see: all of them, or a guest's own.
    fn mine(&self, cwd: &str) -> bool {
        self.guest
            .as_deref()
            .is_none_or(|dir| crate::guest::owns(dir, cwd))
    }

    /// The open sessions this server may see.
    pub(crate) async fn open(&self) -> Vec<Session> {
        self.ready().await;
        let c = self.chats.lock().unwrap_or_else(|e| e.into_inner());
        c.by_id
            .values()
            .filter(|s| s.closed.is_none() && self.mine(&s.cwd))
            .cloned()
            .collect()
    }

    /// The open session `sid`, as the list has it.
    pub(crate) async fn session(&self, sid: Sid) -> Option<Session> {
        self.ready().await;
        let c = self.chats.lock().unwrap_or_else(|e| e.into_inner());
        c.by_id.get(&sid).cloned()
    }

    /// Runs tool `name` with arguments `a`; the answer is what the agent reads.
    pub(crate) async fn call(&self, name: &str, a: &Value) -> anyhow::Result<String> {
        let s = |k: &str| a[k].as_str().filter(|v| !v.is_empty()).map(str::to_owned);
        if self.guest.is_none() {
            let cfg = config::Config::load();
            if let Some(got) = crate::apps::mcp::call(&cfg.home, &cfg.state_dir, name, a).await {
                return got.map_err(|why| anyhow::anyhow!(why));
            }
        }
        match name {
            "ask" if self.guest.is_some() => {
                let text = s("text").ok_or_else(|| anyhow::anyhow!("text is required"))?;
                self.ask(text, "through the femme MCP", ASK_WAIT).await
            }
            "list_chats" => self.list().await,
            "read_chat" => {
                let sid = self.sid(&s("chat").unwrap_or_default()).await?;
                let limit = a["limit"].as_u64().unwrap_or(20).clamp(1, 200) as u16;
                self.read(sid, limit).await
            }
            "start_chat" => {
                let cwd = match &self.guest {
                    Some(dir) => {
                        anyhow::ensure!(
                            s("resume").is_none(),
                            "a guest starts new chats only, not resumed ones"
                        );
                        crate::guest::folder(dir, s("cwd").as_deref())?
                            .to_string_lossy()
                            .into_owned()
                    }
                    None => s("cwd").ok_or_else(|| anyhow::anyhow!("cwd is required"))?,
                };
                let req = Req::SessionCreate {
                    cwd,
                    agent: Agent::Claude,
                    mode: Mode::Headless,
                    label: s("label"),
                    name: None,
                    prompt: s("prompt"),
                    model: s("model"),
                    resume: s("resume"),
                    fork: a["fork"].as_bool().unwrap_or(false),
                    effort: None,
                    parent: None,
                };
                match self.client.request_timeout(req, WAIT).await? {
                    Resp::Session(sid) => Ok(format!("started chat {sid}")),
                    other => anyhow::bail!("unexpected answer {other:?}"),
                }
            }
            "send_message" => {
                let sid = self.sid(&s("chat").unwrap_or_default()).await?;
                let text = s("text").ok_or_else(|| anyhow::anyhow!("text is required"))?;
                let now = a["now"].as_bool().unwrap_or(false);
                let req = Req::Prompt {
                    sid,
                    text,
                    attachments: Vec::new(),
                    how: if now {
                        PromptHow::InterruptThenSend
                    } else {
                        PromptHow::Queue
                    },
                };
                self.client.request_timeout(req, WAIT).await?;
                Ok(if now {
                    format!("sent to {sid}; its current turn was stopped for it")
                } else {
                    format!("sent to {sid}; it runs after the chat's current turn")
                })
            }
            "stop_chat" => {
                let sid = self.sid(&s("chat").unwrap_or_default()).await?;
                // counted before the stop: an agent that ends by itself right after is one less
                let agents = {
                    let c = self.chats.lock().unwrap_or_else(|e| e.into_inner());
                    let tasks = c.by_id.get(&sid).map(|s| &s.bg_tasks[..]);
                    tasks
                        .unwrap_or_default()
                        .iter()
                        .filter(|t| t.task_type == "local_agent")
                        .count()
                };
                self.client
                    .request_timeout(Req::Interrupt { sid }, WAIT)
                    .await?;
                Ok(stopped_line(sid, agents))
            }
            "close_chat" => {
                let sid = self.sid(&s("chat").unwrap_or_default()).await?;
                self.client
                    .request_timeout(Req::SessionClose { sid }, WAIT)
                    .await?;
                Ok(format!(
                    "closed {sid}: its agent is ended and will not restart"
                ))
            }
            _ => anyhow::bail!("no tool {name}"),
        }
    }

    /// A guest's question to their own gateway chat (the open chat in their folder labelled with
    /// their name; started when there is none), and its answer once its turn ends, up to `wait`.
    /// `via` says where it came from (the MCP, WhatsApp): the same chat answers both.
    async fn ask(&self, text: String, via: &str, wait: Duration) -> anyhow::Result<String> {
        let dir = self.guest.clone().unwrap_or_default();
        let who = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let gateway = self
            .open()
            .await
            .into_iter()
            .filter(|s| s.label.as_deref() == Some(who.as_str()))
            .max_by_key(|s| s.created);
        let sid = match gateway {
            Some(s) => s.id,
            None => {
                let cwd = crate::guest::folder(&dir, None)?;
                let req = Req::SessionCreate {
                    cwd: cwd.to_string_lossy().into_owned(),
                    agent: Agent::Claude,
                    mode: Mode::Headless,
                    label: Some(who.clone()),
                    name: None,
                    prompt: None,
                    model: None,
                    resume: None,
                    fork: false,
                    effort: None,
                    parent: None,
                };
                match self.client.request_timeout(req, WAIT).await? {
                    Resp::Session(sid) => sid,
                    other => anyhow::bail!("unexpected answer {other:?}"),
                }
            }
        };
        let before = crate::spawn::last_said(&self.client, sid)
            .await
            .map_or(0, |i| i.seq);
        let req = Req::Prompt {
            sid,
            text: format!("[{who}, a teammate, {via}]\n{text}"),
            attachments: Vec::new(),
            how: PromptHow::Queue,
        };
        self.client.request_timeout(req, WAIT).await?;
        let started = std::time::Instant::now();
        while started.elapsed() < wait {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let Some(s) = self.session(sid).await else {
                anyhow::bail!("the chat {sid} closed");
            };
            let last = crate::spawn::last_said(&self.client, sid).await;
            let fresh = last.as_ref().filter(|i| i.seq > before);
            let Some(what) = crate::spawn::verdict(s.status, fresh.map(|i| (i.kind, i.status)))
            else {
                continue;
            };
            let said = match fresh {
                Some(i) if i.kind != ItemKind::UserMessage => {
                    crate::spawn::text(&self.client, i).await
                }
                _ => String::new(),
            };
            return Ok(match what {
                "done" => said.trim().to_owned(),
                other => format!("the chat is {other}: {}", said.trim()),
            });
        }
        Ok(format!(
            "still working on it (chat {sid}); call read_chat on it in a while for the answer"
        ))
    }

    /// Waits for the first rows of the session list (a fresh connection), up to [`WAIT`].
    async fn ready(&self) {
        let notified = self.loaded.notified();
        if self.chats.lock().unwrap_or_else(|e| e.into_inner()).loaded {
            return;
        }
        let _ = tokio::time::timeout(WAIT, notified).await;
    }

    /// A chat by its id, its handle, or its label when one open chat only has it.
    async fn sid(&self, chat: &str) -> anyhow::Result<Sid> {
        self.ready().await;
        let c = self.chats.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(sid) = chat.parse::<Sid>() {
            // a guest's id of a chat that is not theirs reads as no chat at all
            let theirs = c.by_id.get(&sid).is_some_and(|s| self.mine(&s.cwd));
            anyhow::ensure!(self.guest.is_none() || theirs, "no chat {chat:?}");
            return Ok(sid);
        }
        let open = || {
            c.by_id
                .values()
                .filter(|s| s.closed.is_none() && self.mine(&s.cwd))
        };
        if let Some(s) = open().find(|s| s.handle == chat) {
            return Ok(s.id);
        }
        let named: Vec<Sid> = open()
            .filter(|s| {
                s.label
                    .as_deref()
                    .is_some_and(|l| l.eq_ignore_ascii_case(chat))
            })
            .map(|s| s.id)
            .collect();
        match named[..] {
            [sid] => Ok(sid),
            [] => anyhow::bail!("no chat {chat:?}: use an id or handle from list_chats"),
            _ => anyhow::bail!(
                "{} chats are called {chat:?}: use an id or handle",
                named.len()
            ),
        }
    }

    async fn list(&self) -> anyhow::Result<String> {
        self.ready().await;
        let c = self.chats.lock().unwrap_or_else(|e| e.into_inner());
        let mut open: Vec<&Session> = c
            .by_id
            .values()
            .filter(|s| s.closed.is_none() && self.mine(&s.cwd))
            .collect();
        open.sort_by_key(|s| std::cmp::Reverse(s.created));
        if open.is_empty() {
            return Ok("no open chats".into());
        }
        Ok(open
            .iter()
            .map(|s| {
                format!(
                    "{} ({}) {:?} {:?}/{:?} {}{}{}{}",
                    s.id,
                    s.handle,
                    s.agent,
                    s.status,
                    s.attention,
                    s.cwd,
                    s.label
                        .as_deref()
                        .map(|l| format!(" \"{l}\""))
                        .unwrap_or_default(),
                    s.model
                        .as_deref()
                        .map(|m| format!(" [{m}]"))
                        .unwrap_or_default(),
                    s.parent
                        .and_then(|p| c.by_id.get(&p))
                        .map(|p| format!(" spawned by {}", p.handle))
                        .unwrap_or_default(),
                )
            })
            .collect::<Vec<_>>()
            .join("\n"))
    }

    async fn read(&self, sid: Sid, limit: u16) -> anyhow::Result<String> {
        let req = Req::TranscriptPage {
            sid,
            before_seq: u64::MAX,
            limit,
        };
        let Resp::Page { mut items, .. } = self.client.request_timeout(req, WAIT).await? else {
            anyhow::bail!("unexpected answer");
        };
        items.sort_by_key(|i| i.seq);
        let lines: Vec<String> = items
            .iter()
            .filter(|i| i.parent.is_none())
            .filter_map(|i| {
                let who = match i.kind {
                    ItemKind::UserMessage => "user",
                    ItemKind::PeerMessage => "peer",
                    ItemKind::AssistantMessage => "assistant",
                    ItemKind::ToolCall => "tool",
                    ItemKind::Question => "question",
                    ItemKind::Plan => "plan",
                    ItemKind::Event => "event",
                    _ => return None,
                };
                Some(format!("[{who}] {}", i.preview.trim()))
            })
            .collect();
        Ok(if lines.is_empty() {
            "nothing yet".into()
        } else {
            lines.join("\n\n")
        })
    }
}

/// What `stop_chat` (and `femmed stop`) answers: a stop ends the turn only, so the chat's
/// `agents` background agents are still at work.
fn stopped_line(sid: Sid, agents: usize) -> String {
    match agents {
        0 => format!("stopped the turn of {sid}; the chat stays open"),
        1 => format!("stopped the turn of {sid}; 1 background agent keeps running"),
        n => format!("stopped the turn of {sid}; {n} background agents keep running"),
    }
}

/// The tools' definitions.
fn tools() -> Value {
    let chat =
        json!({"type": "string", "description": "The chat's id or handle (from list_chats)"});
    json!([
        {
            "name": "list_chats",
            "description": "The open agent chats on the user's FEMME box: id, handle, agent, status/attention, folder, label, model.",
            "inputSchema": {"type": "object", "properties": {}},
            "annotations": {"readOnlyHint": true},
        },
        {
            "name": "read_chat",
            "description": "The latest messages of one chat on the box (user, assistant, tool calls, questions), oldest first.",
            "inputSchema": {"type": "object", "properties": {
                "chat": chat,
                "limit": {"type": "integer", "description": "How many recent items (default 20, at most 200)"},
            }, "required": ["chat"]},
            "annotations": {"readOnlyHint": true},
        },
        {
            "name": "start_chat",
            "description": "Start a Claude Code chat on the box in a folder there, optionally with a first message. It keeps running after this session ends. Returns its id.",
            "inputSchema": {"type": "object", "properties": {
                "cwd": {"type": "string", "description": "Absolute folder on the box"},
                "prompt": {"type": "string", "description": "The first message"},
                "label": {"type": "string", "description": "A name for the chat in the apps"},
                "model": {"type": "string", "description": "Model (default: Claude's own)"},
                "resume": {"type": "string", "description": "A Claude conversation uuid on the box to go on with"},
                "fork": {"type": "boolean", "description": "With resume: start as a copy, leaving the original untouched"},
            }, "required": ["cwd"]},
        },
        {
            "name": "send_message",
            "description": "Send a chat on the box a message, as the user would. It runs after the chat's current turn.",
            "inputSchema": {"type": "object", "properties": {
                "chat": chat,
                "text": {"type": "string", "description": "The message"},
                "now": {"type": "boolean", "description": "Stop the chat's current turn and deliver it at once"},
            }, "required": ["chat", "text"]},
        },
        {
            "name": "stop_chat",
            "description": "Stop what a chat on the box is doing now (its current turn), as Esc does. The chat stays open and can be messaged; its background agents keep running.",
            "inputSchema": {"type": "object", "properties": {"chat": chat}, "required": ["chat"]},
        },
        {
            "name": "close_chat",
            "description": "Close a chat on the box: its agent process is ended and is not restarted. Use it to end a chat for good; killing its process does not, FEMME starts it again.",
            "inputSchema": {"type": "object", "properties": {"chat": chat}, "required": ["chat"]},
        },
    ])
}

/// A guest's tools: `ask` their gateway chat first, the rest to manage their own chats.
fn guest_tools() -> Value {
    let mut all = tools();
    let list = all.as_array_mut().expect("a list");
    list.insert(
        0,
        json!({
            "name": "ask",
            "description": "Ask your FEMME chat on the box something, or give it work, and get its answer. It is an agent on the team's server with the team's tools (the Exposure team board, the other agents, the code there); it remembers the conversation. Waits up to 4 minutes for the answer.",
            "inputSchema": {"type": "object", "properties": {
                "text": {"type": "string", "description": "What to ask or ask for"},
            }, "required": ["text"]},
        }),
    );
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_says_which_background_agents_keep_running() {
        let sid = femme_proto::Id(7);
        assert_eq!(
            stopped_line(sid, 0),
            format!("stopped the turn of {sid}; the chat stays open")
        );
        assert_eq!(
            stopped_line(sid, 1),
            format!("stopped the turn of {sid}; 1 background agent keeps running")
        );
        assert_eq!(
            stopped_line(sid, 2),
            format!("stopped the turn of {sid}; 2 background agents keep running")
        );
    }

    #[test]
    fn every_tool_has_a_name_schema_and_description() {
        let t = tools();
        let names: Vec<&str> = t
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "list_chats",
                "read_chat",
                "start_chat",
                "send_message",
                "stop_chat",
                "close_chat"
            ]
        );
        for x in t.as_array().unwrap() {
            assert_eq!(x["inputSchema"]["type"], "object");
            assert!(!x["description"].as_str().unwrap().is_empty());
        }
    }
}
