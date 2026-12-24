//! A chat stopped at its account's usage limit waits here and goes on by itself: the daemon sends
//! the "continue" the user would type. It never switches accounts (cswap's services do); it only
//! notices that the box's active account has room, or that the limit's own reset has passed.
//!
//! The wait is one `Event` row with a [`LimitWait`] in its body, `InProgress` while it is on. It
//! ends `went_on` (the "continue" was sent, or a turn of the chat's own ended without the limit),
//! `cancelled` (the user sent a message or pressed the row's button, which is an interrupt) or
//! `gave_up` (three automatic tries in a row hit the limit again). A daemon restart arms it again
//! from that row. `"autoContinueAtUsageLimit": false` in `~/.claude/settings.json`, Claude Code's
//! own setting, turns it off.
//!
//! A Codex chat waits the same way when every Codex account is out ([`super::codex_account`]):
//! until the soonest reset, or until the daemon's active account changes; it then gets its last
//! message once more.

use std::path::Path;
use std::time::Duration;

use chrono::DateTime;
use femme_agents::items::{body, Event, LimitState, LimitWait};
use femme_agents::AgentStatus;
use femme_proto::rpc::PromptHow;
use femme_proto::state::{Agent, Attention, ItemKind, ItemStatus, SessionStatus};
use femme_store::items as store_items;
use serde_json::Value;
use tokio::time::Instant;

use super::{is_gateway, new_item, put, Actor, Daemon, Put, RESUME};
use crate::daemon::now_ms;

/// Automatic tries in a row that may hit the limit again before the chat gives up.
const TRIES: u8 = 3;
/// A reset further away than this ends no wait: only an account with room does (Claude Code's
/// own rule for its terminal).
const FAR: i64 = 24 * 3600;
/// When the wait is over and the chat cannot take a message yet (a replay, a compaction): the next look.
const RETRY: Duration = Duration::from_secs(5);

/// The box's active Claude account as cswap last read its usage.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Reading {
    /// cswap's number of the account.
    account: u64,
    /// Unix seconds of the reading; 0 when cswap has none.
    fetched_at: i64,
    /// `usageStatus` is `ok`.
    ok: bool,
    five_hour: f64,
    seven_day: f64,
    /// The scoped weekly windows by name (`Fable`).
    scoped: Vec<(String, f64)>,
}

impl Reading {
    /// The active account of a `cswap list --json`; `None` when there is none.
    pub(crate) fn of(cswap: &Value) -> Option<Reading> {
        let a = cswap["accounts"]
            .as_array()?
            .iter()
            .find(|a| a["active"] == true)?;
        let pct = |v: &Value| v["pct"].as_f64().unwrap_or(0.0);
        Some(Reading {
            account: a["number"].as_u64()?,
            fetched_at: a["usageFetchedAt"]
                .as_str()
                .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
                .map_or(0, |t| t.timestamp()),
            ok: a["usageStatus"] == "ok",
            five_hour: pct(&a["usage"]["fiveHour"]),
            seven_day: pct(&a["usage"]["sevenDay"]),
            scoped: a["usage"]["scoped"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| Some((s["name"].as_str()?.to_owned(), pct(s))))
                .collect(),
        })
    }

    /// The account can run a turn that stopped at `window`: its 5-hour and weekly windows are
    /// under 100 %, and for the Fable weekly limit the scoped `Fable` window too.
    fn room(&self, window: Option<&str>) -> bool {
        let fable = window != Some("seven_day_overage_included")
            || !self.scoped.iter().any(|(n, p)| n == "Fable" && *p >= 100.0);
        self.ok && self.five_hour < 100.0 && self.seven_day < 100.0 && fable
    }

    /// [`Reading::room`] for the wait `w`. The account the chat stopped on (or an unknown one) has
    /// room only in a reading newer than the stop: the one before it still says 97 to 99 %.
    fn frees(&self, w: &LimitWait) -> bool {
        let other = w.account.is_some_and(|a| a != self.account);
        self.room(w.window.as_deref()) && (other || self.fetched_at > w.at)
    }
}

/// A wait that is on: its row and when its reset lets the chat go on.
pub(super) struct Wait {
    /// The row's item id.
    id: String,
    w: LimitWait,
    /// The reset plus the margin, when the reset is at most [`FAR`] away.
    timer: Option<Instant>,
    /// The actor's next look at the wait: at the reset, or shortly after a look that found the
    /// wait over while the chat could not take a message.
    pub(super) look: Option<Instant>,
}

