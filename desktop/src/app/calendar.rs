//! `calendar`: today and the next seven days of every signed-in Google account's calendars,
//! merged, through the daemon (`Req::Google`). The button sits under mail's in the right strip; the
//! panel grows out of the strip like the team board's. Each event has its time, its calendar's
//! colour, its place, a `join` link for a call, and yes / no / maybe when the user is invited. It is
//! asked for again every five minutes while the panel is open. The accounts in the bottom row
//! are switches: an account turned off is left out of the agenda, and stays off between runs
//! (`calendar-hidden` beside the desktop's other state files, one address a line).

use std::time::Duration;

use femme_proto::rpc::{CalEvent, GoogleOp, GoogleResp, Rsvp};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Rgba, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window,
};
use gpui_component::tooltip::Tooltip;

use super::gpanel::{self, link_button, Paned, Shell};
use crate::google::{when, Source};
use crate::theme::{self, accent_deep, accent_soft, ink, muted, paper, FONT_MONO, META_SIZE};
use crate::ui::{self, meta, Glyph};

/// How many days the agenda shows, today included.
const DAYS: i64 = 8;

/// The calendar button and its panel.
pub(crate) struct Calendar {
    shell: Shell,
    source: Source,
    /// The last events that came in; kept when a reload fails.
    events: Option<Vec<CalEvent>>,
    loading: bool,
    /// The accounts whose events are not shown.
    hidden: Vec<String>,
}

/// Where the hidden accounts are kept (beside the board's file), none when no home is known.
fn hidden_path() -> Option<std::path::PathBuf> {
    crate::board::store::path_from(std::env::var_os("XDG_STATE_HOME"), std::env::var_os("HOME"))
        .map(|p| p.with_file_name("calendar-hidden"))
}

/// The addresses in a `calendar-hidden` file: one a line, blank lines skipped.
fn parse_hidden(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

impl Paned for Calendar {
    const EVERY: Duration = Duration::from_secs(300);

    fn shell(&mut self) -> &mut Shell {
        &mut self.shell
    }

    fn shell_ref(&self) -> &Shell {
        &self.shell
    }

    fn source(&self) -> &Source {
        &self.source
    }

    fn shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shell.accounts().is_empty() {
            self.reload(window, cx);
        }
    }

    /// Asks for the agenda's days afresh.
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = when::now_ms();
        let offset = when::offset_at(now);
        let today = when::day_of(now, offset);
        let op = GoogleOp::Events {
            from: when::day_start(today, offset),
            to: when::day_start(today + DAYS, offset),
        };
        self.loading = true;
        gpanel::call(self, op, window, cx, |this, answer, _, _| {
            this.loading = false;
            match answer {
                Ok(GoogleResp::Events(events)) => {
                    this.events = Some(events);
                    this.shell.notice = None;
                }
                Ok(_) => this.shell.notice = Some("the daemon answered something else".into()),
                Err(why) => this.shell.notice = Some(why),
            }
        });
        cx.notify();
    }
}

/// `#rrggbb` as a colour; the accent when it is not one.
fn color(hex: &str) -> Rgba {
    hex.strip_prefix('#')
        .filter(|h| h.len() == 6)
        .and_then(|h| u32::from_str_radix(h, 16).ok())
        .map_or_else(accent_deep, theme::rgb8)
}

fn rsvp_word(r: Rsvp) -> &'static str {
    match r {
        Rsvp::Yes => "yes",
        Rsvp::No => "no",
        Rsvp::Maybe => "maybe",
    }
}

impl Calendar {
    /// A closed panel over `source`.
    pub(crate) fn new(source: Source, cx: &mut Context<Self>) -> Self {
        Calendar {
            shell: Shell::new(cx),
            source,
            events: None,
            loading: false,
            hidden: hidden_path()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .map(|t| parse_hidden(&t))
                .unwrap_or_default(),
        }
    }

