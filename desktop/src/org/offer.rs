//! The move card: a manager says this is somebody else's, and offers to take the user there. It sits
//! over the message box of the chat it was made in, and nothing moves until `Go`.

use gpui::{
    div, px, App, ClickEvent, Context, Div, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, Window,
};
use serde_json::json;

use super::model::{Offer, Person};
use super::portrait::{self, Motion};
use super::Org;
use crate::theme::{hard_shadow, ink, muted, paper, BODY_SIZE, FONT_PIXEL};
use crate::ui::{button, button_dark, ruled};

/// Side of a cell of the target's head.
const CELL: f32 = 2.;

/// The card for `offer` to move to `to`.
pub fn card(
    offer: &Offer,
    to: &Person,
    go: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    stay: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let words = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(px(2.))
        .child(
            div()
                .font_family(FONT_PIXEL)
                .text_size(px(26.))
                .line_height(px(24.))
                .text_color(ink())
                .child(format!("This is {}'s. Move you there?", to.title)),
        )
        .child(
            div()
                .text_size(BODY_SIZE)
                .text_color(muted())
                .child(offer.why.clone()),
        );
    let mut card = ruled(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(14.))
            // Room for what pokes out of the target's box: over the card's edge, as far as it goes.
            .mt(px(portrait::poke(&to.seats, CELL) - 6.))
            .px(px(14.))
            .py(px(10.))
            .bg(paper()),
    );
    card.style().box_shadow = Some(hard_shadow());
    // In full colour even when they sleep: they are the ones who would answer.
    let lit = Motion {
        beat: false,
        lively: true,
    };
    card.child(portrait::faces(&to.seats, CELL, lit))
        .child(words)
        .child(
            div()
                .flex()
                .flex_none()
                .gap(px(8.))
                .child(button("org-stay", "Stay").on_click(stay))
                .child(button_dark("org-go", "Go").on_click(go)),
        )
}

/// Tells the daemon what the user chose. The card goes at once: the daemon's next answer lacks it.
pub fn answer(org: &mut Org, id: &str, go: bool, cx: &mut Context<Org>) {
    if let Some(data) = org.data.as_mut() {
        data.offers.retain(|o| o.id != id);
        cx.notify();
    }
    let feature = if go { "org: move" } else { "org: stay" };
    crate::usage::used(feature, cx);
    org.post("offer", json!({"id": id, "go": go}), cx).detach();
}
