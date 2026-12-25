//! What lies over the picture of the select screen: the layers the mouse finds, the names, the counts
//! of those without a place and their list, and the line below that says whom the cursor is on.

use std::collections::HashMap;

use femme_proto::Sid;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, App, AppContext as _, Context, Div, FontWeight, InteractiveElement as _,
    ParentElement as _, Rgba, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
};

use super::super::select::{counts, panel_height, state_color};
use super::super::OrgView;
use crate::org::model::{self, Org, Person};
use crate::org::portrait;
use crate::org::scene::art::Art;
use crate::org::scene::lay::Lay;
use crate::org::scene::places::{self, Target};
use crate::org::scene::walk::At;
use crate::org::scene::{pick, Cut, Scene, Seat, Spot, When};
use crate::sidebar::DraggedChat;
use crate::theme::{
    accent, bar_dim, ink, muted, neon, panel, pause, rgb8, text_on, BODY_SIZE, FONT_PIXEL,
};
use crate::ui::{self, dot, meta, ruled};

/// A name's height in art pixels, and the least side of what can be clicked.
pub(super) const NAME: i32 = 8;
/// The most a mark over a head is wide and high, in art pixels.
const MARK: i32 = 12;
/// The widest the plate of a count gets: `+12 !`.
const COUNT: i32 = 22;
pub(super) const HIT: i32 = 14;
/// The numbers of the counts' layers start here, over those of the people.
const COUNTS: usize = 1000;
/// The widest a worker's name gets.
const NAME_W: f32 = 260.;

impl OrgView {
    /// A layer over everybody and every egg, from the back to the front; whoever is in front takes
    /// the mouse alone.
    pub(super) fn hits(&self, org: &Org, lay: Lay, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let Some(art) = &self.house.art else {
            return Vec::new();
        };
        let all = places::targets(&art.scene, &org.people, &self.house.table);
        let hits = all.into_iter().enumerate().map(|(n, (target, cut))| {
            let id = SharedString::from(format!("org-s-{n}-{target:?}"));
            let el = lay.over(div(), cut).id(id).occlude();
            match target {
                Target::Egg(i) => {
                    let click = art.scene.eggs[i].when == When::Click;
                    el.when(click, |d| {
                        d.cursor_pointer()
                            .on_click(cx.listener(move |t, _, _, cx| t.play(i, cx)))
                    })
                    .when(!click, |d| {
                        d.on_hover(cx.listener(move |t, on: &bool, _, cx| {
                            if *on {
                                t.play(i, cx);
                            }
                        }))
                    })
                }
                Target::Lead(p) => {
                    let open = p.clone();
                    self.table_of(el, n, p, None, cx)
                        .on_click(cx.listener(move |t, _, _, cx| t.go_to(&open, cx)))
                }
                Target::Worker(p, sid) => {
                    let title = self.branch_name(sid, cx);
                    self.table_of(el, n, p, Some(sid), cx)
                        .on_click(cx.listener(move |t, _, _, cx| t.leave_for(sid, cx)))
                        .on_drag(DraggedChat { sid, title }, |chat, _, _, cx| {
                            cx.new(|_| chat.clone())
                        })
                }
            }
        });
        hits.collect()
    }

    /// What everybody at the table of `person` does for the mouse: the cursor follows a pointer that
    /// rests there, and a chat dropped there is filed there. `layer` is this layer's own number.
    fn table_of(
        &self,
        el: Stateful<Div>,
        layer: usize,
        person: String,
        worker: Option<Sid>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (to, over) = (person.clone(), person.clone());
        el.cursor_pointer()
            .on_hover(cx.listener(move |t, on: &bool, _, cx| {
                if worker.is_some() {
                    let now = worker.filter(|_| *on);
                    if *on || t.house.hover == worker {
                        t.house.hover = now;
                        cx.notify();
                    }
                }
                t.rest_on(layer.to_string(), person.clone(), *on, cx);
            }))
            .on_drag_move::<DraggedChat>(cx.listener(
                move |t, ev: &gpui::DragMoveEvent<DraggedChat>, _, cx| {
                    let on = ev.bounds.contains(&ev.event.position);
                    let is = t.house.over.as_ref().is_some_and(|(n, _)| *n == layer);
                    if on != is {
                        // Every layer hears of every move: one takes back only what it said itself.
                        t.house.over = on.then(|| (layer, over.clone()));
                        cx.notify();
                    }
                },
            ))
            .drag_over::<DraggedChat>(|d, _, _, _| {
                d.bg(gpui::Rgba { a: 0.35, ..neon() })
                    .border_2()
                    .border_color(neon())
            })
            .on_drop(cx.listener(move |t, chat: &DraggedChat, _, cx| {
                t.org.update(cx, |o, cx| o.file(chat.sid, Some(&to), cx));
            }))
    }

