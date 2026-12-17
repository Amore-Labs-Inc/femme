//! One app's routes beyond its manifest and its environment: its page with what can be done
//! to it, its logs, its domains, and deleting it.

use super::act::{self, Who};
use super::host::{Host, Hosts};
use super::scrub::Scrubber;
use super::{dokploy, events, exec, host, problem, remove, secrets, traffic, App, What};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::path::Path;

/// What a call about one app is answered with.
pub(super) struct Cx<'a> {
    pub home: &'a Path,
    pub state: &'a Path,
    /// The manifests' folder.
    pub dir: &'a Path,
    pub hosts: &'a Hosts,
    pub who: &'a Who,
    pub now: DateTime<Utc>,
}

/// The app as its own page gets it: everything, the actions it has, and what deleting it
/// would take (nothing when FEMME does not delete it).
pub(super) fn page(cx: &Cx<'_>, app: &App) -> Value {
    let mut v = app.json(cx.now, true, &traffic::Usage::load(cx.state));
    let m = app.manifest();
    let found = app.found.as_ref();
    v["actions"] = json!(found.map_or(&[][..], |_| act::offered(&m.source.kind)));
    let own = act::own_machine();
    v["delete"] = json!(found.and_then(|f| remove::offer(cx.hosts, &m, f, own.as_deref())));
    v
}

/// The value of `name=` in a query.
fn param<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    let mut pairs = query.split('&').filter_map(|q| q.split_once('='));
    pairs.find(|(k, _)| *k == name).map(|(_, v)| v)
}

/// The app's host, and whether it is a system unit there.
fn place<'a>(cx: &'a Cx<'_>, app: &App) -> Result<(&'a Host, bool), (u16, String)> {
    let m = app.manifest();
    let host = cx.hosts.host.get(&m.source.host);
    let host = host.ok_or_else(|| {
        let why = format!(
            "{} is on {:?}, which hosts.toml does not name",
            app.id, m.source.host
        );
        (400, why)
    })?;
    Ok((host, host.system_units.contains(&m.source.name)))
}

/// The Dokploy host of the app and its key, or why it has none.
fn panel<'a>(cx: &'a Cx<'_>, app: &App) -> Result<(&'a Host, String), (u16, String)> {
    let m = app.manifest();
    if m.source.kind != "dokploy" {
        return Err((400, format!("{} is not a Dokploy app", app.id)));
    }
    let (host, _) = place(cx, app)?;
    let key = crate::keys::get(cx.state, &host.dokploy_key).ok().flatten();
    let key = key.ok_or((400, format!("no key {:?} in the vault", host.dokploy_key)))?;
    Ok((host, key))
}

/// Writes down what was done to the app, with who did it.
fn note(cx: &Cx<'_>, app: &App, kind: &str, what: &str) {
    let event = (
        app.id.clone(),
        kind.to_owned(),
        format!("{what} by {}", cx.who.name()),
    );
    if let Err(e) = events::append(cx.state, &cx.now.to_rfc3339(), vec![event]) {
        tracing::warn!("apps: a change was not written down: {e}");
    }
}

/// Looks again, so the answer and the next list show what was just done.
async fn refreshed(cx: &Cx<'_>, id: &str) -> (u16, String) {
    if let Err(why) = super::snapshot(cx.home, cx.state, true, false).await {
        return problem(500, &why);
    }
    match super::all(cx.home, cx.state, false).await {
        Ok((apps, _)) => match apps.iter().find(|a| a.id == id) {
            Some(app) => (200, page(cx, app).to_string()),
            None => problem(404, &format!("no app {id}")),
        },
        Err(why) => problem(500, &why),
    }
}

/// What `what` prints where the app runs, both streams as one text, without the secrets:
/// for a caller that takes one answer, not a stream.
pub(super) async fn output(
    cx: &Cx<'_>,
    app: &App,
    service: &str,
    what: &What,
) -> Result<String, (u16, String)> {
    let (host, system) = place(cx, app)?;
    let script = exec::script(&app.manifest(), system, service, what).map_err(|w| (400, w))?;
    // Refuses rather than show a line with a secret it could not look for.
    let secrets = exec::known_secrets(cx.state).map_err(|w| (500, w))?;
    let printed = host::run(host, &format!("{{ {script}; }} 2>&1"), b"").await;
    let printed = printed.map_err(|w| (502, w))?;
    let clean = Scrubber::all(&secrets, printed.as_bytes());
    Ok(String::from_utf8_lossy(&clean).into_owned())
}

/// `GET <id>/logs?tail=200&service=web`: the last lines, without the secrets.
async fn logs(cx: &Cx<'_>, app: &App, query: &str) -> Result<(u16, String), (u16, String)> {
    let tail = param(query, "tail").and_then(|t| t.parse::<u32>().ok());
    let what = What::Logs {
        tail: tail.unwrap_or(200).min(2000),
        since: None,
        follow: false,
    };
    let service = param(query, "service").unwrap_or("");
    let lines = output(cx, app, service, &what).await?;
    Ok((200, json!({"lines": lines}).to_string()))
}

