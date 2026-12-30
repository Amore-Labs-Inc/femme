//! The right-hand panel's `throughput` tab: a leaderboard of the models FEMME's chats ran on, fastest
//! first by output tokens a second while they write (the median over their model calls), counted by
//! the daemon (`GET /api/throughput/<days>` through `Req::BoardApi`). A model with too few timed
//! calls stands grey at the end, with no rank and no bar. A click on a row opens what its numbers
//! rest on, where its time went and its tokens. Under it, when the daemon could read them, Exposure
//! Inference's servers. The words are made in [`model`].
//!
//! The board is asked for when the tab opens (unless it came in under a minute ago), when the period
//! changes, and every two minutes while the tab stays on show.
//!
//! # `FEMME_SPEED_FIXTURE=<path>`
//!
//! With this variable set the panel shows that JSON file, an answer of the route, for every period
//! instead of asking the daemon: for a screenshot or a try-out. The file is read again at every
//! call, and one that cannot be read shows its error. `desktop/src/throughput/fixture.json` is the
//! one the tests use.

pub mod model;

use std::collections::HashSet;
use std::ffi::OsStr;
use std::time::{Duration, Instant};

use femme_proto::rpc::{Req, Resp};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, relative, AnyElement, App, Context, Div, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, Window,
};

use crate::accounts::clock;
use crate::net::Net;
use crate::theme::{
    accent, border, ink, muted, surface, surface_muted, BODY_SIZE, FONT_MONO, FONT_UI, META_SIZE,
    RULE,
};
use crate::ui;
use model::{Fetched, Period, Throughput};

/// How often the board is asked for again while the tab is on show.
const POLL: Duration = Duration::from_secs(2 * 60);
/// Opening the tab again within this asks for nothing: the pointer passing over the strip opens it.
const FRESH: Duration = Duration::from_secs(60);

/// The environment variable that points the panel at a file instead of the daemon.
pub const FIXTURE_ENV: &str = "FEMME_SPEED_FIXTURE";

/// The answer in the file `path` names, when one is named.
fn fixture(path: Option<&OsStr>) -> Option<Fetched> {
    let path = path.filter(|p| !p.is_empty())?;
    let body = std::fs::read_to_string(path)
        .map(|body| Resp::BoardApi { status: 200, body })
        .map_err(|e| format!("{}: {e}", path.to_string_lossy()));
    Some(model::fetched(body))
}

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
        if let Some(answer) = fixture(std::env::var_os(FIXTURE_ENV).as_deref()) {
            self.take(answer);
            return cx.notify();
        }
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
                t.take(answer);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// An answer came in: a board replaces the one on show, a failure stands under it.
    fn take(&mut self, answer: Fetched) {
        match answer {
            Fetched::Data(data) => {
                self.data = Some(data);
                self.problem = None;
                self.loaded = Some(Instant::now());
            }
            other => self.problem = Some(other),
        }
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

    /// The title, the period switch, when the board was counted, and what its bars are.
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
            .flex_none()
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
            .children(self.data.as_ref().and_then(model::legend).map(line))
    }

    /// One model, the `i`th row: rank, name, engine, the speed bar and its caption; open, its details
    /// under it. With too few samples it has no rank and no bar, and is grey.
    fn row(
        &self,
        i: usize,
        rank: Option<usize>,
        m: &model::ModelRow,
        max: f64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = m.key();
        let open = self.open.contains(&key);
        let share = model::bar(m.median(), max);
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
                    .children(rank.map(|r| r.to_string())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(FONT_UI)
                    .text_size(BODY_SIZE)
                    .font_weight(if rank == Some(1) {
                        FontWeight::BOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .when(m.few, |d| d.text_color(muted()))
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
                .children(model::details(m).into_iter().map(line))
        });
        // Not shrunk: `ui::row` has a least height, so a full panel would squeeze its rows down to
        // it (and cut the caption) instead of scrolling.
        ui::row(("tp-model", i), false)
            .flex_none()
            .debug_selector(move || format!("tp-row-{i}"))
            .flex_col()
            .items_stretch()
            .gap(px(3.))
            .py(px(6.))
            .when(open, |r| r.bg(surface_muted()))
            .child(top)
            .when(!m.few, |r| r.child(bar_line(share, accent())))
            .child(caption(model::caption(m)))
            .when_some(details, |r, d| r.child(d))
            .on_click(cx.listener(move |t, _, _, cx| t.toggle(key.clone(), cx)))
            .into_any_element()
    }
}

/// Small muted mono text that goes on to a second line in a narrow panel, where [`ui::meta`] would
/// cut it.
fn line(text: impl Into<SharedString>) -> Div {
    div()
        .font_family(FONT_MONO)
        .text_size(META_SIZE)
        .text_color(muted())
        .child(text.into())
}

/// The numbers under a bar, on one line with dots between them; in a narrow panel a number that no
/// longer fits goes to the next line whole.
fn caption(parts: Vec<String>) -> impl IntoElement {
    let last = parts.len().saturating_sub(1);
    let parts = parts.into_iter().enumerate().map(move |(i, part)| {
        let dot = if i < last { " ·" } else { "" };
        line(format!("{part}{dot}")).flex_none()
    });
    // the gap is one character of the mono
    div()
        .pl(px(24.))
        .flex()
        .flex_wrap()
        .gap_x(px(7.2))
        .children(parts)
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
        .flex_none()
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
        let body: Vec<AnyElement> = match &self.data {
            None if self.pending.is_some() => vec![quiet("loading…".into()).into_any_element()],
            None => Vec::new(),
            Some(d) if d.models.is_empty() => {
                vec![quiet("no turns measured in this period".into()).into_any_element()]
            }
            Some(d) => {
                let max = model::fastest(d.models.iter().map(|m| m.median()));
                model::ranked(&d.models)
                    .into_iter()
                    .enumerate()
                    .map(|(i, (rank, m))| self.row(i, rank, m, max, cx))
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

#[cfg(test)]
mod tests {
    use gpui::{size, AppContext as _, TestAppContext};

    use super::*;

    const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/throughput/fixture.json");

    struct Shell(Entity<ThroughputPanel>);

    impl Render for Shell {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    /// The height of the first row when the panel is `tall`.
    fn first_row(cx: &mut TestAppContext, tall: f32) -> f32 {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::theme::apply(cx);
        });
        let (_, cx) = cx.add_window_view(|_, cx| {
            Shell(cx.new(|cx| {
                let mut panel = ThroughputPanel::new(None, cx);
                panel.take(fixture(Some(OsStr::new(FIXTURE))).unwrap());
                panel
            }))
        });
        cx.simulate_resize(size(px(376.), px(tall)));
        cx.run_until_parked();
        f32::from(cx.debug_bounds("tp-row-0").unwrap().size.height)
    }

    #[gpui::test]
    fn a_full_panel_scrolls_and_leaves_its_rows_whole(cx: &mut TestAppContext) {
        let whole = first_row(cx, 4000.);
        assert_eq!(first_row(cx, 400.), whole, "a row gave way to the others");
    }

    #[test]
    fn a_file_stands_in_for_the_daemon() {
        assert!(fixture(None).is_none());
        assert!(fixture(Some(OsStr::new(""))).is_none());
        let read = fixture(Some(OsStr::new(FIXTURE)));
        assert!(matches!(read, Some(Fetched::Data(d)) if d.models.len() == 23));
        let gone = fixture(Some(OsStr::new("/nowhere/speed.json")));
        assert!(matches!(gone, Some(Fetched::Failed(why)) if why.starts_with("/nowhere")));
    }
}
