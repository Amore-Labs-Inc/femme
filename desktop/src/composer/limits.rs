//! The account limits left of `send`: how much of the 5-hour and the weekly limit the account this chat
//! runs on has used, in two quiet lines. Hovered, every account of that engine. Chats on engines without
//! such limits show nothing.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::Duration;

use femme_proto::rpc::{Req, Resp};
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
    /// When an Antigravity chat of each box was last on show. Only then is its `agy` asked.
    agy: RefCell<HashMap<BoxId, i64>>,
    /// So many rounds more follow [`SOON`]: one starts `agy`, the next has its answer.
    quick: Cell<u8>,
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
                        .update(cx, |n, cx| n.try_run_on(b, this.ask(b, clock::now()), cx))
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
            let mut waited = Duration::ZERO;
            loop {
                cx.background_executor().timer(SOON).await;
                waited += SOON;
                match this.update(cx, |this, _| this.due(waited)) {
                    Ok(true) => break,
                    Ok(false) => {}
                    Err(_) => return,
                }
            }
        });
        Self {
            source: Source::pick(None),
            docs: HashMap::new(),
            agy: RefCell::default(),
            quick: Cell::new(0),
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

    /// What box `b` is asked.
    fn ask(&self, b: BoxId, now: i64) -> Req {
        // a chat on show is drawn again in every round
        let shown = self.agy.borrow().get(&b).copied();
        if shown.is_some_and(|at| now - at <= 2 * EVERY.as_secs() as i64) {
            api::accounts()
        } else {
            api::accounts_as_known()
        }
    }

    /// Whether the boxes are asked again, `waited` after the last round. Called every [`SOON`].
    fn due(&self, waited: Duration) -> bool {
        let quick = self.quick.get();
        self.quick.set(quick.saturating_sub(1));
        quick > 0 || waited >= EVERY || self.docs.is_empty()
    }

    /// An Antigravity chat of box `b` is on show.
    fn agy_shown(&self, b: BoxId, now: i64) {
        let before = self.agy.borrow_mut().insert(b, now);
        if before.is_none_or(|at| now - at > 2 * EVERY.as_secs() as i64) {
            self.quick.set(2);
        }
    }

    /// The limits behind a chat on box `b`, from what that box said last.
    pub fn limits(&self, b: BoxId, agent: Agent, model: Option<&str>, now: i64) -> Option<Limits> {
        if agent == Agent::Antigravity {
            self.agy_shown(b, now);
        }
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

fn color(tone: Tone) -> Rgba {
    match tone {
        Tone::Calm => muted(),
        Tone::Near => warn_text(),
        Tone::Full => bad(),
    }
}

/// The two lines; `None` while nothing is known of the account in use.
pub fn view(limits: Limits) -> Option<impl IntoElement> {
    let bar = limits.bar();
    if bar.is_empty() {
        return None;
    }
    let line = |(says, tone): (String, Tone)| div().text_color(color(tone)).child(says);
    let lines: Vec<_> = bar.into_iter().map(line).collect();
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
                Tone::Calm if !w.over => ink(),
                t => color(t),
            })
            .child(w.long(now))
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
            agy: RefCell::default(),
            quick: Cell::new(0),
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

    fn silent() -> Accounts {
        Accounts {
            source: Source::Detached,
            docs: HashMap::new(),
            agy: RefCell::default(),
            quick: Cell::new(0),
            _poll: Task::ready(()),
        }
    }

    #[test]
    fn a_box_that_has_not_answered_is_asked_again_soon() {
        let mut a = silent();
        assert!(a.due(SOON));
        let doc = parse_accounts("{}").unwrap();
        a.docs.insert(BoxId::Remote, (doc, 0));
        assert!(!a.due(SOON) && !a.due(EVERY - SOON));
        assert!(a.due(EVERY));
    }

    #[test]
    fn agy_is_asked_only_while_an_antigravity_chat_is_on_show() {
        let mut a = silent();
        let doc = parse_accounts("{}").unwrap();
        a.docs.insert(BoxId::Remote, (doc, 0));
        let full = |a: &Accounts, b, now| a.ask(b, now) == api::accounts();
        a.limits(BoxId::Remote, Agent::Claude, None, 1000);
        assert!(!full(&a, BoxId::Remote, 1000) && !a.due(SOON));

        a.limits(BoxId::Remote, Agent::Antigravity, None, 1000);
        assert!(full(&a, BoxId::Remote, 1000) && !full(&a, BoxId::Local, 1000));
        // one round starts the reading, one fetches it, then it is every round as before
        assert_eq!([(); 3].map(|()| a.due(SOON)), [true, true, false]);
        a.limits(BoxId::Remote, Agent::Antigravity, None, 1030);
        assert!(!a.due(SOON), "still the same chat");

        assert!(full(&a, BoxId::Remote, 1090));
        assert!(!full(&a, BoxId::Remote, 1091), "it was closed");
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
