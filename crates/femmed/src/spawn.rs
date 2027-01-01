//! `femmed spawn` and `femmed wait`: a chat's agent starts other chats on models the user named,
//! and reads their answers when they are done. Unlike a subagent, a spawned chat is a session like
//! any other: it is listed in the sidebar (under the chat that spawned it) and stays when its turn
//! ends, so the user can read it and go on with it.

//!
//! With `--local` the chats start on the user's laptop ([`crate::laptop`]), and the commands here
//! reach those by their id like any other.

use std::io::Write as _;
use std::time::{Duration, Instant};

use femme_client::Client;
use femme_proto::rpc::{Req, Resp};
use femme_proto::state::{Item, ItemKind, ItemStatus, Mode, Session, SessionStatus};
use femme_proto::Sid;
use serde_json::Value;

use crate::mcp::Server;
use crate::org::watch::{self, cli::Shown};
use crate::{cli, laptop, models};

const ANSWER_WAIT: Duration = Duration::from_secs(20);
/// How often `wait` looks at a chat that is not working.
const POLL: Duration = Duration::from_secs(2);
/// How long the app on the laptop may be closed before `wait` says so: it restarts for an update.
const RESTART: Duration = Duration::from_secs(15);

/// The chat this process runs in: the one of the Claude above it, else `FEMME_SID`.
pub(crate) async fn own_sid(client: &Client) -> Option<Sid> {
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
/// is resolved before any chat starts, so a misspelt one starts nothing. `local`: on the laptop,
/// or nowhere.
pub async fn spawn(
    names: Vec<String>,
    effort: Option<String>,
    cwd: Option<String>,
    local: bool,
    task: String,
) -> anyhow::Result<String> {
    // on the laptop itself, here is there
    let local = local && !laptop::is_here().await;
    let specs = names
        .iter()
        .map(|n| models::resolve(n, effort.as_deref()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| anyhow::anyhow!(e))?;
    let cwd = match cwd {
        Some(c) => c,
        None => here(std::env::current_dir()?, crate::org::is_a_seat)?,
    };
    let mut srv = crate::mcp::connect("femmed spawn").await?;
    let parent = own_sid(&srv.client).await;
    // A spawned chat is told who started it and how to answer: it may run on any harness, and
    // none of them knows FEMME's commands by itself.
    let task = match parent {
        Some(p) => match srv.session(p).await {
            Some(by) if local => format!("{task}\n\n{}", local_note(&by.handle)),
            Some(by) => format!("{task}\n\n{}", spawned_note(&by.handle)),
            None => task,
        },
        // its chats are found again by the chat that started them
        None if local => anyhow::bail!("--local starts chats from inside a FEMME chat only"),
        None => task,
    };
    let mut cwd = cwd;
    if local {
        cwd = laptop::ready(&cwd).await?;
        srv = laptop::connect("femmed spawn", srv.all().await).await?;
        laptop::mark::started()?;
    }
    let (mut out, mut failed) = (Vec::new(), false);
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
        let why = match srv.client.request_timeout(req, ANSWER_WAIT).await {
            Ok(Resp::Session(sid)) => {
                out.push(format!("{sid} {}", spec.label));
                continue;
            }
            Ok(other) => format!("unexpected answer {other:?}"),
            Err(e) if local => laptop::unknown(e.into()).to_string(),
            Err(e) => e.to_string(),
        };
        failed = true;
        out.push(format!("failed {}: {why}", spec.label));
    }
    let out = out.join("\n");
    if local && failed {
        println!("{out}");
        anyhow::bail!("not every chat started on the laptop");
    }
    Ok(out)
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

const NOTE: &str = "(FEMME: you were started by chat ";
const LOCAL_NOTE: &str =
    "(FEMME: you run on the user's laptop and were started from their server by chat ";

/// Whether `text` is the task of a spawned chat, by the note under it. The laptop's daemon does not
/// know the chat that started one there, and has nothing else to tell it by.
pub(crate) fn is_task(text: &str) -> bool {
    let last = text.rsplit("\n\n").next().unwrap_or_default();
    last.starts_with(NOTE) || last.starts_with(LOCAL_NOTE)
}

/// What a spawned chat is told under its task: the chat that started it, and the commands that
/// reach it.
fn spawned_note(parent: &str) -> String {
    format!(
        "{NOTE}{parent}. To tell it something or ask it, run \
         `femmed send {parent} \"<text>\"`; it can message you, stop you or close you. \
         `femmed chats` lists the open chats.)"
    )
}

/// [`spawned_note`] for a chat on the laptop.
fn local_note(parent: &str) -> String {
    format!(
        "{LOCAL_NOTE}{parent}. \
         To tell it something or ask it, run `femmed send {parent} \"<text>\"`; it is the only chat of \
         the server you can write to, and it can message you, stop you or close you. End your turn \
         with your whole report too: that is what it reads when a message does not get through.)"
    )
}

/// `femmed chats | read | send | stop | close`: one of the chat tools (`crate::mcp`), as a
/// command for an agent of any harness. A message says which chat sent it, so the other one can
/// answer the same way. A chat this machine does not have is looked for on the laptop.
pub async fn chat(tool: &str, mut args: Value) -> anyhow::Result<String> {
    let srv = crate::mcp::connect("femmed chat").await;
    // an agent on the laptop works on while the app, and its daemon with it, is closed
    let on_laptop = tool == "send_message" && laptop::is_here().await;
    let srv = srv.map_err(|e| if on_laptop { laptop::back::closed() } else { e })?;
    let mut parent = None;
    if tool == "list_chats" {
        let here = srv.call(tool, &args).await?;
        let Some(note) = laptop::mark::open() else {
            return Ok(here);
        };
        // its own are there at once, however long the laptop takes
        println!("{here}");
        return Ok(on_the_laptop(&srv, &note).await);
    }
    if tool == "send_message" {
        let from = match own_sid(&srv.client).await {
            Some(sid) => srv.session(sid).await,
            None => None,
        };
        parent = from.as_ref().and_then(|s| s.parent);
        if let (Some(by), Some(text)) = (from, args["text"].as_str()) {
            args["text"] = Value::String(signed(&by.handle, by.label.as_deref(), text));
        }
    }
    let chat = args["chat"].as_str().unwrap_or_default();
    let here = srv.has(chat).await;
    if let Some(parent) = parent.filter(|_| !here && on_laptop) {
        // one that a chat here started has its parent here
        if srv.session(parent).await.is_none() {
            return laptop::back::send(parent, chat, &args).await;
        }
    }
    if here || !laptop::mark::any() {
        return srv.call(tool, &args).await;
    }
    let there = laptop::reach("femmed chat", srv.all().await)
        .await
        .map_err(|e| anyhow::anyhow!("no chat {chat:?} on this machine, and {e}"))?;
    let said = there.call(tool, &args).await.map_err(laptop::unknown)?;
    if tool == "send_message" && laptop::mark::open().is_none() {
        // the user opened it again; it is sent, whatever comes of the note
        let _ = laptop::mark::started();
    }
    Ok(said)
}

/// The open chats this machine started on the laptop, a line each, or one line that says why they are
/// not shown. `note`: what [`laptop::mark`] says of them.
async fn on_the_laptop(srv: &Server, note: &str) -> String {
    let list = async {
        let there = laptop::reach("femmed chats", srv.all().await).await?;
        if there.open().await.is_empty() {
            laptop::mark::none_open(note);
            return Ok("(no chat started from here is open on the laptop)".to_owned());
        }
        let chats = there.call("list_chats", &Value::Null).await?;
        let lines = chats.lines().map(|l| format!("{l} (local: on the laptop)"));
        anyhow::Ok(lines.collect::<Vec<_>>().join("\n"))
    };
    let list = tokio::time::timeout(laptop::SHORT, list).await;
    let list = list.unwrap_or_else(|_| Err(anyhow::anyhow!("the laptop does not answer")));
    list.unwrap_or_else(|e| format!("(chats on the laptop are not shown: {e})"))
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

/// An item's body: inline, or the blob a long one went to.
async fn body(client: &Client, item: &Item) -> Option<Value> {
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
    serde_json::from_str(&body?).ok()
}

/// An item's whole text: its body, else its preview.
pub(crate) async fn text(client: &Client, item: &Item) -> String {
    (body(client, item).await)
        .and_then(|v| v["text"].as_str().map(str::to_owned))
        .unwrap_or_else(|| item.preview.clone())
}

/// A question as the one who reads it from another chat needs it: its choices, and that it waits.
pub(crate) async fn asked(client: &Client, item: &Item) -> String {
    let body = body(client, item).await;
    let q = crate::headless::question_lines(item, &body.unwrap_or(Value::Null));
    match item.status {
        ItemStatus::Pending => {
            format!("{q}\n(it waits for an answer, which the user gives in the FEMME app)")
        }
        _ => q,
    }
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
    let srv = crate::mcp::connect("femmed wait").await?;
    let (mut here, mut there) = (Vec::new(), Vec::new());
    for i in &ids {
        let sid = i
            .parse::<Sid>()
            .map_err(|_| anyhow::anyhow!("{i}: not a chat id"))?;
        match srv.has(i).await {
            true => here.push(sid),
            false => there.push(sid),
        }
    }
    let mut boxes = vec![(&srv, here)];
    let far;
    if !there.is_empty() && laptop::mark::any() {
        far = laptop::reach("femmed wait", srv.all().await)
            .await
            .map_err(|e| anyhow::anyhow!("{} is not on this machine, and {e}", there[0]))?;
        for sid in &there {
            anyhow::ensure!(far.has(&sid.to_string()).await, "no chat {sid}");
        }
        boxes.push((&far, there));
    } else {
        // as it always was: an id nobody knows is waited for
        boxes[0].1.append(&mut there);
    }
    let started = Instant::now();
    let mut lost: Option<Instant> = None;
    let mut shown = Shown::new(&srv).await;
    while boxes.iter().any(|(_, ids)| !ids.is_empty()) && started.elapsed() < limit {
        let mut waited = Vec::new();
        for (srv, ids) in &boxes {
            for sid in ids {
                let s = srv.session(*sid).await;
                waited.push(watch::cli::waited(*sid, s.as_ref()));
            }
        }
        shown.say(&srv, waited).await;
        tokio::time::sleep(POLL).await;
        for (srv, pending) in &mut boxes {
            let mut left = Vec::new();
            for sid in pending.drain(..) {
                if !answered(srv, sid).await? {
                    left.push(sid);
                }
            }
            *pending = left;
        }
        // the laptop is away: a short while is a restart of the app there, longer is said
        let gone = |(s, ids): &(&Server, Vec<Sid>)| !ids.is_empty() && s.client.link().is_none();
        match boxes.get(1).is_some_and(gone) {
            false => lost = None,
            true if lost.get_or_insert_with(Instant::now).elapsed() < RESTART => {}
            true => match laptop::away().await {
                None => lost = None,
                Some(why) => {
                    shown.say(&srv, Vec::new()).await;
                    anyhow::bail!("{why}. Then run `femmed wait` again on {}", names(&boxes))
                }
            },
        }
    }
    shown.say(&srv, Vec::new()).await;
    Ok(match names(&boxes) {
        ids if ids.is_empty() => "all answered".to_owned(),
        ids => format!("still working (run `femmed wait` on them again): {ids}"),
    })
}

/// The chats in `boxes`, by their ids.
fn names(boxes: &[(&Server, Vec<Sid>)]) -> String {
    let all = boxes.iter().flat_map(|(_, ids)| ids);
    all.map(Sid::to_string).collect::<Vec<_>>().join(" ")
}

/// Prints the answer of chat `sid` when it needs no more waiting, and whether it did.
async fn answered(srv: &Server, sid: Sid) -> anyhow::Result<bool> {
    let Some(s) = srv.session(sid).await else {
        return Ok(false);
    };
    if matches!(s.status, SessionStatus::Starting | SessionStatus::Working) {
        return Ok(false);
    }
    let last = last_said(&srv.client, s.id).await;
    let Some(what) = verdict(s.status, last.as_ref().map(|i| (i.kind, i.status))) else {
        return Ok(false);
    };
    let said = match &last {
        Some(i) if i.kind == ItemKind::Question => asked(&srv.client, i).await,
        Some(i) if i.kind != ItemKind::UserMessage => text(&srv.client, i).await,
        _ => String::new(),
    };
    let label = s.label.as_deref().unwrap_or("");
    let mut stdout = std::io::stdout();
    writeln!(stdout, "== {} {label}: {what}\n{}\n", s.id, said.trim())?;
    stdout.flush()?;
    Ok(true)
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
        assert!(local_note("cnjnwr").contains("femmed send cnjnwr"));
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