impl Wait {
    fn new(id: String, w: LimitWait, margin: Duration) -> Wait {
        let timer = timed(&w).then(|| {
            let left = w.resets_at.unwrap_or(0) - now();
            Instant::now() + Duration::from_secs(u64::try_from(left).unwrap_or(0)) + margin
        });
        Wait {
            id,
            w,
            timer,
            look: timer,
        }
    }
}

/// Unix seconds.
fn now() -> i64 {
    now_ms() / 1000
}

/// The wait's reset is known and at most [`FAR`] after the stop: it ends the wait.
fn timed(w: &LimitWait) -> bool {
    w.resets_at.is_some_and(|r| r - w.at <= FAR)
}

/// `18:50 UTC`.
fn clock(unix: i64) -> String {
    DateTime::from_timestamp(unix, 0).map_or_else(
        || "an unknown time".to_owned(),
        |t| t.format("%H:%M UTC").to_string(),
    )
}

/// The row's line: it must read well alone (the phone and an older app show nothing else).
pub(super) fn text(w: &LimitWait) -> String {
    match w.state {
        LimitState::Waiting => {
            let mut t = "waiting for usage: goes on by itself when an account has room".to_owned();
            if let Some(r) = w.resets_at.filter(|_| timed(w)) {
                t.push_str(&format!(", at the latest {}", clock(r)));
            }
            t
        }
        LimitState::WentOn => format!("usage is back: went on at {}", clock(w.at)),
        LimitState::Cancelled => "will not continue by itself".to_owned(),
        LimitState::GaveUp => {
            "hit the limit three times in a row: send a message to go on".to_owned()
        }
    }
}

/// The limit's name in a push: `5-hour`, `weekly`, `Fable`.
fn limit_name(window: Option<&str>) -> &'static str {
    match window {
        Some("five_hour") => "5-hour",
        Some("seven_day") => "weekly",
        Some("seven_day_overage_included") => "Fable",
        _ => "usage",
    }
}

