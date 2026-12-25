//! One round on the versus screen: the left lead's answer, the idea with the lines kept so far, and
//! the right lead's answer, side by side; under them what came of it.
//!
//! Until both have answered their cards lie face down and then turn over together. Every line is a
//! control with a mark at its edge: a click moves it into the plan in the middle, or back out, and a
//! line of the plan goes by its `×`. The text can be selected like any other: the end of a drag is not
//! a click.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, relative, AnyElement, ClickEvent, Context, Div, ElementId, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window,
};
use gpui_base::Transition;
use serde_json::json;
use std::time::Duration;

use super::OrgView;
use crate::org::model::{LineId, Part, Person, Round, Seat, Side, SideState, Stage};
use crate::org::portrait::{self, Motion};
use crate::theme::{
    accent, accent_soft, bar_dim, ink, mix, muted, neon, panel, paper, pause, text_on, work,
    BODY_SIZE, FONT_MONO, FONT_PIXEL, RULE,
};
use crate::transcript::select::{plain_click, Sel};
use crate::transcript::{markdown, md_view};
use crate::ui::{self, button, button_dark, button_disabled, meta, ruled, ruled_sides, st};

/// How long a card takes to turn over: longer than a panel's slide, it is the moment waited for.
const FLIP: Duration = Duration::from_millis(420);
/// The least height of a card that lies face down.
const FACE_DOWN: f32 = 180.;
/// Side of a cell of the head on a card's back.
const BACK: f32 = 3.;

/// Which side of the screen a card is on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Hand {
    Left,
    Right,
}

/// A row key for an entry's texts, the same as long as the entry is there.
pub(super) fn key(id: &str) -> u64 {
    let hash = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    hash >> 25
}

pub(super) fn words(text: &str, sel: &Sel) -> AnyElement {
    md_view::doc(&markdown::parse(text), ink(), sel)
}

