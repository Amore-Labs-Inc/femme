//! The shell's side of the org chart ([`crate::org`], docs/org.md): giving its screens the centre,
//! the head in the corner of a chat, the card that offers to move, and the slide to another person.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use femme_proto::Sid;
use gpui::{
    canvas, div, px, relative, AnyElement, AppContext as _, Context, Entity,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window,
};
use gpui_component::tooltip::Tooltip;

use super::FemmeApp;
use crate::composer::Composer;
use crate::frame::Centre;
use crate::net::Net;
use crate::org::model::Place;
use crate::org::view::{OrgEvent, OrgView};
use crate::org::{corner, head, offer, Org};
use crate::sidebar::{OnShow, OpenOrg, OpenPerson, Sidebar};
use crate::theme::surface;
use crate::ui::ruled;

/// How long the centre takes to slide over to another person: a screen's width, not a panel's
/// 16 px, so longer than [`crate::motion`]'s.
const SHIFT: Duration = Duration::from_millis(320);

/// What this window remembers for the org.
#[derive(Default)]
pub(super) struct OrgUi {
    /// How wide the transcript was last laid out: the corner's head fits beside its text.
    wide: Rc<Cell<f32>>,
    /// The slide under way: since when, and from which side (1: from the right).
    shift: Option<(Instant, f32)>,
    /// Redraws the corner at its head's next frame.
    beat: Option<Task<()>>,
}

/// The org and its view, with the sidebar told where to look.
pub(super) fn install(
    net: Option<Entity<Net>>,
    sidebar: &Entity<Sidebar>,
    composer: &Entity<Composer>,
    cx: &mut Context<FemmeApp>,
) -> (Entity<Org>, Entity<OrgView>) {
    let org = cx.new(|cx| Org::new(net.clone(), cx));
    let view = cx.new(|cx| OrgView::new(org.clone(), net, cx));
    sidebar.update(cx, |s, cx| s.set_org(org.clone(), cx));
    composer.update(cx, |c, cx| c.set_org(org.clone(), cx));
    (org, view)
}

pub(super) fn subscribe(
    org: &Entity<Org>,
    view: &Entity<OrgView>,
    sidebar: &Entity<Sidebar>,
    window: &mut Window,
    cx: &mut Context<FemmeApp>,
) -> [Subscription; 5] {
    [
        cx.observe(org, |_, _, cx| cx.notify()),
        cx.observe(view, |t, view, cx| {
            let view = view.read(cx);
            let now = match view.pair() {
                Some(id) => OnShow::Pair(id.to_owned()),
                None if view.is_open() => OnShow::Everyone,
                None => OnShow::Session,
            };
            t.sidebar.update(cx, |s, cx| s.set_on_show(now, cx));
            cx.notify();
        }),
        cx.subscribe_in(view, window, |t, _, ev: &OrgEvent, window, cx| {
            t.on_org(ev, window, cx)
        }),
        cx.subscribe_in(sidebar, window, |t, _, _: &OpenOrg, window, cx| {
            t.toggle_org(window, cx)
        }),
        cx.subscribe_in(sidebar, window, |t, _, ev: &OpenPerson, window, cx| {
            t.screen.update(cx, |s, cx| s.close(window, cx));
            t.org_view.update(cx, |v, cx| v.go_to(&ev.0, cx));
        }),
    ]
}

/// The head of whom the user is talking with, and where it goes.
pub(super) enum Corner {
    /// In a strip above the transcript.
    Above(AnyElement),
    /// Over the transcript, beside its text.
    Over(AnyElement),
}

