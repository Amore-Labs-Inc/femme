//! OpenGateway's catalogue, for the `+` menu's `opengateway…`: the chat models it serves now, and
//! which of them the key on this machine may call. The catalogue is public (`/v1/models` without
//! a key lists every model); the same request with the key lists only what its plan covers.
//!
//! A gateway chat runs on pi, which starts only models its `models.json` names: listing the
//! models also writes the usable ones there, under the `opengateway` provider, so the one picked
//! starts. Entries already there are left as they are.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use femme_proto::rpc::GatewayModel;
use serde_json::{json, Value};

use crate::session::GATEWAY;

/// The usable models' entries are written here (`<home>/.pi/agent/models.json`).
const PI_MODELS: &str = ".pi/agent/models.json";
/// The window pi is told a gateway model has, at most: pi auto-compacts 16k below it.
const PI_WINDOW: u64 = 256_000;
/// Where the gateway's key is, as pi reads it: never the key itself in pi's file.
const KEY_FILE: &str = ".config/opengateway/key";

async fn list(client: &reqwest::Client, key: Option<&str>) -> Result<Value, String> {
    let mut req = client.get(format!("{GATEWAY}/v1/models"));
    if let Some(key) = key {
        req = req.bearer_auth(key);
    }
    let resp = req.send().await.map_err(|e| format!("OpenGateway: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "OpenGateway: its model list answered {}",
            resp.status()
        ));
    }
    resp.json().await.map_err(|e| format!("OpenGateway: {e}"))
}

/// The catalogue's chat models, the usable ones first: asks the gateway twice (without the key
/// and with it) and has pi know the usable ones. With no key on this machine none is usable.
pub(crate) async fn models(home: &Path) -> Result<Vec<GatewayModel>, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let key = std::fs::read_to_string(home.join(KEY_FILE))
        .map(|k| k.trim().to_owned())
        .ok()
        .filter(|k| !k.is_empty());
    let all = list(&client, None).await?;
    // a key the gateway refuses leaves the catalogue listed, with nothing usable
    let mine = match &key {
        Some(key) => list(&client, Some(key)).await.unwrap_or(Value::Null),
        None => Value::Null,
    };
    let (models, entries) = chat_models(&all, &mine);
    let file = home.join(PI_MODELS);
    let had = std::fs::read_to_string(&file)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok());
    // ponytail: a models.json that is not JSON is left alone (pi's own error says so); the chat
    // then fails to start with pi's "unknown model" instead of this overwriting a hand-kept file
    let unreadable = had.is_none() && file.exists();
    if let Some(next) = (!unreadable).then(|| pi_with(had, &entries)).flatten() {
        let text = serde_json::to_string_pretty(&next).map_err(|e| e.to_string())?;
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        // written beside it and renamed: pi never reads half a file
        let tmp = file.with_extension("json.femme");
        std::fs::write(&tmp, text + "\n")
            .and_then(|()| std::fs::rename(&tmp, &file))
            .map_err(|e| format!("{}: {e}", file.display()))?;
    }
    Ok(models)
}

/// A model of the list is one a chat can run on: served now, answering in text, over the chat
/// endpoint pi speaks (not an image, speech or embedding model).
fn is_chat(m: &Value) -> bool {
    let has = |v: &Value, s: &str| v.as_array().is_some_and(|a| a.iter().any(|x| x == s));
    m["status"] == "active"
        && has(&m["modalities"]["output"], "text")
        && has(&m["endpoints"], "chat_completions")
}

/// The chat models of the catalogue `all`, those the key's own list `mine` has first (each group
/// in the catalogue's order), and pi's `models.json` entry of each usable one.
fn chat_models(all: &Value, mine: &Value) -> (Vec<GatewayModel>, Vec<Value>) {
    let ids = |v: &Value| -> Vec<Value> { v["data"].as_array().cloned().unwrap_or_default() };
    let usable: HashSet<String> = ids(mine)
        .iter()
        .filter(|m| is_chat(m))
        .filter_map(|m| m["id"].as_str().map(str::to_owned))
        .collect();
    let mut models = Vec::new();
    let mut entries = Vec::new();
    for m in ids(all).iter().filter(|m| is_chat(m)) {
        let Some(id) = m["id"].as_str() else { continue };
        let usable = usable.contains(id);
        if usable {
            let image = m["modalities"]["input"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x == "image"));
            entries.push(json!({
                "id": id,
                "name": id.rsplit('/').next().unwrap_or(id),
                "reasoning": m["reasoning"]["supported_efforts"]
                    .as_array()
                    .is_some_and(|e| !e.is_empty()),
                "input": if image { json!(["text", "image"]) } else { json!(["text"]) },
                // pi compacts at the window less 16k: capped, a long chat stays under the
                // gateway's long-context price tier (>256K) instead of filling 1M first
                "contextWindow": m["context_window"].as_u64().unwrap_or(128_000).min(PI_WINDOW),
                "maxTokens": m["max_output_tokens"].as_u64().unwrap_or(8_192),
            }));
        }
        models.push(GatewayModel {
            id: id.to_owned(),
            usable,
        });
    }
    models.sort_by_key(|m| !m.usable); // stable: the catalogue's order within each group
    (models, entries)
}

