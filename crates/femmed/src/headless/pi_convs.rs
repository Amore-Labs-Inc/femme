//! Pi's own sessions on this machine (`~/.pi/agent/sessions/<folder>/<time>_<id>.jsonl`), the
//! counterpart of [`super::convs`] for the deepseek and inkling chats, which run on pi. Pi writes
//! one JSON object per line: a `session` header (its id and folder), then entries that each name
//! their `parentId` (a session is a tree: going back to an earlier message and answering again
//! starts a branch), of which `message` ones carry the conversation. A resumed chat goes on with
//! `pi --session-id <id>` and shows what the branch it was left on holds ([`items`]).

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use femme_agents::items::{body, AssistantMessage, Thinking, ToolCall, ToolResult, UserMessage};
use femme_proto::rpc::Conversation;
use femme_proto::state::{ItemKind, ItemStatus};
use femme_proto::Sid;
use serde_json::Value;

use super::backfill::{BACKFILL, READ_MAX};
use super::{new_item, put, Put};
use crate::daemon::{now_ms, Daemon};

/// How much of a session's start is read for its folder and first message.
const HEAD: u64 = 64 << 10;
/// A first message that stands in for a title is cut here.
const TITLE_CHARS: usize = 80;

/// Where pi keeps its sessions.
fn root(home: &Path) -> PathBuf {
    home.join(".pi/agent/sessions")
}

/// Every session file of pi's: its path and last write (ms since the epoch).
fn files(home: &Path) -> Vec<(PathBuf, i64)> {
    let Ok(dirs) = std::fs::read_dir(root(home)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for dir in dirs.flatten() {
        let Ok(inside) = std::fs::read_dir(dir.path()) else {
            continue;
        };
        for f in inside.flatten() {
            let path = f.path();
            if path.extension().is_none_or(|e| e != "jsonl") {
                continue;
            }
            let Ok(meta) = f.metadata() else {
                continue;
            };
            if !meta.is_file() || meta.len() == 0 {
                continue;
            }
            let at = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
            out.push((path, at));
        }
    }
    out
}

/// The sessions no open chat holds (`held`: their pi session ids), newest first, at most
/// `limit`. One with no message yet, or whose folder is gone, is left out: nothing to go on with.
pub(crate) fn list(home: &Path, held: &HashSet<String>, limit: usize) -> Vec<Conversation> {
    let mut files = files(home);
    files.sort_by_key(|f| std::cmp::Reverse(f.1));
    let mut out = Vec::new();
    for (path, modified) in files {
        if out.len() >= limit {
            break;
        }
        let Some((id, cwd, title)) = head(&path) else {
            continue;
        };
        if held.contains(&id) || !Path::new(&cwd).is_dir() {
            continue;
        }
        out.push(Conversation {
            uuid: id,
            cwd,
            title,
            modified,
            open: false,
        });
    }
    out
}

/// A session's id, folder and title, from the start of its file: the title is the name pi was
/// given (`session_info`), else the start of the first message typed. `None` without a message.
fn head(path: &Path) -> Option<(String, String, String)> {
    let mut buf = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(HEAD)
        .read_to_end(&mut buf)
        .ok()?;
    let (mut id, mut cwd, mut first, mut named): (_, _, Option<String>, Option<String>) =
        (None, None, None, None);
    for line in buf.split(|b| *b == b'\n') {
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            continue; // the last line of the window may be cut
        };
        match v["type"].as_str() {
            Some("session") => {
                id = v["id"].as_str().map(str::to_owned);
                cwd = v["cwd"].as_str().map(str::to_owned);
            }
            Some("session_info") => {
                named = v["name"]
                    .as_str()
                    .map(|n| n.trim().to_owned())
                    .filter(|n| !n.is_empty());
            }
            Some("message") if first.is_none() && v["message"]["role"] == "user" => {
                first = Some(cut(&text_of(&v["message"]["content"])));
            }
            _ => {}
        }
    }
    let title = named.or(first).filter(|t| !t.is_empty());
    Some((id?, cwd?, title?))
}

/// `text` on one line, cut at [`TITLE_CHARS`].
fn cut(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.char_indices().nth(TITLE_CHARS) {
        Some((at, _)) => format!("{}…", text[..at].trim_end()),
        None => text,
    }
}

