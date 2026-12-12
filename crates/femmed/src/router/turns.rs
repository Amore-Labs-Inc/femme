//! What became of the user's own turns, and how the user rated them.
//!
//! `<state>/router/turns.jsonl`: one line per turn that ended, with what it ran on, how long it
//! took, what was asked (the first [`TEXT_MAX`] characters) and, when the router had read the
//! draft, how it read it ([`super::hint`]). `<state>/router/ratings.jsonl`: one line per rating,
//! the last one of a turn counts. Both stay on this machine. They are what the times in a
//! suggestion come from, and what the router learns from.

use std::collections::{BTreeMap, VecDeque};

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

/// A message the user sent, and what the chat ran on at that moment: an `/effort` sent right
/// after it (to switch back once the turn ends) is on the session's row long before the turn is
/// over.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Request {
    pub text: String,
    /// When it was sent (unix ms); unknown for a message only seen echoed.
    pub at: Option<i64>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// Which message each turn answers. The daemon sees a message twice: when it sends it, and when
/// the agent echoes it as its turn opens. A turn belongs to the first message echoed since the
/// turn before ended; the ones sent are only looked up for when, and on what, they went out.
#[derive(Debug, Default)]
pub(crate) struct Asked {
    /// The messages sent and not yet answered, oldest first.
    sent: VecDeque<Request>,
    /// What opened the turn that runs.
    opener: Option<String>,
}

/// The sent messages kept waiting for their turn: more are a chat that never answers.
const WAITING: usize = 32;

fn is_command(text: &str) -> bool {
    text.trim_start().starts_with('/')
}

impl Asked {
    pub(crate) fn sent(&mut self, request: Request) {
        if is_command(&request.text) {
            return;
        }
        self.sent.push_back(request);
        while self.sent.len() > WAITING {
            self.sent.pop_front();
        }
    }

    /// The agent echoed a message of the user's. A message sent into a running turn does not
    /// become its opener; one after a command does, since not every command ends a turn.
    pub(crate) fn echoed(&mut self, text: &str) {
        if self.opener.as_deref().is_none_or(is_command) {
            self.opener = Some(text.to_owned());
        }
    }

    /// A turn ended: the message it answered. `None` for a command's own turn and when nothing
    /// is known of the message.
    pub(crate) fn ended(&mut self) -> Option<Request> {
        let Some(opener) = self.opener.take() else {
            return self.sent.pop_front();
        };
        if is_command(&opener) {
            return None;
        }
        // an echo cut to a preview still names its message
        let same = |sent: &str| {
            let (sent, echo) = (sent.trim(), opener.trim());
            sent == echo || (echo.len() >= 256 && sent.starts_with(echo))
        };
        match self.sent.iter().position(|r| same(&r.text)) {
            // what was sent before it never got a turn of its own
            Some(at) => self.sent.drain(..=at).next_back(),
            None => Some(Request {
                text: opener,
                at: None,
                model: None,
                effort: None,
            }),
        }
    }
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
    /// What the user asked.
    pub text: Option<&'a str>,
    /// When it was sent (unix ms).
    pub asked_at: Option<i64>,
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
    if let Some(at) = e.asked_at {
        row["wall"] = json!((e.now - at).max(0));
    }
    if let Some(text) = e.text {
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

    fn request(text: &str, at: i64, effort: &str) -> Request {
        Request {
            text: text.to_owned(),
            at: Some(at),
            model: Some("claude-opus-5-5".to_owned()),
            effort: Some(effort.to_owned()),
        }
    }

    #[test]
    fn a_turn_answers_the_message_that_opened_it_not_the_last_one_sent() {
        // a suggestion taken: `/effort medium`, the message, `/effort max`, all sent before the
        // first of the three turns ends
        let mut asked = Asked::default();
        asked.sent(request("/effort medium", 1, "max"));
        asked.sent(request("where is it set", 2, "medium"));
        asked.sent(request("/effort max", 3, "medium"));
        asked.echoed("/effort medium");
        assert_eq!(asked.ended(), None, "the command's own turn");
        asked.echoed("where is it set");
        assert_eq!(asked.ended(), Some(request("where is it set", 2, "medium")));
        asked.echoed("/effort max");
        assert_eq!(asked.ended(), None);
        // an agent whose commands end no turn: the message after one still opens its turn
        asked.sent(request("and now this", 4, "max"));
        asked.echoed("/effort high");
        asked.echoed("and now this");
        assert_eq!(asked.ended(), Some(request("and now this", 4, "max")));
    }

    #[test]
    fn a_message_sent_into_a_running_turn_does_not_take_it_over() {
        let mut asked = Asked::default();
        asked.sent(request("fix the test", 1, "high"));
        asked.echoed("fix the test");
        asked.sent(request("also the docs", 2, "high"));
        asked.echoed("also the docs");
        assert_eq!(asked.ended(), Some(request("fix the test", 1, "high")));
        // no echo of its own left: the oldest one still waiting
        assert_eq!(asked.ended(), Some(request("also the docs", 2, "high")));
        assert_eq!(asked.ended(), None);
        // a message the daemon never sent itself (held over a restart) is known by its echo
        asked.echoed("from before");
        let got = asked.ended().unwrap();
        assert_eq!(
            (got.text.as_str(), got.at, got.effort),
            ("from before", None, None)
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
                text: Some("fix the flaky test"),
                asked_at: Some(1_000),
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
