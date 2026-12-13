//! A suggestion for the message the user is writing: the fastest setting that should still do.
//!
//! The draft goes to the decision model with the questions a subagent's brief gets
//! ([`super::questions`]). In a running chat only a lower effort is ever suggested: a change of
//! model there makes the next call read the whole conversation again. A chat not started yet may
//! also be offered the small model, for finding and fetching. Nothing is applied here: the app
//! shows the line and the user takes it or not.
//!
//! How each draft was read is remembered until its turn ends ([`read_of`]), so the turn log
//! carries it; the times in the line come from that log ([`times`]).

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{jev, name, questions, turns, Effort, Kind, Reading, Settings, BRIEF_MAX};
use crate::config::Config;

/// The drafts whose reading is kept for the turn log.
const REMEMBERED: usize = 64;
/// The fewest past turns a time in the line is made of.
const ENOUGH: usize = 8;

/// A draft, and the chat it is written in.
pub(crate) struct Draft<'a> {
    pub text: &'a str,
    pub model: Option<&'a str>,
    pub effort: Option<Effort>,
    /// The chat has not started: its model can still be chosen freely.
    pub new_chat: bool,
    /// What the agent last said in the chat: "do it" is read against what "it" is.
    pub before: Option<&'a str>,
}

/// What the app shows and, when the user takes it, applies.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Hint {
    pub id: String,
    pub effort: Option<Effort>,
    pub model: Option<&'static str>,
    pub line: String,
}

struct Kept {
    key: String,
    /// What goes into the turn's line of the log.
    read: Value,
}

static KEPT: Mutex<VecDeque<Kept>> = Mutex::new(VecDeque::new());

/// The end of each chat's last answer, by session id, since this daemon started.
// ponytail: one short string a chat, never dropped; evict closed chats if the daemon's memory matters
static LAST: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// The chat `sid` ended a turn with `said`.
pub(crate) fn said(sid: &str, said: &str) {
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    last.insert(sid.to_owned(), super::asks::tail(said));
}

/// The end of what the chat `sid` last said, if it ended a turn since the daemon started.
pub(crate) fn last(sid: &str) -> Option<String> {
    let last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    last.get(sid).cloned()
}

fn key_of(text: &str) -> String {
    Sha256::digest(text.trim().as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn keep(key: String, read: Value) {
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|k| k.key != key);
    kept.push_back(Kept { key, read });
    while kept.len() > REMEMBERED {
        kept.pop_front();
    }
}

/// How the router read the request `text` while it was a draft, if it did: its reading, what it
/// suggested, and whether the user took it.
pub(crate) fn read_of(text: &str) -> Option<Value> {
    let key = key_of(text);
    let kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    kept.iter().find(|k| k.key == key).map(|k| k.read.clone())
}

/// The user sent the message with the suggestion `id` taken.
pub(crate) fn took(id: &str) {
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = kept.iter_mut().find(|k| k.key == id) {
        k.read["took"] = json!(true);
    }
}

/// What to suggest for a draft read as `read`: nothing for hard work or when the chat already
/// runs at that effort or lower.
pub(crate) fn pick(
    d: &Draft,
    read: &Reading,
    sure: f64,
) -> Option<(Option<Effort>, Option<&'static str>)> {
    if read.kind == Kind::Hard || read.effort == Effort::Max {
        return None;
    }
    // Never below medium. The model reads half of the user's past messages as low, and a
    // quarter of those turned into real work; nothing yet says low is enough for them.
    let enough = read.effort.max(Effort::Medium);
    let effort = match d.effort {
        Some(own) if enough < own => Some(enough),
        Some(_) => None,
        None => Some(enough),
    };
    let model = Some(super::model_for(read, sure)).filter(|m| d.new_chat && *m == "haiku");
    (effort.is_some() || model.is_some()).then_some((effort, model))
}

/// `claude-opus-5-5[1m]` as `opus`: turns are compared within a model, whatever its version.
fn family(model: &str) -> &str {
    ["haiku", "sonnet", "opus", "fable"]
        .into_iter()
        .find(|name| model.contains(name))
        .unwrap_or(model)
}

/// The quarter, the middle and the three-quarter mark of how long some turns took, in ms.
pub(crate) type Spread = (u64, u64, u64);

/// How long past turns took that were read as `read` and ran on `model`, by the effort they ran
/// at, for the efforts with at least [`ENOUGH`] turns.
pub(crate) fn times(log: &str, model: &str, read: Effort) -> BTreeMap<String, Spread> {
    let read = name(&read);
    let mut by_effort: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for row in log
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        let same = row["hint"]["read"] == read.as_str()
            && row["model"]
                .as_str()
                .is_some_and(|m| family(m) == family(model));
        if let (true, Some(effort), Some(wall)) =
            (same, row["effort"].as_str(), row["wall"].as_u64())
        {
            by_effort.entry(effort.to_owned()).or_default().push(wall);
        }
    }
    by_effort
        .into_iter()
        .filter(|(_, walls)| walls.len() >= ENOUGH)
        .map(|(effort, mut walls)| {
            walls.sort_unstable();
            let at = |quarter: usize| walls[walls.len() * quarter / 4];
            (effort, (at(1), at(2), at(3)))
        })
        .collect()
}

