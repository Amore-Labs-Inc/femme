//! What the user said to one lead alone, and what came back, in the history of the pair: an ordinary
//! conversation, without a round's cards. Messages to the same lead stand in one window.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
};
use serde_json::json;

use super::round::{key, quiet, words};
use super::OrgView;
use crate::org::model::{Person, Seat, SeatState, Talk, TalkState};
use crate::org::portrait::{self, Motion};
use crate::theme::{bad, bar_dim, mix, muted, neon, paper, queue, BODY_SIZE, FONT_PIXEL, RULE};
use crate::transcript::select::Sel;
use crate::ui::{self, button, button_disabled, meta, ruled, ruled_sides};

impl OrgView {
    /// Message `t` as entry `row` of the history; `first` and `last` of those that stand in one
    /// window with it.
    pub(super) fn talk(
        &self,
        person: &Person,
        t: &Talk,
        row: usize,
        (first, last): (bool, bool),
        beat: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(seat) = person.seat(&t.seat) else {
            return div();
        };
        let sel = Sel::new(row, key(&t.id));
        let sid = seat.sid;
        let bar = first.then(|| {
            ui::title_bar(format!("you and {}", seat.title())).children(sid.map(|sid| {
                div()
                    .id(SharedString::from(format!("org-chat-{}", t.id)))
                    .flex_none()
                    .cursor_pointer()
                    .text_size(px(18.))
                    .text_color(bar_dim())
                    .hover(|s| s.text_color(neon()))
                    .child("its own chat ›")
                    .on_click(cx.listener(move |t, _, _, cx| t.leave_for(sid, cx)))
            }))
        });
        let strip = first.then(|| {
            ruled_sides(
                div().flex_none().h(px(6.)).bg(seat.tint()),
                px(0.),
                px(0.),
                RULE,
                px(0.),
            )
        });
        let mine = (!t.text.is_empty()).then(|| {
            let files = t.files.iter().map(|f| meta(format!("+ {f}")));
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(meta("you"))
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(words(&t.text, &sel)),
                )
                .children(files)
        });
        let edge = |on: bool| if on { RULE } else { px(0.) };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(12.))
            .when(!first, |d| {
                ruled_sides(d, RULE, px(0.), px(0.), px(0.)).border_color(queue())
            })
            .children(mine)
            .child(self.came_back(person, seat, t, &sel, beat, cx));
        let window = ruled_sides(
            div().flex().flex_col().bg(paper()),
            edge(first),
            RULE,
            edge(last),
            RULE,
        );
        div()
            .flex_none()
            .px(px(2.))
            .pb(px(if last { 18. } else { 0. }))
            .child(window.children(bar).children(strip).child(body))
    }

    /// The lead's side: what it said so far, and what it is doing or why nothing came.
    fn came_back(
        &self,
        person: &Person,
        seat: &Seat,
        t: &Talk,
        sel: &Sel,
        beat: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let name = seat.title();
        let said: Vec<&str> = t.said.iter().map(|w| w.text.as_str()).collect();
        let answer = (!said.is_empty()).then(|| {
            div()
                .text_size(BODY_SIZE)
                .child(words(&said.join("\n\n"), sel))
        });
        let doing = |word: &str| {
            let dots = if beat { "..." } else { ".." };
            div()
                .font_family(FONT_PIXEL)
                .text_size(px(22.))
                .line_height(px(20.))
                .text_color(muted())
                .child(format!("{word}{dots}"))
                .into_any_element()
        };
        let now: Option<AnyElement> = match t.state {
            _ if seat.state == SeatState::Waiting && self.is_newest(person, t, cx) => {
                let open = seat.sid.map(|sid| {
                    let id = SharedString::from(format!("org-ask-{}", t.id));
                    button(id, "answer it there")
                        .on_click(cx.listener(move |t, _, _, cx| t.leave_for(sid, cx)))
                });
                let line = format!("{name} asks you something in its own chat.");
                Some(told(line, None).children(open).into_any_element())
            }
            TalkState::Waiting if seat.state == SeatState::Working => Some(
                quiet(format!("{name} is on something else and reads it next.")).into_any_element(),
            ),
            TalkState::Waiting => Some(doing("sending")),
            TalkState::Working => Some(doing("working")),
            TalkState::Failed | TalkState::Stopped => Some(self.nothing(person, seat, t, cx)),
            TalkState::Done => t
                .why
                .clone()
                .map(|why| quiet(format!("{name} said nothing: {why}.")).into_any_element()),
        };
        let motion = Motion {
            beat: beat && matches!(t.state, TalkState::Working),
            lively: false,
        };
        // the head of an old message does not move with the new one
        let mut sitter = seat.clone();
        sitter.state = match t.state {
            TalkState::Working => SeatState::Working,
            _ => SeatState::Idle,
        };
        div()
            .flex()
            .items_start()
            .gap(px(12.))
            .child(portrait::faces(std::slice::from_ref(&sitter), 1., motion).mt(px(8.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(meta(name.to_owned()))
                    .children(answer)
                    .children(now),
            )
    }

    /// Whether nothing was said to that lead after `t`: what its chat waits for now is about it.
    fn is_newest(&self, person: &Person, t: &Talk, cx: &Context<Self>) -> bool {
        let org = self.org.read(cx).data();
        let all = org.and_then(|o| o.talks.get(&person.id));
        let newest = all.and_then(|all| all.iter().rfind(|x| x.seat == t.seat));
        newest.is_some_and(|x| x.id == t.id)
    }

    /// No answer came: why, that the message is still here, and saying it again.
    fn nothing(
        &self,
        person: &Person,
        seat: &Seat,
        t: &Talk,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = seat.title();
        let other = person.seats.iter().find(|s| s.key != seat.key);
        let line = match (t.state, &t.why) {
            (TalkState::Stopped, _) => format!("{name} was stopped."),
            (_, Some(why)) => {
                format!("{name} could not answer: {}", why.trim_end_matches('.')) + "."
            }
            _ => format!("{name} could not answer."),
        };
        if t.text.is_empty() {
            return told(line, None).into_any_element();
        }
        let kept = match (t.state, other) {
            (TalkState::Failed, Some(o)) => Some(format!(
                "Your message is kept here. {} did not get it.",
                o.title()
            )),
            _ => None,
        };
        let id = SharedString::from(format!("org-again-{}", t.id));
        let again = if self.busy.contains(&t.id) {
            button_disabled(id, "say it again")
        } else {
            let talk = t.id.clone();
            button(id, "say it again").on_click(cx.listener(move |t, _, _, cx| {
                t.act("again", &talk, json!({ "talk": talk }), cx);
            }))
        };
        told(line, kept)
            .when(t.state == TalkState::Failed, |d| {
                d.bg(mix(paper(), bad(), 0.14)).border_color(bad())
            })
            .child(again)
            .into_any_element()
    }
}

/// A box with something for the user to know or do, under an answer.
fn told(line: String, more: Option<String>) -> Div {
    ruled(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .px(px(10.))
            .py(px(8.))
            .text_size(BODY_SIZE),
    )
    .child(
        div()
            .flex_1()
            .min_w(px(220.))
            .child(line)
            .children(more.map(|m| div().text_color(muted()).child(m))),
    )
}
