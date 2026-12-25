//! The select screen as a tree, for a window too small for the picture (`view/scene.rs`) and for
//! people it has no place for: who there is, as a fighting game lets you pick a fighter. The top person, the
//! managers' row and the wires between them stand on the desk's dots; under them the branches of
//! the person the cursor is on. The arrow keys move the cursor, Enter opens, Esc goes back; the
//! pointer moves the cursor where it rests and a click opens. A chat dropped on somebody is filed
//! under them.

use femme_proto::Sid;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    canvas, div, px, AnyElement, App, AppContext as _, Context, Div, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, SharedString, Size, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window,
};
use gpui_component::scroll::ScrollableElement as _;

use super::tree::{self, Rect, PLATE};
use super::OrgView;
use crate::org::fixture::{branch_look, branch_title};
use crate::org::model::{Person, Seat, SeatState};
use crate::org::portrait::{self, Motion};
use crate::org::scene::places;
use crate::sidebar::{status_color, DraggedChat};
use crate::theme::{
    accent, accent_soft, bad, bar, bar_dim, bar_text, ink, muted, neon, on_accent_strong, on_bar,
    panel, paper, pause, queue, shadow, work, BODY_SIZE, FONT_PIXEL, FONT_UI, GUTTER, META_SIZE,
};
use crate::ui::{self, brand_tile, dot, meta, ruled, Brand, Glyph};

/// Size of a branch's box, and the room between two.
const BRANCH_W: f32 = 176.;
const BRANCH_H: f32 = 56.;
const BRANCH_GAP: f32 = 12.;
/// Padding inside the branches' panel.
const PAD: f32 = 12.;
/// The keys of the tree, for its title bar.
const KEYS: &str = "arrows move · enter talks · esc goes back";
/// The least the branches' panel is left with, in height.
const BRANCHES_MIN: f32 = 150.;

/// Where the pieces of the page go for its size.
fn stage_height(high: f32) -> f32 {
    (high - 34. - BRANCHES_MIN - 2. * f32::from(GUTTER)).max(0.)
}

fn at(el: Div, r: Rect) -> Div {
    el.absolute()
        .left(px(r.x))
        .top(px(r.y))
        .w(px(r.w))
        .h(px(r.h))
}

impl OrgView {
    /// The page's size as last laid out; before the first time, a guess from the window.
    pub(super) fn page_size(&self, window: &Window) -> (f32, f32) {
        let size: Size<Pixels> = self.size.get();
        if size.width > px(0.) {
            return (size.width.into(), size.height.into());
        }
        let all = window.viewport_size();
        (f32::from(all.width) - 290., f32::from(all.height) - 54.)
    }

    /// How many branch boxes stand in one row.
    pub(super) fn branches_per_row(&self) -> usize {
        let wide = f32::from(self.size.get().width) - 2. * PAD - 12.;
        (((wide + BRANCH_GAP) / (BRANCH_W + BRANCH_GAP)) as usize).max(1)
    }

    pub(super) fn select_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = self.org.clone();
        let Some(org) = entity.read(cx).data().cloned() else {
            self.no_picture(window, cx);
            return self.nobody(cx);
        };
        if org.person(&self.cursor.person).is_none() {
            self.point_at(self.cursor.step(&org, tree::Dir::Down, 1));
        }
        if let Some(page) = self.scene_page(&org, window, cx) {
            return page;
        }
        let (wide, high) = self.page_size(window);
        let (top, row) = org.ranks();
        let seats = |people: &[&Person]| people.iter().map(|p| p.seats.len()).collect::<Vec<_>>();
        let t = tree::tree(&seats(&top), &seats(&row), wide, stage_height(high));
        // The person under the cursor moves, so there is always something that does.
        let beat = self.frame(true, cx);

        let mut stage = div()
            .relative()
            .flex_none()
            .w_full()
            .h(px(t.high))
            .children(t.wires.iter().map(|w| at(div().bg(ink()), *w)));
        let picked = org.person(&self.cursor.person);
        if let (Some(p), Some(boss)) = (picked, t.top.first()) {
            // The cards end above the wire that runs under them.
            let under = t.wires.get(1).map_or(boss.y + boss.h, |bar| bar.y);
            stage = stage.children(self.cards(p, boss, wide, under - boss.y));
        }
        let boxes = top.iter().zip(&t.top).chain(row.iter().zip(&t.row));
        for (person, rect) in boxes {
            stage = stage.child(self.person_box(person, *rect, t.cell, beat, cx));
        }