/// Claude Code's own switch: `"autoContinueAtUsageLimit": false` in `~/.claude/settings.json`.
fn auto_continue(home: &Path) -> bool {
    std::fs::read(home.join(".claude/settings.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .is_none_or(|v| v["autoContinueAtUsageLimit"] != false)
}

impl Actor {
    /// Listens to the active account's usage, and arms the wait a daemon restart interrupted: the
    /// chat's newest row that still says `waiting`.
    pub(super) fn limit_begin(&mut self, d: &Daemon) {
        if self.agent == Agent::Claude {
            self.limit_rx = Some(d.claude_reading.subscribe());
        }
        let open = d.store.read(|c| {
            store_items::items_with_status(c, self.sid, ItemKind::Event, &[ItemStatus::InProgress])
        });
        let waiting = open.unwrap_or_default().into_iter().rev().find_map(|i| {
            let e: Event = serde_json::from_str(i.body.as_deref()?).ok()?;
            Some((i.item_id, e.limit_wait?))
        });
        if let Some((id, w)) = waiting {
            self.wait = Some(Wait::new(id, w, d.cfg.limit_margin));
            // ponytail: a Codex chat's last message is not kept over a restart, so its wait ends here
            if self.agent != Agent::Claude {
                self.limit_end(d, LimitState::Cancelled);
            }
        }
    }

    /// A turn ended at the account's usage limit: the wait starts, or, when one is on (a background
    /// task's report started a turn that failed too), keeps its one row with the new reset.
    pub(super) fn limit_stopped(
        &mut self,
        d: &Daemon,
        base: &str,
        window: Option<String>,
        resets_at: Option<i64>,
    ) {
        let at = now();
        let account = (self.agent == Agent::Claude)
            .then(|| d.claude_reading.borrow().as_ref().map(|r| r.account))
            .flatten();
        if let Some(old) = self.wait.take() {
            let w = LimitWait {
                window: window.or(old.w.window),
                resets_at: resets_at.or(old.w.resets_at),
                state: LimitState::Waiting,
                at,
                account,
            };
            self.limit_write(d, Put::Update(old.id.clone(), limit_body(&w)));
            self.wait = Some(Wait::new(old.id, w, d.cfg.limit_margin));
            return;
        }
        if self.limit_off {
            return;
        }
        let mut w = LimitWait {
            window,
            resets_at,
            state: LimitState::Waiting,
            at,
            account,
        };
        let id = format!("{base}-limit");
        if self.limit_tries >= TRIES {
            // until the user's next message: no wait, and nothing more is sent
            self.limit_off = true;
            w.state = LimitState::GaveUp;
            self.limit_write(d, Put::Done(limit_item(self, &id, &w)));
            return;
        }
        self.limit_write(d, Put::Start(limit_item(self, &id, &w)));
        self.wait = Some(Wait::new(id, w, d.cfg.limit_margin));
    }

    /// Whether a usage limit stopping this chat starts a wait: a Claude chat on Anthropic's own
    /// models (a gateway model has no account of the box behind it), with the setting not off.
    pub(super) fn limit_waits(&self, d: &Daemon) -> bool {
        self.agent == Agent::Claude
            && d.session(self.sid)
                .is_ok_and(|s| !is_gateway(s.model.as_deref()))
            && (self.wait.is_some() || auto_continue(&d.cfg.home))
    }

    /// Goes on when the wait is over: the active account has room (Claude), or the reset has
    /// passed. A Codex chat is brought onto the daemon's active account first.
    pub(super) async fn limit_check(&mut self, d: &Daemon) {
        let Some(w) = &mut self.wait else { return };
        let now = Instant::now();
        if w.look.is_some_and(|t| t <= now) {
            w.look = None;
        }
        let due = w.timer.is_some_and(|t| t <= now);
        let room = self.agent == Agent::Claude
            && d.claude_reading
                .borrow()
                .as_ref()
                .is_some_and(|r| r.frees(&w.w));
        if !due && !room {
            return;
        }
        // an account that changed goes on from there ([`Actor::account_sync`])
        self.account_sync(d).await;
        self.limit_go(d).await;
    }

    /// The wait is over: sends what makes the chat go on, when it can take it (idle, no
    /// compaction running). Claude gets the "continue" (its conversation holds the message that
    /// stopped); Codex gets its last message once more, as after an account switch.
    pub(super) async fn limit_go(&mut self, d: &Daemon) {
        if self.wait.is_none() {
            return;
        }
        let text = match (self.agent, &self.last_prompt) {
            (Agent::Codex, Some((last, _))) => last.clone(),
            _ => RESUME.to_owned(),
        };
        let takes = self.live
            && self.ready().is_ok()
            && self.driver.status() == AgentStatus::Idle
            && self.recompact.is_none()
            && self.moving.is_none();
        let sent = takes.then(|| self.driver.prompt(&text, PromptHow::Queue, &mut self.out));
        if let Some(Err(e)) = &sent {
            tracing::warn!(sid = %self.sid, %e, "the chat was not continued after its usage limit");
        }
        let now = Instant::now();
        if !matches!(sent, Some(Ok(()))) {
            // a replay or a compaction is soon over; a turn that runs ends the wait itself, or
            // stops at the limit and renews it
            if let Some(w) = self.wait.as_mut() {
                w.look = Some(now + RETRY);
            }
            return;
        }
        self.flush().await;
        self.quiet_since = now;
        self.limit_tries += 1;
        // Codex: not sent a third time by the switch a new limit would bring
        self.limit_retry = true;
        self.limit_end(d, LimitState::WentOn);
        self.update(d, None, |s| {
            s.status = SessionStatus::Working;
            s.attention = Attention::None;
        });
        self.commit(d, Vec::new()).await;
    }

    /// A turn ended without the limit: usage is back (something else woke the chat), and the
    /// tries in a row start over.
    pub(super) fn limit_turn_ok(&mut self, d: &Daemon) {
        self.limit_tries = 0;
        if self.recompact.is_none() {
            self.limit_end(d, LimitState::WentOn);
        }
    }

    /// The user sent a message: the wait is theirs to end, and the next stop waits anew.
    pub(super) fn limit_prompted(&mut self, d: &Daemon) {
        self.limit_end(d, LimitState::Cancelled);
        self.limit_tries = 0;
        self.limit_off = false;
    }

    /// The row's button (an interrupt): the wait ends and later stops do not wait, until the
    /// user's next message. `false` when no wait was on.
    pub(super) fn limit_cancel(&mut self, d: &Daemon) -> bool {
        if self.wait.is_none() {
            return false;
        }
        self.limit_end(d, LimitState::Cancelled);
        self.limit_off = true;
        true
    }

    /// What the phone's push says of the turn that just stopped, while its wait is on.
    pub(super) fn limit_push(&self) -> Option<String> {
        let w = self.wait.as_ref()?;
        Some(format!(
            "stopped at the {} limit, goes on by itself",
            limit_name(w.w.window.as_deref())
        ))
    }

    /// The wait is over: its row says how.
    fn limit_end(&mut self, d: &Daemon, state: LimitState) {
        let Some(mut wait) = self.wait.take() else {
            return;
        };
        wait.w.state = state;
        wait.w.at = now();
        self.limit_write(d, Put::Done(limit_item(self, &wait.id, &wait.w)));
    }

    fn limit_write(&self, d: &Daemon, p: Put) {
        if let Err(e) = d.write_items(|tx, _, published| put(tx, self.sid, &p, published)) {
            tracing::warn!(sid = %self.sid, %e, "the wait for usage was not stored");
        }
    }
}

fn limit_body(w: &LimitWait) -> Value {
    body(&Event {
        text: text(w),
        warning: w.state == LimitState::GaveUp,
        limit_wait: Some(w.clone()),
        ..Default::default()
    })
}

/// The wait's row: open while it waits, final once it ended.
fn limit_item(a: &Actor, id: &str, w: &LimitWait) -> femme_proto::state::Item {
    let status = match w.state {
        LimitState::Waiting => ItemStatus::InProgress,
        _ => ItemStatus::Completed,
    };
    new_item(
        a.sid,
        id.to_owned(),
        ItemKind::Event,
        status,
        Some(&limit_body(w)),
        now_ms(),
    )
}

#[cfg(test)]
mod tests {
    use femme_agents::{AgentEvent, StopReason};
    use femme_proto::state::Mode;
    use serde_json::json;

    use super::super::tests::Rig;
    use super::super::{Src, DEEPSEEK};
    use super::*;

    /// What the driver reports for a turn the usage limit stopped.
    fn stopped(resets_at: i64) -> Vec<AgentEvent> {
        vec![
            AgentEvent::TurnStarted,
            AgentEvent::TurnEnded {
                stop: StopReason::Error("usage limit".into()),
                usage: None,
                duration_ms: None,
            },
            AgentEvent::UsageLimit {
                window: Some("five_hour".into()),
                resets_at: Some(resets_at),
            },
        ]
    }

    /// The chat's wait rows: status and body.
    fn rows(rig: &Rig) -> Vec<(ItemStatus, LimitWait)> {
        let all = rig
            .d
            .store
            .read(|c| store_items::page_items(c, rig.a.sid, None, 100));
        let mut v: Vec<_> = all
            .unwrap()
            .into_iter()
            .filter_map(|i| {
                let e: Event = serde_json::from_str(i.body.as_deref()?).ok()?;
                Some((i.status, e.limit_wait?))
            })
            .collect();
        v.reverse();
        v
    }

    /// A background task's report starts a turn that stops at the limit too (17 times in 12
    /// minutes, once): the wait keeps its one row, with the newest reset.
    #[tokio::test]
    async fn more_stops_during_a_wait_keep_the_one_row() {
        let rig = &mut Rig::new(Mode::Headless).await;
        rig.row();
        let reset = now() + 7200;
        for n in 0..3 {
            let events = stopped(reset + n);
            rig.a
                .apply(&rig.d.clone(), Src::Line(n as u64 * 10), events)
                .await;
        }
        let v = rows(rig);
        assert_eq!(v.len(), 1, "{v:?}");
        assert_eq!(v[0].0, ItemStatus::InProgress);
        assert_eq!(v[0].1.state, LimitState::Waiting);
        assert_eq!(v[0].1.resets_at, Some(reset + 2));
        assert_eq!(
            rig.a.limit_push().as_deref(),
            Some("stopped at the 5-hour limit, goes on by itself")
        );
        // a turn of the chat's own that ends well: usage is back
        let fine = vec![
            AgentEvent::TurnStarted,
            AgentEvent::TurnEnded {
                stop: StopReason::EndTurn,
                usage: None,
                duration_ms: None,
            },
        ];
        rig.a.apply(&rig.d.clone(), Src::Line(40), fine).await;
        let v = rows(rig);
        assert_eq!((v.len(), v[0].0), (1, ItemStatus::Completed));
        assert_eq!(v[0].1.state, LimitState::WentOn);
        assert!(rig.a.wait.is_none() && rig.a.limit_push().is_none());
    }

    /// Every Codex account is out: the chat waits like a Claude one, and at the reset its last
    /// message goes to the agent once more, once.
    #[tokio::test]
    async fn a_codex_chat_sends_its_last_message_again_after_the_reset_once() {
        let rig = &mut Rig::new(Mode::Headless).await;
        rig.row();
        let d = rig.d.clone();
        rig.a.agent = Agent::Codex;
        rig.a.driver = femme_agents::driver_for(Agent::Codex);
        rig.a.live = true;
        // the process started and answered `initialize`
        let launch = femme_agents::Launch {
            cwd: "/w".into(),
            ..Default::default()
        };
        rig.a.driver.on_start(&launch, &mut rig.a.out);
        let init: Value = serde_json::from_str(&rig.a.out.lines()[0]).unwrap();
        let answer = json!({"id": init["id"], "result": {}}).to_string();
        rig.a.driver.on_line(0, answer.as_bytes(), &mut rig.a.out);
        rig.a.flush().await;
        rig.a.account_id = Some("acc-1".into());
        rig.a.account_prompted("sort the photos", PromptHow::Queue);

        // the turn fails at the limit, and no account has room; then it ends
        let limit = AgentEvent::UsageLimit {
            window: None,
            resets_at: None,
        };
        let end = AgentEvent::TurnEnded {
            stop: StopReason::Error("usage limit".into()),
            usage: None,
            duration_ms: None,
        };
        let turn = vec![AgentEvent::TurnStarted, limit];
        rig.a.apply(&d, Src::Line(100), turn).await;
        rig.a.apply(&d, Src::Line(200), vec![end]).await;
        let v = rows(rig);
        assert_eq!(v.len(), 1, "{v:?}");
        assert_eq!(
            (v[0].0, v[0].1.state),
            (ItemStatus::InProgress, LimitState::Waiting)
        );
        let sent = |rig: &Rig| -> Vec<String> {
            let held = rig.a.driver.held_prompts();
            held.into_iter().map(|h| h.text).collect()
        };
        rig.a.limit_check(&d).await;
        assert!(sent(rig).is_empty(), "not before the reset");

        // the reset passes
        let w = rig.a.wait.as_mut().unwrap();
        w.timer = Some(Instant::now());
        w.look = w.timer;
        rig.a.on_timer(&d).await;
        assert_eq!(sent(rig), ["sort the photos"], "the last message again");
        assert!(rig.a.limit_retry && rig.a.wait.is_none());
        assert_eq!(rows(rig)[0].1.state, LimitState::WentOn);
        rig.a.on_timer(&d).await;
        rig.a.limit_check(&d).await;
        assert_eq!(sent(rig).len(), 1, "once");
    }

    /// A gateway model has no account of the box behind it: nothing waits for one.
    #[tokio::test]
    async fn a_gateway_chat_does_not_wait() {
        let rig = &mut Rig::new(Mode::Headless).await;
        rig.row();
        rig.a
            .update(&rig.d, None, |s| s.model = Some(DEEPSEEK.to_owned()));
        let events = stopped(now() + 7200);
        rig.a.apply(&rig.d.clone(), Src::Line(0), events).await;
        assert!(rows(rig).is_empty() && rig.a.wait.is_none());
    }

    /// After the row's button no later stop waits, until the user's next message.
    #[tokio::test]
    async fn after_the_button_a_later_stop_does_not_wait() {
        let rig = &mut Rig::new(Mode::Headless).await;
        rig.row();
        let d = rig.d.clone();
        rig.a.apply(&d, Src::Line(0), stopped(now() + 7200)).await;
        assert!(rig.a.limit_cancel(&d));
        rig.a.apply(&d, Src::Line(10), stopped(now() + 7200)).await;
        let v = rows(rig);
        assert_eq!(v.len(), 1, "{v:?}");
        assert_eq!(v[0].1.state, LimitState::Cancelled);
        assert!(
            !rig.a.limit_cancel(&d),
            "no wait: an interrupt is an interrupt"
        );
        rig.a.limit_prompted(&d);
        rig.a.apply(&d, Src::Line(20), stopped(now() + 7200)).await;
        assert_eq!(rows(rig).len(), 2);
    }

    const STOP: i64 = 1_797_040_000;

    fn list(active: u64, five: f64, week: f64, fable: f64, fetched: &str) -> Value {
        let account = |n: u64| {
            json!({"number": n, "active": n == active, "usageStatus": "ok", "usageFetchedAt": fetched,
                "usage": {"fiveHour": {"pct": five}, "sevenDay": {"pct": week},
                          "scoped": [{"name": "Fable", "pct": fable}]}})
        };
        json!({"activeAccountNumber": active, "accounts": [account(1), account(2)]})
    }

    fn wait(window: &str, account: Option<u64>) -> LimitWait {
        LimitWait {
            window: Some(window.into()),
            resets_at: Some(STOP + 3600),
            state: LimitState::Waiting,
            at: STOP,
            account,
        }
    }

    // 2026-12-12T01:46:40Z is STOP
    const BEFORE: &str = "2026-12-12T01:46:00Z";
    const AFTER: &str = "2026-12-12T01:47:10Z";

    #[test]
    fn the_reading_is_the_active_account() {
        let r = Reading::of(&list(2, 4.0, 30.0, 10.0, AFTER)).unwrap();
        assert_eq!((r.account, r.fetched_at), (2, STOP + 30));
        assert!(r.ok && r.room(Some("five_hour")));
        assert_eq!(Reading::of(&json!({"error": "cswap: not found"})), None);
        assert_eq!(Reading::of(&json!({"accounts": [{"number": 1}]})), None);
    }

    #[test]
    fn another_account_with_room_frees_the_chat_at_once() {
        let r = Reading::of(&list(2, 4.0, 30.0, 10.0, BEFORE)).unwrap();
        assert!(r.frees(&wait("five_hour", Some(1))));
        // a full window on it does not
        let full = Reading::of(&list(2, 100.0, 30.0, 10.0, AFTER)).unwrap();
        assert!(!full.frees(&wait("five_hour", Some(1))));
        let week = Reading::of(&list(2, 4.0, 100.0, 10.0, AFTER)).unwrap();
        assert!(!week.frees(&wait("five_hour", Some(1))));
    }

    #[test]
    fn the_account_of_the_stop_needs_a_reading_newer_than_the_stop() {
        let old = Reading::of(&list(1, 97.0, 30.0, 10.0, BEFORE)).unwrap();
        assert!(!old.frees(&wait("five_hour", Some(1))));
        // an account nobody noted at the stop is taken for the same one
        assert!(!old.frees(&wait("five_hour", None)));
        let new = Reading::of(&list(1, 2.0, 30.0, 10.0, AFTER)).unwrap();
        assert!(new.frees(&wait("five_hour", Some(1))));
    }

    #[test]
    fn the_fable_limit_looks_at_the_fable_window_too() {
        let r = Reading::of(&list(2, 4.0, 30.0, 100.0, AFTER)).unwrap();
        assert!(r.frees(&wait("five_hour", Some(1))));
        assert!(!r.frees(&wait("seven_day_overage_included", Some(1))));
    }

    #[test]
    fn an_account_cswap_could_not_read_has_no_room() {
        let mut v = list(2, 0.0, 0.0, 0.0, AFTER);
        v["accounts"][1]["usageStatus"] = json!("token_expired");
        assert!(!Reading::of(&v).unwrap().frees(&wait("five_hour", Some(1))));
    }

    #[test]
    fn the_rows_line_reads_alone() {
        let mut w = wait("five_hour", None);
        assert_eq!(
            text(&w),
            "waiting for usage: goes on by itself when an account has room, at the latest 02:46 UTC"
        );
        // a reset days away ends no wait, so the line promises none
        w.resets_at = Some(STOP + 3 * 24 * 3600);
        assert_eq!(
            text(&w),
            "waiting for usage: goes on by itself when an account has room"
        );
        assert!(Wait::new("i".into(), w.clone(), Duration::ZERO)
            .look
            .is_none());
        w.state = LimitState::WentOn;
        assert_eq!(text(&w), "usage is back: went on at 01:46 UTC");
        w.state = LimitState::Cancelled;
        assert_eq!(text(&w), "will not continue by itself");
        w.state = LimitState::GaveUp;
        assert!(limit_body(&w)["warning"] == true);
    }

    #[test]
    fn the_setting_turns_it_off() {
        let dir = tempfile::tempdir().unwrap();
        assert!(auto_continue(dir.path()), "no settings: on");
        std::fs::create_dir_all(dir.path().join(".claude")).unwrap();
        let f = dir.path().join(".claude/settings.json");
        std::fs::write(&f, r#"{"model":"x"}"#).unwrap();
        assert!(auto_continue(dir.path()));
        std::fs::write(&f, r#"{"autoContinueAtUsageLimit":false}"#).unwrap();
        assert!(!auto_continue(dir.path()));
    }
}