impl OrgView {
    /// Round `i` of `n`, counted from one, as entry `row` of the history.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn round(
        &self,
        person: &Person,
        r: &Round,
        row: usize,
        (i, n): (usize, usize),
        beat: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let sel = Sel::new(row, key(&r.id));
        let latest = i == n;
        let mut cards: Vec<AnyElement> = Vec::new();
        let mut seats = person.seats.iter();
        if let Some(seat) = seats.next() {
            let card = self.side(r, seat, Hand::Left, beat, &sel, window, cx);
            cards.push(card.into_any_element());
        }
        cards.push(self.middle(person, r, &sel, cx).into_any_element());
        if let Some(seat) = seats.next() {
            let card = self.side(r, seat, Hand::Right, beat, &sel, window, cx);
            cards.push(card.into_any_element());
        }
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(8.))
            .px(px(2.))
            .pb(px(if latest { 8. } else { 26. }))
            .child(
                div().flex().justify_center().child(
                    ruled(
                        div()
                            .px(px(10.))
                            .bg(if latest { neon() } else { paper() })
                            .text_color(if latest { text_on(neon()) } else { muted() }),
                    )
                    .font_family(FONT_PIXEL)
                    .text_size(px(20.))
                    .line_height(px(20.))
                    .child(format!("round {i}")),
                ),
            )
            .child(div().flex().gap(px(10.)).children(cards))
            .children((!r.notes.is_empty()).then(|| notes(person, r, &sel)))
    }

    /// A lead's card.
    #[allow(clippy::too_many_arguments)]
    fn side(
        &self,
        r: &Round,
        seat: &Seat,
        hand: Hand,
        beat: bool,
        sel: &Sel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let blank = Side::default();
        let side = r.sides.get(&seat.key).unwrap_or(&blank);
        let unread = side.roast.is_empty() && side.pitch.is_empty();
        // Opened early, a side that is still writing stays face down.
        let down = !r.is_open() || (side.state == SideState::Thinking && unread);
        let cover = gpui_base::transition(
            ElementId::Name(format!("org-flip-{}-{}", r.id, seat.key).into()),
            if down { 1.0f32 } else { 0. },
            Transition::new(crate::motion::scaled(FLIP))
                .ease(gpui_base::animation::cubic_bezier(0.6, 0., 0.2, 1.)),
            window,
            cx,
        );
        let won = r.winner.as_deref() == Some(seat.key.as_str());
        let mut body = div().flex().flex_col().gap(px(12.)).p(px(10.));
        if !down {
            if side.state == SideState::Failed && unread {
                body = body.child(quiet(
                    "No answer from this side. Say it again below, or go on with the other one.",
                ));
            } else {
                if !r.holds() {
                    let none = side.roast.is_empty();
                    body = body.child(
                        section("Counterpoint")
                            .children(self.lines(r, seat, Part::Roast, &side.roast, hand, sel, cx))
                            .children(none.then(|| quiet("No counterpoint: this holds."))),
                    );
                }
                body = body.child(section("Pitch").children(self.lines(
                    r,
                    seat,
                    Part::Pitch,
                    &side.pitch,
                    hand,
                    sel,
                    cx,
                )));
            }
            if r.shots_pending() {
                let dots = if beat {
                    "reading the other…"
                } else {
                    "reading the other.."
                };
                body = body.child(section("After reading the other").child(quiet(dots)));
            } else if !side.shot.is_empty() {
                body = body.child(section("After reading the other").children(self.lines(
                    r,
                    seat,
                    Part::Shot,
                    &side.shot,
                    hand,
                    sel,
                    cx,
                )));
            }
        }
        let tag = won.then(|| {
            let word = if r.notes.is_empty() {
                "runs it"
            } else {
                "ran it"
            };
            st(word, work()).flex_none().text_size(px(16.)).py_0()
        });
        let card = ui::win()
            .flex_1()
            .flex_basis(px(0.))
            .min_w_0()
            .child(ui::title_bar(seat.title()).children(tag))
            .child(ruled_sides(
                div().flex_none().h(px(6.)).bg(seat.tint()),
                px(0.),
                px(0.),
                RULE,
                px(0.),
            ))
            // The name stays in view; what is under it lies face down.
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(FACE_DOWN))
                    .overflow_hidden()
                    .child(body)
                    .when(cover > 0.005, |c| {
                        c.child(back_of_card(seat, side, cover, beat))
                    }),
            );
        card
    }

    #[allow(clippy::too_many_arguments)]
    fn lines(
        &self,
        r: &Round,
        seat: &Seat,
        part: Part,
        lines: &[String],
        hand: Hand,
        sel: &Sel,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let line = |(index, text): (usize, &String)| {
            let id = LineId {
                seat: seat.key.clone(),
                part,
                index,
            };
            let kept = r.is_kept(&id);
            let same = r.is_same(&id);
            let glyph = match (kept, hand) {
                (true, _) => "✓",
                (false, Hand::Left) => "›",
                (false, Hand::Right) => "‹",
            };
            // Once the plan is being built only what went into it keeps its mark.
            let mark = (kept || !r.is_running()).then(|| {
                mark(glyph)
                    .group_hover("org-line", |s| s.bg(accent()))
                    .when(kept, |m| m.bg(seat.tint()).text_color(text_on(seat.tint())))
            });
            let both = same.then(|| {
                div().flex().mt(px(4.)).child(
                    st("both said this", pause())
                        .text_size(px(16.))
                        .line_height(px(14.)),
                )
            });
            let text = div()
                .flex_1()
                .min_w_0()
                .text_size(BODY_SIZE)
                .child(words(text, sel))
                .children(both);
            let row = self
                .control(r, &id, !kept, cx)
                .bg(match (same, kept) {
                    (true, _) => mix(paper(), pause(), 0.3),
                    (false, true) => mix(paper(), seat.tint(), 0.14),
                    _ => paper(),
                })
                .when(same, |d| d.border_color(pause()));
            match hand {
                Hand::Left => row.child(text).children(mark),
                Hand::Right => row.children(mark).child(text),
            }
        };
        lines.iter().enumerate().map(line).collect()
    }

    /// A line of an answer as a button: it lights up under the pointer, and a click puts it in the
    /// plan (`on`) or takes it out. Once somebody runs with the plan it is only a line.
    fn control(&self, r: &Round, id: &LineId, on: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let row = boxed(format!("org-side-{}-{id}", r.id)).border_color(panel());
        if r.is_running() {
            return row;
        }
        let (round, line) = (r.id.clone(), id.clone());
        row.group("org-line")
            .cursor_pointer()
            .hover(|s| s.bg(accent_soft()).border_color(ink()))
            .on_click(cx.listener(move |t, ev: &ClickEvent, _, cx| {
                // The end of a drag that selected text is not for the line. The second of two quick
                // clicks takes back what the first one did.
                if plain_click(ev) || ev.click_count() == 2 {
                    t.org.update(cx, |o, cx| o.keep(&round, &line, on, cx));
                }
            }))
    }

    /// A line of the plan, in its lead's colour. Its text is only text; the `×` takes it out.
    fn planned(
        &self,
        r: &Round,
        id: &LineId,
        seat: &Seat,
        text: &str,
        sel: &Sel,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (round, line) = (r.id.clone(), id.clone());
        boxed(format!("org-plan-{}-{id}", r.id))
            .bg(paper())
            .border_color(ink())
            .child(div().flex_none().w(px(6.)).self_stretch().bg(seat.tint()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(BODY_SIZE)
                    .child(words(text, sel)),
            )
            .children((!r.is_running()).then(|| {
                mark("×")
                    .id("out")
                    .cursor_pointer()
                    .hover(|s| s.bg(accent()))
                    .on_click(cx.listener(move |t, _: &ClickEvent, _, cx| {
                        t.org.update(cx, |o, cx| o.keep(&round, &line, false, cx));
                    }))
            }))
    }

    /// The card in the middle: the idea, the plan so far, and what can be done now.
    fn middle(&self, person: &Person, r: &Round, sel: &Sel, cx: &mut Context<Self>) -> Div {
        let plan = r.plan();
        let mut body = div()
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(10.))
            .p(px(10.))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(words(&r.text, sel)),
            );
        if r.holds() {
            body = body.child(
                ruled(
                    div()
                        .px(px(8.))
                        .py(px(5.))
                        .bg(mix(paper(), work(), 0.22))
                        .text_size(BODY_SIZE),
                )
                .child("Neither has a counterpoint: the idea holds."),
            );
        }
        if r.is_open() {
            let none = plan.is_empty();
            body = body.child(
                section("The plan")
                    .children(plan.iter().filter_map(|(id, text)| {
                        let seat = person.seat(&id.seat)?;
                        Some(self.planned(r, id, seat, text, sel, cx))
                    }))
                    .children(none.then(|| {
                        quiet(if r.is_running() {
                            "No line was kept."
                        } else {
                            "Nothing kept yet: click a line on either side."
                        })
                    })),
            );
        }
        ui::win()
            .flex_1()
            .flex_basis(px(0.))
            .min_w_0()
            .shadow(crate::theme::shadow())
            .child(ui::title_bar("your idea"))
            .child(body)
            .child(self.actions(person, r, cx))
    }

    /// The buttons under the plan, and a line that says where the round is.
    fn actions(&self, person: &Person, r: &Round, cx: &mut Context<Self>) -> Div {
        let foot = ruled_sides(div(), RULE, px(0.), px(0.), px(0.))
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(6.))
            .p(px(10.))
            .bg(panel());
        let row = || div().flex().flex_wrap().gap(px(8.));
        let busy = self.busy.contains(&r.id);
        let id = |what: &str| SharedString::from(format!("org-{what}-{}", r.id));
        let send = |what: &'static str, body: serde_json::Value| {
            let round = r.id.clone();
            move |t: &mut Self, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                t.act(what, &round, body.clone(), cx)
            }
        };
        let only = json!({"round": r.id});
        if !r.is_open() {
            return foot
                .child(note("Both answer before you see either one."))
                .child(row().child(if busy {
                    button_disabled(id("peek"), "peek")
                } else {
                    button(id("peek"), "peek").on_click(cx.listener(send("peek", only)))
                }));
        }
        if r.is_running() {
            let winner = r.winner.as_deref().and_then(|w| person.seat(w));
            let who = winner.map_or("The winner", Seat::title);
            let line = match r.notes.len() {
                0 => format!("{who} is briefing a worker with the plan."),
                _ => format!("{who} runs it. What came of it is below."),
            };
            return foot.child(note(&line));
        }
        if r.shots_pending() {
            return foot.child(note(
                "Each is reading the other's answer and gets one reply.",
            ));
        }
        let leader = r.leader(&person.seats);
        let run = |seat: &Seat, label: String, main: bool, cx: &mut Context<Self>| {
            let id = id(&format!("run-{}", seat.key));
            let body = json!({"round": r.id, "winner": seat.key});
            if busy {
                button_disabled(id, label)
            } else if main {
                button_dark(id, label).on_click(cx.listener(send("run", body)))
            } else {
                button(id, label).on_click(cx.listener(send("run", body)))
            }
        };
        let mut buttons = row();
        if r.stage == Stage::Open {
            buttons = buttons.child(if busy {
                button_disabled(id("fight"), "fight")
            } else {
                button(id("fight"), "fight").on_click(cx.listener(send("fight", only)))
            });
        }
        let (line, buttons) = match leader {
            Some(best) => {
                let of = |s: &Seat| r.score(&s.key);
                let rest: usize = person
                    .seats
                    .iter()
                    .filter(|s| s.key != best.key)
                    .map(of)
                    .sum();
                let label = format!("run with {}", best.title());
                (
                    format!("{} is ahead, {} to {rest}.", best.title(), of(best)),
                    buttons.child(run(best, label, true, cx)),
                )
            }
            None => {
                let all: Vec<_> = person
                    .seats
                    .iter()
                    .map(|s| run(s, format!("run with {}", s.title()), false, cx))
                    .collect();
                let line = if r.plan().is_empty() {
                    "Keep the lines you like, or pick who runs it."
                } else {
                    "Even so far: pick who runs it."
                };
                (line.to_owned(), buttons.children(all))
            }
        };
        foot.child(note(&line)).child(buttons)
    }
}