        div()
            .id("org-select")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .gap(GUTTER)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .child(self.measure(cx))
            .child(self.header(KEYS, None, cx))
            .children(
                entity
                    .read(cx)
                    .trouble()
                    .map(str::to_owned)
                    .map(super::trouble),
            )
            // The people stand in the middle of what the branches leave free.
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .child(stage),
            )
            .children(picked.map(|p| self.branches(p, high - t.high - 34. - 12., None, cx)))
            .into_any_element()
    }

    /// Keeps the page's size, and draws again when it is another one.
    pub(super) fn measure(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let size = self.size.clone();
        let view = cx.entity().downgrade();
        canvas(
            move |bounds, window, _| {
                if size.replace(bounds.size) != bounds.size {
                    let view = view.clone();
                    window.on_next_frame(move |_, cx| {
                        view.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// The black bar: the screen's name, the keys, `extra`, and the way out.
    pub(super) fn header(
        &self,
        keys: &'static str,
        extra: Option<Stateful<Div>>,
        cx: &mut Context<Self>,
    ) -> Div {
        ruled(div().flex_none()).child(
            ui::title_bar("choose who to talk to")
                .child(
                    div()
                        .flex_none()
                        .text_size(px(18.))
                        .text_color(bar_dim())
                        .child(keys),
                )
                .children(extra)
                .child(
                    ui::title_button("org-close", Glyph::Close).on_click(cx.listener(
                        |t, _, _, cx| {
                            t.close(cx);
                        },
                    )),
                ),
        )
    }

    /// There is no org to show: the daemon lost it while the screen was open.
    fn nobody(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(GUTTER)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .child(self.header(KEYS, None, cx))
            .child(
                ui::card().child(
                    "The daemon has no org chart right now. Your chats are where they were.",
                ),
            )
            .into_any_element()
    }

    /// One person: their box, the plate with their name, and the cursor's frame when it is on them.
    fn person_box(
        &self,
        person: &Person,
        rect: Rect,
        cell: f32,
        beat: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let on = self.cursor.person == person.id;
        let here = on && self.cursor.branch.is_none();
        let id = person.id.clone();
        let (hovered, dropped) = (id.clone(), id.clone());
        let motion = Motion { beat, lively: on };
        let plate = ruled(
            div()
                .flex()
                .items_center()
                .justify_center()
                .w_full()
                .h(px(PLATE))
                .px(px(2.))
                .bg(if on { accent() } else { bar() })
                .text_color(if on { ink() } else { bar_text() }),
        )
        .font_family(FONT_PIXEL)
        .text_size(px(plate_size(&person.title, rect.w)))
        .line_height(px(PLATE - 4.))
        .child(div().truncate().child(person.title.clone()));
        let mut stand = div().size_full().flex().flex_col();
        stand.style().box_shadow = Some(shadow());
        at(div(), rect)
            // The frame is under the box, so a head pokes out over it too; its tag is on top.
            .when(on, |d| d.child(cursor_frame(here, beat)))
            .child(
                stand
                    .child(portrait::faces(&person.seats, cell, motion))
                    .child(plate),
            )
            .when(on, |d| d.child(cursor_tag()))
            // The button is a layer over the box and what pokes out of it, so the ears count too.
            .child(
                div()
                    .id(SharedString::from(format!("org-p-{id}")))
                    .absolute()
                    .top(px(-5. * cell))
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .cursor_pointer()
                    .on_hover(cx.listener(move |t, on: &bool, _, cx| {
                        t.rest_on(hovered.clone(), hovered.clone(), *on, cx)
                    }))
                    .on_click(cx.listener(move |t, _, _, cx| t.go_to(&id, cx)))
                    .drag_over::<DraggedChat>(|d, _, _, _| {
                        d.bg(gpui::Rgba { a: 0.35, ..neon() })
                            .border_2()
                            .border_color(neon())
                    })
                    .on_drop(cx.listener(move |t, chat: &DraggedChat, _, cx| {
                        t.org
                            .update(cx, |o, cx| o.file(chat.sid, Some(&dropped), cx));
                    })),
            )
    }

    /// The two cards beside the top person, at most `high`: whom the cursor is on, and who sits there.
    fn cards(&self, p: &Person, boss: &Rect, wide: f32, high: f32) -> Vec<Div> {
        let room = (boss.x - 28.).min(boss.x + boss.w - 28.);
        if room < 190. || wide < 600. {
            return Vec::new();
        }
        let w = room.min(360.);
        let gap = 28.;
        let who = ui::card()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .font_family(FONT_PIXEL)
                    .text_size(px(40.))
                    .line_height(px(34.))
                    .truncate()
                    .child(p.title.clone()),
            )
            .child(
                div()
                    .text_size(BODY_SIZE)
                    .text_color(muted())
                    .line_clamp(area_lines(high))
                    .text_ellipsis()
                    .child(p.area.clone()),
            )
            .child(meta(counts(p)).mt(px(6.)));
        let seats = ui::card()
            .flex()
            .flex_col()
            .gap(px(10.))
            .children(p.seats.iter().map(seat_line));
        let side = |x: f32, card: Div| {
            div()
                .absolute()
                .left(px(x))
                .top(px(boss.y))
                .w(px(w))
                .child(card)
        };
        vec![
            side(boss.x - gap - w, who),
            side(boss.x + boss.w + gap, seats),
        ]
    }

    /// The panel under the tree: the chats filed under `p`, in rows of small boxes. As high as its
    /// rows, up to `room`; more scroll.
    /// `extra` goes at the end of its title.
    pub(super) fn branches(
        &self,
        p: &Person,
        room: f32,
        extra: Option<Stateful<Div>>,
        cx: &mut Context<Self>,
    ) -> Div {
        let per_row = self.branches_per_row();
        let rows: Vec<_> =
            p.branches
                .chunks(per_row)
                .enumerate()
                .map(|(r, chats)| {
                    // With the tile over its boxes and their shadow, or a row that is scrolled to
                    // would be cut off by the panel's edge.
                    let row = div().flex().flex_none().pt(px(9.)).pb(px(6.));
                    row.gap(px(BRANCH_GAP)).children(
                        chats.iter().enumerate().map(|(i, sid)| {
                            self.branch(*sid, r * per_row + i, cx).into_any_element()
                        }),
                    )
                })
                .collect();
        let empty = rows.is_empty();
        let tall = panel_height(rows.len(), room);
        let title = format!("branches of {}", p.title);
        ruled(div().flex().flex_col().flex_none().h(px(tall)).bg(paper()))
            .child(
                ui::title_bar(title)
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(18.))
                            .text_color(on_bar())
                            .child(p.branches.len().to_string()),
                    )
                    .children(extra),
            )
            .child(if empty {
                div().p(px(PAD)).text_color(muted()).child(
                    "No branches yet. Drag a chat from the sidebar onto somebody to file it.",
                )
            } else {
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("org-branches")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.branches)
                            .p(px(PAD))
                            .pt(px(PAD - 1.))
                            .flex()
                            .flex_col()
                            .gap(px(BRANCH_GAP - 9.))
                            .children(rows),
                    )
                    .vertical_scrollbar(&self.branches)
            })
    }

    /// The name of a branch.
    pub(super) fn branch_name(&self, sid: Sid, cx: &App) -> String {
        let net = self.net.as_ref();
        match net.and_then(|n| n.read(cx).model.sessions.get(&sid)) {
            Some(s) => crate::net::title(s),
            None => branch_title(sid).unwrap_or("a chat that has ended").into(),
        }
    }

    /// A branch: its name, what it is doing, and its model's tile poking out above.
    fn branch(&self, sid: Sid, ix: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let session = self
            .net
            .as_ref()
            .and_then(|n| n.read(cx).model.sessions.get(&sid).cloned());
        let title = self.branch_name(sid, cx);
        let (brand, color) = match &session {
            Some(s) => {
                // A chat the user stopped is at rest here, not in trouble.
                let color = match places::state(Some(s)) {
                    rest @ (SeatState::Paused | SeatState::Interrupted) => state_color(rest),
                    _ => status_color(s),
                };
                (Brand::of(s.agent, s.model.as_deref()), color)
            }
            None => match branch_look(sid) {
                Some((agent, state)) => (Brand::of(agent, None), state_color(state)),
                None => (Brand::Claude, queue()),
            },
        };
        let here = self.cursor.branch == Some(ix);
        let chip = title.clone();
        ruled(
            div()
                .id(SharedString::from(format!("org-b-{sid}")))
                .relative()
                .flex_none()
                .w(px(BRANCH_W))
                .h(px(BRANCH_H))
                .px(px(8.))
                .pt(px(12.))
                .pb(px(4.))
                .bg(panel()),
        )
        .shadow(shadow())
        .cursor_pointer()
        .hover(|s| s.bg(accent_soft()))
        .when(here, |d| d.bg(accent()).border_color(neon()))
        .on_click(cx.listener(move |t, _, _, cx| t.leave_for(sid, cx)))
        .on_drag(DraggedChat { sid, title: chip }, |chat, _, _, cx| {
            cx.new(|_| chat.clone())
        })
        .child(
            div()
                .absolute()
                .top(px(-9.))
                .left(px(8.))
                .child(brand_tile(brand)),
        )
        .child(div().absolute().top(px(6.)).right(px(6.)).child(dot(color)))
        .child(
            div()
                .font_family(FONT_UI)
                .text_size(META_SIZE)
                .line_height(px(16.))
                .text_color(ink())
                .line_clamp(2)
                .text_ellipsis()
                .child(title),
        )
    }
}

