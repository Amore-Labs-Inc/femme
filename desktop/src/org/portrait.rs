//! A person in their box, as every screen of the org shows them: the seats' heads side by side,
//! standing on the box's floor and poking out above it, with a mark for what a seat is doing.

use gpui::{
    div, px, Div, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _,
};
use gpui_component::tooltip::Tooltip;

use super::head::{self, GRID, STAND};
use super::model::{Person, Seat, SeatState};
use crate::theme::{ink, muted, panel, paper, pause, FONT_PIXEL, RULE};
use crate::ui::{ruled, st};

/// Which way the box's picture moves.
#[derive(Clone, Copy, Debug, Default)]
pub struct Motion {
    /// The animation's second frame is on.
    pub beat: bool,
    /// The box is under the cursor: its heads move even at rest, and light up when they sleep.
    pub lively: bool,
}

/// How far the tallest of `seats` pokes out above their box, in px: the room to leave over it.
pub fn poke(seats: &[Seat], cell: f32) -> f32 {
    seats.iter().map(head::poke).max().unwrap_or(0) as f32 * cell
}

/// The box of `seats` with cells of `cell` px, without a name: [`STAND`] cells high, as wide as its
/// heads. The rows of a head above its box are drawn over the parent, which must not clip them
/// ([`poke`]).
pub fn faces(seats: &[Seat], cell: f32, motion: Motion) -> Div {
    let side = GRID as f32 * cell;
    // The rule of a box is painted over what is in it, which would draw a line across every head
    // that pokes out: the box only keeps the rule's room, and the first thing in it draws it.
    let mut frame = ruled(
        div()
            .relative()
            .flex_none()
            .w(px(side * seats.len().max(1) as f32))
            .h(px(STAND as f32 * cell)),
    )
    .border_color(gpui::transparent_black())
    .child(
        ruled(div().absolute().bg(panel()))
            .top(-RULE)
            .bottom(-RULE)
            .left(-RULE)
            .right(-RULE),
    );
    // A pair's box has a seam, which their marks and the `vs` sit on.
    for i in 1..seats.len() {
        frame = frame.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(side * i as f32))
                .w(RULE)
                .bg(ink()),
        );
    }
    for (i, seat) in seats.iter().enumerate() {
        let second = motion.beat && head::moves(seat, motion.lively);
        frame = frame.child(
            div()
                .absolute()
                .bottom_0()
                .left(px(side * i as f32))
                .child(head::head(seat, cell, second, motion.lively)),
        );
    }
    for (i, seat) in seats.iter().enumerate() {
        let right = side * (seats.len() - 1 - i) as f32;
        if let Some(mark) = mark(seat, cell, motion.beat) {
            frame = frame.child(mark.absolute().right(px(right)));
        }
    }
    if seats.len() > 1 && cell >= 3. {
        frame = frame.child(
            div()
                .absolute()
                .bottom(px(-1.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    ruled(div().px(px(5.)).bg(paper()).text_color(ink()))
                        .font_family(FONT_PIXEL)
                        .text_size(px(18.))
                        .line_height(px(17.))
                        .child("vs"),
                ),
        );
    }
    frame
}

/// The mark over a head: `!` when the seat waits for the user, `z` while it sleeps.
fn mark(seat: &Seat, cell: f32, beat: bool) -> Option<Div> {
    let small = cell < 2.5;
    match seat.state {
        SeatState::Waiting => {
            // It hops, so it is found at a glance.
            let hop = if beat { 3. } else { 0. };
            let mark = st("!", pause()).top(px(-10. - hop)).mr(px(-6.));
            Some(if small {
                mark.text_size(px(14.)).px(px(4.)).py_0()
            } else {
                mark
            })
        }
        SeatState::Asleep => Some(
            div()
                .top(px(if small { -8. } else { 2. }))
                .mr(px(4.))
                .font_family(FONT_PIXEL)
                .text_size(px(if small { 16. } else { 24. }))
                .line_height(px(18.))
                .text_color(muted())
                .child(if beat && !small { "zZ" } else { "z" }),
        ),
        _ => None,
    }
}

/// A person's box as a button: a pointer, a tooltip that says who and what they are doing.
pub fn button(
    id: impl Into<SharedString>,
    person: &Person,
    cell: f32,
    motion: Motion,
) -> Stateful<Div> {
    let doing: Vec<String> = person
        .seats
        .iter()
        .map(|s| format!("{} {}", s.title(), s.state.word()))
        .collect();
    let tip = SharedString::from(format!("{}: {}", person.title, doing.join(", ")));
    faces(&person.seats, cell, motion)
        .id(id.into())
        .cursor_pointer()
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
}

/// Five pips, `lit` of them in `color`: a seat's effort, the way a fighter's strength is shown.
pub fn pips(lit: usize, color: gpui::Rgba) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .gap(px(2.))
        .children((0..5).map(move |i| {
            let pip = ruled(div().w(px(9.)).h(px(9.)));
            if i < lit {
                pip.bg(color)
            } else {
                pip.bg(panel())
            }
        }))
}
