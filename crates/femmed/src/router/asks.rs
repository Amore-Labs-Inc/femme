//! Whether a turn's last words ask the user something. Such a chat is not finished: it waits for
//! an answer, and the push that tells of it says so (`asks you`, at the priority of `needs you`)
//! instead of `finished`. A question asked through the agent's question tool is known without
//! this; these are the ones written as plain text at the end of an answer.

use std::time::Duration;

use femme_proto::Sid;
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

/// How many of the last lines are looked at when the router does not answer.
const LAST: usize = 10;
/// What opens a list to pick from, English and Turkish.
const PICKS: [&str; 16] = [
    "option",
    "options",
    "ways",
    "pick",
    "choose",
    "choice",
    "choices",
    "which",
    "yol",
    "hangi",
    "hangisi",
    "hangisini",
    "seç",
    "seçin",
    "seçenek",
    "seçenekler",
];

/// How a turn ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Ending {
    /// With a report: its push can be missed.
    #[default]
    Finished,
    /// It may ask the user something: pushed as `finished`, and held back less.
    Unsure,
    /// The same, by the look of it: the router did not say.
    Unread,
    /// The turn failed: pushed as `failed`, and held back less.
    Failed,
    /// It waits for the user's answer.
    Asks,
}

pub(crate) fn tail(said: &str) -> String {
    let skip = said.chars().count().saturating_sub(TAIL);
    said.chars().skip(skip).collect()
}

/// The probability that `said` ends by asking the user, or why there is none.
async fn probability(key: &str, s: &Settings, said: &str) -> Result<f64, String> {
    let question = json!({"asks": {
        "type": "noul",
        "instructions": "The message leaves something for the user to answer, choose, allow or do: a question to the user anywhere in it (also 'want me to ...?', 'may I ...?'), a list of choices to pick from, or a request such as 'tell me when ...'. A question the message answers itself, a quoted question, or a plain report of finished work is not that.",
    }});
    let state = json!({"end_of_message": jev::redact(&tail(said))});
    let answers = jev::ask(
        &s.endpoint,
        &s.model,
        key,
        &state,
        question,
        Duration::from_millis(s.timeout_ms),
    )
    .await
    .map_err(|e| e.why)?;
    answers["asks"]["noul"]
        .as_f64()
        .ok_or_else(|| "no probability in it".to_owned())
}

/// How the turn of `sid` that said `said` last ended.
pub(crate) async fn ending(cfg: &Config, sid: Sid, said: &str) -> Ending {
    let s = Settings::load(cfg);
    if said.trim().is_empty() {
        return Ending::Finished;
    }
    let p = match jev::key(&cfg.home).filter(|_| s.asks) {
        Some(key) => probability(&key, &s, said)
            .await
            .inspect_err(
                |why| tracing::warn!(%sid, %why, "the router did not say how a turn ended"),
            )
            .ok(),
        None => None,
    };
    read(p, said)
}

/// How `said` ended, by the router's `p`. Without one (no key, no answer in time) only a sign of a
/// question leaves it open: every turn would else be sent while the router is down.
fn read(p: Option<f64>, said: &str) -> Ending {
    match p {
        Some(p) if p >= ASKS => Ending::Asks,
        Some(p) if p < REPORTS => Ending::Finished,
        Some(_) => Ending::Unsure,
        None if may_ask(said) => Ending::Unread,
        None => Ending::Finished,
    }
}

/// A question mark outside code, or a list opened as one to pick from, in the last lines.
fn may_ask(said: &str) -> bool {
    // what stands between backticks, one or three, is at the odd places
    let text: Vec<&str> = said.split('`').step_by(2).collect();
    let text = text.join(" ");
    let mut last: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    last.drain(..last.len().saturating_sub(LAST));
    let picks = |l: &str| {
        let l = l.to_lowercase();
        l.split(|c: char| !c.is_alphanumeric())
            .any(|w| PICKS.contains(&w))
    };
    last.iter().any(|l| l.contains('?'))
        || last
            .windows(2)
            .any(|w| !item(w[0]) && item(w[1]) && picks(w[0]))
}