/// How many lines of an area fit a card of `high` px, beside its name and its counts.
fn area_lines(high: f32) -> usize {
    ((high - 86.) / 20.).clamp(1., 4.) as usize
}

/// The size a name is set in on a plate `wide` px across: the largest that shows all of it.
fn plate_size(name: &str, wide: f32) -> f32 {
    // A letter of the pixel face is two fifths of its size wide.
    let fits = |size: &f32| name.chars().count() as f32 * 0.4 * size <= wide - 6.;
    let sizes = if wide >= 160. {
        [26., 21., 18., 16.]
    } else {
        [21., 21., 18., 16.]
    };
    sizes.into_iter().find(fits).unwrap_or(16.)
}

/// `7 branches · 1 waits for you`.
pub(super) fn counts(p: &Person) -> String {
    let n = p.branches.len();
    let mut line = format!("{n} {}", if n == 1 { "branch" } else { "branches" });
    if p.seats.iter().any(|s| s.state.needs_you()) {
        line.push_str(" · waits for you");
    }
    line
}

/// The height of a branch panel of `rows` rows in a room of `room` px, never less than the least
/// panel. The open list of the picture is measured with it as well.
pub(super) fn panel_height(rows: usize, room: f32) -> f32 {
    (rows.max(1) as f32 * (BRANCH_H + BRANCH_GAP + 6.) + 2. * PAD + 34.).min(room.max(BRANCHES_MIN))
}