/// pi's `models.json` (`had`, `None` for no file) with `entries` added to its `opengateway`
/// provider, which is made when there is none. `None` when nothing is to be written: every entry
/// is there already (by id; pi's own stay as they are).
fn pi_with(had: Option<Value>, entries: &[Value]) -> Option<Value> {
    let mut doc = had.unwrap_or_else(|| json!({}));
    let provider = &mut doc["providers"]["opengateway"];
    if !provider.is_object() {
        *provider = json!({
            "name": "OpenGateway",
            "baseUrl": format!("{GATEWAY}/v1"),
            "api": "openai-completions",
            "apiKey": format!("!cat ~/{KEY_FILE}"),
            "models": [],
        });
    }
    if !provider["models"].is_array() {
        provider["models"] = json!([]);
    }
    let list = provider["models"].as_array_mut()?;
    let known: HashSet<String> = list
        .iter()
        .filter_map(|m| m["id"].as_str().map(str::to_owned))
        .collect();
    let new: Vec<Value> = entries
        .iter()
        .filter(|e| e["id"].as_str().is_some_and(|id| !known.contains(id)))
        .cloned()
        .collect();
    if new.is_empty() {
        return None;
    }
    list.extend(new);
    Some(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, status: &str, out: &str, endpoint: &str) -> Value {
        json!({
            "id": id, "status": status,
            "modalities": {"input": ["text", "image"], "output": [out]},
            "endpoints": [endpoint],
            "context_window": 1000, "max_output_tokens": 100,
            "reasoning": {"supported_efforts": null},
        })
    }

    #[test]
    fn the_list_is_the_chat_models_with_the_keys_own_first() {
        let chat = |id: &str| model(id, "active", "text", "chat_completions");
        let all = json!({"data": [
            chat("openai/gpt-6"),
            model("openai/o1", "retired", "text", "chat_completions"),
            model("openai/gpt-image-2", "active", "image", "images"),
            chat("deepseek/flash"),
            chat("z-ai/glm"),
        ]});
        // the key's own list may name one the catalogue has retired: not usable
        let mine = json!({"data": [
            chat("z-ai/glm"),
            chat("deepseek/flash"),
            model("moonshotai/kimi", "deprecated", "text", "chat_completions"),
        ]});
        let (models, entries) = chat_models(&all, &mine);
        let got: Vec<(&str, bool)> = models.iter().map(|m| (m.id.as_str(), m.usable)).collect();
        let want = [
            ("deepseek/flash", true),
            ("z-ai/glm", true),
            ("openai/gpt-6", false),
        ];
        assert_eq!(got, want);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1]["id"], "z-ai/glm");
        assert_eq!(entries[1]["name"], "glm");
        assert_eq!(entries[1]["reasoning"], false);
        assert_eq!(entries[1]["contextWindow"], 1000);
        // no key, or one the gateway refused: the catalogue, nothing usable
        let (models, entries) = chat_models(&all, &Value::Null);
        assert_eq!(models.len(), 3);
        assert!(models.iter().all(|m| !m.usable) && entries.is_empty());
    }

    #[test]
    fn pi_learns_the_new_models_and_keeps_its_own() {
        let entry = |id: &str| json!({"id": id, "name": "new"});
        let had = json!({"providers": {
            "inkling": {"models": [{"id": "i"}]},
            "opengateway": {"apiKey": "!cat k", "models": [{"id": "deepseek/flash", "name": "mine"}]},
        }});
        let entries = [entry("deepseek/flash"), entry("z-ai/glm")];
        let next = pi_with(Some(had.clone()), &entries).expect("one is new");
        let models = &next["providers"]["opengateway"]["models"];
        assert_eq!(models[0], json!({"id": "deepseek/flash", "name": "mine"}));
        assert_eq!(models[1]["id"], "z-ai/glm");
        assert_eq!(models.as_array().unwrap().len(), 2);
        assert_eq!(next["providers"]["opengateway"]["apiKey"], "!cat k");
        assert_eq!(next["providers"]["inkling"], had["providers"]["inkling"]);
        // all there: nothing to write
        assert_eq!(pi_with(Some(next), &entries), None);
        // no file yet: the provider is made, its key read from the key file, never copied
        let fresh = pi_with(None, &entries[1..]).expect("made");
        let p = &fresh["providers"]["opengateway"];
        assert_eq!(p["apiKey"], "!cat ~/.config/opengateway/key");
        assert_eq!(p["baseUrl"], "https://apis.opengateway.ai/v1");
        assert_eq!(p["models"][0]["id"], "z-ai/glm");
        // nothing usable and no file: none is made
        assert_eq!(pi_with(None, &[]), None);
    }
}
