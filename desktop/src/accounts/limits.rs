//! What a chat's bar shows of the accounts: the 5-hour and weekly limits of the account its engine runs
//! on, and of every other account of that engine. Everything here is what is *used*, as on the accounts
//! card. No window needed.

use femme_proto::state::Agent;

use super::model::{percent, AccountList, AccountsDoc, Usage};
use super::{clock, codex_model::CodexDoc};

/// A reading older than this is marked in the bar (the cards give its age from here on).
pub const OLD: i64 = 15 * 60;
/// From here a limit is near.
const NEAR: f64 = 75.;
/// From here it is as good as reached.
const FULL: f64 = 90.;

/// How close a limit is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Room enough, or nothing certain to say.
    Calm,
    /// From 75%.
    Near,
    /// From 90%.
    Full,
}

/// One window of an account: `5h` or `7d`.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    /// `5h` or `7d`.
    pub label: &'static str,
    /// How much of it is used, and when it resets.
    pub usage: Usage,
    /// The box could not renew the reading, or it is [`OLD`].
    pub old: bool,
    /// The window has been reset since the reading: the number says nothing any more.
    pub over: bool,
}

impl Window {
    /// `5h 29%`; `5h ~29%` from an old reading.
    pub fn short(&self) -> String {
        let about = if self.old { "~" } else { "" };
        format!("{} {about}{}%", self.label, percent(self.usage.pct))
    }

    /// `5h 29% · 2h 9m`, for the card; `5h reset since` when the number says nothing any more.
    pub fn long(&self, now: i64) -> String {
        if self.over {
            return format!("{} reset since", self.label);
        }
        format!("{} {}", self.label, self.usage.text(now))
    }

    /// How loud the number is; an old one never is.
    pub fn tone(&self) -> Tone {
        match self.usage.pct {
            _ if self.old || self.over => Tone::Calm,
            p if p >= FULL => Tone::Full,
            p if p >= NEAR => Tone::Near,
            _ => Tone::Calm,
        }
    }
}

/// One account of the chat's engine.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// Its alias, email or number.
    pub name: String,
    /// The engine runs on it now.
    pub active: bool,
    /// Its sign-in is gone: nothing runs on it until it is signed in again.
    pub signed_out: bool,
    /// The 5-hour window first; one that is not known is left out. None for an account that must sign in
    /// again.
    pub windows: Vec<Window>,
    /// What else there is to say: disabled, held, at its limit, an old reading.
    pub note: Option<String>,
}

/// The accounts behind a chat.
#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    /// Whose limits: `Claude`, `Codex`, `Gemini`.
    pub of: &'static str,
    /// Every account, in the box's order.
    pub rows: Vec<Row>,
}

impl Limits {
    /// The box has not been heard for too long: every reading is an old one.
    pub fn age(&mut self) {
        for w in self.rows.iter_mut().flat_map(|r| &mut r.windows) {
            w.old = true;
        }
    }

    /// What the bar itself says, a line each: the active account's windows, without those that have been
    /// reset since. `sign in` when its sign-in is gone, `5h –` when all of them have been reset: the card
    /// behind it stays in reach. Empty: the bar shows nothing.
    pub fn bar(&self) -> Vec<(String, Tone)> {
        let Some(row) = self.rows.iter().find(|r| r.active) else {
            return Vec::new();
        };
        if row.signed_out {
            return vec![("sign in".to_owned(), Tone::Calm)];
        }
        let current = self.current();
        if current.is_empty() {
            let over = |w: &Window| (format!("{} –", w.label), Tone::Calm);
            return row.windows.iter().map(over).collect();
        }
        current.iter().map(|w| (w.short(), w.tone())).collect()
    }

    /// The active account's windows that have not been reset since their reading.
    pub fn current(&self) -> Vec<&Window> {
        let row = self.rows.iter().find(|r| r.active);
        let windows = row.into_iter().flat_map(|r| &r.windows);
        windows.filter(|w| !w.over).collect()
    }
}

/// The windows read at `read` (`None`: the box did not say when).
fn windows<'a>(
    bars: impl IntoIterator<Item = (&'a str, &'a Usage)>,
    read: Option<i64>,
    stale: bool,
    now: i64,
) -> Vec<Window> {
    let old = stale || read.is_some_and(|at| now - at > OLD);
    let mut found: Vec<Window> = bars
        .into_iter()
        .filter_map(|(label, usage)| {
            let label = ["5h", "7d"].into_iter().find(|l| *l == label)?;
            let over = usage.resets_at.is_some_and(|at| at <= now);
            let usage = usage.clone();
            Some(Window {
                label,
                usage,
                old,
                over,
            })
        })
        .collect();
    found.sort_by_key(|w| w.label != "5h");
    found
}

