//! FEMME Apps: every app the user runs, wherever it runs, for the apps and for agents.
//!
//! An app is a manifest (`manifest.rs`: what a person knows about it) joined with what
//! discovery finds (`found.rs`: Dokploy, Docker, systemd, AWS; Caddy for the domains). `hosts.toml` in the manifests' folder names
//! the machines; without it nothing is looked for and no command runs anywhere.
//!
//! | who | how |
//! |---|---|
//! | an app | `Req::BoardApi` with a path under `/api/apps`: `GET /api/apps` (`?all=1` adds the ones not in use, `?fresh=1` looks again now), `GET`/`PATCH /api/apps/<id>`, `POST /api/apps/adopt` |
//! | an agent, a person | `femmed apps`, `femmed apps show <id>`, `notes`, `edit`, `new`, `adopt`, `doctor` |
//!
//! "In use" is `Found::evidence`: made or deployed in the last 30 days, or up with traffic.

mod aws;
mod caddy;
mod cli;
mod docker;
mod dokploy;
mod events;
mod found;
mod host;
mod manifest;
mod systemd;
mod traffic;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub(crate) use cli::{cli, Ask};
use found::Found;
use host::Hosts;
use manifest::Manifest;

const PREFIX: &str = "/api/apps";
/// How long what was found is answered again without looking.
const FRESH_SECS: i64 = 180;
/// How often the daemon looks (`poll`): often enough that an ask finds a fresh look kept.
const POLL: std::time::Duration = std::time::Duration::from_secs(120);
/// Below this many bytes in 30 days an app has only been asked whether it is alive.
const RX_FLOOR: u64 = 1_000_000;
/// Ids that are routes.
const ROUTES: [&str; 4] = ["adopt", "new", "events", "feed"];

/// Whether a `BoardApi` call is for the apps.
pub(crate) fn is_ours(path: &str) -> bool {
    let rest = path.strip_prefix(PREFIX);
    rest.is_some_and(|r| r.is_empty() || r.starts_with('/') || r.starts_with('?'))
}

/// The feature a call is a use of, for the usage log: a change, not a read.
pub(crate) fn feature(method: &str, path: &str) -> Option<&'static str> {
    (is_ours(path) && !method.eq_ignore_ascii_case("GET")).then_some("apps: change")
}

fn problem(status: u16, why: &str) -> (u16, String) {
    (status, json!({"error": why}).to_string())
}

/// What discovery found, when, and what it could not reach.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Snapshot {
    at: String,
    found: Vec<Found>,
    problems: Vec<String>,
}

fn cache(state: &Path) -> PathBuf {
    state.join("apps/found.json")
}

/// Puts each Dokploy app's containers into the app: what Docker says of a container is the
/// truth about whether it runs, so an app Dokploy calls deployed with no container is `down`.
/// `listed` names the hosts whose containers were read.
fn fold(found: Vec<Found>, listed: &[String]) -> Vec<Found> {
    let (mut apps, containers): (Vec<Found>, Vec<Found>) =
        found.into_iter().partition(|f| f.kind != "docker");
    let mut lone = Vec::new();
    for c in containers {
        let owner = apps
            .iter_mut()
            .find(|a| a.kind == "dokploy" && a.host == c.host && a.name == c.name);
        match owner {
            Some(a) => {
                if c.status == "up" {
                    "up".clone_into(&mut a.status);
                }
                a.rx_bytes = c.rx_bytes;
                a.mem_bytes = c.mem_bytes;
                a.services = c.services;
                a.ports = c.ports;
                a.image = c.image;
            }
            None => lone.push(c),
        }
    }
    for a in &mut apps {
        let seen = a.rx_bytes.is_some() || !a.image.is_empty();
        if a.kind == "dokploy" && a.status == "up" && !seen && listed.contains(&a.host) {
            "down".clone_into(&mut a.status);
        }
    }
    apps.extend(lone);
    apps.sort_by(|a, b| (&a.host, &a.kind, &a.name).cmp(&(&b.host, &b.kind, &b.name)));
    apps
}

