//! The sidebar with an org on the daemon (docs/org.md): the chats stand under their person, whose
//! head is on the header, seats first; the chats nobody owns follow in their folders as before. A
//! click on a header goes to that person; a chat dropped on it is filed there.

use femme_proto::Sid;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    canvas, div, fill, point, px, size, Bounds, Context, Div, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _,
};
use gpui_component::tooltip::Tooltip;

use super::{DraggedChat, Group, Row, Sidebar};
use crate::org::model::{self, Person};
use crate::org::portrait::{self, Motion};
use crate::org::Org;
use crate::theme::{accent, accent_soft, ink, neon, on_bar, FONT_PIXEL};
use crate::ui::{icon, meta, title_button_box, Glyph};

/// The button in the title bar (or on top of the strip): the shell opens or closes the org.
pub struct OpenOrg;

/// A click on a person's header: the shell goes to them.
pub struct OpenPerson(pub String);

/// What has the centre: the session the list marks, or the org in its place.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum OnShow {
    /// The selected session.
    #[default]
    Session,
    /// The select screen: nobody is picked yet.
    Everyone,
    /// The versus screen of the pair with this id.
    Pair(String),
}

impl EventEmitter<OpenOrg> for Sidebar {}
impl EventEmitter<OpenPerson> for Sidebar {}

/// Height of a person's header: a head at one pixel a cell, and what pokes out of its box.
const HEADER_H: f32 = 44.;
/// Side of a cell of a header's heads.
const HEAD: f32 = 1.;

/// What the list needs of the org: redrawn when this changes, not at every kept line of a round.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Filing {
    people: Vec<Person>,
    /// The chats on the list that somebody owns, and which of the people that is.
    of: Vec<(Sid, usize)>,
}

impl Filing {
    pub(super) fn of(org: &model::Org, rows: &[Row]) -> Self {
        let place = |r: &Row| {
            let person = org.place(r.sid)?.person();
            let at = org.people.iter().position(|p| p.id == person.id)?;
            Some((r.sid, at))
        };
        // The branches are in `of`; without them here a chat filed off the list changes nothing.
        let mut people = org.people.clone();
        people.iter_mut().for_each(|p| p.branches.clear());
        Filing {
            people,
            of: rows.iter().filter_map(place).collect(),
        }
    }

    fn owner(&self, sid: Sid) -> Option<usize> {
        self.of.iter().find(|(s, _)| *s == sid).map(|(_, at)| *at)
    }

    /// The rows under their people, in the org's order (people with no chat too: they can be
    /// talked to), and the rows nobody owns.
    pub(super) fn split(&self, rows: &[Row]) -> (Vec<Group>, Vec<Row>) {
        let mut groups: Vec<Group> = self
            .people
            .iter()
            .map(|p| Group {
                cwd: format!("org:{}", p.id),
                name: p.title.clone(),
                dir: p.title.clone(),
                rows: Vec::new(),
                away: Vec::new(),
                person: Some(p.clone()),
            })
            .collect();
        let mut loose = Vec::new();
        for r in rows {
            // A spawned chat with no filing of its own stands where its parent does.
            let own = self.owner(r.sid);
            let parent = r.under.and_then(|top| self.owner(top));
            match own.or(parent) {
                Some(at) => {
                    let mut row = r.clone();
                    // Its parent is somebody else's: it stands on its own here.
                    if row.under.is_some() && parent != Some(at) {
                        row.under = None;
                    }
                    groups[at].rows.push(row);
                }
                None => loose.push(r.clone()),
            }
        }
        for g in &mut groups {
            // The seats first, in the person's order; a sort that keeps the order of the rest, and
            // of a chat's own chats.
            let seats = g.person.as_ref().map_or(&[][..], |p| &p.seats);
            let rank = |r: &Row| {
                let top = Some(r.under.unwrap_or(r.sid));
                seats.iter().position(|s| s.sid == top)
            };
            g.rows.sort_by_key(|r| rank(r).unwrap_or(usize::MAX));
        }
        (groups, loose)
    }
}

