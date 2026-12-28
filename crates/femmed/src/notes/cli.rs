//! `femmed notes`: an agent reads the user's notes on the chat it runs in, when they speak of them.
//! It only reads, and only that chat's and its manager's: notes of other chats are not named.

use anyhow::{anyhow, bail};
use serde_json::{json, Value};

use crate::org::cli::ask;

/// The fewest characters of an id that are shown: those that are the time it was made.
const ID_SHOWN: usize = 10;

#[derive(Debug, clap::Subcommand)]
pub enum NotesCmd {
    /// One note as it is written
    Read {
        /// The start of its id, or its title
        #[arg(required = true)]
        note: Vec<String>,
    },
    /// The notes that have all the words
    Search {
        #[arg(required = true)]
        words: Vec<String>,
    },
}

pub async fn run(cmd: Option<NotesCmd>) -> anyhow::Result<String> {
    let me = crate::spawn::own_chat()
        .await
        .ok_or_else(|| anyhow!("not inside a FEMME chat: the user's notes are in the app"))?;
    let srv = crate::mcp::connect("femmed notes").await?;
    let mut path = format!("/api/notes?chat={}", me.id);
    if let Some(NotesCmd::Search { words }) = &cmd {
        path.push_str(&format!("&q={}", crate::google::enc(&words.join(" "))));
    }
    let view = ask(&srv, "GET", &path, Value::Null).await?;
    let Some(NotesCmd::Read { note }) = cmd else {
        return Ok(listed(&view));
    };
    let id = find(&view, &note.join(" "))?;
    let path = format!("/api/notes/{id}");
    let v = ask(&srv, "GET", &path, Value::Null).await?;
    Ok(v["note"]["body"].as_str().unwrap_or_default().to_owned())
}

/// The two parts of a chat's view: its own notes and its manager's.
fn parts(view: &Value) -> Vec<(&Value, &Vec<Value>)> {
    let own = view["notes"].as_array().map(|n| (&view["scope"], n));
    let theirs = &view["manager"];
    let theirs = theirs["notes"].as_array().map(|n| (&theirs["scope"], n));
    own.into_iter().chain(theirs).collect()
}

/// Enough of each id to tell it from the others.
fn short<'a>(id: &'a str, all: &[&str]) -> &'a str {
    let one = |n: &usize| all.iter().filter(|o| o.starts_with(&id[..*n])).count() < 2;
    let n = (ID_SHOWN.min(id.len())..id.len()).find(one);
    &id[..n.unwrap_or(id.len())]
}

fn word<'a>(v: &'a Value, name: &str) -> &'a str {
    v[name].as_str().unwrap_or_default()
}

fn listed(view: &Value) -> String {
    let parts = parts(view);
    let all = parts.iter().flat_map(|(_, notes)| notes.iter());
    let ids: Vec<&str> = all.map(|n| word(n, "id")).collect();
    if ids.is_empty() {
        return "no notes".to_owned();
    }
    let mut out = String::new();
    for (scope, notes) in parts {
        if notes.is_empty() {
            continue;
        }
        let scope = &view["scopes"][scope.as_str().unwrap_or_default()];
        out.push_str(&match word(scope, "kind") {
            "manager" => format!("{} (manager)\n", word(scope, "title")),
            _ => "this chat\n".to_owned(),
        });
        for n in notes {
            let title = match word(n, "title") {
                "" => "untitled",
                t => t,
            };
            out.push_str(&format!("  {}  {title}", short(word(n, "id"), &ids)));
            if n["total"] != json!(0) {
                out.push_str(&format!("  [{}/{}]", n["done"], n["total"]));
            }
            if !word(n, "snippet").is_empty() {
                out.push_str(&format!("  {}", word(n, "snippet")));
            }
            out.push('\n');
        }
    }
    out.trim_end().to_owned()
}

/// The note named by the start of its id, or by its title.
fn find(view: &Value, name: &str) -> anyhow::Result<String> {
    let parts = parts(view);
    let all: Vec<&Value> = parts.iter().flat_map(|(_, notes)| notes.iter()).collect();
    let name = name.trim().to_lowercase();
    anyhow::ensure!(!name.is_empty(), "which note?");
    let title = |n: &Value| word(n, "title").to_lowercase();
    let by_id = |n: &Value| word(n, "id").to_lowercase().starts_with(&name);
    let by_title = |n: &Value| title(n) == name;
    let by_start = |n: &Value| title(n).starts_with(&name);
    for is in [&by_id as &dyn Fn(&Value) -> bool, &by_title, &by_start] {
        let found: Vec<&&Value> = all.iter().filter(|n| is(n)).collect();
        match found[..] {
            [] => {}
            [n] => return Ok(word(n, "id").to_owned()),
            _ => bail!("{} notes go by that: use more of the id", found.len()),
        }
    }
    bail!("no note of this chat or its manager goes by that")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> Value {
        json!({
            "scope": "chat:a", "notes": [
                {"id": "01KD000000AAAA", "title": "Launch", "snippet": "ask first", "done": 1, "total": 2},
                {"id": "01KD000000AABB", "title": "", "snippet": "", "done": 0, "total": 0},
            ],
            "manager": {"scope": "org:x", "notes": [
                {"id": "01KD111111AAAA", "title": "Launch day", "snippet": "", "done": 0, "total": 0},
            ]},
            "scopes": {"chat:a": {"kind": "chat", "title": "Fix it"}, "org:x": {"kind": "manager", "title": "X"}},
        })
    }

    #[test]
    fn a_chat_reads_its_own_notes_and_its_managers_apart() {
        let shown =
            "this chat\n  01KD000000AAA  Launch  [1/2]  ask first\n  01KD000000AAB  untitled\n\
                     X (manager)\n  01KD111111  Launch day";
        assert_eq!(listed(&view()), shown);
        let none = json!({"scope": "chat:a", "notes": [], "manager": null, "scopes": {}});
        assert_eq!(listed(&none), "no notes");
    }

    #[test]
    fn a_note_goes_by_its_id_or_its_title() {
        let id = |name: &str| find(&view(), name).map_err(|e| e.to_string());
        assert_eq!(id("01kd1").as_deref(), Ok("01KD111111AAAA"));
        assert_eq!(id("launch").as_deref(), Ok("01KD000000AAAA"));
        assert_eq!(id("Launch d").as_deref(), Ok("01KD111111AAAA"));
        assert!(id("01KD").unwrap_err().starts_with("3 notes"));
        assert!(id("other").is_err() && id("").is_err());
    }
}