    /// Something set egg `i` off.
    fn play(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.still(cx) {
            return;
        }
        let now = self.house.now(cx);
        let h = &mut self.house;
        if let (Some(conductor), Some(art)) = (&mut h.conductor, &h.art) {
            conductor.trigger(&art.scene, i, now);
            cx.notify();
        }
    }

    /// The names: every manager's, and that of the worker under the pointer or the cursor. A name the
    /// open list covers moves just past the list's near edge; the names of one person move together,
    /// so a pair's name stays above its two.
    pub(super) fn names(&self, org: &Org, lay: Lay, wide: f32, high: f32, cx: &App) -> Vec<Div> {
        let h = &self.house;
        let Some(art) = &h.art else {
            return Vec::new();
        };
        let at = self.at(org);
        // (group, name, middle in px, lit). Workers have a group of their own each.
        let mut tags: Vec<(usize, String, (f32, f32), bool)> = Vec::new();
        let mut worker = org.people.len();
        for (n, p) in org.people.iter().enumerate() {
            // A chat held over somebody's table lights their name up: that is where it would go.
            let here = match &h.over {
                Some((_, over)) => *over == p.id,
                None => matches!(&at, At::Person(on) if *on == p.id),
            };
            let mut heads: Vec<Spot> = Vec::new();
            for (lead, s) in art.scene.seated(p) {
                let name = if p.is_pair() {
                    pair_seat(&p.title, s.title())
                } else {
                    p.title.clone()
                };
                let here = here && !p.is_pair();
                let spot = name_spot(&art.scene, &lead.seat, plate_wide(&name, lay));
                heads.push(over_mark(&lead.seat));
                tags.push((n, name, lay.spot(spot), here));
            }
            // A pair's table has a name of its own over those of the two.
            if let ([a, b], true) = (heads.as_slice(), p.is_pair()) {
                let over = [(a[0] + b[0]) / 2, a[1].min(b[1]) - NAME - 1];
                tags.push((n, p.title.clone(), lay.spot(over), here));
            }
            let slots = art.scene.groups.get(&p.id).map_or(0, |g| g.slots.len());
            for n in 0..slots {
                let (Some(seat), Some(sid)) = (art.scene.slot(&p.id, n), h.table.at(&p.id, n))
                else {
                    continue;
                };
                let here = matches!(&at, At::Worker(_, on) if *on == sid);
                if here || h.hover == Some(sid) {
                    let name = self.branch_name(sid, cx);
                    let spot = name_spot(&art.scene, seat, plate_wide(&name, lay));
                    tags.push((worker, name, lay.spot(spot), here));
                    worker += 1;
                }
            }
        }
        let band = self.list_band(org, art, high);
        let half = lay.len(NAME).max(16.) / 2.;
        let lifts: HashMap<usize, f32> = {
            let mut ys: HashMap<usize, Vec<f32>> = HashMap::new();
            for (group, _, (_, y), _) in &tags {
                ys.entry(*group).or_default().push(*y);
            }
            ys.into_iter()
                .map(|(g, ys)| (g, group_lift(&ys, half, high, band)))
                .collect()
        };
        tags.into_iter()
            .map(|(group, name, (x, y), here)| {
                let y = y + lifts.get(&group).copied().unwrap_or(0.);
                name_at(name, (x, y), here, art.ground, lay, wide)
            })
            .collect()
    }

    /// `+3` at each table with more branches than places: opens their list. It says so when one of
    /// those waits for the user, or stopped.
    pub(super) fn counts_left(
        &self,
        org: &Org,
        lay: Lay,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let h = &self.house;
        let Some(art) = &h.art else {
            return Vec::new();
        };
        let at = self.at(org);
        let mut all = Vec::new();
        for p in &org.people {
            let left: Vec<Sid> = h.table.standing(p).collect();
            let (Some(g), false) = (art.scene.groups.get(&p.id), left.is_empty()) else {
                continue;
            };
            let waits = |sid: &Sid| self.worker(*sid, cx).1.needs_you();
            let waits = left.iter().any(waits);
            let here = matches!(&at, At::More(on) if *on == p.id);
            let text = match waits {
                true => format!("+{} !", left.len()),
                false => format!("+{}", left.len()),
            };
            let cut = Cut {
                x: g.more[0] - HIT / 2,
                y: g.more[1] - HIT / 2,
                w: HIT,
                h: HIT,
            };
            let person = p.id.clone();
            let el = lay
                .over(div(), cut)
                .id(SharedString::from(format!("org-more-{}", p.id)))
                .occlude()
                .flex()
                .items_center()
                .justify_center();
            all.push(
                self.table_of(el, COUNTS + all.len(), p.id.clone(), None, cx)
                    .on_click(cx.listener(move |t, _, _, cx| t.open_list(&person, cx)))
                    .child(plate(text, here, waits, art.ground, lay)),
            );
        }
        all
    }

