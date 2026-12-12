//! What became of the user's own turns, and how the user rated them.
//!
//! `<state>/router/turns.jsonl`: one line per turn that ended, with what it ran on, how long it
//! took, what was asked (the first [`TEXT_MAX`] characters) and, when the router had read the
//! draft, how it read it ([`super::hint`]). `<state>/router/ratings.jsonl`: one line per rating,
//! the last one of a turn counts. Both stay on this machine. They are what the times in a
//! suggestion come from, and what the router learns from.

use std::collections::BTreeMap;

use femme_proto::ids::Sid;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{append, hint};
use crate::config::Config;

/// The turn log's name in the state dir.
pub(crate) const LOG: &str = "router/turns.jsonl";
/// The ratings' name in the state dir.
pub(crate) const RATINGS: &str = "router/ratings.jsonl";
/// The most characters of a request that are kept.
// ponytail: the log only grows, about 100 MB a year at 150 turns a day; rotate it when that hurts
const TEXT_MAX: usize = 2000;

/// What the user said of a turn's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Rating {
    Good,
    Fine,
    Bad,
}

/// A turn of the user's that ended.
pub(crate) struct Ended<'a> {
    pub sid: Sid,
    /// The agent's own id of the conversation: what a subagent's line in the spawn log names, so
    /// a turn's rating reaches the subagents it started.
    pub agent_sid: Option<&'a str>,
    /// The id of the turn's `TurnEnd` item: what a rating names.
    pub turn: &'a str,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    /// The `TurnEnd` item's body.
    pub end: Option<&'a str>,
    /// What the user asked, and when (unix ms).
    pub asked: Option<(&'a str, i64)>,
    /// Unix ms.
    pub now: i64,
}

pub(crate) fn ended(cfg: &Config, e: &Ended) {
    let end: Value = e
        .end
        .and_then(|body| serde_json::from_str(body).ok())
        .unwrap_or(Value::Null);
    let mut row = json!({
        "ev": "turn",
        "sid": e.sid,
        "agent": e.agent_sid,
        "turn": e.turn,
        "model": e.model,
        "effort": e.effort,
        "ms": end["duration_ms"],
        "out": end["usage"]["output"],
        "stop": end["stop"],
    });
    if let Some((text, at)) = e.asked {
        row["wall"] = json!((e.now - at).max(0));
        row["text"] = json!(text.chars().take(TEXT_MAX).collect::<String>());
        if let Some(read) = hint::read_of(text) {
            row["hint"] = read;
        }
    }
    append(cfg, LOG, row);
}

pub(crate) fn rate(cfg: &Config, sid: &str, turn: &str, rating: Rating) {
    append(
        cfg,
        RATINGS,
        json!({"ev": "rate", "sid": sid, "turn": turn, "rating": rating}),
    );
}

/// The ratings of a session's turns, by the turn's id.
pub(crate) fn ratings(cfg: &Config, sid: &str) -> BTreeMap<String, Rating> {
    let log = std::fs::read_to_string(cfg.state_path(RATINGS)).unwrap_or_default();
    ratings_in(&log, sid)
}

fn ratings_in(log: &str, sid: &str) -> BTreeMap<String, Rating> {
    log.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|row| row["sid"] == sid)
        .filter_map(|row| {
            let rating = serde_json::from_value(row["rating"].clone()).ok()?;
            Some((row["turn"].as_str()?.to_owned(), rating))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_rating_of_a_turn_counts_and_other_sessions_are_left_out() {
        let log = [
            json!({"ev": "rate", "sid": "A", "turn": "t1", "rating": "good"}),
            json!({"ev": "rate", "sid": "A", "turn": "t2", "rating": "bad"}),
            json!({"ev": "rate", "sid": "B", "turn": "t9", "rating": "fine"}),
            json!({"ev": "rate", "sid": "A", "turn": "t1", "rating": "fine"}),
            json!({"ev": "rate", "sid": "A", "turn": "t3", "rating": "superb"}),
        ]
        .map(|row| row.to_string())
        .join("\n")
            + "\nnot json";
        let got = ratings_in(&log, "A");
        assert_eq!(
            got.into_iter().collect::<Vec<_>>(),
            [
                ("t1".to_owned(), Rating::Fine),
                ("t2".to_owned(), Rating::Bad)
            ]
        );
    }

    #[test]
    fn a_turn_is_written_with_what_it_ran_on_and_what_was_asked() {
        let dir = std::env::temp_dir().join(format!("femme-turns-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = Config::load().local(dir.clone());
        let sid: Sid = "01ARZ3NDEKTSV4RRFFQ69G5FAV".parse().unwrap();
        let end = json!({"stop": "EndTurn", "duration_ms": 4000,
                         "usage": {"input": 1, "output": 250, "cache_read": 0, "cache_write": 0}})
        .to_string();
        ended(
            &cfg,
            &Ended {
                sid,
                agent_sid: Some("conv-1"),
                turn: "d7-1",
                model: Some("claude-opus-5-5"),
                effort: Some("high"),
                end: Some(&end),
                asked: Some(("fix the flaky test", 1_000)),
                now: 6_500,
            },
        );
        let text = std::fs::read_to_string(cfg.state_path(LOG)).unwrap();
        let row: Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(row["sid"], "01ARZ3NDEKTSV4RRFFQ69G5FAV");
        assert_eq!(row["turn"], "d7-1");
        assert_eq!(
            (&row["model"], &row["effort"]),
            (&json!("claude-opus-5-5"), &json!("high"))
        );
        assert_eq!(
            (&row["ms"], &row["out"], &row["wall"]),
            (&json!(4000), &json!(250), &json!(5500))
        );
        assert_eq!(row["text"], "fix the flaky test");
        assert!(row["ts"].as_u64().unwrap() > 0);
        rate(&cfg, &sid.to_string(), "d7-1", Rating::Good);
        assert_eq!(
            ratings(&cfg, &sid.to_string()).get("d7-1"),
            Some(&Rating::Good)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
