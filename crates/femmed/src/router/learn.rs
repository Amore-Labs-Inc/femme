//! `femmed learn`: what the user's ratings say about the router's picks, and what follows.
//!
//! A turn's label is the user's rating of it (`bad`, or not). A turn nobody rated gets a weaker
//! one, counted half: `bad` when it was interrupted, or when the decision model reads the next
//! message of the chat as a correction of it ([`weak`], kept in `<state>/router/weak.jsonl` so no
//! turn is asked about twice). A subagent's run takes the label of the turn it was started in.
//!
//! What is fitted is small on purpose: per kind of brief, whether the effort the model reads may
//! go one step lower (the runs that explored one step lower were not rated worse) or has to go
//! one step higher (the picks themselves are rated bad too often). Nothing moves before a kind
//! has [`ENOUGH`] labelled runs. The result is `<state>/router/learned.json`, which
//! [`super::decide`] reads.
// ponytail: no model of its own yet. The log keeps the decision model's answers next to every
// outcome, which is what one would be trained on once there are ratings to hold it against.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{append, jev, turns, Kind, Settings};
use crate::config::Config;

/// The fitted shifts' name in the state dir.
pub(crate) const FILE: &str = "router/learned.json";
/// The weaker labels' name in the state dir.
const WEAK: &str = "router/weak.jsonl";
/// The labelled runs a kind needs before its effort moves, and a quarter of it on each side
/// that is compared.
const ENOUGH: f64 = 200.0;
/// How much more often `bad` the lower effort may be and still count as no worse.
const NO_WORSE: f64 = 0.05;
/// From this share of `bad` on, the picks of a kind are too low.
const TOO_OFTEN: f64 = 0.3;
/// From this probability on, the next message is a correction.
const CORRECTION: f64 = 0.8;
/// The most turns one run asks the decision model about.
const WEAK_BATCH: usize = 200;

/// What the ratings changed: per kind of brief, the steps added to the effort the model reads.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Learned {
    #[serde(default)]
    pub shift: BTreeMap<Kind, i8>,
}

impl Learned {
    pub(crate) fn load(cfg: &Config) -> Learned {
        std::fs::read_to_string(cfg.state_path(FILE))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub(crate) fn shift(&self, kind: Kind) -> i8 {
        self.shift.get(&kind).copied().unwrap_or(0)
    }
}

fn rows(log: &str) -> impl Iterator<Item = Value> + '_ {
    log.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
}

/// A turn's label: whether it went badly, and how much the label counts.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Label {
    bad: bool,
    weight: f64,
}

/// The label of every turn that has one, by session and turn id.
fn labels(turn_log: &str, rating_log: &str, weak_log: &str) -> HashMap<(String, String), Label> {
    let key = |row: &Value| {
        Some((
            row["sid"].as_str()?.to_owned(),
            row["turn"].as_str()?.to_owned(),
        ))
    };
    let mut out = HashMap::new();
    for row in rows(turn_log).filter(|r| r["stop"] == "Interrupted") {
        out.extend(key(&row).map(|k| {
            (
                k,
                Label {
                    bad: true,
                    weight: 0.5,
                },
            )
        }));
    }
    for row in rows(weak_log) {
        let bad = row["bad"].as_f64().is_some_and(|p| p >= CORRECTION);
        out.extend(key(&row).map(|k| (k, Label { bad, weight: 0.5 })));
    }
    // the user's own word last: it counts whatever else is known
    for row in rows(rating_log) {
        let bad = row["rating"] == "bad";
        out.extend(key(&row).map(|k| (k, Label { bad, weight: 1.0 })));
    }
    out
}

/// Runs and how many of them went badly, both weighted.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Tally {
    runs: f64,
    bad: f64,
}

impl Tally {
    fn add(&mut self, l: Label) {
        self.runs += l.weight;
        self.bad += if l.bad { l.weight } else { 0.0 };
    }

    fn rate(&self) -> f64 {
        if self.runs > 0.0 {
            self.bad / self.runs
        } else {
            0.0
        }
    }
}

