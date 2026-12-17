//! The feed: every app and what happened to them lately, in one answer that only ever gains
//! fields. It is what a FEMME app with its own screen is given (docs/femme-apps.md), so it
//! holds nothing secret: no variable, no name of one, no note.

use super::events::Event;
use super::traffic::{self, Usage};
use super::{found, App};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};

/// The feed's version: raised only if a field ever changes its meaning.
pub(super) const VERSION: u32 = 1;
/// The events a first reader (`since=0`) gets: the newest.
const FIRST: usize = 200;
/// The kinds that say what an app's status became.
const STATUS: [&str; 6] = ["up", "down", "stopped", "error", "created", "deployed"];

/// The feed after event `since`. `kept` is every event kept, oldest first.
pub(super) fn feed(
    apps: &[App],
    now: DateTime<Utc>,
    usage: &Usage,
    kept: &[Event],
    since: u64,
) -> Value {
    let month = (now - chrono::Duration::days(found::WINDOW_DAYS)).to_rfc3339();
    let list: Vec<Value> = apps
        .iter()
        .filter_map(|a| {
            // What a manifest names and no look found is left out, but for a FEMME app: its
            // manifest is all of it.
            let none = found::Found::default();
            let own = a.found.is_none() && a.manifest().source.kind == "femme";
            let f = a.found.as_ref().or(own.then_some(&none))?;
            let v = a.json(now, false, usage);
            let mine = || kept.iter().rev().filter(|e| e.app == a.id);
            let status_since = mine().find(|e| STATUS.contains(&e.kind.as_str()));
            let deploys = mine().filter(|e| e.kind == "deployed" && e.ts >= month);
            Some(json!({
                "id": a.id, "title": v["title"], "org": v["org"], "group": v["group"],
                "kind": v["kind"], "source": v["source"], "where": v["where"],
                "status": v["status"], "since": status_since.map(|e| e.ts.as_str()),
                "in_use": v["in_use"], "domains": v["domains"],
                "usage": {
                    "requests_30d": v["requests_30d"],
                    "mb_in_30d": v["rx_30d"].as_u64().unwrap_or(0) / 1_000_000,
                    "last_seen": usage.last_day(&traffic::key(f), &f.domains),
                },
                "deploy": {"last": v["last_deploy"], "state": v["deploy_state"],
                           "count_30d": deploys.count()},
                "size": {"mem_mb": v["mem_bytes"].as_u64().map(|b| b / 1_048_576),
                         "env_vars": v["env_vars"]},
                "admin_cli": v["admin_cli"], "has_screen": v["has_screen"],
            }))
        })
        .collect();
    let mut events: Vec<Value> = kept
        .iter()
        .filter(|e| e.rev > since)
        .map(|e| {
            // What was done to an app's variables names them: that stays out of the feed.
            let about_env = e.kind.starts_with("env_") || e.kind == "secret_revealed";
            let detail = if about_env { "" } else { e.detail.as_str() };
            json!({"rev": e.rev, "ts": e.ts, "app": e.app, "kind": e.kind, "detail": detail})
        })
        .collect();
    if since == 0 {
        events.drain(..events.len().saturating_sub(FIRST));
    }
    json!({
        "v": VERSION, "rev": kept.last().map_or(0, |e| e.rev), "now": now.to_rfc3339(),
        "apps": list, "events": events,
    })
}

/// Waits until the events change, `secs` at most: how a screen learns of a change within a
/// second without asking over and over.
pub(super) async fn hold(state: &std::path::Path, secs: u64) {
    let before = super::events::stamp(state);
    let until = tokio::time::Instant::now() + std::time::Duration::from_secs(secs);
    while tokio::time::Instant::now() < until && super::events::stamp(state) == before {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}
