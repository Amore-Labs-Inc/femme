//! Whether a turn's last words ask the user something. Such a chat is not finished: it waits for
//! an answer, and the push that tells of it says so (`asks you`, at the priority of `needs you`)
//! instead of `finished`. A question asked through the agent's question tool is known without
//! this; these are the ones written as plain text at the end of an answer.

use std::time::Duration;

use serde_json::{json, Value};

use super::{jev, Settings};
use crate::config::Config;

/// The end of the message is what is read: a question there is the one that waits.
const TAIL: usize = 1500;
/// From this probability on, the message asks. Measured on 58 made-up endings, English and Turkish:
/// all 32 that ask came out over it, and 3 of the 26 that do not (such as "let me know if anything
/// looks off").
const ASKS: f64 = 0.4;
/// Below this one it does not, for sure.
const REPORTS: f64 = 0.2;

/// How a turn ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Ending {
    /// With a report: its push can be missed.
    #[default]
    Finished,
    /// It may ask the user something: pushed as `finished`, and always sent.
    Unsure,
    /// It waits for the user's answer.
    Asks,
}

pub(crate) fn tail(said: &str) -> String {
    let skip = said.chars().count().saturating_sub(TAIL);
    said.chars().skip(skip).collect()
}

/// The probability that `said` ends by asking the user; `None` without a key or an answer.
pub(crate) async fn probability(cfg: &Config, s: &Settings, said: &str) -> Option<f64> {
    let key = jev::key(&cfg.home)?;
    let question = json!({"asks": {
        "type": "noul",
        "instructions": "The message leaves something for the user to answer, choose, allow or do: a question to the user anywhere in it (also 'want me to ...?', 'may I ...?'), a list of choices to pick from, or a request such as 'tell me when ...'. A question the message answers itself, a quoted question, or a plain report of finished work is not that.",
    }});
    let state = json!({"end_of_message": jev::redact(&tail(said))});
    let answers = jev::ask(
        &s.endpoint,
        &s.model,
        &key,
        &state,
        question,
        Duration::from_millis(s.timeout_ms),
    )
    .await
    .ok()?;
    answers["asks"]["noul"].as_f64()
}

/// How the turn that said `said` last ended.
pub(crate) async fn ending(cfg: &Config, said: &str) -> Ending {
    let s = Settings::load(cfg);
    if said.trim().is_empty() {
        return Ending::Finished;
    }
    if !s.asks || jev::key(&cfg.home).is_none() {
        return unread(said);
    }
    read(probability(cfg, &s, said).await)
}

/// The router was asked: no answer leaves it open.
fn read(p: Option<f64>) -> Ending {
    match p {
        Some(p) if p >= ASKS => Ending::Asks,
        Some(p) if p < REPORTS => Ending::Finished,
        _ => Ending::Unsure,
    }
}

/// There is no router to ask: a question mark leaves it open.
fn unread(said: &str) -> Ending {
    if tail(said).contains('?') {
        Ending::Unsure
    } else {
        Ending::Finished
    }
}

/// `femmed route asks`: `{"text": ...}` in, the probability out.
pub(crate) async fn cli(cfg: &Config, s: &Settings, asked: &Value) -> Option<String> {
    let p = probability(cfg, s, asked["text"].as_str()?).await?;
    Some(json!({"asks": p}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_end_of_a_long_message_is_read() {
        assert_eq!(tail("short"), "short");
        let long = format!("{}{}", "a".repeat(3000), "ö which one?");
        let got = tail(&long);
        assert_eq!(got.chars().count(), TAIL);
        assert!(got.ends_with("ö which one?"));
    }

    #[test]
    fn in_doubt_it_may_ask() {
        assert_eq!(read(Some(0.4)), Ending::Asks);
        assert_eq!(read(Some(0.39)), Ending::Unsure);
        assert_eq!(read(Some(0.2)), Ending::Unsure);
        assert_eq!(read(Some(0.19)), Ending::Finished);
        assert_eq!(read(None), Ending::Unsure, "no answer");
        assert_eq!(unread("Shall I push? All is green."), Ending::Unsure);
        assert_eq!(unread("All is green."), Ending::Finished);
    }

    /// Made-up endings, each with what it is and what the router answered to these instructions on
    /// 2026-12-25. Ask it again when the instructions change (`femmed route asks`).
    #[test]
    fn no_question_is_lost_and_few_reports_ask() {
        let endings: Vec<(&str, Ending)> = include_str!("asks_endings.tsv")
            .lines()
            .map(|l| {
                let mut f = l.splitn(3, '\t');
                let kind = f.next().unwrap();
                (kind, read(f.next().unwrap().parse().ok()))
            })
            .collect();
        let count = |kind, ending| endings.iter().filter(|e| **e == (kind, ending)).count();
        let of = |kind| [Ending::Asks, Ending::Unsure, Ending::Finished].map(|e| count(kind, e));
        assert_eq!(of("asks"), [32, 0, 0]);
        assert_eq!(of("reports"), [3, 3, 20]);
    }
}