/// Per kind: the labelled runs that ran as picked, and the ones that explored one step lower.
fn tallies(
    spawn_log: &str,
    turn_log: &str,
    labels: &HashMap<(String, String), Label>,
) -> BTreeMap<String, (Tally, Tally)> {
    // the turns of each agent conversation, as (start, end, sid, turn)
    let mut turns: HashMap<String, Vec<(u64, u64, String, String)>> = HashMap::new();
    for row in rows(turn_log) {
        let (Some(agent), Some(end), Some(sid), Some(turn)) = (
            row["agent"].as_str(),
            row["ts"].as_u64(),
            row["sid"].as_str(),
            row["turn"].as_str(),
        ) else {
            continue;
        };
        let took = row["wall"].as_u64().or(row["ms"].as_u64()).unwrap_or(0);
        turns.entry(agent.to_owned()).or_default().push((
            end.saturating_sub(took),
            end,
            sid.to_owned(),
            turn.to_owned(),
        ));
    }
    let mut out: BTreeMap<String, (Tally, Tally)> = BTreeMap::new();
    for row in rows(spawn_log).filter(|r| r["ev"] == "spawn" && r["pick"]["why"] == "routed") {
        let (Some(session), Some(at), Some(kind)) = (
            row["session"].as_str(),
            row["ts"].as_u64(),
            row["kind"].as_str(),
        ) else {
            continue;
        };
        let label = turns.get(session).and_then(|of| {
            of.iter()
                .find(|(start, end, ..)| (*start..=*end).contains(&at))
                .and_then(|(.., sid, turn)| labels.get(&(sid.clone(), turn.clone())))
        });
        let Some(label) = label else { continue };
        let cell = out.entry(kind.to_owned()).or_default();
        if row["pick"]["explore"] == true {
            cell.1.add(*label);
        } else {
            cell.0.add(*label);
        }
    }
    out
}

/// The step a kind's effort moves by, from its labelled runs.
fn fit((picked, lower): (Tally, Tally)) -> i8 {
    if picked.runs + lower.runs < ENOUGH {
        return 0;
    }
    if picked.runs >= ENOUGH / 4.0 && picked.rate() >= TOO_OFTEN {
        return 1;
    }
    let both = picked.runs >= ENOUGH / 4.0 && lower.runs >= ENOUGH / 4.0;
    if both && lower.rate() <= picked.rate() + NO_WORSE {
        return -1;
    }
    0
}

/// Asks the decision model, for the unrated turns that another message followed, whether that
/// message corrects them, and keeps the answers. At most [`WEAK_BATCH`] a run.
async fn weak(cfg: &Config, s: &Settings) -> usize {
    let Some(key) = jev::key(&cfg.home) else {
        return 0;
    };
    let read = |name: &str| std::fs::read_to_string(cfg.state_path(name)).unwrap_or_default();
    let (turn_log, rating_log, weak_log) = (read(turns::LOG), read(turns::RATINGS), read(WEAK));
    let known = labels("", &rating_log, &weak_log);
    let mut last: HashMap<String, (String, bool)> = HashMap::new();
    let mut asked = 0;
    for row in rows(&turn_log) {
        let (Some(sid), Some(turn)) = (row["sid"].as_str(), row["turn"].as_str()) else {
            continue;
        };
        // the turn before this one in the chat, if it still wants a label
        let before = last.insert(
            sid.to_owned(),
            (
                turn.to_owned(),
                known.contains_key(&(sid.to_owned(), turn.to_owned())),
            ),
        );
        let (Some((before, false)), Some(text)) = (before, row["text"].as_str()) else {
            continue;
        };
        if asked == WEAK_BATCH {
            break;
        }
        let question = json!({"corrects": {
            "type": "noul",
            "instructions": "This message says the previous answer was wrong or not what was asked, or asks to redo it.",
        }});
        let state = json!({"next_message": jev::redact(text)});
        let answer = jev::ask(
            &s.endpoint,
            &s.model,
            &key,
            &state,
            question,
            Duration::from_millis(s.timeout_ms.max(4000)),
        )
        .await;
        if let Some(p) = answer.ok().and_then(|a| a["corrects"]["noul"].as_f64()) {
            append(
                cfg,
                WEAK,
                json!({"ev": "weak", "sid": sid, "turn": before, "bad": p}),
            );
            asked += 1;
        }
    }
    asked
}