fn note(parts: impl IntoIterator<Item = Option<String>>) -> Option<String> {
    let said: Vec<String> = parts.into_iter().flatten().collect();
    (!said.is_empty()).then(|| said.join(" · "))
}

fn claude(doc: &AccountsDoc, now: i64) -> Option<Limits> {
    let AccountList::Rows(accounts) = &doc.list else {
        return None;
    };
    let offset = clock::local_offset(now);
    let row = |a: &super::model::Account| Row {
        name: a.title.clone(),
        active: a.active,
        signed_out: a.signed_out,
        windows: windows(
            [("5h", &a.five_hour), ("7d", &a.seven_day)]
                .into_iter()
                .filter(|_| !a.signed_out)
                .filter_map(|(l, u)| Some((l, u.as_ref()?))),
            a.fetched_at,
            a.stale,
            now,
        ),
        note: note([
            a.disabled.then(|| "disabled".to_owned()),
            held(doc.hold.as_ref(), a.number, now, offset),
            if a.signed_out {
                Some("sign in again".to_owned())
            } else {
                a.note(now)
            },
        ]),
    };
    let rows = accounts.iter().map(row).collect();
    Some(Limits { of: "Claude", rows })
}

/// `held until 20:10`, while it stands.
fn held(hold: Option<&super::model::Hold>, n: u32, now: i64, offset: i64) -> Option<String> {
    let (line, stands) = hold?.line(n, now, offset)?;
    stands.then_some(line)
}

fn codex(of: &'static str, doc: &CodexDoc, now: i64) -> Limits {
    let offset = clock::local_offset(now);
    let row = |a: &super::codex_model::CodexAccount| Row {
        name: match (of, &a.email) {
            ("Codex", _) | (_, Some(_)) => a.title(),
            // `agy` does not say whose account it is
            _ => "this box's account".to_owned(),
        },
        active: a.active,
        signed_out: !a.signed_in,
        windows: windows(
            a.bars().into_iter().filter(|_| a.signed_in),
            a.usage_at,
            false,
            now,
        ),
        note: note([
            a.sign_in_problem().or_else(|| a.problem.clone()),
            a.disabled.then(|| "disabled".to_owned()),
            a.limited.then(|| "limit reached".to_owned()),
            held(doc.hold.as_ref(), a.number, now, offset),
            // why there is no reading is said already
            a.note(now).filter(|_| a.signed_in),
        ]),
    };
    let rows = doc.accounts.iter().map(row).collect();
    Limits { of, rows }
}

