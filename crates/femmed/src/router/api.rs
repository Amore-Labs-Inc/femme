//! The router as the apps reach it: paths under `/api/router/` of the `BoardApi` request, which
//! every daemon already knows, so an app can ask a daemon older than itself (it is refused there,
//! and the app shows nothing).
//!
//! | call | body | answer |
//! |---|---|---|
//! | `POST /api/router/rate` | `{"sid", "turn", "rating": "good" \| "fine" \| "bad"}` | 204 |
//! | `GET /api/router/ratings?sid=<sid>` | | 200 `{"ratings": {"<turn>": "good"}}` |
//! | `POST /api/router/hint` | `{"sid": <sid or null>, "text": "<the draft>"}` | 200 `{"id", "effort", "model", "line"}`, or 204 |
//! | `POST /api/router/took` | `{"id": "<a hint's id>"}` | 204 |
//!
//! `turn` is the id of the turn's `TurnEnd` item.

use serde_json::{json, Value};

use super::{hint, turns, Effort, Settings};
use crate::daemon::Daemon;

const PREFIX: &str = "/api/router/";

/// Whether a `BoardApi` call is for the router, not for the web app.
pub(crate) fn is_ours(path: &str) -> bool {
    path.starts_with(PREFIX)
}

/// The feature a call is a use of, for the usage log: none for what the app asks by itself.
pub(crate) fn feature(method: &str, path: &str) -> Option<&'static str> {
    match (method.to_ascii_uppercase().as_str(), route(path).0) {
        ("POST", "rate") => Some("rate a turn"),
        ("POST", "took") => Some("router: suggestion taken"),
        _ => None,
    }
}

/// `/api/router/ratings?sid=x` as `("ratings", "sid=x")`.
fn route(path: &str) -> (&str, &str) {
    let rest = path.strip_prefix(PREFIX).unwrap_or_default();
    rest.split_once('?').unwrap_or((rest, ""))
}

/// Answers a call: the status and the body.
pub(crate) async fn call(d: &Daemon, method: &str, path: &str, body: &str) -> (u16, String) {
    let (what, query) = route(path);
    let asked: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let none = |status: u16| (status, String::new());
    match (method.to_ascii_uppercase().as_str(), what) {
        ("POST", "rate") => {
            let rating = serde_json::from_value(asked["rating"].clone());
            match (asked["sid"].as_str(), asked["turn"].as_str(), rating) {
                (Some(sid), Some(turn), Ok(rating)) => {
                    turns::rate(&d.cfg, sid, turn, rating);
                    none(204)
                }
                _ => none(400),
            }
        }
        ("GET", "ratings") => match query.strip_prefix("sid=") {
            Some(sid) => (
                200,
                json!({"ratings": turns::ratings(&d.cfg, sid)}).to_string(),
            ),
            None => none(400),
        },
        ("POST", "hint") => {
            let Some(text) = asked["text"].as_str() else {
                return none(400);
            };
            let session = asked["sid"]
                .as_str()
                .and_then(|sid| sid.parse().ok())
                .and_then(|sid| d.session(sid).ok());
            let before = session.as_ref().and_then(|s| hint::last(&s.id.to_string()));
            let draft = hint::Draft {
                text,
                model: session.as_ref().and_then(|s| s.model.as_deref()),
                effort: session
                    .as_ref()
                    .and_then(|s| s.effort.as_deref())
                    .and_then(Effort::parse),
                new_chat: session.is_none(),
                before: before.as_deref(),
            };
            match hint::ask(&d.cfg, &Settings::load(&d.cfg), &draft).await {
                Some(h) => (200, json!(h).to_string()),
                None => none(204),
            }
        }
        ("POST", "took") => match asked["id"].as_str() {
            Some(id) => {
                hint::took(id);
                none(204)
            }
            None => none(400),
        },
        _ => none(404),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_routers_paths_are_told_from_the_web_apps_and_only_a_persons_act_is_a_use() {
        assert!(is_ours("/api/router/hint") && !is_ours("/api/accounts"));
        assert_eq!(
            route("/api/router/ratings?sid=01AB"),
            ("ratings", "sid=01AB")
        );
        assert_eq!(route("/api/router/rate"), ("rate", ""));
        assert_eq!(feature("post", "/api/router/rate"), Some("rate a turn"));
        assert_eq!(
            feature("POST", "/api/router/took"),
            Some("router: suggestion taken")
        );
        // asked while typing, and when a chat is shown
        assert_eq!(feature("POST", "/api/router/hint"), None);
        assert_eq!(feature("GET", "/api/router/ratings?sid=x"), None);
    }
}
