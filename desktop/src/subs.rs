//! The right-hand panel's `subscriptions` tab: what is paid for each month, read by the daemon from
//! Mercury and the providers' own pages (`GET /api/subscriptions` through `Req::BoardApi`). The
//! totals per currency and the list, soonest renewal first; `refresh` asks the daemon to read every
//! source now (`POST /api/subscriptions/refresh`). The words are made in [`model`].
//!
//! The list is asked for when the tab opens (unless it came in under a minute ago), then every ten
//! minutes while the tab stays on show. Under the list, when the daemon could read it, AWS spend:
//! this month, its forecast, what was paid after credits, the top services and the past months.

pub mod model;

use std::time::{Duration, Instant};

use femme_proto::rpc::Req;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, relative, App, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Task, Window,
};

use crate::accounts::clock;
use crate::net::Net;
use crate::theme::{
    accent_soft, border, ink, muted, surface, warn_text, BODY_SIZE, FONT_UI, META_SIZE, RULE,
};
use crate::ui;
use model::{Fetched, Subs};

/// How often the list is asked for again while the tab is on show.
const POLL: Duration = Duration::from_secs(10 * 60);
/// Opening the tab again within this asks for nothing: the pointer passing over the strip opens it.
const FRESH: Duration = Duration::from_secs(60);

const PATH: &str = "/api/subscriptions";
const REFRESH_PATH: &str = "/api/subscriptions/refresh";

/// The subscriptions tab.
pub struct SubsPanel {
    net: Option<Entity<Net>>,
    focus: FocusHandle,
    /// The last list that came in; kept when a later call fails.
    subs: Option<Subs>,
    /// The last call failed: the daemon is too old, or why.
    problem: Option<Fetched>,
    /// A call is on its way (`refresh` says so on its button).
    busy: bool,
    /// When the last list came in.
    loaded: Option<Instant>,
    /// The tab is on show: the poll goes on.
    visible: bool,
    poll: Option<Task<()>>,
}

impl SubsPanel {
    /// A tab that asks `net`'s daemon for the list once it is first shown.
    pub fn new(net: Option<Entity<Net>>, cx: &mut Context<Self>) -> Self {
        SubsPanel {
            net,
            focus: cx.focus_handle(),
            subs: None,
            problem: None,
            busy: false,
            loaded: None,
            visible: false,
            poll: None,
        }
    }

