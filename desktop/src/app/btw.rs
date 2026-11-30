//! `btw`: side questions about the session on show, asked without touching its turn. The button
//! sits under the board's in the right strip; the card it opens is a small rectangle growing out of
//! the strip (no scrim, no modality) with the session's earlier `/btw` questions and answers above a
//! one-line input.
//!
//! The daemon does the work (`crates/femmed/src/headless/btw.rs`): it forks the conversation, writes
//! the question into the transcript at once and the answer when the fork has it. So the card reads
//! the pairs from [`Transcript`] (they are ordinary items, `btw-<id>` and `btw-<id>-a`), and asking
//! is the same `Req::Prompt` the composer sends: a question with no answer yet is the loading state.

use std::cell::Cell;
use std::rc::Rc;

use femme_proto::rpc::{PromptHow, Req};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    canvas, deferred, div, px, AppContext as _, Bounds, Context, Div, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, MouseDownEvent, ParentElement as _, Pixels, Render,
    Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
};
use gpui_component::input::{InputEvent, Textarea, TextareaState};

use crate::motion;
use crate::net::Net;
use crate::theme::{self, bad, ink, muted, paper, BODY_SIZE, FONT_MONO, FONT_UI};
use crate::transcript::Transcript;
use crate::ui::{self, meta, Glyph};

/// Width of the card.
const CARD_W: Pixels = px(340.);
/// Its tallest list of pairs; older ones scroll.
const LIST_MAX: Pixels = px(320.);

/// The btw button and its card.
pub(crate) struct Btw {
    net: Option<Entity<Net>>,
    transcript: Entity<Transcript>,
    open: bool,
    /// The input, made when the card first opens (a `TextareaState` needs a `Window`).
    input: Option<Entity<TextareaState>>,
    /// Who had the keyboard before the card opened: it goes back on close.
    restore: Option<FocusHandle>,
    /// The button's bounds, measured each frame, so a press on it does not count as "outside".
    button: Rc<Cell<Bounds<Pixels>>>,
    /// Why the last question did not go, under the input.
    notice: Option<String>,
    _subs: Vec<Subscription>,
}

impl Btw {
    /// A closed card for `transcript`'s session.
    pub(crate) fn new(
        net: Option<Entity<Net>>,
        transcript: Entity<Transcript>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subs = Vec::new();
        // The pairs are items: any change to the transcript may add a question or its answer.
        subs.push(cx.observe(&transcript, |this, _, cx| {
            if this.open {
                cx.notify();
            }
        }));
        // Esc closes it wherever the keyboard is; the card takes nothing else.
        let this = cx.weak_entity();
        subs.push(cx.intercept_keystrokes(move |ev, window, cx| {
            if ev.keystroke.key != "escape" {
                return;
            }
            this.update(cx, |this, cx| {
                if this.open {
                    this.close(window, cx);
                    cx.stop_propagation();
                }
            })
            .ok();
        }));
        Btw {
            net,
            transcript,
            open: false,
            input: None,
            restore: None,
            button: Rc::new(Cell::new(Bounds::default())),
            notice: None,
            _subs: subs,
        }
    }