    /// The list of the branches of the person under the cursor, over the half of the picture their
    /// own table is not in.
    /// Where the open list lies, as `clear_of_list` wants it: at the top (true) or the bottom, and its
    /// height. None when no list is open.
    pub(super) fn list_band(&self, org: &Org, art: &Art, high: f32) -> Option<(bool, f32)> {
        if !self.house.listed {
            return None;
        }
        let table = art.scene.groups.get(&self.cursor.person)?;
        let low = table.more[1] > art.scene.size[1] as i32 / 2;
        let of = org.person(&self.cursor.person)?;
        let rows = of.branches.len().div_ceil(self.branches_per_row());
        Some((low, panel_height(rows, high * 0.45)))
    }

    pub(super) fn list(&self, org: &Org, high: f32, cx: &mut Context<Self>) -> Option<Div> {
        let art = self.house.art.as_ref().filter(|_| self.house.listed)?;
        let p = org.person(&self.cursor.person)?;
        let table = art.scene.groups.get(&p.id)?;
        let low = table.more[1] > art.scene.size[1] as i32 / 2;
        let over = div().absolute().left_0().right_0().occlude();
        let over = if low { over.top_0() } else { over.bottom_0() };
        let shut = ui::title_button("org-list-close", ui::Glyph::Close).on_click(cx.listener(
            |t, _, _, cx| {
                t.shut_list();
                cx.notify();
            },
        ));
        Some(over.child(self.branches(p, high * 0.45, Some(shut), cx)))
    }