/// `POST <id>/delete`: the user's alone (`remove.rs`).
async fn delete(cx: &Cx<'_>, app: &App, body: &str) -> Result<(u16, String), (u16, String)> {
    let asked: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let confirm = asked["confirm"].as_str().unwrap_or("");
    let volumes = asked["volumes"].as_bool().unwrap_or(false);
    let Some(found) = &app.found else {
        return Err((
            409,
            format!("{} was not found where its manifest says", app.id),
        ));
    };
    let m = app.manifest();
    let done = remove::remove(cx.hosts, cx.state, &m, found, cx.who, confirm, volumes).await?;
    note(
        cx,
        app,
        "deleted",
        if volumes {
            "with its data"
        } else {
            "its data kept"
        },
    );
    if let Err(e) = remove::set_aside(cx.dir, &app.id) {
        tracing::warn!("apps: {}'s manifest was not put aside: {e}", app.id);
    }
    super::record(cx.dir, &format!("{}: deleted", app.id)).await;
    if let Err(e) = secrets::retire(cx.state, &app.id, cx.now.timestamp_millis()) {
        tracing::warn!("apps: {}'s variables were not put aside: {e}", app.id);
    }
    if let Err(why) = super::snapshot(cx.home, cx.state, true, false).await {
        tracing::warn!("apps: no look after deleting {}: {why}", app.id);
    }
    Ok((200, json!({"done": done}).to_string()))
}

/// Whether it is a host name: letters, digits, dots and dashes, with a dot.
fn host_name(name: &str) -> bool {
    let ok = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-';
    name.contains('.') && name.len() <= 253 && name.chars().all(ok) && !name.starts_with(['.', '-'])
}

/// `POST <id>/domains` and `DELETE <id>/domains/<host>`.
async fn domains(
    cx: &Cx<'_>,
    app: &App,
    method: &str,
    tail: &[&str],
    body: &str,
) -> Result<(u16, String), (u16, String)> {
    let (host, key) = panel(cx, app)?;
    let Some(found) = &app.found else {
        return Err((
            409,
            format!("{} was not found where its manifest says", app.id),
        ));
    };
    let bad = |why: String| (502, why);
    match (method, tail) {
        ("POST", []) => {
            let asked: Value = serde_json::from_str(body).unwrap_or(Value::Null);
            let name = asked["host"].as_str().unwrap_or("").to_ascii_lowercase();
            if !host_name(&name) {
                return Err((400, format!("{name:?} is not a host name")));
            }
            let port = asked["port"].as_u64().and_then(|p| u16::try_from(p).ok());
            let m = app.manifest();
            let service = asked["service"].as_str().unwrap_or(&m.admin.service);
            if found.compose && service.is_empty() {
                let has = found.services.join(", ");
                return Err((400, format!("which service gets it? one of: {has}")));
            }
            dokploy::add_domain(host, &key, found, &name, port, service)
                .await
                .map_err(bad)?;
            note(cx, app, "domain_changed", &format!("+{name}"));
        }
        ("DELETE", [name]) => {
            if !dokploy::remove_domain(host, &key, found, name)
                .await
                .map_err(bad)?
            {
                return Err((404, format!("{} has no domain {name}", app.id)));
            }
            note(cx, app, "domain_changed", &format!("-{name}"));
        }
        _ => return Err((405, "POST a domain, or DELETE one by its name".to_owned())),
    }
    Ok(refreshed(cx, &app.id).await)
}

/// Answers `<id>/logs`, `<id>/delete` and `<id>/domains…`.
pub(super) async fn route(
    cx: &Cx<'_>,
    app: &App,
    method: &str,
    word: &str,
    tail: &[&str],
    query: &str,
    body: &str,
) -> (u16, String) {
    let got = match (method, word, tail) {
        ("GET", "logs", []) => logs(cx, app, query).await,
        ("POST", "delete", []) => delete(cx, app, body).await,
        (_, "domains", _) => domains(cx, app, method, tail, body).await,
        _ => Err((404, "not an apps route".to_owned())),
    };
    got.unwrap_or_else(|(status, why)| problem(status, &why))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_name_is_plain_and_a_query_gives_its_values() {
        assert!(host_name("shop.example.org") && host_name("a-b.io"));
        for bad in ["shop", "a b.io", "-a.io", ".a.io", "a.io/x", "a.io;rm"] {
            assert!(!host_name(bad), "{bad}");
        }
        assert_eq!(param("tail=50&service=web", "service"), Some("web"));
        assert_eq!(param("tail=50", "service"), None);
    }
}
