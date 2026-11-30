//! `/btw <question>`: a side question about a Claude session, answered without touching it. The
//! TUI has it, `claude -p` does not, so FEMME asks a fork of the conversation (`--resume
//! --fork-session`, nothing saved, no tools) and stores the question and the answer as items of the
//! session's own side thread (`parent: "btw"`): the transcript's main view does not draw them, so
//! they never read as messages of the conversation; the desktop's btw card is where they show. The
//! session's own turn, status and agent never see it.

use femme_agents::items::{body, AssistantMessage, UserMessage};
use femme_proto::state::{ItemKind, ItemStatus, Session};
use femme_proto::Id;
use serde_json::Value;

use super::{event_item, new_item, put, Put};
use crate::core::CoreError;
use crate::daemon::{now_ms, Daemon};
use crate::session::{find_on_path, gateway_env};

/// How long one fork may take before it is killed.
const FORK_WAIT: std::time::Duration = std::time::Duration::from_secs(300);

/// The thread the question and the answer sit on: not the conversation's.
const BTW_THREAD: &str = "btw";

/// The question of a `/btw` prompt.
pub(crate) fn question(text: &str) -> Option<&str> {
    let q = text.trim_start().strip_prefix("/btw")?;
    (q.is_empty() || q.starts_with(char::is_whitespace)).then(|| q.trim())
}

/// One run of the fork, killed after [`FORK_WAIT`].
async fn fork(
    claude: &str,
    args: &[String],
    cwd: &str,
    env: &[(String, String)],
) -> Result<std::process::Output, std::io::Error> {
    let mut cmd = tokio::process::Command::new(claude);
    cmd.args(args)
        .current_dir(cwd)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(FORK_WAIT, cmd.output()).await {
        Ok(r) => r,
        Err(_) => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "gave up after 5 minutes",
        )),
    }
}

/// A run the CLI called a success but with no text in its result: worth one more ask.
fn empty_success(stdout: &[u8]) -> bool {
    let Ok(v) = serde_json::from_slice::<Value>(stdout) else {
        return false;
    };
    v["is_error"] != true
        && v["result"]
            .as_str()
            .is_none_or(|r| r.trim().is_empty())
}

/// Writes the question now and the answer when the fork has it.
pub(crate) fn ask(d: &Daemon, s: &Session, q: &str) -> Result<(), CoreError> {
    let Some(conv) = s.agent_sid.clone() else {
        return Err(CoreError::Bad(
            "/btw: the session has no conversation yet".into(),
        ));
    };
    if q.is_empty() {
        return Err(CoreError::Bad("/btw needs a question".into()));
    }
    let path = d.sessions.path(&d.cfg);
    let claude = find_on_path("claude", &path)
        .ok_or_else(|| CoreError::Internal("claude: not found on PATH".into()))?;
    let mut env = d.sessions.child_env(&d.cfg, &path);
    env.extend(gateway_env(&d.cfg.home, s.model.as_deref()).map_err(CoreError::Internal)?);
    let (sid, base) = (s.id, format!("btw-{}", Id::new()));
    let mut asked = new_item(
        sid,
        base.clone(),
        ItemKind::UserMessage,
        ItemStatus::Completed,
        Some(&body(&UserMessage {
            text: format!("/btw {q}"),
        })),
        now_ms(),
    );
    // Its own thread: the transcript's main view hides it, the btw card reads it (see the module).
    asked.parent = Some(BTW_THREAD.into());
    d.write_items(|tx, _, published| put(tx, sid, &Put::Done(asked), published))?;

    let mut args: Vec<String> = [
        "-p",
        "--output-format=json",
        "--fork-session",
        "--no-session-persistence",
    ]
    .iter()
    .map(|a| (*a).to_owned())
    .collect();
    args.push(format!("--resume={conv}"));
    args.push("--tools=".into()); // `--tools ""` would take the question for a tool too
    if let Some(m) = &s.model {
        args.push(format!("--model={m}"));
    }
    args.push(q.to_owned());
    let cwd = s.cwd.clone();
    let me = d.me.clone();
    tokio::spawn(async move {
        // A fork now and then ends with a success and nothing in it (the model answered only with a
        // tool call it had no tools for, or the API hiccuped): ask once more before giving up. A
        // hung side question must not linger: each timeout drops its child, which kills it.
        let mut out = None;
        for _ in 0..2 {
            let run = fork(&claude, &args, &cwd, &env).await;
            let empty = matches!(&run, Ok(o) if empty_success(&o.stdout));
            out = Some(run);
            if !empty {
                break;
            }
        }
        let out = out.expect("the loop runs at least once");
        let Some(d) = me.upgrade() else { return };
        let answer = match &out {
            Ok(o) => answer_of(&o.stdout)
                .ok_or_else(|| format!("/btw failed: {}", why_of(&o.stdout, &o.stderr))),
            Err(e) => Err(format!("/btw failed: {e}")),
        };
        let id = format!("{base}-a");
        let mut item = match answer {
            Ok(text) => new_item(
                sid,
                id,
                ItemKind::AssistantMessage,
                ItemStatus::Completed,
                Some(&body(&AssistantMessage { text })),
                now_ms(),
            ),
            Err(why) => event_item(sid, id, &why, now_ms()),
        };
        item.parent = Some(BTW_THREAD.into());
        if let Err(e) = d.write_items(|tx, _, published| put(tx, sid, &Put::Done(item), published))
        {
            tracing::warn!(%sid, %e, "/btw answer not stored");
        }
    });
    Ok(())
}

