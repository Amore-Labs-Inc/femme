//! A moved chat's history in the next engine's own conversation file (see [`super`]): Claude
//! Code's `~/.claude/projects/<folder>/<uuid>.jsonl`, pi's
//! `~/.pi/agent/sessions/<folder>/<time>_<id>.jsonl` and Codex's
//! `~/.codex/sessions/<y>/<m>/<d>/rollout-<time>-<id>.jsonl`. Each is a file of JSON lines, one
//! per message, that the engine reads when it resumes the conversation; only plain text messages
//! are written. The shapes were taken from files the CLIs wrote themselves (Claude Code 2.1.348,
//! pi 1.3, codex-cli 0.163) and each is checked by a test that has the real CLI resume one.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use femme_proto::state::Agent;
use serde_json::{json, Value};

use super::{merged, opening, preamble, since, Turn};
use crate::headless::{backfill, pi_convs};

/// How a moved chat's engine gets the history.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Given {
    /// The engine's conversation to go on with (`Launch::resume`): the file written here, or the
    /// one the chat had on that engine. `None` starts a new one.
    pub resume: Option<String>,
    /// The history to put in front of the chat's next message, when no file holds it.
    pub carry: Option<String>,
}

/// Whether engine `agent` still has its conversation `id` (a file-based one's file is there;
/// the others keep theirs in a store only they read, and say so themselves when it is gone).
pub(crate) fn has(home: &Path, agent: Agent, id: &str) -> bool {
    match agent {
        Agent::Claude => backfill::find(home, id).is_some(),
        Agent::Pi => pi_convs::find(home, id).is_some(),
        Agent::Codex => codex_find(home, id).is_some(),
        Agent::Antigravity | Agent::Opencode | Agent::Qwen => true,
        Agent::Shell => false,
    }
}

/// Gives engine `to` the `turns` of a chat that ran on `from`, in folder `cwd`. With `back` (the
/// chat's own conversation on `to`, which [`has`] found) the turns are what was said since and
/// are added to it; without, they are the whole history and make a new conversation. An engine
/// whose file cannot be written gets them in front of the next message.
pub(crate) fn give(
    home: &Path,
    cwd: &str,
    from: Agent,
    to: Agent,
    back: Option<&str>,
    model: Option<&str>,
    turns: &[Turn],
) -> Given {
    if turns.is_empty() {
        return Given {
            resume: back.map(str::to_owned),
            carry: None,
        };
    }
    let all: Vec<Turn> = match back {
        Some(_) => std::iter::once(since(from))
            .chain(turns.iter().cloned())
            .collect(),
        None => opening(from)
            .into_iter()
            .chain(turns.iter().cloned())
            .collect(),
    };
    let all = closed(merged(all));
    // the folder as the engine's process will see it
    let cwd = std::fs::canonicalize(cwd)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| cwd.to_owned());
    let written = match (to, back) {
        (Agent::Claude, None) => claude_new(home, &cwd, model, &all),
        (Agent::Claude, Some(id)) => claude_add(home, id, model, &all),
        (Agent::Pi, None) => pi_new(home, &cwd, model, &all),
        (Agent::Pi, Some(id)) => pi_add(home, id, model, &all),
        (Agent::Codex, None) => codex_new(home, &cwd, &all),
        (Agent::Codex, Some(id)) => codex_add(home, id, &all),
        _ => Err(std::io::Error::other("its conversations are not files")),
    };
    match written {
        Ok(id) => Given {
            resume: Some(id),
            carry: None,
        },
        Err(e) => {
            if !matches!(to, Agent::Antigravity | Agent::Opencode | Agent::Qwen) {
                tracing::warn!(?to, %e, "hand-off: no conversation file written, the history rides with the next message");
            }
            Given {
                resume: back.map(str::to_owned),
                carry: Some(preamble(from, back.is_some(), turns)),
            }
        }
    }
}

/// `turns` ending on the agent's: a conversation file that ends on a user's message reads as a
/// question still open, which the next message would pile onto.
fn closed(mut turns: Vec<Turn>) -> Vec<Turn> {
    if turns.last().is_some_and(|t| t.user) {
        turns.push(Turn::agent("(no reply was given)"));
    }
    turns
}

