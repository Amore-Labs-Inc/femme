//! An app's environment variables, as the routes under `/api/apps/<id>/env` answer them.
//!
//! | route | what |
//! |---|---|
//! | `GET …/env` | every variable: its name, whether it is a secret, its length, its value only when it is not a secret, and whether Dokploy has it yet |
//! | `PUT …/env` | sets one: `{"name", "value"}`, or `"from_key"` (a vault key), `"from"` (`app:NAME`), `"generate"` (random bytes); `"secret"` marks it; `"deploy": false` writes it without applying |
//! | `DELETE …/env/<NAME>` | removes one |
//! | `POST …/env/undo` | puts back the values from before the last change |
//! | `POST …/env/sync` | writes what the vault changed; `{"side": "pull"}` or `"push"` first settles what changed on both sides |
//! | `POST …/env/<NAME>/reveal` | the value: only for the user, on an enrolled desktop or phone |
//! | `POST …/env/<NAME>/flag` | `{"secret": bool}`: making a secret plain is a reveal, so that too is the user's only |
//!
//! No answer but `reveal` carries a secret's value, and what is written down about a change
//! is the variable's name.

use std::path::Path;

use base64::Engine;
use serde_json::{json, Value};

use super::host::{Host, Hosts};
use super::{events, problem, secrets, sync, App, Who};

/// What a route needs to know.
pub(super) struct Ctx<'a> {
    pub state: &'a Path,
    pub hosts: &'a Hosts,
    pub who: &'a Who,
    /// Now, RFC 3339, for the events.
    pub at: String,
}

/// The host and the key of the panel that runs the app, or why its environment is not managed.
fn panel<'a>(cx: &'a Ctx<'_>, app: &App) -> Result<(&'a Host, String), String> {
    let m = app.manifest();
    if m.source.kind != "dokploy" || app.found.is_none() {
        return Err(format!(
            "{} is not a Dokploy app that was found: its environment is not managed here",
            app.id
        ));
    }
    let host = cx.hosts.host.get(&m.source.host);
    let host = host.ok_or(format!("hosts.toml does not name {:?}", m.source.host))?;
    let key = crate::keys::get(cx.state, &host.dokploy_key)
        .ok()
        .flatten()
        .ok_or(format!("no key {:?} in the vault", host.dokploy_key))?;
    Ok((host, key))
}

/// `n` random bytes as URL-safe text, for a new secret.
fn random(n: usize) -> Result<String, String> {
    let mut bytes = vec![0u8; n];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes)
        .map_err(|_| "no randomness".to_owned())?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

/// The value a `PUT` asks for, from wherever it says the value comes.
fn value_of(cx: &Ctx<'_>, asked: &Value) -> Result<String, String> {
    let io = |e: std::io::Error| e.to_string();
    if let Some(value) = asked["value"].as_str() {
        return Ok(value.to_owned());
    }
    if let Some(key) = asked["from_key"].as_str() {
        let got = crate::keys::get(cx.state, key).map_err(io)?;
        return got.ok_or(format!("no key {key} in the vault"));
    }
    if let Some(from) = asked["from"].as_str() {
        let (app, name) = from.split_once(':').ok_or("from: write app:NAME")?;
        let got = secrets::get(cx.state, app, name).map_err(io)?;
        return got.ok_or(format!("{app} has no variable {name}"));
    }
    match asked["generate"].as_u64() {
        Some(n @ 8..=256) => random(n as usize),
        Some(_) => Err("generate: between 8 and 256 bytes".to_owned()),
        None => Err("no value: give value, from_key, from or generate".to_owned()),
    }
}

/// Writes down what was done, by name.
fn note(cx: &Ctx<'_>, app: &App, kind: &str, what: String) {
    let detail = format!("{what} by {}", cx.who.name());
    let event = (app.id.clone(), kind.to_owned(), detail);
    if let Err(e) = events::append(cx.state, &cx.at, vec![event]) {
        tracing::warn!("apps: a change was not written down: {e}");
    }
}

/// Writes the vault's changes to Dokploy and says what happened, as a route's answer.
async fn push(cx: &Ctx<'_>, app: &App, deploy: bool) -> (u16, String) {
    let (host, key) = match panel(cx, app) {
        Ok(panel) => panel,
        Err(why) => return problem(400, &why),
    };
    let Some(found) = &app.found else {
        return problem(409, "not found");
    };
    match sync::push(host, &key, cx.state, &app.id, found, deploy).await {
        Ok(done) => {
            let body =
                json!({"written": done.written, "pulled": done.pulled, "applied": done.applied});
            (200, body.to_string())
        }
        // The change is in the vault and will be written by the next push.
        Err(why) => problem(
            502,
            &format!("kept in the vault, not written to Dokploy yet: {why}"),
        ),
    }
}