/// `20 s`, `3 min`.
fn span(ms: u64) -> String {
    let s = (ms + 500) / 1000;
    if s < 90 {
        format!("{} s", s.max(1))
    } else {
        format!("{} min", (s + 30) / 60)
    }
}

/// `10 to 45 s`, `40 s to 3 min`: where the middle half of the turns ended.
fn range((low, _, high): Spread) -> String {
    let (low, high) = (span(low), span(high));
    match (low.rsplit_once(' '), high.rsplit_once(' ')) {
        _ if low == high => low,
        (Some((a, unit)), Some((_, same))) if unit == same => format!("{a} to {high}"),
        _ => format!("{low} to {high}"),
    }
}

/// The line the app shows: `medium should do: 10 to 45 s, high takes 20 s to 2 min`. No times
/// when the log has too few such turns, or says the suggested effort was the slower one.
pub(crate) fn line(
    effort: Option<Effort>,
    model: Option<&str>,
    own: Option<Effort>,
    times: &BTreeMap<String, Spread>,
) -> String {
    let what = match (model, effort) {
        (Some(m), Some(e)) => format!("{m} at {} should do", name(&e)),
        (Some(m), None) => format!("{m} should do"),
        (None, Some(e)) => format!("{} should do", name(&e)),
        (None, None) => String::new(),
    };
    // a time only says something within one model: none when the model would change too
    let time = |e: Option<Effort>| {
        e.filter(|_| model.is_none())
            .and_then(|e| times.get(&name(&e)).copied())
    };
    match (time(effort), time(own), own) {
        (Some(new), Some(now), Some(own)) if new.1 < now.1 => format!(
            "{what}: {}, {} takes {}",
            range(new),
            name(&own),
            range(now)
        ),
        (Some(new), None, _) => format!("{what}: {}", range(new)),
        _ => what,
    }
}

/// Reads the draft and says what to suggest, if anything. `None` too when the router is off, has
/// no key, or the model did not answer in time.
pub(crate) async fn ask(cfg: &Config, s: &Settings, d: &Draft<'_>) -> Option<Hint> {
    let (read, hint) = read(cfg, s, d).await?;
    let key = key_of(d.text);
    let mut kept = json!({"read": read.effort, "kind": read.kind, "p": read.p});
    if let Some(h) = &hint {
        kept["effort"] = json!(h.effort);
        kept["model"] = json!(h.model);
    }
    keep(key, kept);
    hint
}