/// The file of session `id`.
pub(crate) fn find(home: &Path, id: &str) -> Option<PathBuf> {
    // pi names the file `<time>_<id>.jsonl`
    let tail = format!("_{id}.jsonl");
    files(home).into_iter().map(|(p, _)| p).find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(&tail))
    })
}

/// The folder and title of session `id`, for a chat that resumes it.
pub(crate) fn about(home: &Path, id: &str) -> Option<(String, String)> {
    let (_, cwd, title) = head(&find(home, id)?)?;
    Some((cwd, title))
}

/// The model session `id` last ran on, as pi's `--model` takes it (`provider/model id`).
pub(crate) fn last_model(home: &Path, id: &str) -> Option<String> {
    let entries = read(&find(home, id)?)?;
    entries.iter().rev().find_map(|v| {
        if v["type"] != "model_change" {
            return None;
        }
        Some(format!(
            "{}/{}",
            v["provider"].as_str()?,
            v["modelId"].as_str()?
        ))
    })
}

/// A file's lines as JSON, the last [`BACKFILL`] of a big one (the line it cuts is dropped).
fn read(path: &Path) -> Option<Vec<Value>> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let cut = len > READ_MAX;
    if cut {
        f.seek(SeekFrom::Start(len - BACKFILL)).ok()?;
    }
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let lines = buf.split(|b| *b == b'\n').skip(usize::from(cut));
    Some(
        lines
            .filter_map(|l| serde_json::from_slice(l).ok())
            .collect(),
    )
}

/// What a message's `content` says as text: a string, or the `text` blocks of a list (any other
/// block, a picture, as `[image]`).
fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .map(|p| match p["type"].as_str() {
                Some("text") => p["text"].as_str().unwrap_or_default().to_owned(),
                Some("image") => "[image]".to_owned(),
                _ => String::new(),
            })
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The entries of the branch the session was left on: from the last entry back through each
/// `parentId`. A file whose chain breaks is read from the entry the break leaves.
fn branch(all: &[Value]) -> Vec<&Value> {
    let by_id: HashMap<&str, &Value> = all
        .iter()
        .filter_map(|v| Some((v["id"].as_str()?, v)))
        .filter(|(_, v)| v.get("parentId").is_some())
        .collect();
    let Some(mut at) = all.iter().rev().find(|v| v.get("parentId").is_some()) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = vec![at];
    while let Some(parent) = at["parentId"].as_str() {
        let Some(next) = by_id.get(parent) else {
            break;
        };
        if !seen.insert(parent) {
            break; // a loop
        }
        out.push(next);
        at = next;
    }
    out.reverse();
    out
}

/// When an entry happened (ms): its message's own clock, else the entry's.
fn when(v: &Value) -> i64 {
    v["message"]["timestamp"]
        .as_i64()
        .or_else(|| {
            let t = v["timestamp"].as_str()?;
            Some(
                chrono::DateTime::parse_from_rfc3339(t)
                    .ok()?
                    .timestamp_millis(),
            )
        })
        .unwrap_or_else(now_ms)
}

