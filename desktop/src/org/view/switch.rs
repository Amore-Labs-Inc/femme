//! The switch over the message box of a pair: the left lead, both as a fight, the right lead. It
//! stands where the next message goes and stays there until the user moves it, or presses "run with".

use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, Context, Div, InteractiveElement as _, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _,
};
use gpui_component::tooltip::Tooltip;

use super::{OrgEvent, OrgView};
use crate::app::{TalkBoth, TalkLeft, TalkRight};
use crate::org::head::{self, GRID};
use crate::org::model::{Person, Seat, FIGHT};
use crate::theme::{accent, ink, muted, neon, panel, paper, text_on, FONT_PIXEL, RULE};
use crate::ui::{meta, ruled, ruled_sides};

/// Height of the switch; the heads stand on its floor and look out over its top.
const HIGH: f32 = 30.;
/// Side of a cell of the swords.
const SWORD: f32 = 1.5;

impl OrgView {
    /// The switch of the pair on show goes to its place `n`, from the left. False with no pair there.
    pub(crate) fn turn_switch(&mut self, n: usize, cx: &mut Context<Self>) -> bool {
        let Some(who) = self.pair().map(str::to_owned) else {
            return false;
        };
        self.org.update(cx, |o, cx| {
            let person = o.data().and_then(|d| d.person(&who));
            let to = person.and_then(|p| p.places()[n]).map(str::to_owned);
            if let Some(to) = to {
                o.talk_to(&who, &to, cx);
            }
        });
        true
    }

    /// The switch of `person`, with who gets the next message in words beside it.
    pub(super) fn switch(&self, person: &Person, beat: bool, cx: &mut Context<Self>) -> Div {
        let alone = person.alone().map(|s| s.key.as_str());
        let mut seats = person.seats.iter();
        let (left, right) = (seats.next(), seats.next());
        let half = |t: Option<&Seat>, mirrored: bool, cx: &mut Context<Self>| {
            t.map(|s| {
                let on = alone == Some(&s.key);
                let head = div()
                    .relative()
                    .flex_none()
                    .w(px(GRID as f32))
                    .h_full()
                    // the switch's own floor line is under the feet
                    .child(div().absolute().bottom_0().left_0().child(head::head(
                        s,
                        1.,
                        beat && head::moves(s, false),
                        on,
                    )));
                let name = div().child(s.title().to_owned());
                let part = self.part(person, &s.key, on, s.tint(), cx);
                match mirrored {
                    true => part.child(name).child(head),
                    false => part.child(head).child(name),
                }
            })
        };
        let fights = alone.is_none();
        let ground = if fights { neon() } else { paper() };
        let left = half(left, false, cx);
        let middle = ruled_sides(
            self.part(person, FIGHT, fights, neon(), cx),
            px(0.),
            RULE,
            px(0.),
            RULE,
        )
        .border_color(ink())
        .child(head::swords(SWORD, ground))
        .child("Fight");
        let right = half(right, true, cx);
        let words = match person.alone() {
            Some(s) => format!("your next message goes to {} only", s.title()),
            None => {
                "your next message goes to both, and neither sees the other's answer".to_owned()
            }
        };
        div()
            .flex()
            .flex_none()
            .items_end()
            .gap(px(12.))
            // room for the heads that look out
            .pt(px(8.))
            .px(px(2.))
            .child(
                ruled(div().flex().flex_none().h(px(HIGH)).bg(paper()))
                    .shadow(crate::theme::shadow())
                    .children(left)
                    .child(middle)
                    .children(right),
            )
            .child(
                ruled(div().min_w_0().px(px(6.)).bg(panel())).child(meta(words).text_color(ink())),
            )
    }

    /// One of the three: lit when the switch stands on it, else a click moves the switch here.
    fn part(
        &self,
        person: &Person,
        to: &str,
        on: bool,
        tint: gpui::Rgba,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (who, there) = (person.id.clone(), to.to_owned());
        let place = person.places().iter().position(|p| *p == Some(to));
        div()
            .id(SharedString::from(format!("org-to-{to}")))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h_full()
            .px(px(10.))
            .tooltip(move |window, cx| {
                let tip = Tooltip::new("Who gets your next message");
                match place {
                    Some(0) => tip.action(&TalkLeft, Some("Femme")),
                    Some(1) => tip.action(&TalkBoth, Some("Femme")),
                    _ => tip.action(&TalkRight, Some("Femme")),
                }
                .build(window, cx)
            })
            .font_family(FONT_PIXEL)
            .text_size(px(22.))
            .line_height(px(20.))
            .map(|d| match on {
                true => d.bg(tint).text_color(text_on(tint)),
                false => d
                    .bg(paper())
                    .text_color(muted())
                    .cursor_pointer()
                    .hover(|s| s.bg(accent()).text_color(ink())),
            })
            .on_click(cx.listener(move |t, _, _, cx| {
                t.org.update(cx, |o, cx| o.talk_to(&who, &there, cx));
                // the click took the keyboard: what is typed next belongs in the message box
                cx.emit(OrgEvent::Page);
            }))
    }
}
