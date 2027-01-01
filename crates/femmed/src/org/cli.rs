//! `femmed org`: the org chart for the agents, from any harness.

use std::io::Read;
use std::time::Duration;

use anyhow::{anyhow, bail};
use femme_proto::rpc::{Req, Resp};
use serde_json::{json, Value};

const ANSWER_WAIT: Duration = Duration::from_secs(30);

/// What the agent reads once its offer stands. A phone may show no card: the agent's last line is all
/// the user then sees of it.
fn offered(to: &str) -> String {
    format!(
        "offered: end your turn now, with one line in the user's language that says what each word \
         does (a phone may show no card): Answer `go` to move this to {to}, or `stay` to keep it \
         here. Nothing else goes in that answer. Their choice takes them there, or comes to you as \
         a message."
    )
}

#[derive(Debug, clap::Subcommand)]
pub enum OrgCmd {
    /// Offer the user to move to another manager, from inside a chat: they get a card with Go and
    /// Stay. End your turn after it.
    Move {
        /// Their id (`femmed org` lists them)
        person: String,
        /// Why it is theirs, in a few words
        why: String,
    },
    /// File a chat under a person (`none`: under nobody)
    File {
        /// The chat's id, handle or label
        chat: String,
        person: String,
    },
    /// Say something to a person as the user would: co-leads answer it as a round
    Say { person: String, text: String },
    /// One call of the org's API, as the apps make it (docs/org.md)
    #[command(hide = true)]
    Call {
        method: String,
        path: String,
        #[arg(default_value = "{}")]
        body: String,
    },
    /// Print the notebook of the manager this runs in, or replace it with stdin
    Notebook {
        /// Replace it with what stdin holds
        #[arg(long)]
        set: bool,
    },
}

/// One call of the daemon's API, as the apps make it: its answer, or why there is none.
pub(crate) async fn ask(
    srv: &crate::mcp::Server,
    method: &str,
    path: &str,
    body: Value,
) -> anyhow::Result<Value> {
    let req = Req::BoardApi {
        method: method.into(),
        path: path.into(),
        body: match method {
            "GET" => String::new(),
            _ => body.to_string(),
        },
    };
    let Resp::BoardApi { status, body } = srv.client.request_timeout(req, ANSWER_WAIT).await?
    else {
        bail!("an answer that is not one");
    };
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        bail!(
            "{}",
            v["error"]
                .as_str()
                .unwrap_or("this daemon does not know the call")
        );
    }
    Ok(v)
}

/// The chat named by its id, handle or label.
pub(super) fn find<'a>(
    chats: &'a [femme_proto::state::Session],
    name: &str,
) -> anyhow::Result<&'a femme_proto::state::Session> {
    let is = |s: &&femme_proto::state::Session| {
        s.id.to_string() == name || s.handle == name || s.label.as_deref() == Some(name)
    };
    let mut found = chats.iter().filter(is);
    match (found.next(), found.next()) {
        (Some(s), None) => Ok(s),
        (None, _) => Err(anyhow!("{name}: no open chat by that name")),
        _ => Err(anyhow!(
            "{name}: more than one chat by that name, use its id"
        )),
    }
}

pub async fn run(cmd: Option<OrgCmd>) -> anyhow::Result<String> {
    if let Some(OrgCmd::Notebook { set }) = &cmd {
        return notebook(*set);
    }
    let srv = crate::mcp::connect("femmed org").await?;
    match cmd {
        Some(OrgCmd::Move { person, why }) => {
            let me = crate::spawn::own_chat()
                .await
                .ok_or_else(|| anyhow!("not inside a FEMME chat"))?;
            let body = json!({"from": me.id.to_string(), "to": person, "why": why});
            let v = ask(&srv, "POST", "/api/org/move", body).await?;
            Ok(offered(v["title"].as_str().unwrap_or("them")))
        }
        Some(OrgCmd::Say { person, text }) => {
            let body = json!({"person": person, "text": text});
            ask(&srv, "POST", "/api/org/say", body).await?;
            Ok(format!("said to {person}"))
        }
        Some(OrgCmd::Call { method, path, body }) => {
            // the org's calls and no others: the user's notes have a command that only reads
            anyhow::ensure!(super::is_ours(&path), "{path}: not under /api/org");
            let method = method.to_uppercase();
            let v = ask(&srv, &method, &path, serde_json::from_str(&body)?).await?;
            Ok(serde_json::to_string(&v)?)
        }
        Some(OrgCmd::File { chat, person }) => {
            let chats = srv.open().await;
            let s = find(&chats, &chat)?;
            let to = Some(&person).filter(|p| *p != "none");
            let body = json!({"sid": s.id.to_string(), "person": to});
            ask(&srv, "POST", "/api/org/file", body).await?;
            Ok(format!("{chat} is filed under {person}"))
        }
        _ => {
            let org = ask(&srv, "GET", "/api/org", Value::Null).await?;
            Ok(list(&org, &srv.open().await))
        }
    }
}

/// The chart as text: each person, its area, its own chats and what is filed there.
fn list(org: &Value, chats: &[femme_proto::state::Session]) -> String {
    let name = |sid: &Value| {
        let sid = sid.as_str().unwrap_or_default();
        chats.iter().find(|s| s.id.to_string() == sid).map(|s| {
            format!(
                "{} \"{}\"",
                s.handle,
                s.label.as_deref().unwrap_or("untitled")
            )
        })
    };
    let arr = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let mut out = String::new();
    for p in arr(&org["people"]) {
        let word = |k: &str| p[k].as_str().unwrap_or_default().to_owned();
        out.push_str(&format!(
            "{} ({}): {}\n",
            word("id"),
            word("title"),
            word("area")
        ));
        for s in arr(&p["seats"]) {
            let chat = name(&s["sid"]).unwrap_or_else(|| "no chat yet".into());
            let who = s["name"].as_str().unwrap_or_default();
            let state = s["state"].as_str().unwrap_or_default();
            out.push_str(&format!("  {who}: {chat}, {state}\n"));
        }
        for b in arr(&p["branches"]).iter().filter_map(name) {
            out.push_str(&format!("    {b}\n"));
        }
    }
    out.trim_end().to_owned()
}

/// The notebook of the seat whose folder this runs in: `~/org/<person>/NOTEBOOK.md`.
fn notebook(set: bool) -> anyhow::Result<String> {
    let root = super::root(&crate::cli::home_dir()?);
    let here = std::env::current_dir()?;
    let person = here
        .strip_prefix(&root)
        .ok()
        .and_then(|p| p.components().next())
        .ok_or_else(|| anyhow!("run it in a manager's folder, under {}", root.display()))?;
    let book = root.join(person).join("NOTEBOOK.md");
    if !set {
        return Ok(std::fs::read_to_string(&book)?);
    }
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    if text.trim().is_empty() {
        bail!("stdin is empty: the notebook stays as it is");
    }
    // the one before stays beside it: two leads write the same book
    let _ = std::fs::copy(&book, book.with_extension("md.old"));
    let tmp = book.with_extension("md.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &book)?;
    Ok(format!("{} is written", book.display()))
}