/// The back of a card that lies face down: whose it is, and whether they are done. `shut` is how
/// much of the card it still covers; it rolls up like a blind.
fn back_of_card(seat: &Seat, side: &Side, shut: f32, beat: bool) -> Div {
    let ready = side.state != SideState::Thinking;
    let mut sitter = seat.clone();
    sitter.state = if ready {
        crate::org::model::SeatState::Idle
    } else {
        crate::org::model::SeatState::Working
    };
    let motion = Motion {
        beat,
        lively: false,
    };
    let word = if ready {
        st("ready", work()).into_any_element()
    } else {
        div()
            .font_family(FONT_PIXEL)
            .text_size(px(24.))
            .line_height(px(22.))
            .text_color(bar_dim())
            .child(if beat { "thinking..." } else { "thinking.." })
            .into_any_element()
    };
    ruled_sides(
        div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(relative(shut))
            .overflow_hidden()
            .occlude()
            .bg(crate::theme::bar()),
        px(0.),
        px(0.),
        if shut < 1. { px(3.) } else { px(0.) },
        px(0.),
    )
    .border_color(neon())
    .child(
        div()
            .absolute()
            .bottom_0()
            .left_0()
            .w_full()
            .h(px(FACE_DOWN))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .pt(px(16.))
            .child(portrait::faces(std::slice::from_ref(&sitter), BACK, motion))
            .child(word),
    )
}