fn now_iso(plus_ms: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::milliseconds(plus_ms))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// A UUIDv7 (pi's and Codex's ids): FEMME's ids are time first too, with the version put in.
fn uuid_v7() -> String {
    let mut n = femme_proto::Id::new().0;
    n = (n & !(0xf_u128 << 76)) | (7_u128 << 76);
    n = (n & !(0x3_u128 << 62)) | (2_u128 << 62);
    let h = format!("{n:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

fn write_lines(path: &Path, append: bool, lines: &[Value]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut buf = Vec::new();
    for l in lines {
        serde_json::to_writer(&mut buf, l)?;
        buf.push(b'\n');
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(append)
        .write(true)
        .truncate(!append)
        .open(path)?;
    f.write_all(&buf)
}

/// The JSON lines of a file, the ones that parse.
fn read_lines(path: &Path) -> std::io::Result<Vec<Value>> {
    Ok(std::fs::read_to_string(path)?
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect())
}

// ---- Claude Code ----------------------------------------------------------------------------

/// The version written into the lines: the one whose files these were modelled on.
const CLAUDE_VERSION: &str = "2.1.348";

/// Claude Code's folder for the conversations of `cwd`: every character that is not a letter or
/// a digit made `-`.
fn claude_dir(home: &Path, cwd: &str) -> PathBuf {
    let slug: String = cwd
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    home.join(".claude/projects").join(slug)
}

/// `turns` as transcript lines of conversation `sid`, each the child of the one before
/// (`parent`: the line they follow).
fn claude_lines(
    turns: &[Turn],
    sid: &str,
    cwd: &str,
    mut parent: Option<String>,
    model: &str,
) -> Vec<Value> {
    let mut out = Vec::new();
    for (i, t) in turns.iter().enumerate() {
        let uuid = femme_agents::uuid_v4();
        let message = if t.user {
            json!({"role": "user", "content": t.text})
        } else {
            json!({
                "id": format!("msg_{}", &uuid.replace('-', "")[..24]),
                "type": "message",
                "role": "assistant",
                "model": model,
                "content": [{"type": "text", "text": t.text}],
                "stop_reason": "end_turn",
                "stop_sequence": null,
                "usage": {"input_tokens": 0, "output_tokens": 0},
            })
        };
        out.push(json!({
            "parentUuid": parent,
            "isSidechain": false,
            "type": if t.user { "user" } else { "assistant" },
            "uuid": uuid,
            "timestamp": now_iso(i64::try_from(i).unwrap_or(0)),
            "sessionId": sid,
            "cwd": cwd,
            "userType": "external",
            "version": CLAUDE_VERSION,
            "message": message,
        }));
        parent = Some(uuid);
    }
    out
}

/// The model named on the agent's lines: the one the chat goes on with.
fn claude_model(model: Option<&str>) -> String {
    model
        .filter(|m| !m.is_empty())
        .map_or_else(|| crate::models::claude_latest("opus"), str::to_owned)
}

/// A new conversation of `turns` in `cwd`: its uuid, for `claude --resume`.
fn claude_new(
    home: &Path,
    cwd: &str,
    model: Option<&str>,
    turns: &[Turn],
) -> std::io::Result<String> {
    let sid = femme_agents::uuid_v4();
    let path = claude_dir(home, cwd).join(format!("{sid}.jsonl"));
    write_lines(
        &path,
        false,
        &claude_lines(turns, &sid, cwd, None, &claude_model(model)),
    )?;
    Ok(sid)
}

/// Adds `turns` to conversation `id`, after its last line: Claude Code goes on from the newest
/// line that has a `uuid`, whatever its kind.
fn claude_add(
    home: &Path,
    id: &str,
    model: Option<&str>,
    turns: &[Turn],
) -> std::io::Result<String> {
    let path = backfill::find(home, id).ok_or_else(|| std::io::Error::other("no such file"))?;
    let lines = read_lines(&path)?;
    let leaf = lines.iter().rev().find(|l| l["uuid"].is_string());
    let Some(leaf) = leaf else {
        return Err(std::io::Error::other("no line to go on from"));
    };
    let cwd = lines
        .iter()
        .rev()
        .find_map(|l| l["cwd"].as_str())
        .unwrap_or_default();
    let parent = leaf["uuid"].as_str().map(str::to_owned);
    write_lines(
        &path,
        true,
        &claude_lines(turns, id, cwd, parent, &claude_model(model)),
    )?;
    Ok(id.to_owned())
}

// ---- pi ---------------------------------------------------------------------------------------

/// pi's folder for the sessions of `cwd`: `--<cwd without its first slash, the others made -`>--`.
fn pi_dir(home: &Path, cwd: &str) -> PathBuf {
    let slug: String = cwd
        .trim_start_matches(['/', '\\'])
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':') {
                '-'
            } else {
                c
            }
        })
        .collect();
    home.join(".pi/agent/sessions").join(format!("--{slug}--"))
}