/// The conversation of session `id` as items of chat `sid`: what the user typed, the agent's
/// text and thinking, each tool call with its result. Ids come from pi's entry ids (`p<entry>`,
/// `p<entry>:<part>`; a result is `<call id>:result` as the driver names it), so reading it again
/// writes nothing twice.
pub(super) fn items(sid: Sid, path: &Path) -> Vec<Put> {
    let Some(all) = read(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut add = |id: String, kind: ItemKind, b: Value, at: i64| {
        out.push(Put::Done(new_item(
            sid,
            id,
            kind,
            ItemStatus::Completed,
            Some(&b),
            at,
        )));
    };
    for v in branch(&all) {
        let (Some(entry), true) = (v["id"].as_str(), v["type"] == "message") else {
            continue;
        };
        let (m, at) = (&v["message"], when(v));
        match m["role"].as_str() {
            Some("user") => {
                let text = text_of(&m["content"]);
                if !text.trim().is_empty() {
                    add(
                        format!("p{entry}"),
                        ItemKind::UserMessage,
                        body(&UserMessage { text }),
                        at,
                    );
                }
            }
            Some("assistant") => {
                for (i, part) in m["content"].as_array().into_iter().flatten().enumerate() {
                    let id = format!("p{entry}:{i}");
                    match part["type"].as_str() {
                        Some("thinking") => {
                            let text = part["thinking"].as_str().unwrap_or_default().to_owned();
                            if !text.trim().is_empty() {
                                add(id, ItemKind::Thinking, body(&Thinking { text }), at);
                            }
                        }
                        Some("text") => {
                            let text = part["text"].as_str().unwrap_or_default().to_owned();
                            if !text.trim().is_empty() {
                                add(
                                    id,
                                    ItemKind::AssistantMessage,
                                    body(&AssistantMessage { text }),
                                    at,
                                );
                            }
                        }
                        Some("toolCall") => {
                            let call = ToolCall {
                                name: part["name"].as_str().unwrap_or_default().to_owned(),
                                input: part["arguments"].clone(),
                                call_id: part["id"].as_str().unwrap_or_default().to_owned(),
                                task: None,
                            };
                            add(call.call_id.clone(), ItemKind::ToolCall, body(&call), at);
                        }
                        _ => {}
                    }
                }
            }
            Some("toolResult") => {
                let call_id = m["toolCallId"].as_str().unwrap_or_default().to_owned();
                let result = ToolResult {
                    output: text_of(&m["content"]),
                    is_error: m["isError"].as_bool().unwrap_or(false),
                    link: None,
                    call_id,
                };
                add(
                    format!("{}:result", result.call_id),
                    ItemKind::ToolResult,
                    body(&result),
                    at,
                );
            }
            _ => {} // the system prompt, shell runs the user did, anything pi adds later
        }
    }
    out
}

/// Writes the conversation of session `id` into chat `sid`: what a resumed chat shows before pi
/// adds to it. A session that cannot be read leaves the chat empty, as a new one.
pub(super) fn backfill(d: &Daemon, sid: Sid, id: &str) {
    let Some(path) = find(&d.cfg.home, id) else {
        return;
    };
    let puts = items(sid, &path);
    let r =
        d.write_items(|tx, _, published| puts.iter().try_for_each(|p| put(tx, sid, p, published)));
    if let Err(e) = r {
        tracing::warn!(%sid, %e, "the pi session's history was not stored");
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use serde_json::json;

    use super::*;

    const A: &str = "01a20e3a-d3ab-7310-a0b7-7688727031e9";
    const B: &str = "01a20e3b-0000-7000-8000-000000000002";
    const C: &str = "01a20e3c-0000-7000-8000-000000000003";

    fn session(home: &Path, id: &str, age: u64, cwd: &Path, entries: &[Value]) -> PathBuf {
        let dir = root(home).join("--work--");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("2026-11-24T15-44-26-027Z_{id}.jsonl"));
        let mut lines = vec![json!({"type": "session", "version": 3, "id": id, "cwd": cwd})];
        lines.extend(entries.iter().cloned());
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(&path, text).unwrap();
        let f = std::fs::File::options().write(true).open(&path).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(age))
            .unwrap();
        path
    }

    fn msg(id: &str, parent: Option<&str>, m: Value) -> Value {
        json!({"type": "message", "id": id, "parentId": parent, "timestamp": "2026-11-24T15:44:42.652Z", "message": m})
    }

    fn user(id: &str, parent: Option<&str>, text: &str) -> Value {
        msg(
            id,
            parent,
            json!({"role": "user", "timestamp": 1_795_535_082_644_i64,
            "content": [{"type": "text", "text": text}]}),
        )
    }

    #[test]
    fn lists_what_no_chat_holds_newest_first_by_name_or_first_message() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let work = home.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let long = "word ".repeat(40);
        session(
            home,
            A,
            300,
            &work,
            &[user("e1", None, "fix the login bug")],
        );
        session(
            home,
            B,
            10,
            &work,
            &[
                user("e1", None, &long),
                json!({"type": "session_info", "id": "e2", "parentId": "e1", "name": "  Login  "}),
            ],
        );
        session(home, C, 1, &work, &[user("e1", None, "mine already")]);
        // no message yet, and a folder that is gone
        session(home, "01a20e3d-0000-7000-8000-000000000004", 2, &work, &[]);
        session(
            home,
            "01a20e3e-0000-7000-8000-000000000005",
            3,
            &home.join("gone"),
            &[user("e1", None, "x")],
        );

        let got = list(home, &HashSet::from([C.to_owned()]), 10);
        let rows: Vec<_> = got
            .iter()
            .map(|c| (c.uuid.as_str(), c.title.as_str(), c.open))
            .collect();
        assert_eq!(rows, [(B, "Login", false), (A, "fix the login bug", false)]);
        assert!(got.iter().all(|c| c.cwd == work.display().to_string()));
        assert!(got[0].modified > got[1].modified);
        assert_eq!(list(home, &HashSet::new(), 1)[0].uuid, C);
        assert!(list(&home.join("nobody"), &HashSet::new(), 10).is_empty());
        // no name: the first message stands in for the title, cut
        session(home, B, 10, &work, &[user("e1", None, &long)]);
        let cut = format!("{}…", "word ".repeat(16).trim_end());
        assert_eq!(list(home, &HashSet::from([C.to_owned()]), 10)[0].title, cut);
    }

    #[test]
    fn the_branch_the_session_was_left_on_comes_back_as_items() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let work = home.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let call = json!({"type": "toolCall", "id": "call_1", "name": "bash", "arguments": {"command": "ls"}});
        let path = session(
            home,
            A,
            0,
            &work,
            &[
                json!({"type": "model_change", "id": "m1", "parentId": null, "provider": "opengateway", "modelId": "deepseek/v4"}),
                msg(
                    "s",
                    Some("m1"),
                    json!({"role": "system", "content": "be useful"}),
                ),
                user("u1", Some("s"), "list files"),
                msg(
                    "a1",
                    Some("u1"),
                    json!({"role": "assistant", "timestamp": 1_795_535_083_000_i64,
                    "content": [{"type": "thinking", "thinking": "ls it is"}, {"type": "text", "text": "Running ls."}, call]}),
                ),
                msg(
                    "r1",
                    Some("a1"),
                    json!({"role": "toolResult", "toolCallId": "call_1", "toolName": "bash",
                    "isError": false, "timestamp": 1_795_535_084_000_i64,
                    "content": [{"type": "text", "text": "a.txt\nb.txt"}]}),
                ),
                // an answer that was walked back from: not on the branch the session was left on
                msg(
                    "a2",
                    Some("u1"),
                    json!({"role": "assistant", "content": [{"type": "text", "text": "abandoned"}]}),
                ),
                // the branch continues from the tool result
                msg(
                    "a3",
                    Some("r1"),
                    json!({"role": "assistant", "content": [{"type": "text", "text": "Two files."}]}),
                ),
            ],
        );
        let puts = items(femme_proto::Id(1), &path);
        let got: Vec<_> = puts
            .iter()
            .map(|p| match p {
                Put::Done(i) => (i.item_id.as_str(), i.kind, i.ts),
                _ => panic!("only finished items"),
            })
            .collect();
        assert_eq!(
            got,
            [
                ("pu1", ItemKind::UserMessage, 1_795_535_082_644),
                ("pa1:0", ItemKind::Thinking, 1_795_535_083_000),
                ("pa1:1", ItemKind::AssistantMessage, 1_795_535_083_000),
                ("call_1", ItemKind::ToolCall, 1_795_535_083_000),
                ("call_1:result", ItemKind::ToolResult, 1_795_535_084_000),
                ("pa3:0", ItemKind::AssistantMessage, 1_795_535_082_652),
            ]
        );
        let Put::Done(res) = &puts[4] else {
            unreachable!()
        };
        let b: Value = serde_json::from_str(res.body.as_deref().unwrap()).unwrap();
        assert_eq!(
            (b["output"].as_str(), b["is_error"].as_bool()),
            (Some("a.txt\nb.txt"), Some(false))
        );
        assert_eq!(
            last_model(home, A).as_deref(),
            Some("opengateway/deepseek/v4")
        );
        assert_eq!(about(home, A).unwrap().1, "list files");
        assert!(
            find(home, "01a20e3a-d3ab").is_none(),
            "a prefix is not an id"
        );
    }
}
