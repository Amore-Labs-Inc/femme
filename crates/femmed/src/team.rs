//! The Exposure team board (`exposureai.org/team`), for the apps and for agents.
//!
//! Exposure answers its board's JSON routes to an admin API key (`Authorization: Bearer
//! exp_admin_…`, minted at `/admin/settings`), acting as the person the key was issued to. The
//! key is `EXPOSURE_API_KEY`, else `<home>/.config/exposure/key`; it stays on this machine: an
//! app asks the daemon, and the daemon asks Exposure.
//!
//! | who | how |
//! |---|---|
//! | an app | `Req::BoardApi` with a path under `/api/team/`: `/api/team/tasks` is Exposure's `/team/api/tasks`, same method, body and answer |
//! | an agent, a person | `femmed team`, `femmed team add`, `femmed team set` |
//!
//! Without a key every call answers 503 with what to do about it.

use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

const PREFIX: &str = "/api/team/";
const EXPOSURE: &str = "https://exposureai.org/team/api/";
const WAIT: Duration = Duration::from_secs(20);

/// Whether a `BoardApi` call is for the team board.
pub(crate) fn is_ours(path: &str) -> bool {
    path.starts_with(PREFIX)
}

/// The feature a call is a use of, for the usage log: a change, not a read.
pub(crate) fn feature(method: &str, path: &str) -> Option<&'static str> {
    (is_ours(path) && !method.eq_ignore_ascii_case("GET")).then_some("team board: change")
}

/// The key, trimmed, or nothing.
fn key(home: &Path) -> Option<String> {
    std::env::var("EXPOSURE_API_KEY")
        .ok()
        .or_else(|| std::fs::read_to_string(home.join(".config/exposure/key")).ok())
        .map(|k| k.trim().to_owned())
        .filter(|k| !k.is_empty())
}

/// Where Exposure's board routes are (`EXPOSURE_TEAM_URL` names another place, for a test).
fn base() -> String {
    std::env::var("EXPOSURE_TEAM_URL").unwrap_or_else(|_| EXPOSURE.to_owned())
}

/// Exposure's address for an app's `path`, or nothing for a path that is not a plain route of
/// the board: only what a task or category route is made of, and no way out of `/team/api/`.
fn target(base: &str, path: &str) -> Option<String> {
    let rest = path.strip_prefix(PREFIX)?;
    let plain = |c: char| c.is_ascii_alphanumeric() || "/-_?=&".contains(c);
    (!rest.is_empty() && rest.chars().all(plain) && !rest.starts_with('/'))
        .then(|| format!("{base}{rest}"))
}

fn problem(status: u16, why: &str) -> (u16, String) {
    (status, json!({"error": why}).to_string())
}

/// Answers a call with Exposure's own status and body.
pub(crate) async fn call(home: &Path, method: &str, path: &str, body: &str) -> (u16, String) {
    let Some(url) = target(&base(), path) else {
        return problem(404, "not a team board route");
    };
    let Ok(method) = reqwest::Method::from_bytes(method.to_ascii_uppercase().as_bytes()) else {
        return problem(400, "not a method");
    };
    let Some(key) = key(home) else {
        return problem(
            503,
            "no Exposure key on this machine: mint one at exposureai.org/admin/settings and \
             save it as ~/.config/exposure/key",
        );
    };
    let http = match reqwest::Client::builder().timeout(WAIT).build() {
        Ok(http) => http,
        Err(e) => return problem(502, &e.to_string()),
    };
    let mut ask = http.request(method, url).bearer_auth(key);
    if !body.is_empty() {
        ask = ask
            .header("content-type", "application/json")
            .body(body.to_owned());
    }
    match ask.send().await {
        Ok(res) => {
            let status = res.status().as_u16();
            (status, res.text().await.unwrap_or_default())
        }
        Err(e) => problem(502, &format!("cannot reach Exposure: {e}")),
    }
}

/// A call's JSON, or why there is none (Exposure's own `error` when it gave one).
async fn json_of(home: &Path, method: &str, path: &str, body: &Value) -> Result<Value, String> {
    let body = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    let (status, text) = call(home, method, &format!("{PREFIX}{path}"), &body).await;
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if (200..300).contains(&status) {
        Ok(v)
    } else {
        let why = v["error"].as_str().unwrap_or("no reason given");
        Err(format!("the team board answered {status}: {why}"))
    }
}