/// Looks at every source of every host now.
async fn discover(hosts: &Hosts, state: &Path) -> Snapshot {
    let mut jobs = Vec::new();
    for (name, host) in &hosts.host {
        jobs.push(async move {
            // The sources of one machine are asked side by side.
            let panel = async {
                if host.dokploy.is_empty() {
                    return None;
                }
                Some(match crate::keys::get(state, &host.dokploy_key) {
                    Ok(Some(key)) => dokploy::discover(name, host, &key).await,
                    _ => Err(format!(
                        "no key {:?} in the vault (`femmed keys add`)",
                        host.dokploy_key
                    )),
                })
            };
            let containers = async {
                match host.docker {
                    Some(false) => None,
                    _ => Some(docker::discover(name, host).await),
                }
            };
            let sites = async {
                match host.caddy {
                    Some(false) => Vec::new(),
                    _ => caddy::sites(host).await,
                }
            };
            let units = async {
                match host.services {
                    Some(false) => None,
                    _ => Some(systemd::discover(name, host).await),
                }
            };
            let (panel, containers, units, sites) = tokio::join!(panel, containers, units, sites);
            let (mut found, mut problems) = (Vec::new(), Vec::new());
            let docker_read = matches!(containers, Some(Ok(_)));
            for (source, got) in [
                ("Dokploy", panel),
                ("Docker", containers),
                ("systemd", units),
            ] {
                match got {
                    Some(Ok(apps)) => found.extend(apps),
                    Some(Err(e)) => problems.push(format!("{name}: {source}: {e}")),
                    None => {}
                }
            }
            caddy::apply(&mut found, name, &sites);
            (name.clone(), found, problems, docker_read)
        });
    }
    let (per_host, (machines, aws_problems)) =
        tokio::join!(futures::future::join_all(jobs), aws::discover(&hosts.aws));
    let (mut found, mut problems, mut listed) = (machines, aws_problems, Vec::new());
    for (name, f, p, docker_read) in per_host {
        found.extend(f);
        problems.extend(p);
        if docker_read {
            listed.push(name);
        }
    }
    Snapshot {
        at: Utc::now().to_rfc3339(),
        found: fold(found, &listed),
        problems,
    }
}