/// `femmed learn`: labels what can be labelled, fits, writes the result and says what it found.
pub(crate) async fn run(cfg: &Config) -> anyhow::Result<String> {
    let asked = weak(cfg, &Settings::load(cfg)).await;
    let read = |name: &str| std::fs::read_to_string(cfg.state_path(name)).unwrap_or_default();
    let (turn_log, rating_log) = (read(turns::LOG), read(turns::RATINGS));
    let labels = labels(&turn_log, &rating_log, &read(WEAK));
    let tallies = tallies(&read(super::LOG), &turn_log, &labels);
    let learned = Learned {
        shift: tallies
            .iter()
            .filter_map(|(kind, cell)| {
                let kind = serde_json::from_value(json!(kind)).ok()?;
                Some((kind, fit(*cell))).filter(|(_, step)| *step != 0)
            })
            .collect(),
    };
    let path = cfg.state_path(FILE);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, serde_json::to_string(&learned)?)?;
    Ok(report(&rating_log, &labels, &tallies, asked))
}

fn report(
    rating_log: &str,
    labels: &HashMap<(String, String), Label>,
    tallies: &BTreeMap<String, (Tally, Tally)>,
    asked: usize,
) -> String {
    let rated: HashMap<(String, String), String> = rows(rating_log)
        .filter_map(|r| {
            Some((
                (
                    r["sid"].as_str()?.to_owned(),
                    r["turn"].as_str()?.to_owned(),
                ),
                r["rating"].as_str()?.to_owned(),
            ))
        })
        .collect();
    let count = |word: &str| rated.values().filter(|r| *r == word).count();
    let mut out = format!(
        "{} turns rated ({} good, {} fine, {} bad), {} more labelled by what came next ({asked} asked now)\n",
        rated.len(),
        count("good"),
        count("fine"),
        count("bad"),
        labels.len().saturating_sub(rated.len()),
    );
    if tallies.is_empty() {
        out.push_str("no routed subagent under a labelled turn yet\n");
        return out;
    }
    let _ = writeln!(
        out,
        "\n{:<10} {:>9} {:>5} {:>9} {:>5}  effort",
        "kind", "as picked", "bad", "one lower", "bad"
    );
    for (kind, (picked, lower)) in tallies {
        let step = match fit((*picked, *lower)) {
            1 => "one step higher".to_owned(),
            -1 => "one step lower".to_owned(),
            _ if picked.runs + lower.runs < ENOUGH => format!(
                "as read (has {:.0} of {ENOUGH:.0} labelled runs)",
                picked.runs + lower.runs
            ),
            _ => "as read".to_owned(),
        };
        let _ = writeln!(
            out,
            "{kind:<10} {:>9.1} {:>4.0}% {:>9.1} {:>4.0}%  {step}",
            picked.runs,
            picked.rate() * 100.0,
            lower.runs,
            lower.rate() * 100.0,
        );
    }
    out
}