async fn read(cfg: &Config, s: &Settings, d: &Draft<'_>) -> Option<(Reading, Option<Hint>)> {
    if !s.hint {
        return None;
    }
    let key = jev::key(&cfg.home)?;
    let draft: String = d.text.chars().take(BRIEF_MAX).collect();
    let mut state = json!({
        "request": jev::redact(&draft),
        "chat": if d.new_chat { "not started yet" } else { "running" },
    });
    if let Some(before) = d.before {
        state["the_agents_last_answer_in_this_chat"] =
            json!(jev::redact(&super::asks::tail(before)));
    }
    let answers = jev::ask(
        &s.endpoint,
        &s.model,
        &key,
        &state,
        questions("request"),
        Duration::from_millis(s.timeout_ms),
    )
    .await
    .ok()?;
    let read = Reading::parse(&answers)?;
    let hint = pick(d, &read, s.sure).map(|(effort, model)| {
        let log = std::fs::read_to_string(cfg.state_path(turns::LOG)).unwrap_or_default();
        let times = d
            .model
            .map(|m| times(&log, m, read.effort))
            .unwrap_or_default();
        Hint {
            id: key_of(d.text),
            effort,
            model,
            line: line(effort, model, d.effort, &times),
        }
    });
    Some((read, hint))
}