/// The org chart in 11 by 9 pixels: one box over three.
const CHART: [&str; 9] = [
    "....###....",
    "....###....",
    ".....#.....",
    ".#########.",
    ".#...#...#.",
    ".#...#...#.",
    "###.###.###",
    "###.###.###",
    "###.###.###",
];

fn chart() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |bounds, (), window, _| {
            let scale = window.scale_factor();
            let snap = |v: f32| (v * scale).round() / scale;
            let (x0, y0) = (snap(bounds.origin.x.into()), snap(bounds.origin.y.into()));
            for (y, row) in CHART.iter().enumerate() {
                for (x, _) in row.bytes().enumerate().filter(|(_, c)| *c == b'#') {
                    let at = point(px(x0 + x as f32), px(y0 + y as f32 * 1.));
                    window.paint_quad(fill(Bounds::new(at, size(px(1.), px(1.))), on_bar()));
                }
            }
        },
    )
    .w(px(11.))
    .h(px(9.))
}

impl Sidebar {
    /// The list follows `org` from now on.
    pub(crate) fn set_org(&mut self, org: Entity<Org>, cx: &mut Context<Self>) {
        self._org = Some(cx.observe(&org, |t, _, cx| t.refresh(cx)));
        self.org = Some(org);
        self.refresh(cx);
    }

    /// The org took the centre, or gave it back.
    pub(crate) fn set_on_show(&mut self, now: OnShow, cx: &mut Context<Self>) {
        if self.on_show != now {
            self.on_show = now;
            cx.notify();
        }
    }

    /// Whether the centre shows chat `sid` itself.
    pub(super) fn is_selected(&self, sid: Sid) -> bool {
        self.selected == Some(sid) && self.on_show == OnShow::Session
    }

    /// Whether `sid` is a seat of the pair on show: the strip has no header to mark.
    pub(super) fn is_seated(&self, sid: Sid) -> bool {
        let (OnShow::Pair(id), Some(filing)) = (&self.on_show, &self.shown.filing) else {
            return false;
        };
        filing.people.iter().any(|p| p.id == *id && p.holds(sid))
    }

