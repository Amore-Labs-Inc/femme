//! `femmed spawn` and `femmed wait`: a chat's agent starts other chats on models the user named,
//! and reads their answers when they are done. Unlike a subagent, a spawned chat is a session like
//! any other: it is listed in the sidebar (under the chat that spawned it) and stays when its turn
//! ends, so the user can read it and go on with it.

use std::collections::HashMap;
use std::io::Write as _;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use femme_client::{Client, Event};
use femme_proto::rpc::{Req, Resp, Scope};
use femme_proto::state::{Item, ItemKind, ItemStatus, Mode, Row, Session, SessionStatus};
use femme_proto::Sid;
use femme_transport::DeviceIdentity;
use serde_json::Value;
use ulid::Ulid;

use crate::{cli, config, models};

const ANSWER_WAIT: Duration = Duration::from_secs(20);
/// How often `wait` looks at a chat that is not working.
const POLL: Duration = Duration::from_secs(2);

fn connect(name: &str) -> anyhow::Result<Client> {
    let sock = config::sock_path();
    anyhow::ensure!(sock.exists(), "no daemon at {}", sock.display());
    let mut proxy = tokio::process::Command::new(std::env::current_exe()?);
    proxy.arg("proxy");
    let mut cfg = femme_client::Config::new(DeviceIdentity::generate(name), Ulid::generate());
    cfg.ssh_command = Some(proxy);
    Ok(Client::start(cfg))
}

/// The chat this process runs in: the one of the Claude above it, else `FEMME_SID`.
async fn own_sid(client: &Client) -> Option<Sid> {
    if let Some(agent_sid) = cli::home_dir().ok().and_then(|h| cli::own_conversation(&h)) {
        let req = Req::SessionOf { agent_sid };
        if let Ok(Resp::Session(sid)) = client.request_timeout(req, ANSWER_WAIT).await {
            return Some(sid);
        }
    }
    std::env::var("FEMME_SID").ok()?.parse().ok()
}

/// The row of the chat this process runs in, when it runs in one.
pub(crate) async fn own_chat() -> Option<Session> {
    let srv = crate::mcp::connect("femmed open").await.ok()?;
    let sid = own_sid(&srv.client).await?;
    srv.session(sid).await
}

/// The longest name [`rename`] gives, in characters.
const NAME_MAX: usize = 80;

/// Names the chat this process runs in (`femmed rename`).
pub async fn rename(name: &str) -> anyhow::Result<String> {
    let words: Vec<&str> = name.split_whitespace().collect();
    let name: String = words.join(" ").chars().take(NAME_MAX).collect();
    anyhow::ensure!(!name.is_empty(), "a name, please");
    let srv = crate::mcp::connect("femmed rename").await?;
    let sid = own_sid(&srv.client)
        .await
        .ok_or_else(|| anyhow::anyhow!("not inside a FEMME chat"))?;
    let req = Req::SessionLabel {
        sid,
        label: Some(name.clone()),
    };
    match srv.client.request_timeout(req, ANSWER_WAIT).await? {
        Resp::Ok => Ok(format!("renamed to {name}")),
        other => anyhow::bail!("unexpected answer {other:?}"),
    }
}