impl FemmeApp {
    fn on_org(&mut self, ev: &OrgEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            OrgEvent::Show(sid) => {
                self.open_session(*sid, cx);
                self.land_focus(window, cx);
            }
            OrgEvent::Closed | OrgEvent::Page => self.land_focus(window, cx),
            OrgEvent::Shift(side) => self.org_ui.shift = Some((Instant::now(), *side)),
        }
        cx.notify();
    }

    /// mod+1, 2, 3: a pair's switch goes to its place `n`, wherever in the window the keyboard is.
    /// With no pair on show the key is whoever's it is.
    pub(super) fn turn_switch(&mut self, n: usize, cx: &mut Context<Self>) {
        if !self.org_view.update(cx, |v, cx| v.turn_switch(n, cx)) {
            cx.propagate();
        }
    }

    /// mod+shift+o, the sidebar's button and the head in the corner: the select screen opens on the
    /// person of the chat on show, or closes. Without an org on the daemon there is nothing to open.
    pub(super) fn toggle_org(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.org.read(cx).data().is_none() {
            return;
        }
        let sid = self.shown.sid;
        self.screen.update(cx, |s, cx| s.close(window, cx));
        let closed = self.org_view.update(cx, |v, cx| {
            let closed = v.close(cx);
            if !closed {
                v.select(sid, cx);
            }
            closed
        });
        if !closed {
            self.focus_centre(window, cx);
        }
        cx.notify();
    }

    /// Esc that nobody took, from the sidebar say: the org's screens go back a step by it.
    pub(super) fn org_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let k = &ev.keystroke;
        let esc = k.key == "escape" && !k.modifiers.modified();
        if esc && matches!(self.centre_now(cx), Centre::Org) {
            self.org_view.update(cx, |v, cx| v.back(window, cx));
            cx.stop_propagation();
        }
    }

    /// Another session is on show. The org gives the centre back, unless the session is one of the
    /// chats of the very pair on the versus screen (the daemon has just made it).
    pub(super) fn leave_org_for(&mut self, sid: Option<Sid>, cx: &mut Context<Self>) {
        let own = self.org_view.read(cx).pair().is_some_and(|id| {
            let org = self.org.read(cx).data();
            let person = org.and_then(|o| o.person(id));
            person.zip(sid).is_some_and(|(p, sid)| p.holds(sid))
        });
        if !own {
            self.org_view.update(cx, |v, cx| v.close(cx));
        }
    }

    /// The head in the corner of the transcript of `sid`: whom the user is talking with.
    pub(super) fn org_corner(
        &self,
        sid: Sid,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Corner> {
        let org = self.org.read(cx).data()?;
        let wide = match self.org_ui.wide.get() {
            w if w > 0. => w,
            _ => f32::from(window.viewport_size().width) - 290.,
        };
        let corner = corner::corner(org, sid, wide, self.org_beats(cx))?;
        let tip = corner::tip(org, sid);
        let (measured, me) = (self.org_ui.wide.clone(), cx.entity().downgrade());
        let measure = canvas(
            move |bounds, window, _| {
                let now = f32::from(bounds.size.width);
                if (measured.replace(now) - now).abs() > 0.5 {
                    let me = me.clone();
                    window.on_next_frame(move |_, cx| {
                        me.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
            },
            |_, _, _, _| {},
        );
        let measure = measure.absolute().w_full().h(px(1.));
        let head = div()
            .id("org-corner")
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_click(cx.listener(|t, _, window, cx| t.toggle_org(window, cx)))
            .child(corner.picture);
        Some(if corner.strip {
            let strip = ruled(
                div()
                    .relative()
                    .flex()
                    .flex_none()
                    .px(px(10.))
                    .bg(surface()),
            );
            Corner::Above(strip.child(measure).child(head).into_any_element())
        } else {
            let over = div().absolute().top_0().left_0().w_full().child(measure);
            let head = head.absolute().top_0().left(px(10.));
            Corner::Over(over.child(head).into_any_element())
        })
    }

    /// The seat on show is working: its head in the corner moves, slowly, beside the text.
    fn org_corner_moves(&self, cx: &Context<Self>) -> bool {
        let Centre::Transcript(sid) = self.centre_now(cx) else {
            return false;
        };
        let place = self.org.read(cx).data().and_then(|o| o.place(sid));
        let moving = matches!(place, Some(Place::Seat(_, s)) if head::moves(s, false));
        moving && !cx.reduce_motion() && !crate::power::low()
    }

    fn org_beats(&self, cx: &Context<Self>) -> bool {
        self.org_corner_moves(cx) && head::beat(head::CALM)
    }

    /// Called as the window is drawn: asks for the corner's next frame while its head moves.
    pub(super) fn org_tick(&mut self, cx: &mut Context<Self>) {
        if self.org_ui.beat.is_some() || !self.org_corner_moves(cx) {
            return;
        }
        self.org_ui.beat = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(head::next_beat(head::CALM))
                .await;
            this.update(cx, |t, cx| {
                t.org_ui.beat = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Called as the window is drawn: the org's picture gives its textures back once it is not on show,
    /// and stands still under the board.
    pub(super) fn org_away(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.centre_now(cx) == Centre::Org;
        let covered = self.board.read(cx).is_open();
        self.org_view
            .update(cx, |v, cx| v.put_away(shown, covered, window, cx));
    }

    /// The card over the message box when the chat on show offers to move the user.
    pub(super) fn org_offer(&self, sid: Sid, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (o, to) = self.org.read(cx).data()?.offer_from(&[sid])?;
        let (o, to) = (o.clone(), to.clone());
        let (go, stay, target) = (o.id.clone(), o.id.clone(), to.id.clone());
        let card = offer::card(
            &o,
            &to,
            cx.listener(move |t, _, _, cx| {
                t.org
                    .update(cx, |org, cx| offer::answer(org, &go, true, cx));
                t.org_view
                    .update(cx, |v, cx| v.move_to(Some(sid), &target, cx));
            }),
            cx.listener(move |t, _, window, cx| {
                t.org
                    .update(cx, |org, cx| offer::answer(org, &stay, false, cx));
                t.land_focus(window, cx);
            }),
        );
        Some(card.into_any_element())
    }

    /// `centre` on its way in from the side while the view shifts to another person.
    pub(super) fn shifted(&self, centre: AnyElement, window: &Window) -> AnyElement {
        let Some((since, side)) = self.org_ui.shift else {
            return centre;
        };
        let t = since.elapsed().as_secs_f32() / crate::motion::scaled(SHIFT).as_secs_f32();
        if t >= 1. {
            return centre;
        }
        window.request_animation_frame();
        // Fast in, soft stop.
        let left = side * (1. - t).powi(3);
        div()
            .size_full()
            .overflow_hidden()
            .child(
                div()
                    .relative()
                    .size_full()
                    .left(relative(left))
                    .child(centre),
            )
            .into_any_element()
    }
}
