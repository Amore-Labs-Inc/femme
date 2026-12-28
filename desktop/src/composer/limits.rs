//! The account limits left of `send`: how much of the 5-hour and the weekly limit the account this chat
//! runs on has used, in two quiet lines. Hovered, every account of that engine. Chats on engines without
//! such limits show nothing.

use std::collections::HashMap;
use std::time::Duration;

use femme_proto::rpc::Resp;
use femme_proto::state::Agent;
use gpui::{
    div, px, App, AppContext as _, Context, Entity, EntityId, FontWeight, Global,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Rgba,
    StatefulInteractiveElement as _, Styled as _, Task, WeakEntity,
};
use gpui_component::tooltip::Tooltip;

use crate::accounts::limits::{self, Limits, Row, Tone, OLD};
use crate::accounts::model::{parse_accounts, AccountsDoc};
use crate::accounts::{api, clock, source::Source};
use crate::net::{BoxId, Net};
use crate::theme::{bad, ink, muted, paper, warn_text, FONT_MONO, FONT_PIXEL, META_SIZE};

/// How often the box is asked. It answers from what it read last.
const EVERY: Duration = Duration::from_secs(30);
/// While no box has answered yet, as when the app starts before its link is up.
const SOON: Duration = Duration::from_secs(5);
/// The width of `5h ~100%`: the message box beside it keeps its own while the digits change.
const WIDTH: Pixels = px(60.);

/// The card hangs from the pointer: this much air over and under it, the height of the two lines, keeps
/// it off the numbers wherever on them the pointer is.
const CLEAR: Pixels = px(42.);

/// Each box's accounts, asked for once however many composers are open.
pub struct Accounts {
    source: Source,
    /// What each box said last, and when.
    docs: HashMap<BoxId, (AccountsDoc, i64)>,
    _poll: Task<()>,
}

/// The [`Accounts`] of each connection, while a composer holds them.
#[derive(Default)]
struct Shared(HashMap<EntityId, WeakEntity<Accounts>>);

impl Global for Shared {}

impl Accounts {
    /// The accounts behind `net`, shared with the other composers.
    pub fn of(net: &Entity<Net>, cx: &mut App) -> Entity<Accounts> {
        let id = net.entity_id();
        let known = cx.default_global::<Shared>().0.get(&id);
        if let Some(there) = known.and_then(WeakEntity::upgrade) {
            return there;
        }
        let new = cx.new(|cx| Accounts::new(net.downgrade(), cx));
        cx.default_global::<Shared>().0.insert(id, new.downgrade());
        new
    }

    fn new(net: WeakEntity<Net>, cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn(async move |this, cx| loop {
            for b in [BoxId::Remote, BoxId::Local] {
                let asked = this.update(cx, |this, cx| match (&this.source, b) {
                    (Source::Fixture(_), BoxId::Local) => None,
                    (Source::Fixture(_), _) => Some(this.source.send(api::accounts(), cx)),
                    _ => net
                        .update(cx, |n, cx| n.try_run_on(b, api::accounts(), cx))
                        .ok(),
                });
                let Ok(asked) = asked else { return };
                let Some(asked) = asked else { continue };
                let got = match asked.await {
                    Ok(Resp::BoardApi { status: 200, body }) => parse_accounts(&body).ok(),
                    _ => None,
                };
                if this.update(cx, |this, cx| this.got(b, got, cx)).is_err() {
                    return;
                }
            }
            let Ok(wait) = this.update(cx, |this, _| pause(!this.docs.is_empty())) else {
                return;
            };
            cx.background_executor().timer(wait).await;
        });
        Self {
            source: Source::pick(None),
            docs: HashMap::new(),
            _poll: poll,
        }
    }

    /// Drawn again also when nothing new came: a reading gets old and a window is reset with time alone.
    fn got(&mut self, b: BoxId, doc: Option<AccountsDoc>, cx: &mut Context<Self>) {
        if let Some(doc) = doc {
            self.docs.insert(b, (doc, clock::now()));
        }
        cx.notify();
    }

    /// The limits behind a chat on box `b`, from what that box said last.
    pub fn limits(&self, b: BoxId, agent: Agent, model: Option<&str>, now: i64) -> Option<Limits> {
        let (doc, at) = self.docs.get(&b)?;
        let mut limits = limits::of(doc, agent, model, now)?;
        if now - at > OLD {
            limits.age();
        }
        Some(limits)
    }
}

/// The accounts panel was just told `doc` (after a switch, say): the bars show it without waiting for the
/// next round.
pub fn heard(net: &Entity<Net>, doc: &AccountsDoc, cx: &mut App) {
    let known = cx.default_global::<Shared>().0.get(&net.entity_id());
    let Some(accounts) = known.and_then(WeakEntity::upgrade) else {
        return;
    };
    let b = net.read(cx).model.route(&api::accounts());
    accounts.update(cx, |a, cx| a.got(b, Some(doc.clone()), cx));
}

