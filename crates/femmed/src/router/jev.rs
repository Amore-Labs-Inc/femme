//! A decision model over the System One request shape (TypeSafe's Jev by default): a state and
//! typed questions go in, a choice with its probabilities or the probability of yes comes out.
//! It writes no text, and it answers in a fraction of a second, which is what lets a hook wait
//! for it.
//!
//!   POST <endpoint>
//!   Authorization: Bearer <key>
//!   {"model": "jev-latest", "state": "<JSON as a string>", "questions": {"kind": {"type": "choice", ...}}}
//!   -> {"answers": {"kind": {"type": "choice", "choice": "read", "probabilities": {"read": 0.9, ...}}}}
//!
//! The key is `TYPESAFE_API_KEY`, else `<home>/.config/typesafe/key`. Without one nothing is
//! asked and the router changes nothing.

use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

pub(crate) const ENDPOINT: &str = "https://api.typesafe.ai/v1/systemone";
pub(crate) const MODEL: &str = "jev-latest";

/// The key, trimmed, or nothing.
pub(crate) fn key(home: &Path) -> Option<String> {
    std::env::var("TYPESAFE_API_KEY")
        .ok()
        .or_else(|| std::fs::read_to_string(home.join(".config/typesafe/key")).ok())
        .map(|k| k.trim().to_owned())
        .filter(|k| !k.is_empty())
}

/// Why the model gave no answer.
#[derive(Debug)]
pub(crate) struct NoAnswer {
    /// In words, fit for a log: never what was asked or answered.
    pub why: String,
    /// The start of what it said: it may echo the state.
    said: String,
}

impl NoAnswer {
    fn new(why: impl Into<String>) -> NoAnswer {
        NoAnswer {
            why: why.into(),
            said: String::new(),
        }
    }
}

impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the decision model gave no answer: {}", self.why)?;
        if !self.said.is_empty() {
            write!(f, ": {}", self.said)?;
        }
        Ok(())
    }
}

/// A failed request in words.
fn why(e: &reqwest::Error) -> &'static str {
    if e.is_timeout() {
        "timeout"
    } else if e.is_connect() {
        "no connection"
    } else {
        "the connection broke"
    }
}

/// The model's answers to `questions` about `state`, under the questions' names.
pub(crate) async fn ask(
    endpoint: &str,
    model: &str,
    key: &str,
    state: &Value,
    questions: Value,
    timeout: Duration,
) -> Result<Value, NoAnswer> {
    let http = reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| NoAnswer::new(e.to_string()))?;
    let body = json!({"model": model, "state": state.to_string(), "questions": questions});
    let res = http
        .post(endpoint)
        .bearer_auth(key)
        .json(&body)
        .send()
        .await
        .map_err(|e| NoAnswer::new(why(&e)))?;
    let status = res.status();
    let text = res.text().await.map_err(|e| NoAnswer::new(why(&e)))?;
    if !status.is_success() {
        return Err(NoAnswer {
            why: format!("status {status}"),
            said: text.chars().take(120).collect(),
        });
    }
    let mut v: Value = serde_json::from_str(&text).map_err(|_| NoAnswer::new("not JSON"))?;
    match v["answers"].take() {
        a @ Value::Object(_) => Ok(a),
        _ => Err(NoAnswer::new("no answers in it")),
    }
}

/// `text` with what looks like a credential replaced: `NAME_KEY=value` style pairs, bearer tokens,
/// the well-known key prefixes and long random-looking words. Pattern matching, not a guarantee.
pub(crate) fn redact(text: &str) -> String {
    const PREFIXES: [&str; 8] = [
        "sk-",
        "ghp_",
        "github_pat_",
        "AKIA",
        "xoxb-",
        "xoxp-",
        "AIza",
        "eyJ",
    ];
    const NAMES: [&str; 6] = ["key", "token", "secret", "password", "passwd", "auth"];
    let wordy = |c: char| c.is_ascii_alphanumeric() || "+/_=-.".contains(c);
    let secret = |w: &str| {
        let w = w.trim_matches(|c: char| !wordy(c));
        let known = w.len() >= 20 && PREFIXES.iter().any(|p| w.starts_with(p));
        // A path, a dotted name or a sentence fragment is not a key.
        let random = w.len() >= 32
            && w.chars()
                .all(|c| c.is_ascii_alphanumeric() || "+_=-".contains(c))
            && w.chars().any(|c| c.is_ascii_digit())
            && w.chars().any(|c| c.is_ascii_alphabetic());
        known || random
    };
    let mut out = String::with_capacity(text.len());
    let mut after_bearer = false;
    for piece in text.split_inclusive(char::is_whitespace) {
        let word = piece.trim_end();
        let tail = &piece[word.len()..];
        let named = word.split_once(['=', ':']).filter(|(name, value)| {
            let name = name.to_ascii_lowercase();
            value.len() >= 8 && NAMES.iter().any(|n| name.ends_with(n))
        });
        if let Some((name, _)) = named {
            out.push_str(name);
            out.push_str("=[redacted]");
        } else if (after_bearer && word.len() >= 16) || secret(word) {
            out.push_str("[redacted]");
        } else {
            out.push_str(word);
        }
        out.push_str(tail);
        after_bearer = word.eq_ignore_ascii_case("bearer");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_are_replaced_and_ordinary_text_is_kept() {
        let said =
            "deploy with API_KEY=abcdef123456 and Authorization: Bearer abcdefghijklmnop1234 to \
                    crates/femmed/src/router/jev.rs then ghp_abcdefghijklmnopqrstuvwxyz0123 and \
                    9f8e7d6c5b4a39281706f5e4d3c2b1a09f8e7d6c";
        let got = redact(said);
        assert!(!got.contains("abcdef123456"), "{got}");
        assert!(!got.contains("abcdefghijklmnop1234"), "{got}");
        assert!(!got.contains("ghp_"), "{got}");
        assert!(!got.contains("9f8e7d6c"), "{got}");
        assert!(got.contains("crates/femmed/src/router/jev.rs"), "{got}");
        assert!(got.contains("API_KEY=[redacted]"), "{got}");
        assert_eq!(
            redact("find where the token is refreshed\nin auth.rs"),
            "find where the token is refreshed\nin auth.rs"
        );
    }
}