/// Answers a call under `/api/apps/<id>/env`; `tail` is what follows `env` in the path.
pub(super) async fn route(
    cx: &Ctx<'_>,
    app: &App,
    method: &str,
    tail: &[&str],
    query: &str,
    body: &str,
) -> (u16, String) {
    let asked: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let deploy =
        asked["deploy"].as_bool().unwrap_or(true) && !query.split('&').any(|q| q == "deploy=0");
    let io = |e: std::io::Error| problem(500, &e.to_string());
    if let Err(why) = panel(cx, app) {
        return problem(400, &why);
    }
    let id = app.id.as_str();
    match (method, tail) {
        ("GET", []) => match secrets::list(cx.state, id) {
            Ok(vars) => {
                let vars: Vec<Value> = vars
                    .iter()
                    .map(|v| {
                        json!({"name": v.name, "secret": v.secret, "len": v.len,
                               "value": v.value, "state": v.state, "has_prev": v.has_prev})
                    })
                    .collect();
                let imported = sync::imported(cx.state, id);
                (200, json!({"vars": vars, "imported": imported}).to_string())
            }
            Err(e) => io(e),
        },
        ("PUT", []) => {
            let name = asked["name"].as_str().unwrap_or("");
            if !secrets::valid_name(name) {
                return problem(400, &format!("{name:?} is not a variable's name"));
            }
            if !sync::imported(cx.state, id) {
                // The vault takes in what Dokploy has first, so this write keeps it.
                let (host, key) = match panel(cx, app) {
                    Ok(panel) => panel,
                    Err(why) => return problem(400, &why),
                };
                let Some(found) = &app.found else {
                    return problem(409, "not found");
                };
                if let Err(why) = sync::take_one(host, &key, cx.state, id, found).await {
                    return problem(502, &why);
                }
            }
            let value = match value_of(cx, &asked) {
                Ok(value) => value,
                Err(why) => return problem(400, &why),
            };
            // The environment is lines: a value with a line break has to be a quoted one.
            let quoted = value.len() >= 2 && value.starts_with('"') && value.ends_with('"');
            if value.contains('\n') && !quoted {
                return problem(400, "a value with a line break goes in double quotes");
            }
            // A generated value is a secret whatever its name says, and so is one taken from
            // the vault: a copy under a plain name would show it.
            let taken = !asked["value"].is_string();
            let secret = asked["secret"].as_bool().or(taken.then_some(true));
            if secret == Some(false) && !cx.who.is_device() {
                let is_secret = secrets::list(cx.state, id)
                    .is_ok_and(|vars| vars.iter().any(|v| v.name == name && v.secret));
                if is_secret || taken {
                    return problem(403, "making a secret plain shows it: only the user does that, on the desktop or the phone");
                }
            }
            if let Err(e) = secrets::put(cx.state, id, name, &value, secret) {
                return io(e);
            }
            note(cx, app, "env_changed", format!("set {name}"));
            push(cx, app, deploy).await
        }
        ("DELETE", [name]) => match secrets::remove(cx.state, id, name) {
            Ok(true) => {
                note(cx, app, "env_changed", format!("removed {name}"));
                push(cx, app, deploy).await
            }
            Ok(false) => problem(404, &format!("{id} has no variable {name}")),
            Err(e) => io(e),
        },
        ("POST", ["undo"]) => match secrets::undo(cx.state, id) {
            Ok(names) if names.is_empty() => problem(409, "nothing to undo"),
            Ok(names) => {
                note(
                    cx,
                    app,
                    "env_changed",
                    format!("put back {}", names.join(", ")),
                );
                push(cx, app, deploy).await
            }
            Err(e) => io(e),
        },
        ("POST", ["sync"]) => {
            if let Some(side) = asked["side"].as_str() {
                let (host, key) = match panel(cx, app) {
                    Ok(panel) => panel,
                    Err(why) => return problem(400, &why),
                };
                let Some(found) = &app.found else {
                    return problem(409, "not found");
                };
                let vault_wins = match side {
                    "push" => true,
                    "pull" => false,
                    _ => return problem(400, "side: pull or push"),
                };
                match sync::settle(host, &key, cx.state, id, found, vault_wins).await {
                    Ok(names) if !names.is_empty() => {
                        note(
                            cx,
                            app,
                            "env_changed",
                            format!("settled {} ({side})", names.join(", ")),
                        );
                    }
                    Ok(_) => {}
                    Err(why) => return problem(502, &why),
                }
            }
            push(cx, app, deploy).await
        }
        ("POST", [name, "reveal"]) => {
            if !cx.who.is_device() {
                return problem(
                    403,
                    "a value is shown only to the user, on the desktop or the phone",
                );
            }
            match secrets::get(cx.state, id, name) {
                Ok(Some(value)) => {
                    note(cx, app, "secret_revealed", (*name).to_owned());
                    (200, json!({"value": value}).to_string())
                }
                Ok(None) => problem(404, &format!("{id} has no variable {name}")),
                Err(e) => io(e),
            }
        }
        ("POST", [name, "flag"]) => {
            let Some(secret) = asked["secret"].as_bool() else {
                return problem(400, "secret: true or false");
            };
            if !secret && !cx.who.is_device() {
                return problem(403, "making a secret plain shows it: only the user does that, on the desktop or the phone");
            }
            match secrets::set_flag(cx.state, id, name, secret) {
                Ok(true) => (200, json!({"name": name, "secret": secret}).to_string()),
                Ok(false) => problem(404, &format!("{id} has no variable {name}")),
                Err(e) => io(e),
            }
        }
        _ => problem(404, "not an env route"),
    }
}

/// The app's variables as `femmed apps env run` gives them to a command: every value, for
/// this process only.
pub(super) fn all_of(state: &Path, app: &str) -> std::io::Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    for v in secrets::list(state, app)? {
        if let Some(value) = secrets::get(state, app, &v.name)? {
            out.push((v.name, value));
        }
    }
    Ok(out)
}
