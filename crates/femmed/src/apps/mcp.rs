//! The apps as tools of `femmed mcp`, for the clients that reach FEMME that way (Claude Code on
//! a laptop, Claude desktop). They are the same questions `femmed apps` asks, and like it they
//! never answer a secret's value and never delete. A guest's server does not have them.

use super::{act, cli, Ask, What};
use serde_json::{json, Value};
use std::path::Path;

/// The tools' definitions.
pub(crate) fn tools() -> Vec<Value> {
    let id = json!({"type": "string", "description": "The app's id (from apps_list)"});
    let read = json!({"readOnlyHint": true});
    vec![
        json!({
            "name": "apps_list",
            "description": "The user's apps and servers, wherever they run: id, status, where, why each counts as in use, its domain. Lists the ones in use; all=true adds the rest.",
            "inputSchema": {"type": "object", "properties": {
                "all": {"type": "boolean", "description": "Also the apps nothing used in 30 days"},
            }},
            "annotations": read,
        }),
        json!({
            "name": "apps_show",
            "description": "One app: where it runs, its domains, repo, the names of its environment variables, its admin CLI if it has one, and the notes kept about it for whoever works on it.",
            "inputSchema": {"type": "object", "properties": {"id": id}, "required": ["id"]},
            "annotations": read,
        }),
        json!({
            "name": "apps_env",
            "description": "An app's environment variables as FEMME's vault holds them: every name, and the value only where it is not a secret.",
            "inputSchema": {"type": "object", "properties": {"id": id}, "required": ["id"]},
            "annotations": read,
        }),
        json!({
            "name": "apps_env_set",
            "description": "Set one environment variable of an app, write it to Dokploy and apply it (a restart, or a redeploy when it needs one). Give exactly one of value, from_key, from or generate; the last three set a secret without showing it.",
            "inputSchema": {"type": "object", "properties": {
                "id": id,
                "name": {"type": "string", "description": "The variable's name"},
                "value": {"type": "string", "description": "The value, for one that is not a secret"},
                "from_key": {"type": "string", "description": "Take the value of this key of FEMME's vault"},
                "from": {"type": "string", "description": "Take another app's variable: app:NAME"},
                "generate": {"type": "integer", "description": "Make a new random secret of this many bytes (8 to 256)"},
                "deploy": {"type": "boolean", "description": "false: write it without restarting the app"},
            }, "required": ["id", "name"]},
        }),
        json!({
            "name": "apps_action",
            "description": "Deploy, redeploy, restart, stop or start an app. Deploying is for Dokploy apps; the rest also work on containers, services and machines.",
            "inputSchema": {"type": "object", "properties": {
                "id": id,
                "action": {"type": "string", "enum": act::ACTIONS},
            }, "required": ["id", "action"]},
        }),
        json!({
            "name": "apps_exec",
            "description": "Run a shell line inside an app's production container (or on its host for a service) and get what it prints, with every secret FEMME holds replaced by [its name]. Waits up to a minute.",
            "inputSchema": {"type": "object", "properties": {
                "id": id,
                "command": {"type": "string", "description": "The shell line"},
                "service": {"type": "string", "description": "For a compose app: the service to go into"},
                "user": {"type": "string", "description": "The user to run as (default: root)"},
            }, "required": ["id", "command"]},
        }),
        json!({
            "name": "apps_logs",
            "description": "The last lines of an app's logs, with the secrets taken out.",
            "inputSchema": {"type": "object", "properties": {
                "id": id,
                "tail": {"type": "integer", "description": "How many lines (default 100, at most 2000)"},
                "service": {"type": "string", "description": "For a compose app: the service whose logs"},
            }, "required": ["id"]},
            "annotations": read,
        }),
    ]
}

/// Runs an apps tool; nothing when `name` is not one of them.
pub(crate) async fn call(
    home: &Path,
    state: &Path,
    name: &str,
    a: &Value,
) -> Option<Result<String, String>> {
    let text = |k: &str| a[k].as_str().unwrap_or("").to_owned();
    let id = text("id");
    let ask = match name {
        "apps_list" => Ask::List {
            all: a["all"].as_bool().unwrap_or(false),
            fresh: false,
            json: false,
        },
        "apps_show" => Ask::Show { id, json: false },
        "apps_env" => Ask::Env { id },
        "apps_env_set" => {
            let mut how = a.clone();
            if let Some(fields) = how.as_object_mut() {
                fields.remove("id");
            }
            Ask::EnvSet { id, how }
        }
        "apps_action" => {
            let asked = text("action");
            let Some(action) = act::ACTIONS.iter().find(|known| **known == asked) else {
                let known = act::ACTIONS.join(", ");
                return Some(Err(format!("action: one of {known}")));
            };
            Ask::Act { id, action }
        }
        "apps_exec" | "apps_logs" => {
            let what = match name {
                "apps_exec" => What::Exec {
                    cmd: vec![text("command")],
                    user: a["user"].as_str().map(str::to_owned),
                },
                _ => What::Logs {
                    tail: a["tail"].as_u64().unwrap_or(100).min(2000) as u32,
                    since: None,
                    follow: false,
                },
            };
            return Some(super::captured(home, state, &id, &text("service"), what).await);
        }
        _ => return None,
    };
    Some(cli(home, state, ask).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn every_tool_is_answered_and_nothing_else_is() {
        let none = std::env::temp_dir().join("femme-apps-mcp-none");
        for tool in tools() {
            let name = tool["name"].as_str().unwrap();
            assert!(name.starts_with("apps_") && tool["inputSchema"]["type"] == "object");
            // No hosts.toml: each one is taken and says so, none is passed over.
            let got = call(&none, &none, name, &json!({"id": "x", "action": "stop"})).await;
            assert!(got.is_some(), "{name}");
        }
        assert!(call(&none, &none, "list_chats", &json!({})).await.is_none());
        assert!(call(&none, &none, "apps_delete", &json!({"id": "x"}))
            .await
            .is_none());
        let bad = call(
            &none,
            &none,
            "apps_action",
            &json!({"id": "x", "action": "delete"}),
        )
        .await;
        assert!(bad.unwrap().unwrap_err().starts_with("action: one of"));
    }
}
