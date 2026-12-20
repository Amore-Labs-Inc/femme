//! What the mail panel draws: the account pills, then the list, an open mail, or the form.

use femme_proto::rpc::{MailAct, MailHead};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
};
use gpui_component::input::{Input, Textarea};
use gpui_component::tooltip::Tooltip;

use super::super::gpanel::{self, link_button, Paned};
use super::{model, Mail};
use crate::google::when;
use crate::theme::{
    self, accent_deep, accent_soft, hover, ink, muted, paper, BODY_SIZE, FONT_MONO, META_SIZE,
};
use crate::ui::{self, meta, Glyph};

/// A ruled row of one-line content: the account pills, the search line.
fn band() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .px(px(8.))
        .py(px(6.))
        .border_b_1()
        .border_color(ink())
}

/// A small text button in the panel: an action on a mail.
fn action(id: &str, words: &'static str) -> Stateful<Div> {
    ui::button(SharedString::from(format!("mail-{id}")), words)
        .h(px(22.))
        .px(px(6.))
        .text_size(META_SIZE)
        .font_family(FONT_MONO)
}

/// The star of a row or an open mail.
fn star(starred: bool) -> &'static str {
    if starred {
        "*"
    } else {
        "·"
    }
}

impl Mail {
    /// The card's body.
    pub(super) fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(link) = gpanel::link_body(self, "mail", cx) {
            return link;
        }
        let main = if self.compose.is_some() {
            self.form(cx)
        } else if self.reading.is_some() {
            self.reader(cx)
        } else {
            self.list(cx)
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.pills(cx))
            .child(main)
            .into_any_element()
    }

    /// One pill per account, the one shown dark; its `×` signs it out. Then "add account".
    fn pills(&self, cx: &mut Context<Self>) -> Div {
        let accounts = self.shell_ref().accounts().to_vec();
        let add: AnyElement = if self.shell_ref().accounts().is_empty() {
            gpanel::sign_in_row(self, "Sign in with Google", cx)
        } else {
            let row = gpanel::sign_in_row(self, "+ account", cx);
            div().flex_none().child(row).into_any_element()
        };
        let pills = accounts.into_iter().enumerate().map(|(i, account)| {
            let on = self.account.as_ref() == Some(&account);
            let pick = account.clone();
            let pill = ui::chip(account.clone())
                .h(px(20.))
                .px(px(6.))
                .max_w(px(220.))
                .font_family(FONT_MONO)
                .text_size(META_SIZE)
                .id(SharedString::from(format!("mail-acct-{i}")))
                .cursor_pointer()
                .on_click(cx.listener(move |t, _, window, cx| t.pick(pick.clone(), window, cx)));
            if !on {
                return pill.bg(paper()).hover(|s| s.bg(hover())).into_any_element();
            }
            let out = account.clone();
            let tip = SharedString::from(format!("sign out of {account}"));
            pill.bg(accent_deep())
                .text_color(paper())
                .child(
                    div()
                        .id(SharedString::from(format!("mail-acct-out-{i}")))
                        .flex_none()
                        .px(px(2.))
                        .hover(|s| s.bg(ink()))
                        .child("×")
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .on_click(cx.listener(move |t, _, window, cx| {
                            cx.stop_propagation();
                            gpanel::sign_out(t, out.clone(), window, cx);
                        })),
                )
                .into_any_element()
        });
        band().flex_wrap().children(pills).child(add)
    }

    /// The search line, the list and its "more".
    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let inputs = self.inputs.as_ref();
        let search = inputs.map(|i| {
            div().flex_1().min_w_0().child(
                Input::new(&i.search)
                    .appearance(false)
                    .bordered(false)
                    .text_size(BODY_SIZE),
            )
        });
        let new = action("new", "new").on_click(cx.listener(|t, _, window, cx| {
            t.compose(false, window, cx);
        }));
        let head = band().children(search).child(new);
        let mut list = div()
            .id("mail-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pb(px(8.));
        if self.mails.is_empty() {
            let words = match (self.loading, self.query.is_empty()) {
                (true, _) => "loading…",
                (false, true) => "the inbox is empty",
                (false, false) => "nothing matches",
            };
            list = list.child(div().p(px(10.)).child(meta(words)));
        } else {
            let now = when::now_ms();
            let offset = when::offset_at(now);
            for m in &self.mails {
                list = list.child(self.row(m, now, offset, cx));
            }
            if self.next.is_some() {
                let words = if self.more_loading {
                    "loading…"
                } else {
                    "more"
                };
                list = list.child(
                    div().flex().justify_center().p(px(8.)).child(
                        action("more", words)
                            .on_click(cx.listener(|t, _, window, cx| t.more(window, cx))),
                    ),
                );
            }
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(head)
            .child(list)
            .into_any_element()
    }

    /// One mail in the list: who, when, the subject and the start of it; bold while unread.
    fn row(&self, m: &MailHead, now: i64, offset: i64, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = m.id.clone();
        let star_id = m.id.clone();
        let act = if m.starred {
            MailAct::Unstar
        } else {
            MailAct::Star
        };
        let star = div()
            .id(SharedString::from(format!("mail-star-{}", m.id)))
            .flex_none()
            .w(px(16.))
            .font_family(crate::theme::FONT_PIXEL)
            .text_size(px(20.))
            .line_height(px(16.))
            .text_color(if m.starred { accent_deep() } else { muted() })
            .hover(|s| s.text_color(ink()))
            .child(star(m.starred))
            .on_click(cx.listener(move |t, _, window, cx| {
                cx.stop_propagation();
                t.act(star_id.clone(), act, window, cx);
            }));
        let weight = if m.unread {
            gpui::FontWeight::BOLD
        } else {
            gpui::FontWeight::NORMAL
        };
        let top = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(star)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(weight)
                    .child(model::sender(&m.from).to_owned()),
            )
            .child(
                div()
                    .flex_none()
                    .font_family(FONT_MONO)
                    .text_size(META_SIZE)
                    .text_color(if m.unread { ink() } else { muted() })
                    .child(when::mail_date(m.date, now, offset)),
            );
        let subject = if m.subject.is_empty() {
            "(no subject)".to_owned()
        } else {
            m.subject.clone()
        };
        div()
            .id(SharedString::from(format!("mail-{}", m.id)))
            .flex()
            .flex_col()
            .px(px(8.))
            .py(px(5.))
            .border_b_1()
            .border_color(theme::border())
            .cursor_pointer()
            .hover(|s| s.bg(accent_soft()))
            .when(m.unread, |d| d.border_l_2().border_color(accent_deep()))
            .child(top)
            .child(
                div()
                    .pl(px(22.))
                    .truncate()
                    .font_weight(weight)
                    .child(subject),
            )
            .child(
                div()
                    .pl(px(22.))
                    .truncate()
                    .text_color(muted())
                    .child(m.snippet.clone()),
            )
            .on_click(cx.listener(move |t, _, window, cx| t.read(id.clone(), window, cx)))
    }

    /// The mail open: back, its actions, its head and its text.
    fn reader(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(r) = &self.reading else {
            return div().into_any_element();
        };
        let id = r.head.id.clone();
        let this = cx.entity().downgrade();
        let on = move |act: MailAct| {
            let (id, this) = (id.clone(), this.clone());
            move |_: &gpui::ClickEvent, window: &mut gpui::Window, cx: &mut gpui::App| {
                this.update(cx, |t, cx| t.act(id.clone(), act, window, cx))
                    .ok();
            }
        };
        let (read_words, read_act) = if r.head.unread {
            ("mark read", MailAct::Read)
        } else {
            ("mark unread", MailAct::Unread)
        };
        let (star_words, star_act) = if r.head.starred {
            ("unstar", MailAct::Unstar)
        } else {
            ("star", MailAct::Star)
        };
        let back = ui::icon_button("mail-back", Glyph::Back)
            .tooltip(|window, cx| Tooltip::new("back to the list").build(window, cx))
            .on_click(cx.listener(|t, _, _, cx| {
                t.reading = None;
                cx.notify();
            }));
        let actions = band()
            .flex_wrap()
            .child(back)
            .child(action("archive", "archive").on_click(on(MailAct::Archive)))
            .child(action("read", read_words).on_click(on(read_act)))
            .child(action("star", star_words).on_click(on(star_act)))
            .child(action("trash", "trash").on_click(on(MailAct::Trash)))
            .child(div().flex_1())
            .child(
                ui::button_dark("mail-reply", "reply")
                    .h(px(22.))
                    .px(px(8.))
                    .on_click(cx.listener(|t, _, window, cx| t.compose(true, window, cx))),
            );
        let now = when::now_ms();
        let line = |label: &str, value: &str| {
            (!value.is_empty()).then(|| {
                div()
                    .flex()
                    .gap(px(6.))
                    .child(div().flex_none().w(px(40.)).child(meta(label.to_owned())))
                    .child(div().flex_1().min_w_0().truncate().child(value.to_owned()))
            })
        };
        let head = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(2.))
            .px(px(10.))
            .py(px(8.))
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_size(px(16.))
                    .child(r.head.subject.clone()),
            )
            .children(line("from", &r.head.from))
            .children(line("to", &r.to))
            .children(line("cc", &r.cc))
            .children(line(
                "date",
                &when::mail_date(r.head.date, now, when::offset_at(now)),
            ));
        let text = match &r.text {
            None => meta("loading…").into_any_element(),
            Some(t) if t.trim().is_empty() => meta("(no text)").into_any_element(),
            Some(t) => {
                // Web addresses (the box writes a link's after its words) open in the browser.
                let ranges = model::links(t);
                let urls: Vec<String> = ranges.iter().map(|r| t[r.clone()].to_string()).collect();
                let style = gpui::HighlightStyle {
                    color: Some(theme::accent_text().into()),
                    underline: Some(gpui::UnderlineStyle {
                        thickness: px(1.),
                        ..Default::default()
                    }),
                    ..Default::default()
                };
                let text = gpui::StyledText::new(t.clone())
                    .with_highlights(ranges.iter().map(|r| (r.clone(), style)));
                gpui::InteractiveText::new("mail-body", text)
                    .on_click(ranges, move |i, _, cx| cx.open_url(&urls[i]))
                    .into_any_element()
            }
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(actions)
            .child(head)
            .child(
                div()
                    .id("mail-text")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(10.))
                    .py(px(8.))
                    .child(text),
            )
            .into_any_element()
    }

    /// The compose form.
    fn form(&self, cx: &mut Context<Self>) -> AnyElement {
        let (Some(c), Some(inputs)) = (&self.compose, &self.inputs) else {
            return div().into_any_element();
        };
        let field = |label: &'static str, input: AnyElement| {
            band()
                .child(div().flex_none().w(px(52.)).child(meta(label)))
                .child(div().flex_1().min_w_0().child(input))
        };
        let plain = |s| {
            Input::new(s)
                .appearance(false)
                .bordered(false)
                .text_size(BODY_SIZE)
                .into_any_element()
        };
        let send = if c.sending {
            ui::button_disabled("mail-send", "sending…")
        } else {
            ui::button_dark("mail-send", "send")
                .on_click(cx.listener(|t, _, window, cx| t.send(window, cx)))
        };
        let title = if c.reply_to.is_some() {
            "reply"
        } else {
            "new mail"
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                band()
                    .child(div().font_weight(gpui::FontWeight::BOLD).child(title))
                    .child(div().flex_1())
                    .child(link_button("mail-discard", "discard").on_click(cx.listener(
                        |t, _, _, cx| {
                            t.compose = None;
                            cx.notify();
                        },
                    ))),
            )
            .child(field("from", meta(c.account.clone()).into_any_element()))
            .child(field("to", plain(&inputs.to)))
            .child(field("subject", plain(&inputs.subject)))
            .child(
                div()
                    .id("mail-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(8.))
                    .py(px(6.))
                    .child(
                        Textarea::new(&inputs.body)
                            .appearance(false)
                            .bordered(false)
                            .text_size(BODY_SIZE),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .p(px(8.))
                    .border_t_1()
                    .border_color(ink())
                    .child(send),
            )
            .into_any_element()
    }
}