/// The accounts behind a chat on `agent` and `model`; `None` for an engine without such limits, or when
/// the box does not know them.
pub fn of(doc: &AccountsDoc, agent: Agent, model: Option<&str>, now: i64) -> Option<Limits> {
    match agent {
        // a gateway's model (`deepseek/...`) does not count on the Claude account
        Agent::Claude if model.is_some_and(|m| m.contains('/')) => None,
        Agent::Claude => claude(doc, now),
        Agent::Codex => Some(codex("Codex", doc.codex.as_ref()?, now)),
        Agent::Antigravity => {
            let agy = doc.antigravity.as_ref()?;
            // its Claude and GPT models have limits of their own
            let model = model.unwrap_or_default().to_lowercase();
            Some(if model.contains("claude") || model.contains("gpt") {
                codex("Antigravity's Claude and GPT", &agy.others, now)
            } else {
                codex("Gemini", &agy.gemini, now)
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::model::parse_accounts;
    use super::*;
    use serde_json::{json, Value};

    const NOW: i64 = 1_793_700_000;

    fn body() -> Value {
        let file: Value = serde_json::from_str(include_str!("fixture.json")).unwrap();
        file["accounts"].clone()
    }

    fn doc(v: &Value) -> AccountsDoc {
        parse_accounts(&v.to_string()).unwrap()
    }

    fn short(l: &Limits) -> Vec<String> {
        l.current().into_iter().map(Window::short).collect()
    }

    #[test]
    fn a_chat_shows_the_account_its_engine_runs_on() {
        let d = doc(&body());
        let claude = of(&d, Agent::Claude, Some("claude-opus-5-6"), NOW).unwrap();
        assert_eq!(
            (claude.of, short(&claude)),
            ("Claude", vec!["5h 31%".into(), "7d 48%".into()])
        );
        let codex = of(&d, Agent::Codex, None, NOW).unwrap();
        assert_eq!(
            (codex.of, short(&codex)),
            ("Codex", vec!["5h 24%".into(), "7d 40%".into()])
        );
        assert_eq!(codex.rows.iter().filter(|r| r.active).count(), 1);
        assert!(
            claude.rows.len() > 1 && codex.rows.len() > 1,
            "and all the others"
        );
        let gemini = of(&d, Agent::Antigravity, Some("gemini-4-neon-high"), NOW).unwrap();
        assert_eq!(
            (gemini.of, short(&gemini)),
            ("Gemini", vec!["5h 2%".into(), "7d 14%".into()])
        );
        assert_eq!(gemini.rows[0].name, "this box's account");
        let theirs = of(&d, Agent::Antigravity, Some("claude-opus-5-5"), NOW).unwrap();
        assert_eq!(short(&theirs), ["5h 0%", "7d 91%"]);
    }

    #[test]
    fn an_engine_without_such_limits_shows_none() {
        let d = doc(&body());
        for agent in [Agent::Qwen, Agent::Pi, Agent::Opencode, Agent::Shell] {
            assert_eq!(of(&d, agent, None, NOW), None, "{agent:?}");
        }
        // an older daemon, no reading yet, cswap failing
        let d = doc(&json!({"cswap": {"error": "no config"}}));
        for agent in [Agent::Claude, Agent::Codex, Agent::Antigravity] {
            assert_eq!(of(&d, agent, None, NOW), None, "{agent:?}");
        }
    }

    #[test]
    fn a_claude_chat_on_a_gateway_model_has_no_claude_limits() {
        let d = doc(&body());
        let model = Some("deepseek/deepseek-v4.1-flash-ultrafast");
        assert_eq!(of(&d, Agent::Claude, model, NOW), None);
    }

    /// Claude's bar with its active account changed by `change`: what it says, and how loud.
    fn claude_bar(change: impl Fn(&mut Value)) -> Vec<(String, Tone)> {
        let mut v = body();
        for a in v["cswap"]["accounts"].as_array_mut().unwrap() {
            if a["active"] == json!(true) {
                change(a);
            }
        }
        let l = of(&doc(&v), Agent::Claude, None, NOW).unwrap();
        l.bar()
    }

    fn said(bar: &[(String, Tone)]) -> Vec<(&str, Tone)> {
        bar.iter().map(|(s, t)| (s.as_str(), *t)).collect()
    }

    fn iso(at: i64) -> Value {
        let day =
            at.div_euclid(86_400) - clock::parse_iso("2026-11-03T00:00:00Z").unwrap() / 86_400;
        let s = at.rem_euclid(86_400);
        let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
        json!(format!("2026-11-{:02}T{h:02}:{m:02}:{s:02}Z", 3 + day))
    }

    #[test]
    fn claudes_last_good_reading_is_marked_and_never_loud() {
        let bar = claude_bar(|a| {
            let good = a["usage"].take();
            a["lastGoodUsage"] = good;
            a["lastGoodUsage"]["fiveHour"]["pct"] = json!(97);
            a["lastGoodFetchedAt"] = iso(NOW - 7200);
        });
        let calm = Tone::Calm;
        assert_eq!(said(&bar), [("5h ~97%", calm), ("7d ~48%", calm)]);
        let bar = claude_bar(|a| a["usageFetchedAt"] = iso(NOW - OLD - 1));
        assert_eq!(said(&bar), [("5h ~31%", calm), ("7d ~48%", calm)]);
    }

    #[test]
    fn a_reading_that_is_not_renewed_gets_old() {
        // `agy` has failed since, or the link is down and the last document stays
        let mut v = body();
        v["antigravity"]["accounts"][0]["usage_at"] = json!(NOW);
        let d = doc(&v);
        let at = |now| short(&of(&d, Agent::Antigravity, None, now).unwrap());
        assert_eq!(at(NOW + OLD), ["5h 2%", "7d 14%"]);
        assert_eq!(at(NOW + OLD + 1), ["5h ~2%", "7d ~14%"]);
    }

    #[test]
    fn a_window_that_was_reset_since_is_not_in_the_bar() {
        let full = |at: i64| {
            claude_bar(|a| {
                a["usage"]["fiveHour"]["pct"] = json!(97);
                a["usage"]["fiveHour"]["resetsAt"] = iso(at);
            })
        };
        let week = ("7d 48%", Tone::Calm);
        assert_eq!(said(&full(NOW + 1)), [("5h 97%", Tone::Full), week]);
        assert_eq!(said(&full(NOW)), [week]);
        // all of them: no number, but the card stays in reach
        let bar = claude_bar(|a| {
            for w in ["fiveHour", "sevenDay"] {
                a["usage"][w]["resetsAt"] = iso(NOW - 1);
            }
        });
        assert_eq!(said(&bar), [("5h –", Tone::Calm), ("7d –", Tone::Calm)]);
    }

    #[test]
    fn the_bar_says_sign_in_when_the_account_in_use_must() {
        let bar = claude_bar(|a| {
            a["usage"] = Value::Null;
            a["usageStatus"] = json!("relogin_required");
        });
        assert_eq!(said(&bar), [("sign in", Tone::Calm)]);
        let mut v = body();
        v["codex"]["accounts"][0]["signed_in"] = json!(false);
        let codex = of(&doc(&v), Agent::Codex, None, NOW).unwrap();
        assert_eq!(said(&codex.bar()), [("sign in", Tone::Calm)]);
        // another account's sign-in is the card's to say
        let mut v = body();
        v["codex"]["accounts"][1]["signed_in"] = json!(false);
        let codex = of(&doc(&v), Agent::Codex, None, NOW).unwrap();
        assert_eq!(codex.bar()[0].0, "5h 24%");
    }

    #[test]
    fn the_card_says_reset_since_instead_of_an_old_number() {
        let mut v = body();
        v["cswap"]["accounts"][1]["usage"]["fiveHour"] =
            json!({"pct": 97, "resetsAt": iso(NOW - 1)});
        v["cswap"]["accounts"][1]["usage"]["sevenDay"] =
            json!({"pct": 62, "resetsAt": iso(NOW + 7200)});
        let l = of(&doc(&v), Agent::Claude, None, NOW).unwrap();
        let long: Vec<_> = l.rows[1].windows.iter().map(|w| w.long(NOW)).collect();
        assert_eq!(long, ["5h reset since", "7d 62% · 2h 0m"]);
        assert_eq!(l.rows[1].windows[0].tone(), Tone::Calm);
    }

    #[test]
    fn an_account_that_must_sign_in_again_says_that_and_no_number() {
        let mut v = body();
        let a = &mut v["cswap"]["accounts"][1];
        a["lastGoodUsage"] = a["usage"].take();
        a["lastGoodFetchedAt"] = iso(NOW - 7200);
        a["usageStatus"] = json!("relogin_required");
        a["disabled"] = json!(true);
        v["codex"]["accounts"][0]["signed_in"] = json!(false);
        let d = doc(&v);
        for (agent, n, says) in [
            (Agent::Claude, 1, "disabled · sign in again"),
            (Agent::Codex, 0, "sign in again"),
        ] {
            let l = of(&d, agent, None, NOW).unwrap();
            assert_eq!(l.rows[n].windows, [], "{agent:?}");
            assert_eq!(l.rows[n].note.as_deref(), Some(says));
        }
    }

    #[test]
    fn an_account_says_what_is_wrong_with_it() {
        let mut v = body();
        v["hold"] = json!({"account": 1, "until": NOW + 600});
        v["cswap"]["accounts"][1]["disabled"] = json!(true);
        v["antigravity"]["accounts"][0]["problem"] = json!("not signed in");
        let d = doc(&v);
        let said = |a, n: usize| {
            of(&d, a, None, NOW).unwrap().rows[n]
                .note
                .clone()
                .unwrap_or_default()
        };
        assert!(said(Agent::Claude, 0).starts_with("held until "));
        assert!(said(Agent::Claude, 1).starts_with("disabled"));
        assert!(said(Agent::Codex, 1).starts_with("limit reached"));
        assert_eq!(said(Agent::Codex, 2), "sign in again · disabled");
        assert!(said(Agent::Antigravity, 0).starts_with("not signed in"));
    }

    #[test]
    fn a_limit_that_is_near_changes_its_tone() {
        let tone = |pct| {
            let usage = Usage {
                pct,
                resets_at: None,
                countdown: None,
            };
            Window {
                label: "5h",
                usage,
                old: false,
                over: false,
            }
            .tone()
        };
        assert_eq!([0., 74.9, 75., 89.9, 90., 104.].map(tone), {
            use Tone::*;
            [Calm, Calm, Near, Near, Full, Full]
        });
    }
}
