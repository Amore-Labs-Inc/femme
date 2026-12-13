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
/// From this probability on, the message asks.
const SURE: f64 = 0.7;

pub(crate) fn tail(said: &str) -> String {
    let skip = said.chars().count().saturating_sub(TAIL);
    said.chars().skip(skip).collect()
}

/// The probability that `said` ends by asking the user; `None` without a key or an answer.
pub(crate) async fn probability(cfg: &Config, s: &Settings, said: &str) -> Option<f64> {
    let key = jev::key(&cfg.home)?;
    let question = json!({"asks": {
        "type": "noul",
        "instructions": "The message ends by asking the user a question or for a decision, and the work waits for the answer. An offer of optional next steps is not that.",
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

/// Whether the turn that ended with `said` waits for the user's answer. False when the router
/// cannot say.
pub(crate) async fn asks(cfg: &Config, said: &str) -> bool {
    let s = Settings::load(cfg);
    s.asks && !said.trim().is_empty() && probability(cfg, &s, said).await.is_some_and(|p| p >= SURE)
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
}