/// One look at a time, across the daemon and every `femmed apps`: the lock is held until the
/// file is dropped. Nothing when it cannot be had (then the look goes on without it).
async fn turn(state: &Path) -> Option<std::fs::File> {
    let path = state.join("apps/look.lock");
    std::fs::create_dir_all(path.parent()?).ok()?;
    let file = std::fs::File::create(&path).ok()?;
    for _ in 0..300 {
        match file.try_lock() {
            Ok(()) => return Some(file),
            Err(std::fs::TryLockError::WouldBlock) => {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
            Err(std::fs::TryLockError::Error(_)) => return None,
        }
    }
    None
}

/// What a new look adds to what is kept: the events since the look before, and the day's
/// traffic.
fn log(home: &Path, state: &Path, before: Option<&Snapshot>, now: &Snapshot) {
    let (manifests, _) = manifest::load_all(&manifest::dir(home));
    let by_id = |found: &[Found]| -> BTreeMap<String, Found> {
        join(manifests.clone(), found.to_vec())
            .into_iter()
            .filter_map(|a| Some((a.id, a.found?)))
            .collect()
    };
    // A problem starts with the machine it is about (`darkosxl: …`, `aws eu-north-1: …`).
    let unread: Vec<String> = now
        .problems
        .iter()
        .filter_map(|p| p.split(": ").next())
        .map(|host| host.replacen("aws ", "aws:", 1))
        .collect();
    if let Some(before) = before {
        let happened = events::diff(&by_id(&before.found), &by_id(&now.found), &unread);
        if let Err(e) = events::append(state, &now.at, happened) {
            tracing::warn!("apps: the events were not kept: {e}");
        }
    }
    let mut usage = traffic::Usage::load(state);
    usage.sample(now.at.get(..10).unwrap_or(""), &now.found);
    if let Err(e) = usage.save(state) {
        tracing::warn!("apps: the traffic was not kept: {e}");
    }
}

/// The daemon's part: looks every two minutes, so that what happens to an app is noticed and
/// an ask finds a fresh look kept. Without a hosts file it does nothing.
pub async fn poll(home: PathBuf, state: PathBuf) {
    loop {
        if manifest::dir(&home).join("hosts.toml").exists() {
            if let Err(why) = snapshot(&home, &state, true).await {
                tracing::warn!("apps: {why}");
            }
        }
        tokio::time::sleep(POLL).await;
    }
}

/// What was found: the last look if it is fresh enough, else a new one (kept for the next ask).
async fn snapshot(home: &Path, state: &Path, fresh: bool) -> Result<Snapshot, String> {
    let Some(hosts) = Hosts::load(&manifest::dir(home))? else {
        return Ok(Snapshot {
            problems: vec![format!(
                "no {}/hosts.toml: no machine is looked at",
                manifest::dir(home).display()
            )],
            ..Snapshot::default()
        });
    };
    let kept = || -> Option<Snapshot> {
        let text = std::fs::read_to_string(cache(state)).ok()?;
        serde_json::from_str(&text).ok()
    };
    let at = |s: &Snapshot| found::time(&s.at);
    let young = |s: &Snapshot| at(s).is_some_and(|t| (Utc::now() - t).num_seconds() < FRESH_SECS);
    if !fresh {
        if let Some(kept) = kept().filter(young) {
            return Ok(kept);
        }
    }
    let asked = Utc::now();
    let _turn = turn(state).await;
    let before = kept();
    // Another look ended while this one waited for its turn: that one is fresh.
    if let Some(theirs) = before.clone().filter(|s| at(s).is_some_and(|t| t > asked)) {
        return Ok(theirs);
    }
    let now = discover(&hosts, state).await;
    let path = cache(state);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, serde_json::to_vec(&now).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
    log(home, state, before.as_ref(), &now);
    Ok(now)
}

/// One app: its manifest, what was found for it, or both.
#[derive(Debug, Clone)]
struct App {
    id: String,
    manifest: Option<Manifest>,
    found: Option<Found>,
}

/// Joins manifests with what was found. A found app with no manifest gets an id from its
/// name (Dokploy's name for it; its unique `appName` when that id is taken).
fn join(manifests: Vec<Manifest>, found: Vec<Found>) -> Vec<App> {
    let mut left: Vec<Option<Found>> = found.into_iter().map(Some).collect();
    let mut apps: Vec<App> = manifests
        .into_iter()
        .map(|m| {
            let s = &m.source;
            let hit = left.iter_mut().find(|f| {
                f.as_ref()
                    .is_some_and(|f| f.kind == s.kind && f.host == s.host && f.name == s.name)
            });
            App {
                id: m.id.clone(),
                found: hit.and_then(Option::take),
                manifest: Some(m),
            }
        })
        .collect();
    for f in left.into_iter().flatten() {
        // Dokploy's own name for an app is the one people know; elsewhere the name is the id
        // (a unit's description is its title, not its id).
        let label = match f.kind.as_str() {
            "dokploy" if !f.label.is_empty() => &f.label,
            _ => &f.name,
        };
        let mut id = manifest::slug(label);
        if id.is_empty() || apps.iter().any(|a| a.id == id) {
            id = manifest::slug(&f.name);
        }
        if id.is_empty() {
            continue;
        }
        // Two machines may carry one name tag: the second is `name-2`.
        let taken = |id: &str| apps.iter().any(|a| a.id == id);
        if taken(&id) {
            let Some(n) = (2..100).find(|n| !taken(&format!("{id}-{n}"))) else {
                continue;
            };
            id = format!("{id}-{n}");
        }
        apps.push(App {
            id,
            manifest: None,
            found: Some(f),
        });
    }
    apps.sort_by(|a, b| a.id.cmp(&b.id));
    apps
}

/// The manifest a found app starts with.
fn stub(id: &str, f: &Found) -> Manifest {
    let mut m = Manifest {
        id: id.to_owned(),
        title: f.label.clone(),
        ..Manifest::default()
    };
    m.source.kind.clone_from(&f.kind);
    m.source.host.clone_from(&f.host);
    m.source.name.clone_from(&f.name);
    m.repo.github.clone_from(&f.repo);
    if let [one] = f.services.as_slice() {
        m.admin.service.clone_from(one);
    }
    m
}

impl App {
    /// The manifest it has, or the one it would start with.
    fn manifest(&self) -> Manifest {
        match (&self.manifest, &self.found) {
            (Some(m), _) => m.clone(),
            (None, Some(f)) => stub(&self.id, f),
            (None, None) => Manifest::default(),
        }
    }

    /// The app as the apps and `--json` get it. `full` adds what only one app's page shows.
    fn json(&self, now: DateTime<Utc>, full: bool, usage: &traffic::Usage) -> Value {
        let m = self.manifest();
        let none = Found::default();
        let f = self.found.as_ref().unwrap_or(&none);
        let since = (now - chrono::Duration::days(found::WINDOW_DAYS)).format("%Y-%m-%d");
        let rx_30d = usage.received(&traffic::key(f), &since.to_string());
        // Made, deployed or up with traffic; else what it received over the 30 days.
        let evidence = f.evidence(now).or_else(|| {
            let text = format!("{} received in the last 30 days", found::bytes(rx_30d));
            (rx_30d >= RX_FLOOR).then_some(text)
        });
        let mut v = json!({
            "id": self.id, "title": m.title, "org": m.org, "group": m.group, "kind": m.kind,
            "source": m.source.kind, "where": m.source.host, "name": m.source.name,
            "project": f.project,
            "status": if self.found.is_some() { f.status.as_str() } else { "not found" },
            "in_use": evidence.is_some(), "evidence": evidence,
            "domains": f.domains, "admin_cli": m.has_admin_cli(),
            "has_manifest": self.manifest.is_some(), "has_screen": !m.screen.lib.is_empty(),
            "created": f.created, "last_deploy": f.last_deploy, "deploy_state": f.deploy_state,
            "env_vars": f.env_names.len(), "rx_bytes": f.rx_bytes, "rx_30d": rx_30d,
            "mem_bytes": f.mem_bytes,
        });
        if full {
            v["env_names"] = json!(f.env_names);
            v["repo"] = json!({"path": m.repo.path, "github": m.repo.github, "branch": f.branch});
            v["admin"] =
                json!({"cli": m.admin.cli, "where": m.admin.place, "service": m.admin.service});
            v["health"] = json!(m.health.url);
            v["notes"] = json!(m.notes.text);
            v["image"] = json!(f.image);
            v["ports"] = json!(f.ports);
            v["services"] = json!(f.services);
        }
        v
    }
}

/// Every app, and what the look could not reach.
async fn all(home: &Path, state: &Path, fresh: bool) -> Result<(Vec<App>, Snapshot), String> {
    let snap = snapshot(home, state, fresh).await?;
    let (manifests, wrong) = manifest::load_all(&manifest::dir(home));
    let mut snap_out = snap.clone();
    snap_out.problems.extend(wrong);
    Ok((join(manifests, snap.found), snap_out))
}

/// Keeps the manifests' folder under git, one commit per change, so a change can be read and
/// undone. Best effort: a machine without git still has its manifests.
async fn record(dir: &Path, what: &str) {
    let git = |args: &[&str]| {
        let mut cmd = tokio::process::Command::new("git");
        cmd.arg("-C").arg(dir).args(args);
        cmd.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        cmd
    };
    if !dir.join(".git").exists() {
        let _ = git(&["init", "-q"]).status().await;
    }
    let _ = git(&["add", "-A"]).status().await;
    let who = [
        "-c",
        "user.name=femmed",
        "-c",
        "user.email=femmed@localhost",
    ];
    let _ = git(&[&who[..], &["commit", "-q", "-m", what]].concat())
        .status()
        .await;
}

/// Answers a call.
pub(crate) async fn call(
    home: &Path,
    state: &Path,
    method: &str,
    path: &str,
    body: &str,
) -> (u16, String) {
    let (route, query) = path.split_once('?').unwrap_or((path, ""));
    let has = |flag: &str| query.split('&').any(|q| q == flag);
    let rest = route.strip_prefix(PREFIX).unwrap_or("").trim_matches('/');
    let method = method.to_ascii_uppercase();
    let dir = manifest::dir(home);
    let now = Utc::now();
    if (method.as_str(), rest) == ("GET", "events") {
        let number = |name: &str| {
            let value = query
                .split('&')
                .find_map(|q| q.strip_prefix(name)?.strip_prefix('='));
            value.and_then(|v| v.parse::<u64>().ok())
        };
        let last = number("last").map_or(usize::MAX, |n| n as usize);
        let events = events::read(state, number("since").unwrap_or(0), last);
        return (200, json!({"events": events}).to_string());
    }
    let (apps, snap) = match all(home, state, has("fresh=1")).await {
        Ok(got) => got,
        Err(why) => return problem(500, &why),
    };
    let usage = traffic::Usage::load(state);
    match (method.as_str(), rest) {
        ("GET", "") => {
            let list: Vec<Value> = apps
                .iter()
                .map(|a| a.json(now, false, &usage))
                .filter(|a| has("all=1") || a["in_use"] == true)
                .collect();
            let body = json!({"at": snap.at, "apps": list, "problems": snap.problems});
            (200, body.to_string())
        }
        ("POST", "adopt") => {
            let mut made = Vec::new();
            for a in apps.iter().filter(|a| a.manifest.is_none()) {
                if let Err(why) = manifest::save(&dir, &a.manifest()) {
                    return problem(500, &why);
                }
                made.push(a.id.clone());
            }
            if !made.is_empty() {
                record(&dir, &format!("adopt {} apps", made.len())).await;
            }
            (200, json!({"adopted": made}).to_string())
        }
        ("POST", "new") => {
            let id = serde_json::from_str::<Value>(body).unwrap_or(Value::Null)["id"]
                .as_str()
                .unwrap_or("")
                .to_owned();
            if ROUTES.contains(&id.as_str()) {
                return problem(
                    400,
                    &format!("{id} is a word of the apps' routes, not an id"),
                );
            }
            if apps.iter().any(|a| a.id == id) {
                return problem(409, &format!("there is an app {id} already"));
            }
            match manifest::save_new(&dir, &id) {
                Ok(()) => {
                    record(&dir, &format!("new {id}")).await;
                    (201, json!({"id": id}).to_string())
                }
                Err(why) => problem(400, &why),
            }
        }
        (m, id) if !id.is_empty() && !id.contains('/') => {
            let Some(app) = apps.iter().find(|a| a.id == id) else {
                return problem(
                    404,
                    &format!("no app {id} (`femmed apps --all` lists them)"),
                );
            };
            match m {
                "GET" => (200, app.json(now, true, &usage).to_string()),
                "PATCH" => {
                    let fields: Value = serde_json::from_str(body).unwrap_or(Value::Null);
                    let Some(fields) = fields.as_object().filter(|o| !o.is_empty()) else {
                        return problem(400, "the body is the fields to set, by name");
                    };
                    let mut m = app.manifest();
                    for (key, value) in fields {
                        let Some(value) = value.as_str() else {
                            return problem(400, &format!("{key}: not a string"));
                        };
                        let set = match key.as_str() {
                            "notes.append" => {
                                let text = m.notes.text.trim_end().to_owned();
                                let sep = if text.is_empty() { "" } else { "\n" };
                                m.set("notes", &format!("{text}{sep}{value}\n"))
                            }
                            key => m.set(key, value),
                        };
                        if let Err(why) = set {
                            return problem(400, &why);
                        }
                    }
                    if let Err(why) = manifest::save(&dir, &m) {
                        return problem(500, &why);
                    }
                    let keys: Vec<&str> = fields.keys().map(String::as_str).collect();
                    record(&dir, &format!("{id}: {}", keys.join(", "))).await;
                    let now_app = App {
                        id: app.id.clone(),
                        manifest: Some(m),
                        found: app.found.clone(),
                    };
                    (200, now_app.json(now, true, &usage).to_string())
                }
                _ => problem(405, "GET or PATCH"),
            }
        }
        _ => problem(404, "not an apps route"),
    }
}

#[cfg(test)]
mod tests;
