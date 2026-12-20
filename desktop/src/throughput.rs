//! The right-hand panel's `throughput` tab: a leaderboard of the models FEMME's chats ran on, fastest
//! first by median output tokens per model second, read by the daemon from its own transcripts
//! (`GET /api/throughput/<days>` through `Req::BoardApi`). A click on a row opens where its time went
//! and its tokens. Under it, when the daemon could read them, Exposure Inference's servers. The
//! words are made in [`model`].
//!
//! The board is asked for when the tab opens (unless it came in under a minute ago), when the period
//! changes, and every two minutes while the tab stays on show.

pub mod model;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use femme_proto::rpc::Req;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, relative, AnyElement, App, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Task, Window,
};

use crate::accounts::clock;
use crate::net::Net;
use crate::theme::{
    accent, border, ink, muted, surface, surface_muted, BODY_SIZE, FONT_UI, META_SIZE, RULE,
};
use crate::ui;
use model::{Fetched, Period, Throughput};

/// How often the board is asked for again while the tab is on show.
const POLL: Duration = Duration::from_secs(2 * 60);
/// Opening the tab again within this asks for nothing: the pointer passing over the strip opens it.
const FRESH: Duration = Duration::from_secs(60);

/// The throughput tab.
pub struct ThroughputPanel {
    net: Option<Entity<Net>>,
    focus: FocusHandle,
    period: Period,
    /// The last board that came in for `period`; kept when a later call fails.
    data: Option<Throughput>,
    /// The last call failed: the daemon is too old, or why.
    problem: Option<Fetched>,
    /// The call on its way, by number; an answer to an older one (another period) is dropped.
    pending: Option<u64>,
    seq: u64,
    /// When the last board came in.
    loaded: Option<Instant>,
    /// The rows opened by a click, by [`model::ModelRow::key`].
    open: HashSet<String>,
    /// The tab is on show: the poll goes on.
    visible: bool,
    poll: Option<Task<()>>,
}

impl ThroughputPanel {
    /// A tab that asks `net`'s daemon for the board once it is first shown.
    pub fn new(net: Option<Entity<Net>>, cx: &mut Context<Self>) -> Self {
        ThroughputPanel {
            net,
            focus: cx.focus_handle(),
            period: Period::default(),
            data: None,
            problem: None,
            pending: None,
            seq: 0,
            loaded: None,
            open: HashSet::new(),
            visible: false,
            poll: None,
        }
    }

