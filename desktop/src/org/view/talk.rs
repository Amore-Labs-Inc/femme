//! What the user said to one lead alone, and what came back, in the history of the pair: an ordinary
//! conversation, without a round's cards. Messages to the same lead stand in one window.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, AnyElement, App, ClickEvent, Context, Div, FontWeight, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window,
};
use serde_json::json;

use super::round::{key, quiet, words};
use super::OrgView;
use crate::org::model::{Entry, Person, Seat, SeatState, Talk, TalkState};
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
        let mine = t.asked().then(|| {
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
            TalkState::Done => match (&t.with, &t.why) {
                (Some(with), _) => Some(self.together(person, t, with, cx)),
                (_, why) => why
                    .as_ref()
                    .map(|why| quiet(format!("{name}: {why}.")).into_any_element()),
            },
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

    /// The answer to `t` stands under the later message `with`: says so, and leads there.
    fn together(
        &self,
        person: &Person,
        t: &Talk,
        with: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let org = self.org.read(cx).data();
        let history = org.map(|o| o.history(&person.id)).unwrap_or_default();
        let (line, row) = together(&history, t, with);
        let Some(row) = row else {
            return quiet(format!("{line}.")).into_any_element();
        };
        let id = SharedString::from(format!("org-with-{}", t.id));
        let go = cx.listener(move |t: &mut Self, _: &ClickEvent, _, cx| {
            t.rounds.scroll_to_top_of_item(row);
            cx.notify();
        });
        link(id, line, go).into_any_element()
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
        if !t.asked() {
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

/// A quiet line that leads somewhere, in a row of its own: only its words take the click.
fn link(
    id: SharedString,
    line: &str,
    go: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let words = div()
        .id(id)
        .debug_selector(|| "org-link".to_owned())
        .flex_none()
        .cursor_pointer()
        .hover(|s| s.text_color(neon()))
        .text_color(muted())
        .text_size(BODY_SIZE)
        .child(format!("{line} ›"))
        .on_click(go);
    div().flex().child(words)
}

/// What is said of `t`, answered under the message `with`, and the row of that one in the history.
fn together(history: &[Entry<'_>], t: &Talk, with: &str) -> (&'static str, Option<usize>) {
    let place = |id: &str| {
        let is = |e: &Entry| matches!(e, Entry::Talk(x) if x.id == id);
        history.iter().position(is)
    };
    let row = place(with);
    let next = match (place(&t.id), row) {
        (Some(from), Some(to)) if from < to => {
            let between = &history[from + 1..to];
            !between
                .iter()
                .any(|e| matches!(e, Entry::Talk(x) if x.seat == t.seat && x.asked()))
        }
        _ => false,
    };
    let line = match next {
        true => "Answered together with your next message",
        false => "Answered together with a later message",
    };
    (line, row)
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

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::{point, IntoElement, Modifiers, Render, TestAppContext};

    use super::*;

    /// The line as it stands under a message: in a column that is wider than it.
    struct Column(Rc<Cell<usize>>);

    impl Render for Column {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let clicks = self.0.clone();
            let go =
                move |_: &ClickEvent, _: &mut Window, _: &mut App| clicks.set(clicks.get() + 1);
            let line = link("t".into(), "Answered together", go);
            div().w(px(900.)).flex().flex_col().child(line)
        }
    }

    #[gpui::test]
    fn only_the_words_of_a_line_lead_somewhere(cx: &mut TestAppContext) {
        let clicks = Rc::new(Cell::new(0));
        let column = Column(clicks.clone());
        let (_, cx) = cx.add_window_view(|_, _| column);
        cx.run_until_parked();
        let words = cx.debug_bounds("org-link").unwrap();
        cx.simulate_click(words.center(), Modifiers::default());
        assert_eq!(clicks.get(), 1);
        for x in [words.right() + px(4.), px(880.)] {
            cx.simulate_click(point(x, words.center().y), Modifiers::default());
            assert_eq!(clicks.get(), 1, "beside the words, at {x:?}");
        }
    }

    #[test]
    fn a_shared_answer_leads_to_the_message_it_stands_under() {
        let talk = |id: &str, seat: &str| Talk {
            id: id.into(),
            seat: seat.into(),
            text: id.into(),
            ..Talk::default()
        };
        let all = [
            talk("a", "opus"),
            talk("b", "opus"),
            talk("x", "astra"),
            talk("c", "opus"),
        ];
        let history: Vec<Entry> = all.iter().map(Entry::Talk).collect();
        let next = "Answered together with your next message";
        let later = "Answered together with a later message";
        assert_eq!(together(&history, &all[1], "c"), (next, Some(3)));
        assert_eq!(together(&history, &all[0], "c"), (later, Some(3)));
        assert_eq!(together(&history, &all[0], ""), (later, None));
    }
}