/// Starts one chat per name in `names` on `task`, and prints `<id> <name>` for each. Every name
/// is resolved before any chat starts, so a misspelt one starts nothing.
pub async fn spawn(
    names: Vec<String>,
    effort: Option<String>,
    cwd: Option<String>,
    task: String,
) -> anyhow::Result<String> {
    let specs = names
        .iter()
        .map(|n| models::resolve(n, effort.as_deref()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| anyhow::anyhow!(e))?;
    let cwd = match cwd {
        Some(c) => c,
        None => here(std::env::current_dir()?, crate::org::is_a_seat)?,
    };
    let srv = crate::mcp::connect("femmed spawn").await?;
    let client = &srv.client;
    let parent = own_sid(client).await;
    // A spawned chat is told who started it and how to answer: it may run on any harness, and
    // none of them knows FEMME's commands by itself.
    let task = match parent {
        Some(p) => match srv.session(p).await {
            Some(by) => format!("{task}\n\n{}", spawned_note(&by.handle)),
            None => task,
        },
        None => task,
    };
    let mut out = Vec::new();
    for spec in specs {
        let req = Req::SessionCreate {
            cwd: cwd.clone(),
            agent: spec.agent,
            mode: Mode::Headless,
            label: Some(spec.label.clone()),
            name: None,
            prompt: Some(task.clone()),
            model: spec.model,
            resume: None,
            fork: false,
            effort: spec.effort,
            parent,
        };
        // one that does not start is said, and the others still start
        out.push(match client.request_timeout(req, ANSWER_WAIT).await {
            Ok(Resp::Session(sid)) => format!("{sid} {}", spec.label),
            Ok(other) => format!("failed {}: unexpected answer {other:?}", spec.label),
            Err(e) => format!("failed {}: {e}", spec.label),
        });
    }
    Ok(out.join("\n"))
}

/// The folder a chat starts in when none is named: this one, unless it is a manager's own, where the
/// worker would read that it is a manager and may not edit.
fn here(
    cwd: std::path::PathBuf,
    is_a_seat: fn(&std::path::Path) -> bool,
) -> anyhow::Result<String> {
    anyhow::ensure!(
        !is_a_seat(&cwd),
        "this is a manager's own folder: say where the worker works with --cwd <folder>"
    );
    Ok(cwd.to_string_lossy().into_owned())
}

/// What a spawned chat is told under its task: the chat that started it, and the commands that
/// reach it.
fn spawned_note(parent: &str) -> String {
    format!(
        "(FEMME: you were started by chat {parent}. To tell it something or ask it, run \
         `femmed send {parent} \"<text>\"`; it can message you, stop you or close you. \
         `femmed chats` lists the open chats.)"
    )
}

/// `femmed chats | read | send | stop | close`: one of the chat tools (`crate::mcp`), as a
/// command for an agent of any harness. A message says which chat sent it, so the other one can
/// answer the same way.
pub async fn chat(tool: &str, mut args: Value) -> anyhow::Result<String> {
    let srv = crate::mcp::connect("femmed chat").await?;
    if tool == "send_message" {
        let from = match own_sid(&srv.client).await {
            Some(sid) => srv.session(sid).await,
            None => None,
        };
        if let (Some(by), Some(text)) = (from, args["text"].as_str()) {
            args["text"] = Value::String(signed(&by.handle, by.label.as_deref(), text));
        }
    }
    srv.call(tool, &args).await
}

/// `text` as chat `handle` (called `label`) sends it to another chat.
fn signed(handle: &str, label: Option<&str>, text: &str) -> String {
    let name = label.map(|l| format!(" \"{l}\"")).unwrap_or_default();
    format!(
        "[from FEMME chat {handle}{name}; answer with: femmed send {handle} \"<text>\"]\n{text}"
    )
}

/// What `wait` says of a chat that needs no more waiting, `None` while it works.
pub(crate) fn verdict(
    status: SessionStatus,
    last: Option<(ItemKind, ItemStatus)>,
) -> Option<&'static str> {
    match status {
        SessionStatus::Blocked => Some("waiting on a question for the user"),
        SessionStatus::Paused => Some("paused"),
        SessionStatus::Interrupted => Some("interrupted"),
        SessionStatus::Crashed => Some("crashed"),
        SessionStatus::Failed => Some("failed"),
        SessionStatus::Closed => Some("closed"),
        // idle before its first turn (the prompt is on its way) is not done: its turn is over
        // when the last thing said is the agent's, and finished
        SessionStatus::Idle => last
            .filter(|(k, s)| *k == ItemKind::AssistantMessage && *s != ItemStatus::InProgress)
            .map(|_| "done"),
        SessionStatus::Starting | SessionStatus::Working => None,
    }
}

/// An item's whole text: its body (inline, or the blob a long one went to), else its preview.
pub(crate) async fn text(client: &Client, item: &Item) -> String {
    let body = match (&item.body, item.blob_hash) {
        (Some(b), _) => Some(b.clone()),
        (None, Some(hash)) => match client
            .request_timeout(Req::BlobGet { hash }, ANSWER_WAIT)
            .await
        {
            Ok(Resp::Blob(bytes)) => String::from_utf8(bytes).ok(),
            _ => None,
        },
        (None, None) => None,
    };
    body.and_then(|b| serde_json::from_str::<Value>(&b).ok())
        .and_then(|v| v["text"].as_str().map(str::to_owned))
        .unwrap_or_else(|| item.preview.clone())
}

/// The last thing said in the chat's own transcript (the user's or the agent's), and the question
/// it waits on when there is one.
pub(crate) async fn last_said(client: &Client, sid: Sid) -> Option<Item> {
    let req = Req::TranscriptPage {
        sid,
        before_seq: u64::MAX,
        limit: 40,
    };
    let Ok(Resp::Page { items, .. }) = client.request_timeout(req, ANSWER_WAIT).await else {
        return None;
    };
    items
        .into_iter()
        .filter(|i| i.parent.is_none())
        .filter(|i| {
            matches!(
                i.kind,
                ItemKind::UserMessage | ItemKind::AssistantMessage | ItemKind::Question
            )
        })
        .max_by_key(|i| i.seq)
}