    /// The line under the picture, `high` px: whom the cursor is on, how many branches they have, and
    /// who sits there and does what.
    pub(super) fn line(&self, p: &Person, high: f32, cx: &mut Context<Self>) -> Div {
        let person = p.id.clone();
        let row = || div().flex().items_center().gap(px(12.)).min_w_0();
        let who = row()
            .flex_1()
            .child(
                div()
                    .flex_none()
                    .font_family(FONT_PIXEL)
                    .text_size(px(26.))
                    .line_height(px(24.))
                    .child(p.title.clone()),
            )
            .child(meta(counts(p)).flex_none().id("org-branch-count").when(
                !p.branches.is_empty(),
                |d| {
                    d.cursor_pointer()
                        .hover(|s| s.text_color(neon()))
                        .on_click(cx.listener(move |t, _, _, cx| t.open_list(&person, cx)))
                },
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(BODY_SIZE)
                    .text_color(muted())
                    .child(p.area.clone()),
            );
        let seats = row().flex_none().children(p.seats.iter().map(seat_words));
        let line = ruled(div().flex().flex_none().h(px(high)).px(px(10.)).bg(panel()));
        // Narrow, those who sit there get a row of their own.
        let line = if high > super::LINE {
            line.flex_col().py(px(4.))
        } else {
            line.items_center().gap(px(12.))
        };
        line.overflow_hidden().child(who).child(seats)
    }

    /// The switch between the scenes, once there are two: the clock's choice, then each of them.
    pub(super) fn scene_switch(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let have = pick::have();
        let on = self.house.name?;
        (have.len() > 1).then(|| {
            let word = match &self.house.picked {
                Some(_) => format!("scene: {on}"),
                None => format!("scene: {on} (auto)"),
            };
            div()
                .id("org-scene-switch")
                .debug_selector(|| "org-scene-switch".into())
                .flex_none()
                .mx(px(12.))
                .cursor_pointer()
                .text_size(px(18.))
                .text_color(bar_dim())
                .hover(|s| s.text_color(neon()))
                .child(word)
                .on_click(cx.listener(|t, _, _, cx| t.next_scene(cx)))
        })
    }

    /// The switch goes one on: the scene on show goes, and the next one starts from nothing.
    fn next_scene(&mut self, cx: &mut Context<Self>) {
        let h = &mut self.house;
        let (have, now) = (pick::have(), pick::Local::now());
        h.picked = pick::next(h.picked.as_deref(), h.name.unwrap_or(""), now, &have);
        pick::save(h.picked.as_deref());
        h.leave();
        cx.notify();
    }
}

/// The name of one seat of a pair, under the pair's own name: `Inference · Neon` is `Neon`, so the two
/// seats' names do not run into each other. A seat named some other way keeps its name.
pub(super) fn pair_seat(pair: &str, title: &str) -> String {
    let own = format!("{} · ", pair.trim());
    match title.strip_prefix(&own).map(str::trim) {
        Some(short) if !short.is_empty() => short.to_owned(),
        _ => title.to_owned(),
    }
}

/// Where a name goes: at its place. One that stands beside or below somebody does so only where it
/// lies on nobody, on no mark and on no count: one longer than the scene meant it goes over their mark.
/// `wide` is its plate's width in art pixels.
pub(super) fn name_spot(scene: &Scene, seat: &Seat, wide: i32) -> Spot {
    let above = over_mark(seat);
    if seat.label[1] <= above[1] {
        return seat.label;
    }
    let plate = around(seat.label, wide, NAME);
    let seats = scene.groups.values().flat_map(|g| {
        let leads = g.leads.iter().map(|l| &l.seat);
        leads.chain(&g.slots)
    });
    let counts = scene.groups.values().map(|g| around(g.more, COUNT, HIT));
    let taken = seats.flat_map(|s| [s.hit, around(s.mark, MARK, MARK)]);
    if taken.chain(counts).any(|t| t.meets(&plate)) {
        above
    } else {
        seat.label
    }
}

/// The place of a name over the mark of its person.
pub(super) fn over_mark(seat: &Seat) -> Spot {
    let ([x, y], [middle, mark]) = (seat.label, seat.mark);
    let up = mark - MARK / 2 - NAME / 2;
    // A name that has its place at somebody's side goes back over their head.
    let aside = y > up && (x - middle).abs() > MARK / 2;
    [if aside { middle } else { x }, y.min(up)]
}

fn around([x, y]: Spot, w: i32, h: i32) -> Cut {
    Cut {
        x: x - w / 2,
        y: y - h / 2,
        w,
        h,
    }
}

/// How wide the plate of `name` is, in art pixels: a letter of the pixel face is two fifths of its
/// size wide.
pub(super) fn plate_wide(name: &str, lay: Lay) -> i32 {
    let text = (name.chars().count() as f32 * 0.4 * letters(lay)).min(NAME_W);
    ((text + 8.) / lay.len(1)).ceil() as i32
}

/// The size of the letters of a name.
fn letters(lay: Lay) -> f32 {
    (lay.len(NAME) * 1.05).clamp(16., 30.)
}

fn plate(text: String, here: bool, waits: bool, ground: Rgba, lay: Lay) -> Div {
    let (back, front) = match (here, waits) {
        (true, _) => (accent(), ink()),
        (_, true) => (pause(), text_on(pause())),
        _ => (Rgba { a: 0.82, ..ground }, rgb8(0xF2E9D8)),
    };
    let size = letters(lay);
    div()
        .flex_none()
        .px(px(4.))
        .bg(back)
        .text_color(front)
        .font_family(FONT_PIXEL)
        .text_size(px(size))
        .line_height(px((size * 0.95).round()))
        .font_weight(FontWeight::NORMAL)
        .child(div().max_w(px(NAME_W)).truncate().child(text))
}

/// How far a group of names moves so that the open list covers none of them: the largest move one of
/// them needs, so the group keeps its shape. `band` is the list's side (true: at the top) and its
/// height in px. A name is covered when any of it is under the list.
pub(super) fn group_lift(ys: &[f32], half: f32, stage: f32, band: Option<(bool, f32)>) -> f32 {
    match band {
        Some((true, px)) => ys
            .iter()
            .filter(|y| **y - half < px)
            .map(|y| px + half + 4. - y)
            .fold(0., f32::max),
        Some((false, px)) => ys
            .iter()
            .filter(|y| **y + half > stage - px)
            .map(|y| stage - px - half - 4. - y)
            .fold(0., f32::min),
        None => 0.,
    }
}

/// A name with its middle at `(x, y)` in px, kept inside a stage `wide` px across.
fn name_at(name: String, (x, y): (f32, f32), here: bool, ground: Rgba, lay: Lay, wide: f32) -> Div {
    let high = lay.len(NAME).max(16.);
    let half = NAME_W / 2. + 8.;
    let x = x.clamp(half, (wide - half).max(half));
    div()
        .absolute()
        .left(px(x - half))
        .top(px(y - high / 2.))
        .w(px(2. * half))
        .h(px(high))
        .flex()
        .items_center()
        .justify_center()
        .child(plate(name, here, false, ground, lay))
}

/// A seat on the line under the picture: what it does, its name, its effort and its model.
fn seat_words(seat: &model::Seat) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .child(dot(state_color(seat.state)))
        .child(
            div()
                .font_family(FONT_PIXEL)
                .text_size(px(20.))
                .line_height(px(18.))
                .child(seat.title().to_owned()),
        )
        .child(meta(seat.state.word()))
        .children((seat.power() > 0).then(|| portrait::pips(seat.power(), seat.tint())))
        .child(meta(seat.engine()))
}