/// How long until the boxes are asked again.
fn pause(known: bool) -> Duration {
    if known {
        EVERY
    } else {
        SOON
    }
}

fn color(tone: Tone) -> Rgba {
    match tone {
        Tone::Calm => muted(),
        Tone::Near => warn_text(),
        Tone::Full => bad(),
    }
}

/// The two lines; `None` while nothing is known of the account in use.
pub fn view(limits: Limits) -> Option<impl IntoElement> {
    if limits.current().is_empty() {
        return None;
    }
    let line = |w: &limits::Window| div().text_color(color(w.tone())).child(w.short());
    let lines: Vec<_> = limits.current().into_iter().map(line).collect();
    Some(
        div()
            .id("c-limits")
            .flex_none()
            .w(WIDTH)
            .flex()
            .flex_col()
            .items_end()
            .gap(px(2.))
            .pb(px(2.))
            .font_family(FONT_MONO)
            .text_size(META_SIZE)
            .whitespace_nowrap()
            .children(lines)
            .tooltip(move |window, cx| {
                let limits = limits.clone();
                Tooltip::element(move |_, _| card(&limits))
                    .bg(paper())
                    .my(CLEAR)
                    .build(window, cx)
            }),
    )
}

fn card(limits: &Limits) -> impl IntoElement {
    let now = clock::now();
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .p(px(6.))
        .bg(paper())
        .text_color(ink())
        .font_family(FONT_MONO)
        .text_size(META_SIZE)
        .child(
            div()
                .font_family(FONT_PIXEL)
                .text_size(px(18.))
                .child(format!("{} limits used", limits.of)),
        )
        .children(limits.rows.iter().map(|r| account(r, now)))
}

fn account(row: &Row, now: i64) -> impl IntoElement {
    let weight = if row.active {
        FontWeight::BOLD
    } else {
        FontWeight::NORMAL
    };
    let windows = row.windows.iter().map(|w| {
        div()
            .w(px(132.))
            .whitespace_nowrap()
            .text_color(match w.tone() {
                Tone::Calm => ink(),
                t => color(t),
            })
            .child(format!("{} {}", w.label, w.usage.text(now)))
    });
    let windows: Vec<_> = windows.collect();
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .font_weight(weight)
                .child(
                    div()
                        .w(px(16.))
                        .flex_none()
                        .child(if row.active { "▸" } else { "" }),
                )
                .child(div().w(px(230.)).truncate().child(row.name.clone()))
                .children(windows),
        )
        .children(row.note.clone().map(|n| {
            div()
                .pl(px(16.))
                .max_w(px(510.))
                .text_color(muted())
                .child(n)
        }))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::TestAppContext;

    use super::*;
    use crate::theme::{contrast, DARK, LIGHT};

    /// A box that stays silent, or says the same again, still has its numbers drawn anew: they get old.
    #[gpui::test]
    fn every_round_draws_again_and_an_old_answer_is_marked(cx: &mut TestAppContext) {
        let accounts = cx.new(|_| Accounts {
            source: Source::pick(None),
            docs: HashMap::new(),
            _poll: Task::ready(()),
        });
        let drawn = Rc::new(Cell::new(0));
        let count = drawn.clone();
        let _watch = cx.update(|cx| cx.observe(&accounts, move |_, _| count.set(count.get() + 1)));
        let used = r#"{"codex":{"active":1,"accounts":[{"number":1,"active":true,"signed_in":true,
            "usage":{"windows":[{"label":"5h","used_percent":97}]}}]}}"#;
        let doc = parse_accounts(used).unwrap();
        for said in [Some(doc.clone()), Some(doc), None] {
            accounts.update(cx, |a, cx| a.got(BoxId::Remote, said, cx));
        }
        assert_eq!(drawn.get(), 3);
        accounts.read_with(cx, |a, _| {
            let at = a.docs[&BoxId::Remote].1;
            let bar = |now| {
                let l = a.limits(BoxId::Remote, Agent::Codex, None, now).unwrap();
                let w = l.current()[0].clone();
                (w.short(), w.tone())
            };
            assert_eq!(bar(at + OLD), ("5h 97%".to_owned(), Tone::Full));
            assert_eq!(bar(at + OLD + 1), ("5h ~97%".to_owned(), Tone::Calm));
        });
    }

    #[test]
    fn a_box_that_has_not_answered_is_asked_again_soon() {
        assert_eq!(pause(false), SOON);
        assert_eq!(pause(true), EVERY);
    }

    /// The lines are read on the composer's paper, small.
    #[test]
    fn every_tone_can_be_read_in_light_and_dark() {
        for p in [&LIGHT, &DARK] {
            for color in [p.muted, p.warn_text, p.bad, p.ink] {
                let c = contrast(color, p.paper);
                assert!(c >= 4.5, "{color:?} on paper: {c:.2}");
            }
        }
    }
}