/// A line of a list: `- a`, `2. b`, `A) c`.
fn item(line: &str) -> bool {
    let first = line.split_whitespace().next().unwrap_or_default();
    let mark = first.strip_suffix(['.', ')']);
    matches!(first, "-" | "*" | "•")
        || mark.is_some_and(|m| {
            (1..=2).contains(&m.chars().count()) && m.chars().all(char::is_alphanumeric)
        })
}

/// `femmed route asks`: `{"text": ...}` in, the probability out.
pub(crate) async fn cli(cfg: &Config, s: &Settings, asked: &Value) -> Option<String> {
    let key = jev::key(&cfg.home)?;
    let p = probability(&key, s, asked["text"].as_str()?).await.ok()?;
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
        assert_eq!(read(Some(0.4), ""), Ending::Asks);
        assert_eq!(read(Some(0.39), ""), Ending::Unsure);
        assert_eq!(read(Some(0.2), ""), Ending::Unsure);
        assert_eq!(read(Some(0.19), "Why? It was full."), Ending::Finished);
    }

    #[test]
    fn without_an_answer_only_a_sign_of_a_question_may_ask() {
        for asks in [
            "Shall I push? All is green.",
            "Three ways:\n\n1. keep\n2. drop\n\nI would take 2.",
            "Seçenekler:\nA) iade\nB) yenisi",
        ] {
            assert_eq!(read(None, asks), Ending::Unread, "{asks}");
        }
        let long_ago = format!("Why did it fail?\n{}", "It was full.\n".repeat(12));
        for reports in [
            "All is green.",
            "Three changes:\n1. faster\n2. blue",
            "Always on, the optional part too:\n1. faster\n2. blue",
            "It reads `is_ok()?` now.",
            &long_ago,
        ] {
            assert_eq!(read(None, reports), Ending::Finished, "{reports}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn no_answer_says_why_and_never_the_text() {
        const ASKED: &str = "Shall I tell the reviewer?";
        let mut script = [
            (200, r#"{"answers":{"asks":{"noul":0.9}}}"#),
            (429, "you sent: Shall I tell the reviewer?"),
            (200, "the reviewer"),
        ]
        .into_iter();
        let s = Settings {
            endpoint: crate::notify::tests::stub_by(move |_, _| {
                script
                    .next()
                    .map(|(status, text)| (status, text.to_owned()))
            }),
            ..Settings::default()
        };
        assert_eq!(probability("k", &s, ASKED).await, Ok(0.9));
        for why in ["status 429 Too Many Requests", "not JSON"] {
            assert_eq!(probability("k", &s, ASKED).await, Err(why.to_owned()));
        }

        // a listener that never answers
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let s = Settings {
            endpoint: format!("http://{}/", l.local_addr().unwrap()),
            timeout_ms: 100,
            ..Settings::default()
        };
        assert_eq!(probability("k", &s, ASKED).await, Err("timeout".to_owned()));
    }

    /// Made-up endings, each with what it is and what the router answered to these instructions on
    /// 2026-12-25. Ask it again when the instructions change (`femmed route asks`).
    #[test]
    fn no_question_is_lost_and_few_reports_ask() {
        let endings: Vec<(&str, Option<f64>, String)> = include_str!("asks_endings.tsv")
            .lines()
            .map(|l| {
                let mut f = l.splitn(3, '\t');
                let (kind, p) = (f.next().unwrap(), f.next().unwrap().parse().ok());
                (kind, p, f.next().unwrap().replace("\\n", "\n"))
            })
            .collect();
        let count = |kind, ending, router: bool| {
            endings
                .iter()
                .filter(|(k, p, said)| *k == kind && read(p.filter(|_| router), said) == ending)
                .count()
        };
        let all = [Ending::Asks, Ending::Unsure, Ending::Finished];
        let of = |kind| all.map(|e| count(kind, e, true));
        assert_eq!(of("asks"), [32, 0, 0]);
        assert_eq!(of("reports"), [3, 3, 20]);
        // the router is off: the signs alone
        let all = [Ending::Asks, Ending::Unread, Ending::Finished];
        let of = |kind| all.map(|e| count(kind, e, false));
        assert_eq!(of("asks"), [0, 18, 14]);
        assert_eq!(of("reports"), [0, 5, 21]);
    }
}