    /// The button that opens the org, when the daemon has one.
    pub(super) fn org_button(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        self.shown.filing.as_ref()?;
        Some(
            title_button_box("sb-org")
                .child(chart())
                .tooltip(|window, cx| {
                    Tooltip::new("Everyone (org chart)")
                        .action(&crate::app::ToggleOrg, Some("Femme"))
                        .build(window, cx)
                })
                .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenOrg))),
        )
    }

    /// A folder's header below the people: a chat dropped on it is nobody's any more.
    pub(super) fn takes_unfiled(&self, header: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        if self.shown.filing.is_none() {
            return header;
        }
        header
            .drag_over::<DraggedChat>(|d, _, _, _| d.bg(accent_soft()).border_1())
            .on_drop(cx.listener(|t, chat: &DraggedChat, _, cx| {
                if let Some(org) = &t.org {
                    org.update(cx, |o, cx| o.file(chat.sid, None, cx));
                }
            }))
    }

    /// A person's header: their head, their name, and the chevron that folds their chats.
    pub(super) fn person_header(
        &self,
        g: &Group,
        person: &Person,
        folded: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (id, fold) = (person.id.clone(), g.cwd.clone());
        let dropped = id.clone();
        let on = matches!(&self.on_show, OnShow::Pair(on) if *on == id);
        let chevron = div()
            .id(SharedString::from(format!("sbo-f-{}", person.id)))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .cursor_pointer()
            .when(folded, |d| d.child(meta(g.rows.len().to_string())))
            .child(icon(if folded { Glyph::Right } else { Glyph::Down }))
            .on_click(cx.listener(move |t, _, _, cx| {
                cx.stop_propagation();
                if !t.folded.remove(&fold) {
                    t.folded.insert(fold.clone());
                }
                cx.notify();
            }));
        div()
            .id(SharedString::from(format!("sbo-{}", person.id)))
            .flex()
            .flex_none()
            .items_end()
            .gap(px(8.))
            .w_full()
            .h(px(HEADER_H))
            .px(px(8.))
            .pb(px(4.))
            .mt(px(4.))
            .cursor_pointer()
            .map(|d| {
                if on {
                    d.bg(accent())
                } else {
                    d.hover(|s| s.bg(accent_soft()))
                }
            })
            .on_hover(cx.listener(Self::hover_changed))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenPerson(id.clone()))))
            .drag_over::<DraggedChat>(|d, _, _, _| {
                d.bg(accent_soft()).border_1().border_color(neon())
            })
            .on_drop(cx.listener(move |t, chat: &DraggedChat, _, cx| {
                if let Some(org) = &t.org {
                    org.update(cx, |o, cx| o.file(chat.sid, Some(&dropped), cx));
                }
            }))
            .child(portrait::faces(&person.seats, HEAD, Motion::default()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(FONT_PIXEL)
                    .text_size(px(22.))
                    .line_height(px(24.))
                    .text_color(ink())
                    .child(person.title.clone()),
            )
            .when(!g.rows.is_empty() || !g.away.is_empty(), |d| {
                d.child(chevron)
            })
            // As on a selected row.
            .when(on, |d| {
                let bar = div().absolute().top_0().bottom_0().left_0();
                d.relative().child(bar.w(px(4.)).bg(ink()))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::org::model::Seat;
    use crate::sidebar::groups;
    use femme_proto::Id;

    fn row(n: u128, under: Option<u128>) -> Row {
        Row {
            under: under.map(Id),
            ..Row::of(&crate::sidebar::tests::session(n, 0))
        }
    }

    fn org() -> model::Org {
        let seat = |key: &str, n| Seat {
            key: key.into(),
            sid: Some(Id(n)),
            ..Seat::default()
        };
        let person = |id: &str, seats| Person {
            id: id.into(),
            title: id.to_uppercase(),
            seats,
            ..Person::default()
        };
        model::Org {
            people: vec![
                person("desk", vec![seat("opus", 1)]),
                person("femme", vec![seat("opus", 2), seat("astra", 3)]),
            ],
            filed: [4u128, 5]
                .map(|n| (Id(n).to_string(), "femme".to_owned()))
                .into(),
            ..model::Org::default()
        }
    }

    fn sids(g: &Group) -> Vec<u128> {
        g.rows.iter().map(|r| r.sid.0).collect()
    }

    #[test]
    fn chats_stand_under_their_person_with_the_seats_first_in_order() {
        // As the list has them: newest first.
        let rows: Vec<Row> = [5, 4, 3, 2, 9].map(|n| row(n, None)).into();
        let (people, loose) = Filing::of(&org(), &rows).split(&rows);
        assert_eq!(people.len(), 2, "desk is there with no chat on the list");
        assert!(people[0].rows.is_empty());
        assert_eq!(sids(&people[1]), [2, 3, 5, 4]);
        assert_eq!(loose.len(), 1);
        assert!(groups(&loose)[0].person.is_none());
    }

    #[test]
    fn a_spawned_chat_stays_with_its_parent_unless_it_is_filed_elsewhere() {
        // 7 was spawned by the desk's seat and is nobody's; 4 was too, and is filed under femme.
        let rows = vec![row(2, None), row(1, None), row(7, Some(1)), row(4, Some(1))];
        let (people, loose) = Filing::of(&org(), &rows).split(&rows);
        assert!(loose.is_empty());
        assert_eq!(sids(&people[0]), [1, 7]);
        assert_eq!(people[0].rows[1].under, Some(Id(1)));
        assert_eq!(sids(&people[1]), [2, 4]);
        assert_eq!(people[1].rows[1].under, None);
    }

    #[test]
    fn a_kept_line_does_not_redraw_the_list() {
        let rows = vec![row(2, None)];
        let before = Filing::of(&org(), &rows);
        let mut later = org();
        later.rev += 1;
        later
            .rounds
            .insert("femme".into(), vec![Default::default()]);
        assert_eq!(Filing::of(&later, &rows), before);
    }
}