/// The answer in `claude -p --output-format=json`'s result, unless it is an error or empty. An
/// empty `result` is not an answer: the CLI says `success` with nothing in it, which the card would
/// show as a question that got no reply.
pub(super) fn answer_of(stdout: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(stdout).ok()?;
    if v["is_error"] == true {
        return None;
    }
    v["result"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

/// Why a fork that gave no answer gave none, for the item the card shows: the CLI's own error
/// text, its `subtype` when the result was merely empty, and its stderr when there is one.
pub(super) fn why_of(stdout: &[u8], stderr: &[u8]) -> String {
    let err = String::from_utf8_lossy(stderr);
    let err = err.trim();
    let said = serde_json::from_slice::<Value>(stdout).ok().and_then(|v| {
        let text = v["result"].as_str().unwrap_or("").trim();
        let empty = text.is_empty();
        let sub = v["subtype"].as_str().unwrap_or("");
        match (v["is_error"] == true, empty) {
            (true, false) => Some(text.to_owned()),
            (true, true) => Some(format!("the CLI reported an error ({sub})")),
            (false, true) => Some(format!("the fork returned nothing ({sub})")),
            (false, false) => None,
        }
    });
    match (said, err.is_empty()) {
        (Some(s), false) => format!("{s}: {err}"),
        (Some(s), true) => s,
        (None, false) => err.to_owned(),
        (None, true) => "no answer and nothing said".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_btw_and_its_question() {
        assert_eq!(question("/btw what is 2+2"), Some("what is 2+2"));
        assert_eq!(question("/btw"), Some(""));
        assert_eq!(question("/btwx hi"), None);
        assert_eq!(question("tell me /btw"), None);
        assert_eq!(
            answer_of(br#"{"is_error":false,"result":"4"}"#).as_deref(),
            Some("4")
        );
        assert_eq!(answer_of(br#"{"is_error":true,"result":"no"}"#), None);
        assert_eq!(
            answer_of(br#"{"is_error":false,"subtype":"success","result":""}"#),
            None
        );
        assert_eq!(
            why_of(
                br#"{"is_error":false,"subtype":"success","result":""}"#,
                b""
            ),
            "the fork returned nothing (success)"
        );
        assert!(empty_success(
            br#"{"is_error":false,"subtype":"success","result":""}"#
        ));
        assert!(!empty_success(
            br#"{"is_error":false,"subtype":"success","result":"4"}"#
        ));
        assert!(!empty_success(
            br#"{"is_error":true,"result":"an error"}"#
        ));
        assert!(!empty_success(b"not json"));
        assert_eq!(
            why_of(br#"{"is_error":true,"result":"credit balance"}"#, b"warn"),
            "credit balance: warn"
        );
    }
}