    /// Shows or hides `account`'s events, and keeps the choice.
    fn toggle(&mut self, account: String, cx: &mut Context<Self>) {
        match self.hidden.iter().position(|a| *a == account) {
            Some(i) => {
                self.hidden.remove(i);
            }
            None => self.hidden.push(account),
        }
        if let Some(p) = hidden_path() {
            let text: String = self.hidden.iter().map(|a| format!("{a}\n")).collect();
            let _ = p.parent().map(std::fs::create_dir_all);
            if let Err(e) = std::fs::write(&p, text) {
                self.shell.notice = Some(format!("could not keep the choice: {e}"));
            }
        }
        cx.notify();
    }

    /// One switch per account: dark when its events show, plain when they are hidden.
    fn switches(&self, cx: &mut Context<Self>) -> Div {
        let pills = self
            .shell
            .accounts()
            .iter()
            .enumerate()
            .map(|(i, account)| {
                let on = !self.hidden.contains(account);
                let pick = account.clone();
                let tip = SharedString::from(if on {
                    format!("hide {account}'s calendar")
                } else {
                    format!("show {account}'s calendar")
                });
                let pill = ui::chip(account.clone())
                    .h(px(20.))
                    .px(px(6.))
                    .max_w(px(220.))
                    .font_family(FONT_MONO)
                    .text_size(META_SIZE)
                    .id(SharedString::from(format!("cal-acct-{i}")))
                    .cursor_pointer()
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .on_click(cx.listener(move |t, _, _, cx| t.toggle(pick.clone(), cx)));
                if on {
                    pill.bg(accent_deep()).text_color(paper())
                } else {
                    pill.bg(paper()).text_color(muted()).line_through()
                }
            });
        div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .flex_1()
            .min_w_0()
            .children(pills)
    }

    /// Answers the invitation `ev`: shown at once, put back by a reload when the daemon refuses.
    fn rsvp(&mut self, ev: &CalEvent, answer: Rsvp, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(e) = self
            .events
            .iter_mut()
            .flatten()
            .find(|e| e.account == ev.account && e.calendar == ev.calendar && e.id == ev.id)
        {
            e.rsvp = Some(answer);
        }
        let op = GoogleOp::Rsvp {
            account: ev.account.clone(),
            calendar: ev.calendar.clone(),
            event: ev.id.clone(),
            answer,
        };
        gpanel::call(self, op, window, cx, |this, answer, window, cx| {
            if let Err(why) = answer {
                this.shell.notice = Some(why);
                this.reload(window, cx);
            }
        });
        cx.notify();
    }

    /// One answer button of an invitation: dark when it is the user's answer.
    fn answer(&self, ev: &CalEvent, r: Rsvp, n: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = SharedString::from(format!("cal-rsvp-{n}-{}", rsvp_word(r)));
        let b = if ev.rsvp == Some(r) {
            ui::button_dark(id, rsvp_word(r))
        } else {
            ui::button(id, rsvp_word(r))
        };
        let ev = ev.clone();
        b.h(px(20.))
            .px(px(6.))
            .font_family(FONT_MONO)
            .text_size(META_SIZE)
            .on_click(cx.listener(move |t, _, window, cx| t.rsvp(&ev, r, window, cx)))
    }