/// An entry id as pi makes them: eight hex digits. The end of a uuid: its start is the time,
/// the same for every entry written in one go (and an entry that is its own parent hangs pi).
fn pi_id() -> String {
    let u = femme_agents::uuid_v4();
    u[u.len() - 8..].to_owned()
}

/// A model as the session row has it (`opengateway/deepseek/deepseek-v4.1`) in pi's two parts:
/// the provider and the model's id there.
fn pi_model(model: Option<&str>) -> (&str, &str) {
    model
        .and_then(|m| m.split_once('/'))
        .unwrap_or(("opengateway", "deepseek/deepseek-v4.1-flash-ultrafast"))
}

/// `turns` as session entries, each the child of the one before (`parent`: the entry they
/// follow).
fn pi_entries(turns: &[Turn], mut parent: Option<String>, model: Option<&str>) -> Vec<Value> {
    let (provider, model) = pi_model(model);
    let now = chrono::Utc::now().timestamp_millis();
    let mut out = Vec::new();
    for (i, t) in turns.iter().enumerate() {
        let (id, plus) = (pi_id(), i64::try_from(i).unwrap_or(0));
        let content = json!([{"type": "text", "text": t.text}]);
        let message = if t.user {
            json!({"role": "user", "content": content, "timestamp": now + plus})
        } else {
            json!({
                "role": "assistant",
                "content": content,
                "api": "openai-completions",
                "provider": provider,
                "model": model,
                "usage": {
                    "input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 0,
                    "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0},
                },
                "stopReason": "stop",
                "timestamp": now + plus,
            })
        };
        out.push(json!({
            "type": "message",
            "id": id,
            "parentId": parent,
            "timestamp": now_iso(plus),
            "message": message,
        }));
        parent = Some(id);
    }
    out
}

/// A new session of `turns` in `cwd`: its id, for `pi --session-id`.
fn pi_new(home: &Path, cwd: &str, model: Option<&str>, turns: &[Turn]) -> std::io::Result<String> {
    let sid = uuid_v7();
    let at = now_iso(0);
    let name = format!("{}_{sid}.jsonl", at.replace([':', '.'], "-"));
    let (provider, model_id) = pi_model(model);
    let change = pi_id();
    let mut lines = vec![
        json!({"type": "session", "version": 3, "id": sid, "timestamp": at, "cwd": cwd}),
        json!({"type": "model_change", "id": change, "parentId": null, "timestamp": at,
               "provider": provider, "modelId": model_id}),
    ];
    lines.extend(pi_entries(turns, Some(change), model));
    write_lines(&pi_dir(home, cwd).join(name), false, &lines)?;
    Ok(sid)
}

/// Adds `turns` to session `id`, after its last entry (where pi goes on from).
fn pi_add(home: &Path, id: &str, model: Option<&str>, turns: &[Turn]) -> std::io::Result<String> {
    let path = pi_convs::find(home, id).ok_or_else(|| std::io::Error::other("no such file"))?;
    let lines = read_lines(&path)?;
    let leaf = lines
        .iter()
        .rev()
        .filter(|l| l["type"] != "session")
        .find_map(|l| l["id"].as_str());
    let Some(leaf) = leaf else {
        return Err(std::io::Error::other("no entry to go on from"));
    };
    write_lines(
        &path,
        true,
        &pi_entries(turns, Some(leaf.to_owned()), model),
    )?;
    Ok(id.to_owned())
}

// ---- Codex ------------------------------------------------------------------------------------

/// The rollout file of thread `id`: Codex names it `rollout-<time>-<id>.jsonl`, under the day
/// it began.
fn codex_find(home: &Path, id: &str) -> Option<PathBuf> {
    let tail = format!("-{id}.jsonl");
    let mut dirs = vec![home.join(".codex/sessions")];
    while let Some(dir) = dirs.pop() {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = e.path();
            if path.is_dir() {
                dirs.push(path);
            } else if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("rollout-") && n.ends_with(&tail))
            {
                return Some(path);
            }
        }
    }
    None
}