/// One task as a line: the start of its id, its status, whose it is, when it is due, its title.
fn line(task: &Value) -> String {
    let s = |k: &str| task[k].as_str().unwrap_or("");
    let id: String = s("id").chars().take(8).collect();
    let due = match s("due_date") {
        "" => "no date",
        d => d,
    };
    format!(
        "{id}  {:<11}  {:<5}  {due:<10}  {}",
        s("status"),
        s("assignee"),
        s("title")
    )
}

/// The board as text: open tasks first, by person; `all` adds the done ones.
fn listing(board: &Value, all: bool) -> String {
    let empty = Vec::new();
    let tasks = board["tasks"].as_array().unwrap_or(&empty);
    let mut lines: Vec<String> = tasks
        .iter()
        .filter(|t| all || t["status"] != "done")
        .map(line)
        .collect();
    if lines.is_empty() {
        lines.push("no open tasks".to_owned());
    }
    let me = board["me"]["key"].as_str().unwrap_or("?");
    format!("you are {me}\n{}", lines.join("\n"))
}

/// The task whose id starts with `id`: the full id, or why it is not one task.
fn find(board: &Value, id: &str) -> Result<String, String> {
    let empty = Vec::new();
    let hits: Vec<&str> = board["tasks"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .filter_map(|t| t["id"].as_str())
        .filter(|full| full.starts_with(id))
        .collect();
    match hits.as_slice() {
        [one] => Ok((*one).to_owned()),
        [] => Err(format!("no task's id starts with {id}")),
        _ => Err(format!("{} tasks' ids start with {id}", hits.len())),
    }
}

/// What `femmed team` was asked to do.
pub(crate) enum Ask {
    List { all: bool },
    Add { title: String, fields: Value },
    Set { id: String, fields: Value },
}

/// `femmed team …`: does it and says what the board now holds.
pub(crate) async fn cli(home: &Path, ask: Ask) -> Result<String, String> {
    let board = json_of(home, "GET", "tasks", &Value::Null).await?;
    match ask {
        Ask::List { all } => Ok(listing(&board, all)),
        Ask::Add { title, mut fields } => {
            fields["title"] = json!(title);
            if fields["assignee"].is_null() {
                fields["assignee"] = board["me"]["key"].clone();
            }
            let made = json_of(home, "POST", "tasks", &fields).await?;
            Ok(format!("added\n{}", line(&made["task"])))
        }
        Ask::Set { id, fields } => {
            let id = find(&board, &id)?;
            let now = json_of(home, "PATCH", &format!("tasks/{id}"), &fields).await?;
            Ok(format!("changed\n{}", line(&now["task"])))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_apps_path_becomes_exposures_and_nothing_leaves_the_boards_routes() {
        let to = |p| target("https://x/team/api/", p);
        assert_eq!(
            to("/api/team/tasks"),
            Some("https://x/team/api/tasks".to_owned())
        );
        assert_eq!(
            to("/api/team/tasks/0a1b-2c/comments"),
            Some("https://x/team/api/tasks/0a1b-2c/comments".to_owned())
        );
        for bad in [
            "/api/team/",
            "/api/team/../admin/api-keys",
            "/api/team//evil.example/x",
            "/api/team/tasks#x",
            "/api/accounts",
        ] {
            assert_eq!(to(bad), None, "{bad}");
        }
        assert!(is_ours("/api/team/tasks") && !is_ours("/api/router/hint"));
        assert_eq!(feature("GET", "/api/team/tasks"), None);
        assert_eq!(
            feature("patch", "/api/team/tasks/1"),
            Some("team board: change")
        );
    }

    #[test]
    fn the_board_is_listed_open_first_and_a_task_is_found_by_the_start_of_its_id() {
        let board = json!({"me": {"key": "cem"}, "tasks": [
            {"id": "aaaa1111-0", "title": "Pricing page", "assignee": "cem", "status": "in_progress", "due_date": "2026-12-16"},
            {"id": "aaaa2222-0", "title": "Old", "assignee": "dora", "status": "done", "due_date": null},
        ]});
        let open = listing(&board, false);
        assert!(
            open.starts_with("you are cem\naaaa1111  in_progress  cem    2026-12-16  Pricing page")
        );
        assert!(!open.contains("Old") && listing(&board, true).contains("no date     Old"));
        assert_eq!(find(&board, "aaaa2"), Ok("aaaa2222-0".to_owned()));
        assert!(find(&board, "aaaa").is_err() && find(&board, "zz").is_err());
    }
}