    /// One event on `day`: its time, its calendar's dot, its title, then its place, call and answer.
    fn event(
        &self,
        ev: &CalEvent,
        day: i64,
        n: usize,
        now: i64,
        offset: i64,
        cx: &mut Context<Self>,
    ) -> Div {
        let past = !ev.all_day && ev.end <= now;
        let tip = SharedString::from(format!("{} · {}", ev.calendar_name, ev.account));
        let dot = div()
            .id(SharedString::from(format!("cal-dot-{n}")))
            .flex_none()
            .pt(px(5.))
            .child(ui::dot(color(&ev.color)))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));
        let join = ev.call.clone().map(|url| {
            link_button(format!("cal-join-{n}"), "↗ join")
                .on_click(move |_, _, cx| cx.open_url(&url))
        });
        let place = (!ev.location.is_empty()).then(|| {
            div()
                .min_w_0()
                .truncate()
                .text_color(muted())
                .child(ev.location.clone())
        });
        let answers = ev.rsvp.map(|_| {
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(meta("going?"))
                .child(self.answer(ev, Rsvp::Yes, n, cx))
                .child(self.answer(ev, Rsvp::No, n, cx))
                .child(self.answer(ev, Rsvp::Maybe, n, cx))
        });
        let title = if ev.title.is_empty() {
            "(no title)".to_owned()
        } else {
            ev.title.clone()
        };
        let declined = ev.rsvp == Some(Rsvp::No);
        div()
            .flex()
            .gap(px(8.))
            .px(px(8.))
            .py(px(5.))
            .border_b_1()
            .border_color(theme::border())
            .hover(|s| s.bg(accent_soft()))
            .when(past, |d| d.opacity(0.55))
            .child(
                div()
                    .flex_none()
                    .w(px(96.))
                    .pt(px(1.))
                    .font_family(FONT_MONO)
                    .text_size(META_SIZE)
                    .text_color(ink())
                    .child(when::span(ev, day, offset)),
            )
            .child(dot)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .when(declined, |d| d.line_through().text_color(muted()))
                                    .child(title),
                            )
                            .children(join),
                    )
                    .children(place)
                    .children(answers),
            )
    }

    fn agenda(&self, cx: &mut Context<Self>) -> AnyElement {
        let list = div()
            .id("cal-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pb(px(8.));
        let Some(events) = &self.events else {
            let words = if self.loading {
                "loading…"
            } else {
                "nothing yet"
            };
            return list
                .child(div().p(px(10.)).child(meta(words)))
                .into_any_element();
        };
        let now = when::now_ms();
        let offset = when::offset_at(now);
        let today = when::day_of(now, offset);
        let shown: Vec<CalEvent> = events
            .iter()
            .filter(|e| !self.hidden.contains(&e.account))
            .cloned()
            .collect();
        let days = when::agenda(&shown, today, DAYS, offset);
        if days.is_empty() {
            return list
                .child(
                    div()
                        .p(px(10.))
                        .child(meta("nothing on the calendar this week")),
                )
                .into_any_element();
        }
        let mut list = list;
        let mut n = 0;
        for (day, evs) in days {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .pt(px(10.))
                    .pb(px(2.))
                    .font_family(FONT_MONO)
                    .text_size(px(11.))
                    .text_color(if day == today { accent_deep() } else { ink() })
                    .child(when::day_heading(day, today))
                    .child(div().flex_1().h(px(1.)).bg(muted())),
            );
            for ev in evs {
                list = list.child(self.event(ev, day, n, now, offset, cx));
                n += 1;
            }
        }
        list.into_any_element()
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(link) = gpanel::link_body(self, "calendar", cx) {
            return link;
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.agenda(cx))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .py(px(5.))
                    .border_t_1()
                    .border_color(ink())
                    .bg(paper())
                    .child(self.switches(cx))
                    .child(gpanel::sign_in_row(self, "+ account", cx)),
            )
            .into_any_element()
    }
}

impl Render for Calendar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let button = gpanel::button(self, "calendar", Glyph::Calendar, "calendar", cx);
        let n = self.shell.accounts().len();
        let title = match n {
            0 | 1 => "calendar".to_owned(),
            n => format!("calendar · {n} accounts"),
        };
        gpanel::render(
            self,
            "calendar",
            button,
            title,
            |this, cx| (Vec::new(), this.body(cx)),
            window,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::parse_hidden;

    #[test]
    fn the_hidden_file_is_one_address_a_line() {
        assert_eq!(parse_hidden("a@x\n\n  b@y  \n"), ["a@x", "b@y"]);
        assert!(parse_hidden("").is_empty());
    }
}