/// `turns` as rollout lines: `response_item` messages, which Codex puts before the model again
/// when it resumes the thread. No `event_msg` lines go with them: those are what Codex hands
/// back as the thread's history on a resume, and the driver would store that history as new
/// items of a transcript that already has them. (So Codex's own TUI shows none of it either.)
/// `ordinal`: the number of the first line in a file that numbers its lines (Codex 0.163's own).
fn codex_lines(turns: &[Turn], mut ordinal: Option<u64>) -> Vec<Value> {
    let mut out = Vec::new();
    for (i, t) in turns.iter().enumerate() {
        let payload = if t.user {
            json!({"type": "message", "role": "user",
                   "content": [{"type": "input_text", "text": t.text}]})
        } else {
            json!({"type": "message", "role": "assistant", "status": "completed",
                   "content": [{"type": "output_text", "text": t.text, "annotations": []}],
                   "phase": "final_answer"})
        };
        let mut line = json!({
            "timestamp": now_iso(i64::try_from(i).unwrap_or(0) + 1),
            "type": "response_item",
            "payload": payload,
        });
        if let Some(n) = ordinal.as_mut() {
            line["ordinal"] = json!(*n);
            *n += 1;
        }
        out.push(line);
    }
    out
}

/// A new thread of `turns` in `cwd`: its id, for `thread/resume`. Codex finds the file by the
/// id in its name, and runs the thread on the provider its first line names.
fn codex_new(home: &Path, cwd: &str, turns: &[Turn]) -> std::io::Result<String> {
    let id = uuid_v7();
    let at = now_iso(0);
    let local = chrono::Local::now();
    let path = home
        .join(".codex/sessions")
        .join(local.format("%Y/%m/%d").to_string())
        .join(format!(
            "rollout-{}-{id}.jsonl",
            local.format("%Y-%m-%dT%H-%M-%S")
        ));
    let mut lines = vec![json!({
        "timestamp": at,
        "type": "session_meta",
        "payload": {
            "id": id, "timestamp": at, "cwd": cwd, "originator": "femme",
            "cli_version": CODEX_VERSION, "model_provider": "openai",
        },
    })];
    lines.extend(codex_lines(turns, None));
    write_lines(&path, false, &lines)?;
    Ok(id)
}

/// The version written into a rollout's first line: the one whose files these were modelled on.
const CODEX_VERSION: &str = "0.163.0";

