//! The versus screen of a pair of co-leads: both fighters in the bar on top with what has been kept
//! from each, their history under it (the newest in view, older ones above), and one message box with
//! the switch that says who hears it (`view/switch.rs`). A round is drawn by `view/round.rs`, what was
//! said to one of them alone by `view/talk.rs`.

use femme_proto::Sid;
use gpui::{
    div, px, relative, AnyElement, Context, Div, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window,
};
use gpui_component::input::{Copy as CopyAction, Escape};
use gpui_component::scroll::ScrollableElement as _;

use super::{OrgView, BANNER};
use crate::org::model::{Entry, Org, Person, Round, Seat};
use crate::org::offer;
use crate::org::portrait::{self, Motion};
use crate::theme::{bar_dim, desk, ink, muted, neon, BODY_SIZE, FONT_PIXEL, FONT_UI, GUTTER};
use crate::transcript::select as text;
use crate::ui::{self, meta, ruled, Glyph};

/// Side of a cell of the fighters' heads in the top bar.
const FIGHTER: f32 = 2.;

impl OrgView {
    pub(super) fn versus_page(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = self.org.clone();
        let (data, trouble) = {
            let org = entity.read(cx);
            // of this pair alone: the page is drawn from one state while it draws
            let only = |o: &Org| Org {
                people: o.people.iter().filter(|p| p.id == id).cloned().collect(),
                rounds: [(id.to_owned(), o.rounds_of(id).to_vec())].into(),
                talks: o
                    .talks
                    .get(id)
                    .map(|t| (id.to_owned(), t.clone()))
                    .into_iter()
                    .collect(),
                ..Org::default()
            };
            let data = org.data().map(only).unwrap_or_default();
            (data, org.trouble().map(str::to_owned))
        };
        let person = data.person(id).cloned();
        let rounds = data.rounds_of(id);
        let history = data.history(id);
        let Some(person) = person else {
            return ui::card()
                .child("They are not on the org chart any more.")
                .into_any_element();
        };
        let last = rounds.last();
        let waiting = last.is_some_and(|r| !r.is_open() || r.shots_pending())
            || history
                .iter()
                .any(|e| matches!(e, Entry::Talk(t) if t.is_on()));
        let working = waiting || person.seats.iter().any(portrait_moves);
        let beat = self.frame(working, cx);

        let n = rounds.len();
        let on_round = matches!(history.last(), Some(Entry::Round(..)));
        self.follow(history.len(), on_round, window);
        // messages to the same lead, one after the other, stand in one window
        let lead = |i: Option<usize>| match i.and_then(|i| history.get(i)) {
            Some(Entry::Talk(t)) => Some(t.seat.as_str()),
            _ => None,
        };
        let list: Vec<AnyElement> = history
            .iter()
            .enumerate()
            .map(|(row, e)| match e {
                Entry::Round(i, r) => self
                    .round(&person, r, row, (*i, n), beat, window, cx)
                    .into_any_element(),
                Entry::Talk(t) => {
                    let here = Some(t.seat.as_str());
                    let first = lead(row.checked_sub(1)) != here;
                    let last = lead(Some(row + 1)) != here;
                    self.talk(&person, t, row, (first, last), beat, cx)
                        .into_any_element()
                }
            })
            .collect();
        let empty = list.is_empty();
        let body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("org-rounds")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.rounds)
                    // The scrollbar has its own strip of desk, right of the cards.
                    .pr(px(12.))
                    .flex()
                    .flex_col()
                    .children(list),
            )
            .children(empty.then(|| first_words(&person)))
            .vertical_scrollbar(&self.rounds);

        let chats: Vec<Sid> = person.seats.iter().filter_map(|s| s.sid).collect();
        let offered = entity
            .read(cx)
            .data()
            .and_then(|o| o.offer_from(&chats))
            .map(|(o, to)| (o.clone(), to.clone()));
        let card = offered.map(|(o, to)| {
            let (stay, go) = (o.id.clone(), o.id.clone());
            let target = to.id.clone();
            offer::card(
                &o,
                &to,
                cx.listener(move |t, _, _, cx| {
                    t.org
                        .update(cx, |org, cx| offer::answer(org, &go, true, cx));
                    t.move_to(None, &target, cx);
                }),
                cx.listener(move |t, _, _, cx| {
                    t.org
                        .update(cx, |org, cx| offer::answer(org, &stay, false, cx));
                }),
            )
        });

        div()
            .id("org-versus")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .gap(GUTTER)
            // As over a transcript: Esc drops a selection first, and ctrl-c copies one.
            .capture_action(cx.listener(|t, _: &Escape, window, cx| {
                cx.stop_propagation();
                if !text::clear(window, cx) {
                    t.back(window, cx);
                }
            }))
            .capture_action(cx.listener(|_, _: &CopyAction, window, cx| {
                if text::on_copy(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(self.fighters(&person, last, rounds.len(), beat, cx))
            .child(body)
            .children(trouble.map(super::trouble))
            .children(card)
            .children(person.has_switch().then(|| self.switch(&person, beat, cx)))
            .children(self.composer.clone().map(|c| div().flex_none().child(c)))
            .children(self.banner(window))
            .into_any_element()
    }

    /// The bar on top: left fighter, the round, right fighter, and the way back.
    fn fighters(
        &self,
        person: &Person,
        round: Option<&Round>,
        n: usize,
        beat: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let motion = Motion {
            beat,
            lively: false,
        };
        let kept = |s: &Seat| round.map_or(0, |r| r.score(&s.key));
        // whoever does not hear the next message steps back
        let alone = person.alone();
        let there = |s: &Seat| alone.is_none_or(|a| a.key == s.key);
        let stand = |s: &Seat, mirrored: bool| {
            let shade = if there(s) { 1. } else { 0.4 };
            fighter(s, kept(s), mirrored, motion).opacity(shade)
        };
        let left = person.seats.first().map(|s| stand(s, false));
        let right = person.seats.get(1).map(|s| stand(s, true));
        let middle = div()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .child(
                div()
                    .font_family(FONT_PIXEL)
                    .text_size(px(38.))
                    .line_height(px(30.))
                    .text_color(ink())
                    .child(if alone.is_some() { "SOLO" } else { "VS" }),
            )
            .child(meta(match (alone, n) {
                (Some(s), _) => format!("{} only", s.title()),
                (None, 0) => "say something".to_owned(),
                (None, n) => format!("round {n}"),
            }));
        ui::win()
            .flex_none()
            .child(
                ui::title_bar(format!("{} · two leads", person.title))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(18.))
                            .text_color(bar_dim())
                            .child("esc goes back to everyone"),
                    )
                    .child(
                        ui::title_button("org-back", Glyph::Back)
                            .on_click(cx.listener(|t, _, window, cx| t.back(window, cx))),
                    )
                    .child(
                        ui::title_button("org-leave", Glyph::Close).on_click(cx.listener(
                            |t, _, _, cx| {
                                t.close(cx);
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(16.))
                    .px(px(14.))
                    .pt(px(34.))
                    .pb(px(10.))
                    .child(div().flex_1().min_w_0().children(left))
                    .child(middle)
                    .child(div().flex_1().min_w_0().children(right)),
            )
    }

    /// `ROUND 2` or `FIGHT!` over the page for a second. It takes no clicks.
    fn banner(&mut self, window: &mut Window) -> Option<Div> {
        let (since, word) = self.banner.clone()?;
        let t = since.elapsed().as_secs_f32() / crate::motion::scaled(BANNER).as_secs_f32();
        if t >= 1. {
            self.banner = None;
            return None;
        }
        window.request_animation_frame();
        // In fast from large, still for a while, then gone.
        let enter = (t / 0.16).min(1.);
        let leave = ((t - 0.8) / 0.2).clamp(0., 1.);
        let size = 110. + 90. * (1. - enter) * (1. - enter);
        let shade = |dx: f32, color| {
            div()
                .absolute()
                .left(px(dx))
                .top(px(dx))
                .text_color(color)
                .child(word.clone())
        };
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .opacity(enter * (1. - leave))
                .child(
                    div()
                        .relative()
                        .font_family(FONT_PIXEL)
                        .text_size(px(size))
                        .line_height(relative(1.))
                        .whitespace_nowrap()
                        .child(shade(5., ink()))
                        .child(shade(2.5, desk()))
                        .child(div().text_color(neon()).child(word.clone())),
                ),
        )
    }
}

fn portrait_moves(seat: &Seat) -> bool {
    crate::org::head::moves(seat, false) || seat.state == crate::org::model::SeatState::Waiting
}

/// One fighter of the bar: head, name, model, and a mark for every line kept from them. The right
/// one is the left one's mirror image.
fn fighter(seat: &Seat, kept: usize, mirrored: bool, motion: Motion) -> Div {
    let face = portrait::faces(std::slice::from_ref(seat), FIGHTER, motion);
    let marks = (0..kept.min(12)).map(|_| ruled(div().size(px(12.)).bg(seat.tint())));
    let score = div()
        .flex()
        .items_center()
        .gap(px(3.))
        .h(px(14.))
        .children(marks)
        .child(
            meta(match kept {
                0 => "nothing kept yet".to_owned(),
                n => format!("{n} kept"),
            })
            .ml(px(3.)),
        );
    let words = div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(4.))
        .child(
            div()
                .font_family(FONT_PIXEL)
                .text_size(px(32.))
                .line_height(px(24.))
                .child(seat.title().to_owned()),
        )
        .child(meta(format!("{} · {}", seat.engine(), seat.state.word())))
        .child(score);
    let row = div().flex().items_end().gap(px(12.));
    if mirrored {
        row.flex_row_reverse().child(face).child(words.items_end())
    } else {
        row.child(face).child(words)
    }
}

/// What the page says before the first round.
fn first_words(person: &Person) -> Div {
    let names: Vec<&str> = person.seats.iter().map(Seat::title).collect();
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(
            ui::card()
                .max_w(px(460.))
                .font_family(FONT_UI)
                .text_size(BODY_SIZE)
                .child(format!(
                    "Say an idea below. {} both hear it, and neither sees the other's answer \
                     until both are ready. Click the lines you want to keep.",
                    names.join(" and ")
                ))
                .child(
                    div()
                        .mt(px(6.))
                        .text_color(muted())
                        .child(person.area.clone()),
                ),
        )
}