/// Prints each chat's answer as its turn ends, for up to `limit`; chats still working then are
/// named, and `wait` can be run again on them.
pub async fn wait(ids: Vec<String>, limit: Duration) -> anyhow::Result<String> {
    let mut pending = ids
        .iter()
        .map(|i| {
            i.parse::<Sid>()
                .map_err(|_| anyhow::anyhow!("{i}: not a chat id"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let client = connect("femmed wait")?;
    let chats: Arc<Mutex<HashMap<Sid, Session>>> = Arc::default();
    let mut events = client.events();
    {
        let chats = chats.clone();
        tokio::spawn(async move {
            while let Some(ev) = events.recv().await {
                if let Event::Changes {
                    scope: Scope::Global,
                    rows,
                    ..
                } = ev
                {
                    let mut c = chats.lock().unwrap_or_else(|e| e.into_inner());
                    for row in rows {
                        if let Row::Session(s) = row {
                            c.insert(s.id, s);
                        }
                    }
                }
            }
        });
    }
    client
        .subscribe(Scope::Global)
        .await
        .map_err(|e| anyhow::anyhow!("subscribe: {e}"))?;
    let started = Instant::now();
    let mut stdout = std::io::stdout();
    while !pending.is_empty() && started.elapsed() < limit {
        tokio::time::sleep(POLL).await;
        let rows: Vec<Session> = {
            let c = chats.lock().unwrap_or_else(|e| e.into_inner());
            pending
                .iter()
                .filter_map(|sid| c.get(sid).cloned())
                .collect()
        };
        for s in rows {
            if matches!(s.status, SessionStatus::Starting | SessionStatus::Working) {
                continue;
            }
            let last = last_said(&client, s.id).await;
            let Some(what) = verdict(s.status, last.as_ref().map(|i| (i.kind, i.status))) else {
                continue;
            };
            let said = match &last {
                Some(i) if i.kind != ItemKind::UserMessage => text(&client, i).await,
                _ => String::new(),
            };
            let label = s.label.as_deref().unwrap_or("");
            writeln!(stdout, "== {} {label}: {what}\n{}\n", s.id, said.trim())?;
            stdout.flush()?;
            pending.retain(|p| *p != s.id);
        }
    }
    Ok(match pending.len() {
        0 => "all answered".to_owned(),
        _ => {
            let ids: Vec<String> = pending.iter().map(Sid::to_string).collect();
            format!(
                "still working (run `femmed wait` on them again): {}",
                ids.join(" ")
            )
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_between_chats_says_who_sent_it_and_how_to_answer() {
        assert_eq!(
            signed("cnjnwr", Some("trgpt2"), "stop: you are over the cap"),
            "[from FEMME chat cnjnwr \"trgpt2\"; answer with: femmed send cnjnwr \"<text>\"]\n\
             stop: you are over the cap"
        );
        assert!(signed("ab12cd", None, "hi").starts_with("[from FEMME chat ab12cd; answer"));
        assert!(spawned_note("cnjnwr").contains("femmed send cnjnwr"));
    }

    #[test]
    fn a_worker_does_not_start_in_a_managers_folder_unasked() {
        assert_eq!(here("/repo".into(), |_| false).unwrap(), "/repo");
        let no = here("/org/desk/opus".into(), |_| true)
            .unwrap_err()
            .to_string();
        assert!(no.contains("--cwd") && !no.contains('\n'), "{no}");
    }

    #[test]
    fn a_chat_is_done_when_its_agent_spoke_last() {
        use SessionStatus::{Blocked, Idle, Working};
        // the prompt is delivered but the turn has not begun
        let user = Some((ItemKind::UserMessage, ItemStatus::Completed));
        assert_eq!(verdict(Idle, user), None);
        assert_eq!(verdict(Idle, None), None);
        let answer = Some((ItemKind::AssistantMessage, ItemStatus::Completed));
        assert_eq!(verdict(Idle, answer), Some("done"));
        let typing = Some((ItemKind::AssistantMessage, ItemStatus::InProgress));
        assert_eq!(verdict(Idle, typing), None);
        assert_eq!(verdict(Working, answer), None);
        assert!(verdict(Blocked, answer).is_some_and(|v| v.contains("question")));
    }
}