/// The dot of a seat's state.
pub(super) fn state_color(state: SeatState) -> gpui::Rgba {
    match state {
        SeatState::Working => work(),
        SeatState::Waiting => pause(),
        s if s.troubled() => bad(),
        _ => queue(),
    }
}

/// A seat on the right-hand card: name, effort, model, and what it is doing.
fn seat_line(seat: &Seat) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(FONT_PIXEL)
                        .text_size(px(26.))
                        .line_height(px(22.))
                        .font_weight(FontWeight::NORMAL)
                        .child(seat.title().to_owned()),
                )
                .children((seat.power() > 0).then(|| portrait::pips(seat.power(), seat.tint()))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(dot(state_color(seat.state)))
                .child(meta(seat.state.word()))
                .child(div().flex_1())
                .child(meta(seat.engine())),
        )
}

/// The cursor: a thick frame around the box. It blinks while it is on the person
/// themselves, and holds still while it is down among their branches.
fn cursor_frame(here: bool, beat: bool) -> Div {
    let color = if here && beat { ink() } else { neon() };
    div()
        .absolute()
        .top(px(-5.))
        .bottom(px(-5.))
        .left(px(-5.))
        .right(px(-5.))
        .border_4()
        .border_color(color)
}

/// The cursor's tag: player one.
fn cursor_tag() -> Div {
    ruled(
        div()
            .absolute()
            .top(px(-24.))
            .left(px(-5.))
            .px(px(5.))
            .bg(neon())
            .text_color(on_accent_strong()),
    )
    .font_family(FONT_PIXEL)
    .text_size(px(20.))
    .line_height(px(17.))
    .child("1P")
}

#[cfg(test)]
mod tests {
    use super::{area_lines, plate_size};

    #[test]
    fn a_long_name_is_set_smaller_until_it_fits_its_plate() {
        assert_eq!(plate_size("Exposure & art", 192.), 26.);
        assert_eq!(plate_size("Exposure & art", 128.), 21.);
        assert_eq!(plate_size("Exposure & art", 96.), 16.);
        assert_eq!(plate_size("Desk", 96.), 21.);
    }

    #[test]
    fn a_card_shows_as_much_of_an_area_as_fits_over_the_wire() {
        assert_eq!(area_lines(109.), 1);
        assert_eq!(area_lines(129.), 2);
        assert_eq!(area_lines(400.), 4);
    }
}