/// Adds `turns` to thread `id`, at the end of its rollout, numbered on when the file numbers
/// its lines.
fn codex_add(home: &Path, id: &str, turns: &[Turn]) -> std::io::Result<String> {
    let path = codex_find(home, id).ok_or_else(|| std::io::Error::other("no such file"))?;
    let lines = read_lines(&path)?;
    if lines.is_empty() {
        return Err(std::io::Error::other("an empty rollout"));
    }
    let next = lines
        .iter()
        .filter_map(|l| l["ordinal"].as_u64())
        .max()
        .map(|n| n + 1);
    write_lines(&path, true, &codex_lines(turns, next))?;
    Ok(id.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv() -> Vec<Turn> {
        vec![
            Turn::user("the secret word is KIWI-42"),
            Turn::agent("Noted."),
        ]
    }

    fn lines_of(path: &Path) -> Vec<Value> {
        read_lines(path).unwrap()
    }

    /// The real CLIs, each resuming a conversation written here and asked for what it holds:
    /// `cargo test -p femmed --lib handoff::write::tests::live -- --ignored --test-threads 1`.
    /// They use the signed-in accounts of this machine (one tiny call each) and write under the
    /// real home, in a folder of their own that is removed again.
    fn live(to: Agent, model: Option<&str>, cli: &[&str]) {
        let home = PathBuf::from(std::env::var("HOME").unwrap());
        let cwd = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(cwd.path()).unwrap();
        let dir = dir.to_str().unwrap();
        let g = give(&home, dir, Agent::Antigravity, to, None, model, &conv());
        assert_eq!(g.carry, None);
        let id = g.resume.unwrap();
        let mut cmd = std::process::Command::new("timeout");
        cmd.arg("120").args(cli).arg(&id);
        cmd.arg("What is the secret word? Answer with the word only.");
        let out = cmd
            .current_dir(dir)
            .env("CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG", "1")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        // what was written for this folder, whatever the outcome
        let _ = std::fs::remove_dir_all(claude_dir(&home, dir));
        let _ = std::fs::remove_dir_all(pi_dir(&home, dir));
        if let Some(rollout) = codex_find(&home, &id) {
            let _ = std::fs::remove_file(rollout);
        }
        let said = String::from_utf8_lossy(&out.stdout);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(said.contains("KIWI-42"), "stdout: {said}\nstderr: {err}");
    }

    #[test]
    #[ignore = "runs the real claude"]
    fn live_claude_resumes_a_written_conversation() {
        let model = "claude-haiku-5-5";
        live(
            Agent::Claude,
            Some(model),
            &["claude", "-p", "--model", model, "--resume"],
        );
    }

    #[test]
    #[ignore = "runs the real pi"]
    fn live_pi_resumes_a_written_session() {
        let model = "opengateway/deepseek/deepseek-v4.1-flash-ultrafast";
        live(
            Agent::Pi,
            Some(model),
            &["pi", "-p", "--model", model, "--session-id"],
        );
    }

    #[test]
    #[ignore = "runs the real codex"]
    fn live_codex_resumes_a_written_rollout() {
        live(
            Agent::Codex,
            None,
            &["codex", "exec", "--skip-git-repo-check", "resume"],
        );
    }

    #[test]
    fn a_claude_conversation_is_a_chain_of_lines_in_the_folders_directory() {
        let home = tempfile::tempdir().unwrap();
        let id = claude_new(
            home.path(),
            "/home/u/my.proj_x",
            Some("claude-haiku-5-5"),
            &conv(),
        )
        .unwrap();
        let path = home
            .path()
            .join(format!(".claude/projects/-home-u-my-proj-x/{id}.jsonl"));
        let l = lines_of(&path);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0]["type"], "user");
        assert_eq!(l[0]["parentUuid"], Value::Null);
        assert_eq!(l[0]["message"]["content"], "the secret word is KIWI-42");
        assert_eq!(l[0]["sessionId"], id.as_str());
        assert_eq!(l[0]["cwd"], "/home/u/my.proj_x");
        assert_eq!(l[1]["type"], "assistant");
        assert_eq!(l[1]["parentUuid"], l[0]["uuid"]);
        assert_eq!(l[1]["message"]["model"], "claude-haiku-5-5");
        assert_eq!(l[1]["message"]["content"][0]["text"], "Noted.");
        assert!(has(home.path(), Agent::Claude, &id));

        // more turns go after the file's last line with a uuid, whatever its kind
        let extra = json!({"type": "attachment", "uuid": "leaf-1", "parentUuid": l[1]["uuid"], "cwd": "/home/u/my.proj_x"});
        write_lines(&path, true, &[extra, json!({"type": "last-prompt"})]).unwrap();
        let again = claude_add(home.path(), &id, None, &[Turn::user("and LIME-7")]).unwrap();
        assert_eq!(again, id);
        let l = lines_of(&path);
        assert_eq!(l.len(), 5);
        assert_eq!(l[4]["parentUuid"], "leaf-1");
        assert_eq!(l[4]["sessionId"], id.as_str());
        assert_eq!(l[4]["cwd"], "/home/u/my.proj_x");
        assert!(claude_add(home.path(), "no-such", None, &conv()).is_err());
    }

    #[test]
    fn a_pi_session_is_a_header_a_model_and_a_chain_of_entries() {
        let home = tempfile::tempdir().unwrap();
        let model = Some("inkling/inkling-2-mini-sq-10");
        let id = pi_new(home.path(), "/home/u/proj", model, &conv()).unwrap();
        let path = pi_convs::find(home.path(), &id).unwrap();
        assert!(path
            .parent()
            .unwrap()
            .ends_with(".pi/agent/sessions/--home-u-proj--"));
        let l = lines_of(&path);
        assert_eq!(l.len(), 4);
        assert_eq!(l[0]["type"], "session");
        assert_eq!(l[0]["id"], id.as_str());
        assert_eq!(l[0]["cwd"], "/home/u/proj");
        assert_eq!(l[1]["type"], "model_change");
        assert_eq!(l[1]["provider"], "inkling");
        assert_eq!(l[1]["modelId"], "inkling-2-mini-sq-10");
        assert_eq!(l[2]["parentId"], l[1]["id"]);
        let ids: std::collections::HashSet<&str> =
            l[1..].iter().map(|e| e["id"].as_str().unwrap()).collect();
        assert_eq!(ids.len(), 3, "every entry has an id of its own");
        assert_eq!(l[2]["message"]["role"], "user");
        assert_eq!(
            l[2]["message"]["content"][0]["text"],
            "the secret word is KIWI-42"
        );
        assert_eq!(l[3]["parentId"], l[2]["id"]);
        assert_eq!(l[3]["message"]["role"], "assistant");
        assert_eq!(l[3]["message"]["model"], "inkling-2-mini-sq-10");
        // what FEMME reads of a pi session reads this one
        assert_eq!(pi_convs::last_model(home.path(), &id).as_deref(), model);

        pi_add(home.path(), &id, None, &[Turn::user("and LIME-7")]).unwrap();
        let l = lines_of(&path);
        assert_eq!(l.len(), 5);
        assert_eq!(l[4]["parentId"], l[3]["id"]);
        assert_eq!(l[4]["message"]["content"][0]["text"], "and LIME-7");
    }

    #[test]
    fn a_codex_thread_is_a_rollout_named_by_its_id_that_holds_only_what_the_model_reads() {
        let home = tempfile::tempdir().unwrap();
        let id = codex_new(home.path(), "/home/u/proj", &conv()).unwrap();
        let path = codex_find(home.path(), &id).unwrap();
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("rollout-") && name.ends_with(&format!("-{id}.jsonl")));
        assert!(has(home.path(), Agent::Codex, &id));
        assert!(!has(
            home.path(),
            Agent::Codex,
            "01a28306-0000-7000-8000-000000000000"
        ));
        let l = lines_of(&path);
        assert_eq!(l.len(), 3);
        assert_eq!(l[0]["type"], "session_meta");
        let meta = &l[0]["payload"];
        assert_eq!(meta["id"], id.as_str());
        assert_eq!(meta["cwd"], "/home/u/proj");
        assert_eq!(meta["model_provider"], "openai");
        assert!(meta["originator"].is_string() && meta["cli_version"].is_string());
        assert!(l
            .iter()
            .all(|x| x["ordinal"].is_null() && x["type"] != "event_msg"));
        assert_eq!(l[1]["payload"]["role"], "user");
        assert_eq!(l[1]["payload"]["content"][0]["type"], "input_text");
        assert_eq!(
            l[1]["payload"]["content"][0]["text"],
            "the secret word is KIWI-42"
        );
        assert_eq!(l[2]["payload"]["role"], "assistant");
        assert_eq!(l[2]["payload"]["content"][0]["type"], "output_text");

        // a file of Codex's own numbers its lines: what is added goes on from the last number
        write_lines(
            &path,
            true,
            &[json!({"type": "event_msg", "ordinal": 7, "payload": {}})],
        )
        .unwrap();
        codex_add(
            home.path(),
            &id,
            &[Turn::user("and LIME-7"), Turn::agent("ok")],
        )
        .unwrap();
        let l = lines_of(&path);
        assert_eq!(l.len(), 6);
        assert_eq!(
            (l[4]["ordinal"].as_u64(), l[5]["ordinal"].as_u64()),
            (Some(8), Some(9))
        );
        assert_eq!(l[4]["payload"]["content"][0]["text"], "and LIME-7");
    }

    #[test]
    fn a_history_that_ends_on_the_user_is_closed_and_an_unwritable_engine_carries_it() {
        let home = tempfile::tempdir().unwrap();
        let turns = [Turn::user("the word is KIWI")];
        let g = give(
            home.path(),
            "/w",
            Agent::Claude,
            Agent::Pi,
            None,
            None,
            &turns,
        );
        let id = g.resume.unwrap();
        assert_eq!(g.carry, None);
        let l = lines_of(&pi_convs::find(home.path(), &id).unwrap());
        // the opening and its answer, the message, and the reply that closes it
        let roles: Vec<&str> = l[2..]
            .iter()
            .map(|e| e["message"]["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["user", "assistant", "user", "assistant"]);
        assert!(l[2]["message"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("[FEMME moved this chat here from Claude."));

        let g = give(
            home.path(),
            "/w",
            Agent::Claude,
            Agent::Antigravity,
            None,
            None,
            &turns,
        );
        assert_eq!(g.resume, None);
        assert!(g.carry.unwrap().contains("User:\nthe word is KIWI"));
        // back on an engine with what was said since: its own conversation, told so
        let g = give(
            home.path(),
            "/w",
            Agent::Pi,
            Agent::Opencode,
            Some("ses_1"),
            None,
            &turns,
        );
        assert_eq!(g.resume.as_deref(), Some("ses_1"));
        assert!(g.carry.unwrap().starts_with(
            "[FEMME: since your last message this chat went on on another engine (last: pi)."
        ));
        // nothing new to bring
        let g = give(
            home.path(),
            "/w",
            Agent::Pi,
            Agent::Claude,
            Some("abc"),
            None,
            &[],
        );
        assert_eq!(
            g,
            Given {
                resume: Some("abc".into()),
                carry: None
            }
        );
    }
}