    /// The tab has come into view: the list is asked for unless it is fresh, and again every
    /// [`POLL`] until [`SubsPanel::hidden`].
    pub fn shown(&mut self, cx: &mut Context<Self>) {
        self.visible = true;
        if self.loaded.is_none_or(|at| at.elapsed() >= FRESH) && !self.busy {
            self.call("GET", PATH, cx);
        }
        if self.poll.is_none() {
            self.poll = Some(cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(POLL).await;
                let on = this.update(cx, |t, cx| {
                    if t.visible && !t.busy {
                        t.call("GET", PATH, cx);
                    }
                    t.visible
                });
                if !matches!(on, Ok(true)) {
                    break;
                }
            }));
        }
        cx.notify();
    }

    /// The tab is no longer on show: the poll stops.
    pub fn hidden(&mut self) {
        self.visible = false;
        self.poll = None;
    }

    /// One call for the list; its answer replaces the one there is, a failure keeps it.
    fn call(&mut self, method: &str, path: &str, cx: &mut Context<Self>) {
        let Some(net) = self.net.clone() else {
            self.problem = Some(Fetched::Failed("no daemon connection".into()));
            return;
        };
        self.busy = true;
        let req = Req::BoardApi {
            method: method.into(),
            path: path.into(),
            body: String::new(),
        };
        let sent = net.update(cx, |n, cx| n.try_run(req, cx));
        cx.spawn(async move |this, cx| {
            let answer = model::fetched(sent.await);
            this.update(cx, |t, cx| {
                t.busy = false;
                match answer {
                    Fetched::Subs(subs) => {
                        t.subs = Some(subs);
                        t.problem = None;
                        t.loaded = Some(Instant::now());
                    }
                    other => t.problem = Some(other),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            self.call("POST", REFRESH_PATH, cx);
        }
    }

    /// The totals, when the list was read, and `refresh`.
    fn header(&self, now: i64, cx: &mut Context<Self>) -> impl IntoElement {
        let totals = self.subs.as_ref().and_then(model::totals);
        let updated = self
            .subs
            .as_ref()
            .and_then(|s| s.updated_at)
            .map(|ms| model::updated(ms, now));
        let button = if self.busy {
            ui::button_disabled("subs-refresh", "refreshing…")
        } else {
            ui::button("subs-refresh", "refresh").on_click(cx.listener(|t, _, _, cx| t.refresh(cx)))
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .py(px(8.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .font_family(FONT_UI)
                            .text_size(BODY_SIZE)
                            .font_weight(FontWeight::BOLD)
                            .text_color(ink())
                            .child("Subscriptions"),
                    )
                    .when_some(totals, |d, t| {
                        d.child(
                            div()
                                .font_family(FONT_UI)
                                .text_size(BODY_SIZE)
                                .text_color(ink())
                                .child(t),
                        )
                    })
                    .when_some(updated, |d, u| d.child(ui::meta(u))),
            )
            .child(button)
    }

    /// One subscription: name and detail on the left, price, date and who pays on the right.
    fn row(&self, i: usize, sub: &model::Sub, today: i64) -> impl IntoElement {
        let soon = model::renews_soon(sub, today);
        let date = model::date_text(sub, today);
        let ending = model::cancelling(sub);
        let url = sub.manage_url.clone().filter(|u| !u.trim().is_empty());
        let left = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .font_family(FONT_UI)
                    .text_size(BODY_SIZE)
                    .truncate()
                    .child(sub.name.clone()),
            )
            .when_some(
                sub.detail.clone().filter(|d| !d.trim().is_empty()),
                |d, detail| d.child(ui::meta(detail)),
            );
        let right = div()
            .flex()
            .flex_col()
            .flex_none()
            .items_end()
            .gap(px(2.))
            .child(
                div()
                    .font_family(FONT_UI)
                    .text_size(BODY_SIZE)
                    .child(model::price(sub)),
            )
            .when_some(date, |d, date| {
                d.child(
                    div()
                        .font_family(FONT_UI)
                        .text_size(META_SIZE)
                        .text_color(if ending {
                            warn_text()
                        } else if soon {
                            ink()
                        } else {
                            muted()
                        })
                        .when(soon, |d| d.font_weight(FontWeight::BOLD))
                        .child(date),
                )
            });
        // Not shrunk: a full panel scrolls instead of squeezing its rows to `ui::row`'s least height.
        ui::row(("sub", i), false)
            .flex_none()
            .gap(px(10.))
            .py(px(6.))
            .when(soon, |r| r.bg(accent_soft()))
            .child(left)
            .child(right)
            .when_some(model::payer(sub), |r, who| {
                r.child(ui::chip(who).max_w(px(110.)))
            })
            .map(|r| match url {
                Some(url) => r.on_click(move |_, _, cx| cx.open_url(&url)),
                None => r.cursor_default(),
            })
    }
}

/// The AWS block under the list: this month and its forecast, the top services, then a bar per
/// past month (its width is the month's usage against the biggest one shown).
fn aws_block(aws: &model::Aws) -> Option<impl IntoElement> {
    let headline = aws.headline()?;
    let text = |t: String| {
        div()
            .font_family(FONT_UI)
            .text_size(META_SIZE)
            .text_color(ink())
            .child(t)
    };
    let services = aws.services().into_iter().map(|(name, usage)| {
        div()
            .flex()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().child(ui::meta(name)))
            .child(div().flex_none().child(ui::meta(usage)))
    });
    let months = aws.past().into_iter().map(|(month, said, share)| {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().w(px(70.)).flex_none().child(ui::meta(month)))
            .child(
                div()
                    .flex_1()
                    .h(px(8.))
                    .child(div().h_full().w(relative(share)).bg(muted())),
            )
            .child(div().flex_none().child(ui::meta(said)))
    });
    Some(
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(4.))
            .mt(px(8.))
            .px(px(10.))
            .py(px(8.))
            .border_t(RULE)
            .border_color(border())
            .child(
                div()
                    .font_family(FONT_UI)
                    .text_size(BODY_SIZE)
                    .font_weight(FontWeight::BOLD)
                    .text_color(ink())
                    .child("AWS"),
            )
            .child(text(headline))
            .children(services)
            .children(months),
    )
}

impl Render for SubsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = clock::now();
        let today = model::today(now, clock::local_offset(now));
        let quiet = |text: String| {
            div()
                .flex_none()
                .px(px(10.))
                .py(px(6.))
                .font_family(FONT_UI)
                .text_size(META_SIZE)
                .text_color(muted())
                .child(text)
        };
        let problem = match &self.problem {
            Some(Fetched::Old) => Some("this box's FEMME is older than the app".to_owned()),
            Some(Fetched::Failed(why)) => Some(why.clone()),
            _ => None,
        };
        let body = match &self.subs {
            None if self.busy => vec![quiet("loading…".into()).into_any_element()],
            None => Vec::new(),
            Some(s) if s.subs.is_empty() => {
                vec![quiet("No current subscriptions found.".into()).into_any_element()]
            }
            Some(s) => s
                .subs
                .iter()
                .enumerate()
                .map(|(i, sub)| self.row(i, sub, today).into_any_element())
                .collect(),
        };
        let errors = self.subs.as_ref().and_then(model::errors_line);
        let aws = self
            .subs
            .as_ref()
            .and_then(|s| s.aws.as_ref())
            .and_then(aws_block);
        div()
            .id("subs")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(surface())
            .text_color(ink())
            .overflow_y_scroll()
            .child(self.header(now, cx))
            .children(body)
            .when_some(aws, |d, a| d.child(a))
            .when_some(errors, |d, e| d.child(quiet(e)))
            .when_some(problem, |d, p| d.child(quiet(p)))
    }
}

impl Focusable for SubsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