    /// Opens the card and puts the keyboard in its input, remembering who had it.
    pub(crate) fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return;
        }
        self.open = true;
        self.notice = None;
        self.restore = window.focused(cx);
        let input = self.ensure_input(window, cx);
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Closes the card and gives the keyboard back to whoever had it.
    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        self.notice = None;
        if let Some(handle) = self.restore.take() {
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.close(window, cx)
        } else {
            self.open(window, cx)
        }
    }

    fn ensure_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextareaState> {
        if let Some(input) = &self.input {
            return input.clone();
        }
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 3)
                .submit_on_enter(true)
        });
        self._subs
            .push(cx.subscribe_in(&input, window, Self::on_input));
        self.input = Some(input.clone());
        input
    }

    fn on_input(
        &mut self,
        _: &Entity<TextareaState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let InputEvent::PressEnter { shift: false, .. } = event {
            self.ask(window, cx);
        }
    }

    /// Sends the input's text as `/btw <question>`: the daemon's own path, which answers beside the
    /// session's turn (so it does not wait for the turn to end, and the turn never sees it).
    fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.input.clone() else {
            return;
        };
        let q = input.read(cx).value().trim().to_owned();
        if q.is_empty() {
            return;
        }
        let Some(net) = self.net.clone() else {
            self.notice = Some("no daemon connection".into());
            cx.notify();
            return;
        };
        let Some(sid) = net.read(cx).model.current else {
            self.notice = Some("no session on show".into());
            cx.notify();
            return;
        };
        input.update(cx, |input, cx| input.set_value("", window, cx));
        self.notice = None;
        let req = Req::Prompt {
            sid,
            text: format!("/btw {q}"),
            attachments: Vec::new(),
            how: PromptHow::Queue,
        };
        let sent = net.update(cx, |net, cx| net.try_run(req, cx));
        cx.spawn_in(window, async move |this, cx| {
            let why = sent.await.err();
            this.update_in(cx, |this, _, cx| {
                this.notice = why;
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The button: pink while the card is open, occluding the strip under it like the board's.
    fn button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let button = if self.open {
            ui::icon_button_on("btw", Glyph::Btw)
        } else {
            ui::icon_button("btw", Glyph::Btw)
        };
        button
            .occlude()
            .tooltip(|window, cx| {
                gpui_component::tooltip::Tooltip::new("btw: ask beside the session")
                    .build(window, cx)
            })
            .on_click(cx.listener(|this, _, window, cx| this.toggle(window, cx)))
    }

    /// The pairs, newest first.
    fn rows(&self, cx: &Context<Self>) -> Vec<(String, Option<String>)> {
        let mut rows = self.transcript.read(cx).btws();
        rows.reverse();
        rows
    }

    /// The card: a title bar, the pairs, and the input under the ink rule.
    fn card(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let rows = self.rows(cx);
        let list = if rows.is_empty() {
            div()
                .id("btw-empty")
                .py(px(8.))
                .child(meta("no btw yet: ask one below"))
        } else {
            div()
                .id("btw-list")
                .flex()
                .flex_col()
                .gap(px(8.))
                .max_h(LIST_MAX)
                .overflow_y_scroll()
                .children(rows.into_iter().map(|(q, a)| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(BODY_SIZE)
                                .text_color(muted())
                                .child(format!("/btw {q}")),
                        )
                        .child(match a {
                            Some(a) => div()
                                .text_size(BODY_SIZE)
                                .text_color(ink())
                                .child(a)
                                .into_any_element(),
                            None => meta("asking…").into_any_element(),
                        })
                }))
        };
        let input = self.input.as_ref().map(|input| {
            Textarea::new(input)
                .appearance(false)
                .bordered(false)
                .text_size(BODY_SIZE)
        });
        let button = self.button.clone();
        let mut card = ui::ruled(
            div()
                .id("btw-card")
                .occlude()
                .flex()
                .flex_col()
                .w(CARD_W)
                .bg(paper())
                .font_family(FONT_UI)
                .text_size(BODY_SIZE)
                .line_height(gpui::relative(1.35))
                .text_color(ink()),
        );
        card.style().box_shadow = Some(theme::hard_shadow());
        card.on_mouse_down_out(cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
            // A press on the button is its own: it toggles, and must not read as "outside".
            if !button.get().contains(&ev.position) {
                this.close(window, cx);
            }
        }))
        .child(ui::tb("btw"))
        .child(div().p(px(8.)).child(list))
        .child(div().flex_none().h(px(1.)).bg(ink()))
        .child(div().p(px(6.)).children(input))
        .children(
            self.notice
                .as_ref()
                .map(|why| div().px(px(6.)).pb(px(4.)).text_color(bad()).child(why.clone())),
        )
    }
}

impl Render for Btw {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let a = motion::appear("btw-card", self.open, window, cx);
        let measured = self.button.clone();
        div()
            .id("btw")
            .relative()
            .flex_none()
            .child(self.button(cx))
            .child(
                canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            // It grows out of the strip to the left of the button, fading up, and goes the same way.
            .when_some(a, |d, a| {
                d.child(deferred(
                    div()
                        .absolute()
                        .top_0()
                        .left(-CARD_W - px(10.))
                        .opacity(a.opacity())
                        .child(self.card(cx)),
                ))
            })
    }
}
