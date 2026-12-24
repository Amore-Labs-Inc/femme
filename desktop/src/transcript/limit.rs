//! The row of a Claude chat that stopped at a usage limit. The daemon writes an `Event` whose body
//! carries `limit_wait`, and rewrites the same item when the wait ends:
//! `◷ waiting for usage · goes on by itself when an account has room, at the latest 21:50
//! [Don't continue]`, then one muted line saying how it ended.
//!
//! The reading of the body and the wording are pure and tested here; the gpui part only draws
//! them and sends the interrupt.

use femme_proto::rpc::Req;
use femme_proto::state::Item;
use gpui::{
    div, px, AnyElement, Context, ParentElement as _, StatefulInteractiveElement as _, Styled as _,
};

use super::live::Transcript;
use super::mcp::act_button;
use super::rows::column;
use super::select::{Sel, Selectable};
use crate::theme::{muted, warn_text, FONT_MONO};

/// A reset further away than this is not named: "at the latest" a week from now helps nobody.
const NAMED_WITHIN: i64 = 24 * 3600;

/// Where the wait stands (`limit_wait.state`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// The chat stopped and goes on by itself.
    Waiting,
    /// It went on.
    WentOn,
    /// The user said not to continue.
    Cancelled,
    /// It hit the limit again and again: the daemon stopped trying.
    GaveUp,
}

/// An `Event` body's `limit_wait`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitWait {
    /// Where the wait stands.
    pub state: State,
    /// Which limit (`five_hour`, `seven_day`, …), when the daemon knows.
    pub window: Option<String>,
    /// When that limit resets (unix seconds), when the daemon knows.
    pub resets_at: Option<i64>,
    /// While waiting, when the chat stopped; afterwards, when the wait ended (unix seconds).
    pub at: Option<i64>,
}

/// The wait an `Event` is about (its body's `limit_wait`), when it is such a row. A state this
/// build does not know is not one: the row stays a plain event with the daemon's own text.
pub(super) fn limit_wait_of(item: &Item) -> Option<LimitWait> {
    let b: serde_json::Value = serde_json::from_str(item.body.as_deref()?).ok()?;
    let w = b.get("limit_wait")?;
    let state = match w.get("state")?.as_str()? {
        "waiting" => State::Waiting,
        "went_on" => State::WentOn,
        "cancelled" => State::Cancelled,
        "gave_up" => State::GaveUp,
        _ => return None,
    };
    Some(LimitWait {
        state,
        window: w.get("window").and_then(|v| v.as_str()).map(str::to_owned),
        resets_at: w.get("resets_at").and_then(serde_json::Value::as_i64),
        at: w.get("at").and_then(serde_json::Value::as_i64),
    })
}

/// `secs` since the epoch as `HH:MM` in the zone `offset(secs)` seconds east of UTC.
fn hhmm(secs: i64, offset: impl Fn(i64) -> i64) -> String {
    let day = (secs + offset(secs)).rem_euclid(86_400);
    format!("{:02}:{:02}", day / 3600, day % 3600 / 60)
}

impl LimitWait {
    /// The chat still waits: the row has its `[Don't continue]`.
    pub fn waiting(&self) -> bool {
        self.state == State::Waiting
    }

    /// Drawn as a warning rather than a muted note.
    pub fn warning(&self) -> bool {
        self.state == State::GaveUp
    }

    /// The row's line; `offset` says how far the zone is east of UTC at an instant (seconds).
    pub fn line(&self, offset: impl Fn(i64) -> i64) -> String {
        match self.state {
            State::Waiting => {
                let mut out =
                    "◷ waiting for usage · goes on by itself when an account has room".to_owned();
                let near = self
                    .resets_at
                    .zip(self.at)
                    .filter(|(resets, at)| resets - at <= NAMED_WITHIN);
                if let Some((resets, _)) = near {
                    out.push_str(&format!(", at the latest {}", hhmm(resets, offset)));
                }
                out
            }
            State::WentOn => match self.at {
                Some(at) => format!("· usage is back · went on at {}", hhmm(at, offset)),
                None => "· usage is back · went on".to_owned(),
            },
            State::Cancelled => "· will not continue by itself".to_owned(),
            State::GaveUp => {
                "⚠ hit the limit three times in a row · send a message to go on".to_owned()
            }
        }
    }
}

impl Transcript {
    /// `[Don't continue]`: what the composer's Esc sends later in a turn (`Req::Interrupt`), which
    /// the daemon takes as "cancel the wait" while the chat waits. It rewrites the row then.
    fn limit_stop(&mut self, cx: &mut Context<Self>) {
        let Some(sid) = self.items.sid() else {
            return;
        };
        self.request(Req::Interrupt { sid }, cx, |this, res, cx| {
            if let Err(e) = res {
                this.note = Some(format!("still waiting for usage: {e}"));
                cx.notify();
            }
        });
    }

