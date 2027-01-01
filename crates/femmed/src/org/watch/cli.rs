//! `femmed watch` and `femmed unwatch`, from inside a chat of any harness, and how a running
//! `femmed wait` says that it runs.

use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use femme_proto::rpc::Req;
use femme_proto::state::Session;
use femme_proto::Sid;
use serde_json::{json, Value};

use crate::laptop;
use crate::mcp::Server;
use crate::org::cli::{ask, find};

/// What a daemon from before the watches answers, in words.
const OLD: &str = "this FEMME is older than the watches: `femmed wait` still works";

async fn me(srv: &Server) -> anyhow::Result<Session> {
    let sid = crate::spawn::own_sid(&srv.client).await;
    let s = match sid {
        Some(sid) => srv.session(sid).await,
        None => None,
    };
    s.ok_or_else(|| anyhow!("not inside a FEMME chat"))
}

/// The chat `name` of this machine; one on the laptop is refused by what it is.
async fn named(srv: &Server, name: &str) -> anyhow::Result<Session> {
    let e = match find(&srv.open().await, name) {
        Ok(s) => return Ok(s.clone()),
        Err(e) => e,
    };
    if laptop::mark::any() {
        if let Ok(far) = laptop::reach("femmed watch", srv.all().await).await {
            if far.has(name).await {
                bail!(
                    "{name} runs on the laptop, and a watch sees only the chats of this machine: run \
                     `femmed wait {name}` in the background instead"
                );
            }
        }
    }
    Err(e)
}

fn known(e: anyhow::Error) -> anyhow::Error {
    match e.to_string() == "not an org route" {
        true => anyhow!(OLD),
        false => e,
    }
}

/// Sets a watch on `chat`, or lists the ones of the chat this runs in.
pub(crate) async fn watch(
    chat: Option<String>,
    note: Option<String>,
    trouble: bool,
) -> anyhow::Result<String> {
    let srv = crate::mcp::connect("femmed watch").await?;
    let me = me(&srv).await?;
    let Some(chat) = chat else {
        let org = ask(&srv, "GET", "/api/org", Value::Null).await?;
        let Some(all) = org["watch"].as_object() else {
            bail!(OLD);
        };
        return Ok(list(all.get(&me.id.to_string()).unwrap_or(&Value::Null)));
    };
    let on = named(&srv, &chat).await?;
    let body = json!({
        "by": me.id.to_string(), "on": on.id.to_string(), "note": note, "trouble": trouble,
    });
    let set = ask(&srv, "POST", "/api/org/watch", body).await;
    let v = set.map_err(known)?;
    let (name, state) = (v["name"].as_str(), v["state"].as_str());
    let when = match trouble {
        true => {
            "when it fails, stops without an answer, runs out of tokens or waits for an answer, and \
             not when a turn of it ends well"
        }
        false => {
            "when its turn ends, and when it fails, stops without an answer, runs out of tokens or \
             waits for an answer"
        }
    };
    Ok(format!(
        "watching {}: {} now. A message wakes you {when}. The watch lasts, over a compaction and a \
         restart too, until `femmed unwatch {}`; the user sees it above the message box. There is \
         nothing to poll: go on, or end your turn.",
        name.unwrap_or(&chat),
        super::words(state.unwrap_or_default()),
        on.handle,
    ))
}

pub(crate) async fn unwatch(chat: String) -> anyhow::Result<String> {
    let srv = crate::mcp::connect("femmed unwatch").await?;
    let me = me(&srv).await?;
    let on = named(&srv, &chat).await?;
    let body = json!({ "by": me.id.to_string(), "on": on.id.to_string() });
    let gone = ask(&srv, "POST", "/api/org/unwatch", body).await;
    gone.map_err(known)?;
    Ok(format!("no longer watching {chat}"))
}

/// The lasting watches of `all`, a line each.
fn list(all: &Value) -> String {
    let word = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_owned();
    let lasting = all.as_array().into_iter().flatten();
    let lines: Vec<String> = lasting
        .filter(|v| v["wait"] != true)
        .map(|v| {
            let (chat, name, note) = (word(v, "chat"), word(v, "name"), word(v, "note"));
            let only = match v["trouble"] == true {
                true => ", only trouble",
                false => "",
            };
            let why = match note.is_empty() {
                true => String::new(),
                false => format!(": {note}"),
            };
            let state = word(v, "state");
            format!("{chat} {name}, {}{only}{why}", super::words(&state))
        })
        .collect();
    match lines.is_empty() {
        true => "you watch no chat".to_owned(),
        false => lines.join("\n"),
    }
}

/// How often a wait says that it still runs: well within the daemon's patience
/// ([`super::LEASE`]), so that one that was killed is soon gone from the apps.
const SAYS: Duration = Duration::from_secs(4);
/// How long the daemon may take to hear it: the wait itself goes on.
const HEARS: Duration = Duration::from_secs(3);

/// A `femmed wait` that the apps show above the message box of the chat it runs in.
pub(crate) struct Shown {
    by: Option<Sid>,
    id: String,
    last: Option<Instant>,
    /// The chats as they were last told.
    chats: Vec<Value>,
}

impl Shown {
    /// Nothing is shown of one that runs in no chat.
    pub(crate) async fn new(srv: &Server) -> Shown {
        Shown {
            by: crate::spawn::own_sid(&srv.client).await,
            id: crate::org::new_id(),
            last: None,
            chats: Vec::new(),
        }
    }

    /// It waits for `chats` now: none of them, it is over. A daemon that does not know of this is not
    /// asked again.
    pub(crate) async fn say(&mut self, srv: &Server, chats: Vec<Value>) {
        let Some(by) = self.by else { return };
        let fresh = self.last.is_some_and(|at| at.elapsed() < SAYS);
        if fresh && chats == self.chats {
            return;
        }
        let body = json!({ "id": self.id, "by": by.to_string(), "chats": chats });
        let req = Req::BoardApi {
            method: "POST".into(),
            path: "/api/org/waits".into(),
            body: body.to_string(),
        };
        (self.last, self.chats) = (Some(Instant::now()), chats);
        let said = srv.client.request_timeout(req, HEARS).await;
        if matches!(said, Ok(femme_proto::rpc::Resp::BoardApi { status, .. }) if status == 404) {
            self.by = None;
        }
    }
}

/// A chat that is waited for, with what the daemon may not know of it.
pub(crate) fn waited(sid: Sid, s: Option<&Session>) -> Value {
    use femme_proto::state::SessionStatus::{Blocked, Idle, Paused, Starting, Working};
    let state = match s.map(|s| s.status) {
        Some(Starting | Working) => super::event::WORKING,
        Some(Blocked) => super::event::ASKS,
        Some(Idle | Paused) => super::event::IDLE,
        Some(_) => super::event::STOPPED,
        None => "",
    };
    let name = s.map(super::name).unwrap_or_default();
    json!({ "chat": sid.to_string(), "name": name, "state": state })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_has_the_lasting_ones_with_why() {
        let all = json!([
            { "chat": "01A", "name": "Tide", "state": "out", "note": "take over", "trouble": true },
            { "chat": "01B", "name": "Reef", "state": "working", "note": "" },
            { "chat": "01C", "name": "Foam", "state": "working", "note": "", "wait": true },
        ]);
        assert_eq!(
            list(&all),
            "01A Tide, out of tokens, only trouble: take over\n01B Reef, working"
        );
        assert_eq!(list(&Value::Null), "you watch no chat");
    }
}