/// `femmed route hint`: `{"text": ..., "model": ..., "effort": ..., "new": false}` in, how the
/// draft is read and what would be suggested out.
pub(crate) async fn cli(cfg: &Config, s: &Settings, asked: &Value) -> Option<String> {
    let d = Draft {
        text: asked["text"].as_str()?,
        model: asked["model"].as_str(),
        effort: asked["effort"].as_str().and_then(Effort::parse),
        new_chat: asked["new"] == true,
        before: asked["before"].as_str(),
    };
    let (read, hint) = read(cfg, s, &d).await?;
    Some(json!({"read": read.effort, "kind": read.kind, "p": read.p, "hint": hint}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(effort: Option<Effort>, new_chat: bool) -> Draft<'static> {
        Draft {
            text: "where is the accent colour set",
            model: Some("claude-opus-5-5"),
            effort,
            new_chat,
            before: None,
        }
    }

    fn read(kind: Kind, p: f64, effort: Effort) -> Reading {
        Reading { kind, p, effort }
    }

    #[test]
    fn a_running_chat_is_only_ever_offered_a_lower_effort() {
        let high = draft(Some(Effort::High), false);
        assert_eq!(
            pick(&high, &read(Kind::Lookup, 0.9, Effort::Low), 0.6),
            Some((Some(Effort::Medium), None)),
            "never below medium, and no model: the chat would read itself again"
        );
        let medium = draft(Some(Effort::Medium), false);
        assert_eq!(
            pick(&medium, &read(Kind::Lookup, 0.9, Effort::Low), 0.6),
            None
        );
        assert_eq!(pick(&high, &read(Kind::Read, 0.9, Effort::High), 0.6), None);
        let low = draft(Some(Effort::Low), false);
        assert_eq!(
            pick(&low, &read(Kind::Implement, 0.9, Effort::High), 0.6),
            None
        );
        // hard work is left as the user set it
        assert_eq!(
            pick(&high, &read(Kind::Hard, 0.9, Effort::Medium), 0.6),
            None
        );
        assert_eq!(
            pick(&high, &read(Kind::Implement, 0.9, Effort::Max), 0.6),
            None
        );
    }

    #[test]
    fn a_chat_not_started_is_offered_the_small_model_for_finding_and_fetching() {
        let new = draft(None, true);
        assert_eq!(
            pick(&new, &read(Kind::Web, 0.9, Effort::Low), 0.6),
            Some((Some(Effort::Medium), Some("haiku")))
        );
        assert_eq!(
            pick(&new, &read(Kind::Web, 0.9, Effort::Medium), 0.6),
            Some((Some(Effort::Medium), None)),
            "research is not mechanical"
        );
        assert_eq!(
            pick(&new, &read(Kind::Web, 0.5, Effort::Low), 0.6),
            Some((Some(Effort::Medium), None)),
            "not sure of the kind: the effort alone"
        );
        assert_eq!(
            pick(&new, &read(Kind::Implement, 0.9, Effort::High), 0.6),
            Some((Some(Effort::High), None))
        );
    }

    #[test]
    fn the_times_are_of_turns_read_the_same_way_on_the_same_model() {
        let turn = |model: &str, effort: &str, read: &str, wall: u64| {
            json!({"ev": "turn", "model": model, "effort": effort, "wall": wall, "hint": {"read": read}})
                .to_string()
        };
        let mut log = Vec::new();
        for i in 0..9u64 {
            log.push(turn(
                "claude-opus-5-5",
                "medium",
                "medium",
                10_000 + i * 1000,
            ));
            log.push(turn(
                "claude-opus-5-5[1m]",
                "high",
                "medium",
                40_000 + i * 1000,
            ));
            // read otherwise, or on another model: not this draft's company
            log.push(turn("claude-opus-5-5", "medium", "high", 900_000));
            log.push(turn("claude-fable-5-2", "medium", "medium", 900_000));
        }
        // too few at max to say anything
        log.push(turn("claude-opus-5-5", "max", "medium", 5));
        log.push("not json".to_owned());
        let got = times(&log.join("\n"), "claude-opus-5-5", Effort::Medium);
        assert_eq!(
            got.into_iter().collect::<Vec<_>>(),
            [
                ("high".to_owned(), (42_000, 44_000, 46_000)),
                ("medium".to_owned(), (12_000, 14_000, 16_000))
            ]
        );
    }

    #[test]
    fn the_line_says_what_should_do_and_how_long_each_takes_when_known() {
        let times: BTreeMap<String, Spread> = [
            ("medium".to_owned(), (9_600, 20_400, 45_000)),
            ("high".to_owned(), (40_000, 95_000, 185_000)),
        ]
        .into();
        let (medium, high) = (Some(Effort::Medium), Some(Effort::High));
        assert_eq!(
            line(medium, None, high, &times),
            "medium should do: 10 to 45 s, high takes 40 s to 3 min"
        );
        assert_eq!(
            line(medium, None, None, &times),
            "medium should do: 10 to 45 s"
        );
        // nothing known of the chat's own effort: the suggested one's time alone
        assert_eq!(
            line(medium, None, Some(Effort::Max), &times),
            "medium should do: 10 to 45 s"
        );
        assert_eq!(
            line(medium, None, high, &BTreeMap::new()),
            "medium should do"
        );
        assert_eq!(
            line(medium, Some("haiku"), None, &times),
            "haiku at medium should do"
        );
        // slower at the lower effort in the log: no times, not a claim that is false
        let odd: BTreeMap<String, Spread> = [
            ("medium".to_owned(), (40_000, 50_000, 60_000)),
            ("high".to_owned(), (10_000, 20_000, 30_000)),
        ]
        .into();
        assert_eq!(line(medium, None, high, &odd), "medium should do");
        assert_eq!(range((120_000, 150_000, 240_000)), "2 to 4 min");
        assert_eq!(range((5_000, 5_100, 5_200)), "5 s");
    }

    #[test]
    fn a_drafts_reading_is_found_again_by_its_text_and_marked_when_taken() {
        let text = "a draft only this test writes, 7c1f";
        assert_eq!(read_of(text), None);
        keep(key_of(text), json!({"read": "medium"}));
        assert_eq!(
            read_of(&format!("  {text}\n")),
            Some(json!({"read": "medium"}))
        );
        took(&key_of(text));
        assert_eq!(read_of(text), Some(json!({"read": "medium", "took": true})));
    }

    #[test]
    fn a_chats_last_answer_is_kept_by_its_end_for_the_next_draft() {
        assert_eq!(last("01NOBODY"), None);
        said(
            "01SOMEONE",
            &format!("{}Shall I rename all 40 files?", "x".repeat(3000)),
        );
        let kept = last("01SOMEONE").unwrap();
        assert!(kept.ends_with("Shall I rename all 40 files?") && kept.len() < 3000);
    }
}