    /// The row of a chat that stopped at a usage limit, in the sign-in row's dress.
    pub(super) fn limit_row(
        &self,
        seq: u64,
        wait: &LimitWait,
        sel: &Sel,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = wait.line(crate::accounts::clock::local_offset);
        let stop = wait.waiting().then(|| {
            act_button(("limit-stop", seq), "Don't continue")
                .on_click(cx.listener(|this, _, _, cx| this.limit_stop(cx)))
        });
        column(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(8.))
                .font_family(FONT_MONO)
                .text_size(px(12.))
                .text_color(if wait.warning() { warn_text() } else { muted() })
                .child(Selectable::new(sel.slot(), text))
                .children(stop),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use femme_proto::state::{ItemKind, ItemStatus};

    fn item(body: &str) -> Item {
        Item {
            sid: femme_proto::Id(1),
            item_id: "t1:limit".into(),
            seq: 1,
            rev: 1,
            kind: ItemKind::Event,
            status: ItemStatus::InProgress,
            preview: String::new(),
            body: Some(body.into()),
            blob_hash: None,
            ts: 0,
            parent: None,
        }
    }

    fn wait(limit_wait: &str) -> LimitWait {
        limit_wait_of(&item(&format!(
            r#"{{"text":"waiting for usage","limit_wait":{limit_wait}}}"#
        )))
        .expect("a limit row")
    }

    /// Istanbul: three hours east, all year.
    fn plus3(_: i64) -> i64 {
        3 * 3600
    }

    // 2026-12-12 17:06:40 UTC
    const AT: i64 = 1_797_095_200;

    #[test]
    fn the_body_is_read_and_unknown_keys_are_ignored() {
        let w = limit_wait_of(&item(
            r#"{"text":"waiting for usage: goes on by itself when an account has room, at the latest 18:50 UTC",
                "limit_wait":{"window":"five_hour","resets_at":1797044400,"state":"waiting","at":1797040000,"account":"b"}}"#,
        ));
        assert_eq!(
            w,
            Some(LimitWait {
                state: State::Waiting,
                window: Some("five_hour".into()),
                resets_at: Some(1_797_044_400),
                at: Some(1_797_040_000),
            })
        );
        let bare = wait(r#"{"state":"waiting","at":5}"#);
        assert_eq!((bare.window, bare.resets_at), (None, None));
    }

    #[test]
    fn a_body_without_limit_wait_is_a_plain_event() {
        assert_eq!(
            limit_wait_of(&item(r#"{"text":"Conversation compacted"}"#)),
            None
        );
        assert_eq!(limit_wait_of(&item(r#"{"text":"x","warning":true}"#)), None);
        assert_eq!(limit_wait_of(&item("not json")), None);
        let mut none = item("");
        none.body = None;
        assert_eq!(limit_wait_of(&none), None);
        // a state from a newer daemon: its own text is shown as it is
        assert_eq!(
            limit_wait_of(&item(
                r#"{"text":"x","limit_wait":{"state":"paused","at":1}}"#
            )),
            None
        );
    }

    #[test]
    fn waiting_names_a_reset_within_a_day_in_local_time() {
        // resets 1h 43m 20s later: 18:50 UTC, 21:50 in Istanbul
        let w = wait(&format!(
            r#"{{"window":"five_hour","resets_at":{},"state":"waiting","at":{AT}}}"#,
            AT + 6200
        ));
        assert_eq!(
            w.line(plus3),
            "◷ waiting for usage · goes on by itself when an account has room, at the latest 21:50"
        );
        assert_eq!(
            w.line(|_| 0),
            "◷ waiting for usage · goes on by itself when an account has room, at the latest 18:50"
        );
        assert!(w.waiting() && !w.warning());
        // exactly a day away is still named
        let day = wait(&format!(
            r#"{{"resets_at":{},"state":"waiting","at":{AT}}}"#,
            AT + 86_400
        ));
        assert!(day.line(plus3).ends_with(", at the latest 20:06"));
    }

    #[test]
    fn waiting_without_a_near_reset_names_no_time() {
        let plain = "◷ waiting for usage · goes on by itself when an account has room";
        let unknown = wait(&format!(r#"{{"state":"waiting","at":{AT}}}"#));
        assert_eq!(unknown.line(plus3), plain);
        let far = wait(&format!(
            r#"{{"window":"seven_day","resets_at":{},"state":"waiting","at":{AT}}}"#,
            AT + 86_401
        ));
        assert_eq!(far.line(plus3), plain);
        assert!(far.waiting());
    }

    #[test]
    fn a_wait_that_ended_says_how() {
        let on = wait(&format!(
            r#"{{"window":"five_hour","resets_at":{},"state":"went_on","at":{AT}}}"#,
            AT + 6200
        ));
        assert_eq!(on.line(plus3), "· usage is back · went on at 20:06");
        // west of UTC, across midnight
        assert_eq!(
            on.line(|_| -18 * 3600),
            "· usage is back · went on at 23:06"
        );
        let off = wait(&format!(r#"{{"state":"cancelled","at":{AT}}}"#));
        assert_eq!(off.line(plus3), "· will not continue by itself");
        let up = wait(&format!(r#"{{"state":"gave_up","at":{AT}}}"#));
        assert_eq!(
            up.line(plus3),
            "⚠ hit the limit three times in a row · send a message to go on"
        );
        assert!(up.warning() && !on.warning() && !off.warning());
        // only a wait still on has its button
        assert!(!on.waiting() && !off.waiting() && !up.waiting());
    }

    #[test]
    fn the_row_uses_the_computers_own_zone() {
        let offset = crate::accounts::clock::local_offset;
        let on = wait(&format!(r#"{{"state":"went_on","at":{AT}}}"#));
        let local = (AT + offset(AT)).rem_euclid(86_400);
        assert_eq!(
            on.line(offset),
            format!(
                "· usage is back · went on at {:02}:{:02}",
                local / 3600,
                local % 3600 / 60
            )
        );
    }
}