/// Runs [`run`] once a day for as long as the daemon lives; the first time an hour after it
/// started, so a restart does not spend the model's time at once.
pub async fn daily(cfg: Config) {
    let mut wait = Duration::from_secs(3600);
    loop {
        tokio::time::sleep(wait).await;
        match run(&cfg).await {
            Ok(said) => {
                tracing::info!(found = %said.lines().next().unwrap_or_default(), "router learned")
            }
            Err(e) => tracing::warn!(%e, "router: learning failed"),
        }
        wait = Duration::from_secs(86_400);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(rows: &[Value]) -> String {
        rows.iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_rating_beats_what_came_next_and_an_interrupt_is_a_weak_bad() {
        let turn_log = lines(&[
            json!({"ev": "turn", "sid": "A", "turn": "t1", "stop": "Interrupted"}),
            json!({"ev": "turn", "sid": "A", "turn": "t2", "stop": "EndTurn"}),
            json!({"ev": "turn", "sid": "A", "turn": "t3", "stop": "Interrupted"}),
        ]);
        let weak_log = lines(&[
            json!({"ev": "weak", "sid": "A", "turn": "t2", "bad": 0.9}),
            json!({"ev": "weak", "sid": "A", "turn": "t4", "bad": 0.1}),
        ]);
        let rating_log =
            lines(&[json!({"ev": "rate", "sid": "A", "turn": "t3", "rating": "good"})]);
        let got = labels(&turn_log, &rating_log, &weak_log);
        let of = |turn: &str| got.get(&("A".to_owned(), turn.to_owned())).copied();
        assert_eq!(
            of("t1"),
            Some(Label {
                bad: true,
                weight: 0.5
            })
        );
        assert_eq!(
            of("t2"),
            Some(Label {
                bad: true,
                weight: 0.5
            })
        );
        assert_eq!(
            of("t3"),
            Some(Label {
                bad: false,
                weight: 1.0
            })
        );
        assert_eq!(
            of("t4"),
            Some(Label {
                bad: false,
                weight: 0.5
            })
        );
        assert_eq!(of("t5"), None);
    }

    #[test]
    fn a_subagent_takes_the_label_of_the_turn_it_was_started_in() {
        let turn_log = lines(&[
            // from 1000 to 5000
            json!({"ev": "turn", "sid": "A", "agent": "conv", "turn": "t1", "ts": 5000, "wall": 4000}),
            json!({"ev": "turn", "sid": "A", "agent": "conv", "turn": "t2", "ts": 9000, "wall": 2000}),
        ]);
        let spawn = |at: u64, session: &str, why: &str, explore: bool| {
            json!({"ev": "spawn", "session": session, "ts": at, "kind": "read",
                   "pick": {"why": why, "explore": explore}})
        };
        let spawn_log = lines(&[
            spawn(2000, "conv", "routed", false),
            spawn(3000, "conv", "routed", true),
            spawn(8000, "conv", "routed", false),
            // left alone by the router, another chat's, between two turns: none counts
            spawn(2500, "conv", "hard", false),
            spawn(2500, "other", "routed", false),
            spawn(6000, "conv", "routed", false),
        ]);
        let labels: HashMap<_, _> = [
            (
                ("A".to_owned(), "t1".to_owned()),
                Label {
                    bad: true,
                    weight: 1.0,
                },
            ),
            (
                ("A".to_owned(), "t2".to_owned()),
                Label {
                    bad: false,
                    weight: 0.5,
                },
            ),
        ]
        .into();
        let got = tallies(&spawn_log, &turn_log, &labels);
        assert_eq!(
            got.get("read"),
            Some(&(
                Tally {
                    runs: 1.5,
                    bad: 1.0
                },
                Tally {
                    runs: 1.0,
                    bad: 1.0
                }
            ))
        );
    }

    #[test]
    fn nothing_moves_before_there_are_enough_runs_and_then_only_one_step() {
        let t = |runs: f64, bad: f64| Tally { runs, bad };
        assert_eq!(fit((t(100.0, 0.0), t(60.0, 0.0))), 0, "too few");
        assert_eq!(
            fit((t(150.0, 15.0), t(60.0, 7.0))),
            -1,
            "lower was no worse"
        );
        assert_eq!(fit((t(150.0, 15.0), t(60.0, 15.0))), 0, "lower was worse");
        assert_eq!(
            fit((t(190.0, 15.0), t(20.0, 0.0))),
            0,
            "too few explored to tell"
        );
        assert_eq!(
            fit((t(200.0, 70.0), t(60.0, 10.0))),
            1,
            "the picks go badly"
        );
    }

    #[test]
    fn what_was_learned_is_read_back_by_kind() {
        let learned: Learned =
            serde_json::from_str(r#"{"shift": {"read": -1, "review": 1}}"#).unwrap();
        assert_eq!(
            (
                learned.shift(Kind::Read),
                learned.shift(Kind::Review),
                learned.shift(Kind::Web)
            ),
            (-1, 1, 0)
        );
        assert_eq!(
            serde_json::from_str::<Learned>("{}").unwrap(),
            Learned::default()
        );
    }
}