/// What the winner reported and the checker found, under the round.
fn notes(person: &Person, r: &Round, sel: &Sel) -> Div {
    let line = |note: &crate::org::model::Note| {
        let seat = person.seat(&note.seat)?;
        let role = if r.winner.as_deref() == Some(note.seat.as_str()) {
            "ran it"
        } else {
            "checked it"
        };
        Some(
            div()
                .flex()
                .items_start()
                .gap(px(12.))
                .child(
                    portrait::faces(std::slice::from_ref(seat), 1., Motion::default()).mt(px(8.)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(meta(format!("{} {role}", seat.title())))
                        .child(div().text_size(BODY_SIZE).child(words(&note.text, sel))),
                ),
        )
    };
    ui::win().child(ui::title_bar("what came of it")).child(
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(12.))
            .children(r.notes.iter().filter_map(line)),
    )
}

/// A titled group of lines.
fn section(title: &'static str) -> Div {
    div().flex().flex_col().gap(px(5.)).child(
        div()
            .font_family(FONT_PIXEL)
            .text_size(px(20.))
            .line_height(px(18.))
            .text_color(muted())
            .child(title),
    )
}

/// The box round a line: its text, and room for a mark.
fn boxed(id: String) -> Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .flex()
        .items_start()
        .gap(px(8.))
        .px(px(7.))
        .py(px(5.))
        .border_1()
}

/// The square at a line's edge that says it can be clicked, and which way it goes.
fn mark(glyph: &'static str) -> Div {
    ruled(
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(18.))
            .mt(px(1.))
            .bg(paper())
            .text_color(ink()),
    )
    .font_family(FONT_MONO)
    .font_weight(FontWeight::BOLD)
    .text_size(px(13.))
    .line_height(px(14.))
    .child(glyph)
}

/// A plain sentence where lines would be.
pub(super) fn quiet(text: impl Into<SharedString>) -> Div {
    div()
        .px(px(8.))
        .text_size(BODY_SIZE)
        .text_color(muted())
        .child(text.into())
}

/// The sentence over the buttons.
fn note(text: &str) -> Div {
    div()
        .text_size(BODY_SIZE)
        .text_color(ink())
        .child(text.to_owned())
}
