//! The way back: a chat on the laptop that a chat of the server started reports to it with
//! `femmed send`, like a worker on the server does.
//!
//! It uses the login the laptop has already, the one the desktop app falls back to when QUIC does
//! not go through (`FEMME_SSH`, in the environment or in `~/.config/femme/desktop.env`). It is used
//! for this alone: one message, to the one chat that started the sender.

use femme_client::RequestError;
use femme_proto::state::Session;
use femme_proto::Sid;
use serde_json::Value;

use super::{ask, sock, ssh, LIST, PROXY};
use crate::mcp::follow;

/// What a worker whose message does not get through does instead.
const REPORT: &str = "End your turn with your whole report: the chat that started you reads it";

/// The `ssh` name of the server, as the desktop app has it.
fn alias() -> Option<String> {
    let given = |v: Option<String>| v.filter(|s| !s.trim().is_empty());
    let env = |k: &str| given(std::env::var(k).ok());
    let host = env("FEMME_SSH").or_else(|| {
        let config = env("XDG_CONFIG_HOME").or_else(|| Some(env("HOME")? + "/.config"))?;
        let file = std::fs::read_to_string(format!("{config}/femme/desktop.env")).ok()?;
        given(crate::config::parse_env_file(&file).remove("FEMME_SSH"))
    })?;
    // it is an argument of ssh: never an option, never more than a name
    let name = |c: char| c.is_ascii_alphanumeric() || "._-@".contains(c);
    let ok = !host.starts_with('-') && host.chars().all(name);
    ok.then_some(host)
}

/// What a chat here is told whose message finds the app closed.
pub(crate) fn closed() -> anyhow::Error {
    anyhow::anyhow!("not sent: FEMME is closed on this laptop now. {REPORT}")
}

/// Sends chat `to` what `args` says, from a chat here that `parent` started, a chat of the server:
/// `to` has to be that one. An error says that it was not sent, or that this is not known.
pub(crate) async fn send(parent: Sid, to: &str, args: &Value) -> anyhow::Result<String> {
    let host = alias().ok_or_else(|| {
        anyhow::anyhow!("not sent: this laptop has no ssh name for the server (FEMME_SSH)")
    })?;
    let at = sock("FEMME_SERVER_SOCK", "")?;
    let look = "FEMME_SOCK=$s \"$f\" proxy </dev/null >/dev/null 2>&1 && echo ready";
    let up = ask(ssh(&host, &at, look), "").await;
    anyhow::ensure!(
        up.as_deref() == Some("ready\n"),
        "not sent: the server cannot be reached now. {REPORT}"
    );
    let srv = tokio::time::timeout(LIST, follow("femmed send", ssh(&host, &at, PROXY)))
        .await
        .map_err(|_| anyhow::anyhow!("not sent: the link to the server went down. {REPORT}"))?
        .map_err(|e| anyhow::anyhow!("not sent: {e}"))?;
    let chat = srv.session(parent).await;
    let named =
        |s: &Session| to == s.handle || to == s.id.to_string() || s.label.as_deref() == Some(to);
    let chat = chat.filter(named).ok_or_else(|| {
        anyhow::anyhow!("not sent: from here only the chat that started this one can be written to")
    })?;
    anyhow::ensure!(chat.closed.is_none(), "not sent: chat {to} is closed");
    let mut args = args.clone();
    args["chat"] = Value::String(parent.to_string());
    let sent = srv.call("send_message", &args).await;
    sent.map_err(|e| match e.downcast_ref::<RequestError>() {
        Some(RequestError::Timeout) => anyhow::anyhow!(
            "the link to the server went down before it answered: it is not known whether this \
             arrived, so do not send it again. {REPORT}"
        ),
        _ => anyhow::anyhow!("not sent: {e}"),
    })
}