    /// The tab has come into view: the board is asked for unless it is fresh, and again every
    /// [`POLL`] until [`ThroughputPanel::hidden`].
    pub fn shown(&mut self, cx: &mut Context<Self>) {
        self.visible = true;
        if self.loaded.is_none_or(|at| at.elapsed() >= FRESH) && self.pending.is_none() {
            self.call(cx);
        }
        if self.poll.is_none() {
            self.poll = Some(cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(POLL).await;
                let on = this.update(cx, |t, cx| {
                    if t.visible && t.pending.is_none() {
                        t.call(cx);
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

    /// One call for the current period; its answer replaces the board, a failure keeps it.
    fn call(&mut self, cx: &mut Context<Self>) {
        let Some(net) = self.net.clone() else {
            self.problem = Some(Fetched::Failed("no daemon connection".into()));
            return;
        };
        self.seq += 1;
        let seq = self.seq;
        self.pending = Some(seq);
        let req = Req::BoardApi {
            method: "GET".into(),
            path: self.period.path(),
            body: String::new(),
        };
        let sent = net.update(cx, |n, cx| n.try_run(req, cx));
        cx.spawn(async move |this, cx| {
            let answer = model::fetched(sent.await);
            this.update(cx, |t, cx| {
                if t.pending != Some(seq) {
                    return;
                }
                t.pending = None;
                match answer {
                    Fetched::Data(data) => {
                        t.data = Some(data);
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

    /// Another period: the old board goes, the new one is asked for at once.
    fn pick(&mut self, period: Period, cx: &mut Context<Self>) {
        if period == self.period {
            return;
        }
        self.period = period;
        self.data = None;
        self.problem = None;
        self.loaded = None;
        self.call(cx);
    }

    fn toggle(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.open.remove(&key) {
            self.open.insert(key);
        }
        cx.notify();
    }

    /// The title, the period switch, and when the board was counted.
    fn header(&self, now: i64, cx: &mut Context<Self>) -> impl IntoElement {
        let updated = self
            .data
            .as_ref()
            .and_then(|d| d.updated_at)
            .map(|ms| crate::subs::model::updated(ms, now));
        let switch = Period::ALL.map(|p| {
            let id = ("tp-period", p.days() as usize);
            if p == self.period {
                ui::button_dark(id, p.label())
            } else {
                ui::button(id, p.label()).on_click(cx.listener(move |t, _, _, cx| t.pick(p, cx)))
            }
        });
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .px(px(10.))
            .py(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .font_family(FONT_UI)
                            .text_size(BODY_SIZE)
                            .font_weight(FontWeight::BOLD)
                            .text_color(ink())
                            .child("throughput"),
                    )
                    .children(switch),
            )
            .when_some(updated, |d, u| d.child(ui::meta(u)))
    }

    /// One model: rank, name, engine, the speed bar and its numbers; open, its details under it.
    fn row(
        &self,
        rank: usize,
        m: &model::ModelRow,
        max: f64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = m.key();
        let open = self.open.contains(&key);
        let share = model::bar(m.tok_s.and_then(|s| s.median), max);
        let top = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .w(px(18.))
                    .flex_none()
                    .font_family(FONT_UI)
                    .text_size(META_SIZE)
                    .text_color(muted())
                    .child(format!("{rank}")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(FONT_UI)
                    .text_size(BODY_SIZE)
                    .font_weight(if rank == 1 {
                        FontWeight::BOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .truncate()
                    .child(m.name().to_owned()),
            )
            .child(
                div()
                    .flex_none()
                    .font_family(FONT_UI)
                    .text_size(META_SIZE)
                    .text_color(muted())
                    .child(m.engine.clone()),
            );
        let details = open.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .pl(px(24.))
                .children(model::details(m).into_iter().map(ui::meta))
        });
        ui::row(("tp-model", rank), false)
            .flex_col()
            .items_stretch()
            .gap(px(3.))
            .py(px(6.))
            .when(open, |r| r.bg(surface_muted()))
            .child(top)
            .child(bar_line(share, accent()))
            .child(div().pl(px(24.)).child(ui::meta(model::summary(m))))
            .when_some(details, |r, d| r.child(d))
            .on_click(cx.listener(move |t, _, _, cx| t.toggle(key.clone(), cx)))
            .into_any_element()
    }
}

/// A bar `share` of the row wide, indented under the name.
fn bar_line(share: f32, color: gpui::Rgba) -> impl IntoElement {
    div().pl(px(24.)).child(
        div()
            .w_full()
            .h(px(6.))
            .child(div().h_full().w(relative(share)).bg(color)),
    )
}

/// Exposure Inference's servers, fastest first: name and model, the bar, then the numbers.
fn exposure_block(e: &model::Exposure) -> impl IntoElement {
    let max = model::fastest(e.servers.iter().map(|s| s.tps.and_then(|t| t.median)));
    let servers = e.servers.iter().map(|s| {
        div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .py(px(4.))
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(FONT_UI)
                            .text_size(BODY_SIZE)
                            .truncate()
                            .child(s.backend.clone()),
                    )
                    .child(div().flex_none().child(ui::meta(s.model.clone()))),
            )
            .child(
                div().w_full().h(px(6.)).child(
                    div()
                        .h_full()
                        .w(relative(model::bar(s.tps.and_then(|t| t.median), max)))
                        .bg(muted()),
                ),
            )
            .child(ui::meta(model::server_line(s)))
    });
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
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
                .child("Exposure Inference"),
        )
        .child(ui::meta(format!("{:.0} requests", e.requests.max(0.0))))
        .children(servers)
}

impl Render for ThroughputPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = clock::now();
        let quiet = |text: String| {
            div()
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
        let body: Vec<AnyElement> = match &self.data {
            None if self.pending.is_some() => vec![quiet("loading…".into()).into_any_element()],
            None => Vec::new(),
            Some(d) if d.models.is_empty() => {
                vec![quiet("no turns measured in this period".into()).into_any_element()]
            }
            Some(d) => {
                let max = model::fastest(d.models.iter().map(|m| m.tok_s.and_then(|s| s.median)));
                model::ranked(&d.models)
                    .into_iter()
                    .map(|(rank, m)| self.row(rank, m, max, cx))
                    .collect()
            }
        };
        let exposure = self
            .data
            .as_ref()
            .and_then(|d| d.exposure.as_ref())
            .map(exposure_block);
        let errors = self.data.as_ref().and_then(model::errors_line);
        div()
            .id("throughput")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(surface())
            .text_color(ink())
            .overflow_y_scroll()
            .child(self.header(now, cx))
            .children(body)
            .when_some(exposure, |d, e| d.child(e))
            .when_some(errors, |d, e| d.child(quiet(e)))
            .when_some(problem, |d, p| d.child(quiet(p)))
    }
}

impl Focusable for ThroughputPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
