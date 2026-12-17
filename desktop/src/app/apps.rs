//! `apps`: every app FEMME knows of (the daemon's `/api/apps`, `docs/apps.md`), and the key vault.
//! The button sits under the calendar's in the right strip; the panel grows out of the strip like
//! the team board's (no scrim, the window's height, its left edge drags) and asks again every 30 s
//! while it is open.
//!
//! Two tabs. `apps`: the apps grouped by organisation (else by where they run and how), each a
//! status mark and word, its name and where it runs; `›` opens one (`detail.rs`): its status, its
//! actions, its environment (`env.rs`), domains, notes, events and logs, and at the bottom the
//! typed delete (`delete.rs`). `keys`: the flat vault (`keys.rs`).
//!
//! Text is selectable and a click on it does nothing: only what looks like a button acts. A value
//! the eye button shows stays 30 seconds and goes (`secret.rs`).

mod delete;
mod detail;
pub(crate) use detail::OpenScreen;
mod domains;
mod env;
mod keys;
mod model;
mod secret;
mod source;

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use femme_proto::rpc::KeyInfo;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    canvas, deferred, div, px, AnyElement, AppContext as _, Axis, Bounds, Context, Div,
    DragMoveEvent, ElementId, Empty, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    MouseDownEvent, ParentElement as _, Pixels, Render, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window,
};
use gpui_base::SelectableText;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::resizable::HandleEdge;
use gpui_component::resize_handle;
use gpui_component::tooltip::Tooltip;

use crate::motion;
use crate::net::Net;
use crate::theme::{
    self, accent_deep, bad, bar_hover, done, hover, ink, muted, paper, pause, work, BODY_SIZE,
    FONT_MONO, FONT_UI, GUTTER, META_SIZE, TOP_BAR_H,
};
use crate::ui::{self, meta, Glyph};
use model::{App, Failure, List, Show, Tone};
use secret::Reveals;
use source::Source;

/// Width of the panel until its left edge is dragged.
const CARD_W: Pixels = px(460.);
/// The narrowest the panel is dragged to, and how much of the window it always leaves.
const CARD_MIN: f32 = 340.;
const LEFT_OVER: f32 = 320.;
/// The gap between the panel and the strip's button.
const GAP: Pixels = px(10.);
/// How often the list is asked again while the panel is open.
const EVERY: Duration = Duration::from_secs(30);

/// The payload of a drag of the panel's left edge.
#[derive(Clone)]
struct AppsGrip;

impl Render for AppsGrip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// The panel's width with its left edge dragged to `pointer` and its right edge at `right`.
fn dragged(pointer: f32, right: f32, viewport: f32) -> f32 {
    let most = (viewport - LEFT_OVER).max(CARD_MIN);
    (right - pointer).clamp(CARD_MIN, most)
}

/// The two tabs of the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Apps,
    Keys,
}

/// A line at the bottom of the card: what was done, or why it was not.
#[derive(Clone, Debug)]
enum Note {
    Said(String),
    Failed(String),
}

/// The apps button and its panel.
pub(crate) struct Apps {
    source: Source,
    open: bool,
    tab: Tab,
    width: Pixels,
    /// Who had the keyboard before the panel opened: it goes back on close.
    restore: Option<FocusHandle>,
    /// The button's bounds, measured each frame.
    button: Rc<Cell<Bounds<Pixels>>>,
    /// The last list that came in; kept when a reload fails.
    list: Option<List>,
    show: Show,
    loading: bool,
    filter: Option<Entity<InputState>>,
    note: Option<Note>,
    /// The refresh loop while the panel is open.
    ticker: Option<Task<()>>,
    /// The app shown in place of the list.
    opened: Option<detail::Opened>,
    keys: keys::KeysTab,
    /// Values on show from the eye buttons, 30 seconds each.
    reveals: Reveals,
    /// Counts the reveals down while there are any.
    reveal_tick: Option<Task<()>>,
    /// A button that asks for a second click (`stop`, `remove`), by its id, until another is pressed.
    armed: Option<String>,
    _subs: Vec<Subscription>,
}

impl Apps {
    /// A closed panel that asks `net`'s daemon (or the fixture: `FEMME_APPS_FIXTURE=1`).
    pub(crate) fn new(net: Option<Entity<Net>>, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        let escape = cx.intercept_keystrokes(move |ev, window, cx| {
            if ev.keystroke.key != "escape" {
                return;
            }
            this.update(cx, |this, cx| {
                if !this.open {
                    return;
                }
                // Esc in an opened app goes back to the list first.
                if this.opened.is_some() {
                    this.back(cx);
                } else {
                    this.close(window, cx);
                }
                cx.stop_propagation();
            })
            .ok();
        });
        Apps {
            source: Source::new(net),
            open: false,
            tab: Tab::Apps,
            width: CARD_W,
            restore: None,
            button: Rc::new(Cell::new(Bounds::default())),
            list: None,
            show: Show::InUse,
            loading: false,
            filter: None,
            note: None,
            ticker: None,
            opened: None,
            keys: keys::KeysTab::default(),
            reveals: Reveals::default(),
            reveal_tick: None,
            armed: None,
            _subs: vec![escape],
        }
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return;
        }
        self.open = true;
        self.restore = window.focused(cx);
        if self.filter.is_none() {
            let filter = cx.new(|cx| InputState::new(window, cx).placeholder("filter…"));
            self._subs.push(
                cx.subscribe_in(&filter, window, |_, _, ev: &InputEvent, _, cx| {
                    if let InputEvent::Change = ev {
                        cx.notify();
                    }
                }),
            );
            self.filter = Some(filter);
        }
        self.ticker = Some(cx.spawn_in(window, async move |weak, cx| loop {
            cx.background_executor().timer(EVERY).await;
            let alive = weak.update_in(cx, |t, window, cx| {
                if t.open {
                    t.reload(false, window, cx);
                }
                t.open
            });
            if !matches!(alive, Ok(true)) {
                break;
            }
        }));
        self.reload(false, window, cx);
        cx.notify();
    }

    /// Closes the panel: every value on show goes, and the keyboard goes back.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        self.ticker = None;
        self.reveals.clear();
        self.reveal_tick = None;
        self.armed = None;
        self.keys.forget();
        if let Some(o) = self.opened.as_mut() {
            o.forget();
        }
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

    /// Sends one `/api/apps…` call; `done` runs on the panel with the body, or why there is none.
    fn call(
        &mut self,
        method: &str,
        path: String,
        body: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<String, Failure>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let sent = self.source.board(method, path, body, cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = model::answer(sent.await);
            this.update_in(cx, |this, window, cx| {
                done(this, answer, window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// What the open tab shows, asked again: the list (and the opened app), or the keys.
    fn reload(&mut self, fresh: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self.tab {
            Tab::Keys => self.load_keys(window, cx),
            Tab::Apps => {
                self.load_list(fresh, window, cx);
                if let Some(id) = self.opened.as_ref().map(|o| o.id.clone()) {
                    self.load_app(&id, window, cx);
                }
            }
        }
    }

    fn load_list(&mut self, fresh: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        self.call(
            "GET",
            model::list_path(fresh),
            String::new(),
            window,
            cx,
            |this, answer, _, _| {
                this.loading = false;
                match answer
                    .map_err(|f| f.why)
                    .and_then(|b| model::parse_list(&b))
                {
                    Ok(list) => {
                        this.list = Some(list);
                        if matches!(this.note, Some(Note::Failed(_))) {
                            this.note = None;
                        }
                    }
                    Err(why) => this.note = Some(Note::Failed(why)),
                }
            },
        );
        cx.notify();
    }

    fn pick_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.armed = None;
        self.reload(false, window, cx);
        cx.notify();
    }

    /// Arms button `id` for a second click; whether it already was (then it acts).
    fn second_click(&mut self, id: &str) -> bool {
        if self.armed.as_deref() == Some(id) {
            self.armed = None;
            true
        } else {
            self.armed = Some(id.to_owned());
            false
        }
    }

    /// Counts the values on show down, once a second, and drops each when its time is up.
    fn tick_reveals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reveal_tick.is_some() {
            return;
        }
        self.reveal_tick = Some(cx.spawn_in(window, async move |weak, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let more = weak.update(cx, |t, cx| {
                t.reveals.sweep(Instant::now());
                cx.notify();
                let more = !t.reveals.is_empty();
                if !more {
                    t.reveal_tick = None;
                }
                more
            });
            if !matches!(more, Ok(true)) {
                break;
            }
        }));
    }

    /// The button: pink while the panel is open.
    fn strip_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let b = if self.open {
            ui::icon_button_on("apps", Glyph::Apps)
        } else {
            ui::icon_button("apps", Glyph::Apps)
        };
        b.occlude()
            .tooltip(|window, cx| Tooltip::new("apps and keys").build(window, cx))
            .on_click(cx.listener(|this, _, window, cx| this.toggle(window, cx)))
    }

    /// One chip of a row of choices: dark when picked.
    fn choice(
        id: impl Into<SharedString>,
        label: String,
        on: bool,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let chip = ui::chip(label)
            .h(px(20.))
            .px(px(6.))
            .font_family(FONT_MONO)
            .text_size(META_SIZE)
            .id(ElementId::Name(id.into()))
            .cursor_pointer();
        let chip = if on {
            chip.bg(accent_deep()).text_color(paper())
        } else {
            chip.bg(paper()).hover(|s| s.bg(hover()))
        };
        chip.on_click(cx.listener(move |this, _, window, cx| pick(this, window, cx)))
    }

    /// A ruled heading: `EXPOSURE ─────── right`.
    fn heading(words: String, right: Option<AnyElement>) -> Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .px(px(6.))
            .pt(px(10.))
            .pb(px(2.))
            .font_family(FONT_MONO)
            .text_size(px(11.))
            .text_color(ink())
            .child(div().flex_none().child(words.to_uppercase()))
            .child(div().flex_1().h(px(1.)).bg(muted()))
            .children(right)
    }

    /// One app's row: mark and word, the id, where it runs, and `›` (the only control).
    fn row(&self, a: &App, cx: &mut Context<Self>) -> Stateful<Div> {
        let m = model::mark_of(a);
        let id = a.id.clone();
        let place = if a.source == "femme" {
            "FEMME".to_owned()
        } else {
            a.place.clone()
        };
        div()
            .id(ElementId::Name(format!("app-{}", a.id).into()))
            .flex()
            .items_center()
            .gap(px(8.))
            .min_h(px(28.))
            .px(px(6.))
            .border_b_1()
            .border_color(theme::border())
            .child(status_mark(&m).w(px(92.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(sel(format!("app-id-{}", a.id), a.id.clone())),
            )
            .when(a.has_screen, |d| {
                let sid = a.id.clone();
                d.child(
                    small_button(format!("app-screen-{}", a.id), "open screen").on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.open_screen(sid.clone(), window, cx)
                        }),
                    ),
                )
            })
            .child(
                div()
                    .flex_none()
                    .max_w(px(120.))
                    .overflow_hidden()
                    .font_family(FONT_MONO)
                    .text_size(META_SIZE)
                    .text_color(muted())
                    .child(sel(format!("app-where-{}", a.id), place)),
            )
            .child(
                small_button(format!("app-open-{}", a.id), "›")
                    .tooltip(|window, cx| Tooltip::new("open").build(window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_app(id.clone(), window, cx)
                    })),
            )
    }

    /// The list: the counts and the filter, the problems, then the groups.
    fn list_view(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let body = div()
            .id("apps-list")
            .flex()
            .flex_col()
            .px(px(4.))
            .pb(px(8.));
        let Some(list) = &self.list else {
            let words = if self.loading {
                "asking the daemon…"
            } else {
                "nothing here"
            };
            return body.child(div().p(px(8.)).child(meta(words)));
        };
        let filter = self
            .filter
            .as_ref()
            .map(|f| f.read(cx).value().to_string())
            .unwrap_or_default();
        let mut body = body.children(list.problems.iter().enumerate().map(|(i, p)| {
            div()
                .px(px(6.))
                .pt(px(4.))
                .font_family(FONT_MONO)
                .text_size(META_SIZE)
                .text_color(muted())
                .child(sel(format!("apps-problem-{i}"), format!("▲ {p}")))
        }));
        let groups = model::grouped(&list.apps, self.show, &filter);
        if groups.is_empty() {
            return body.child(div().p(px(8.)).child(meta("nothing here")));
        }
        for (name, apps) in groups {
            body = body.child(Self::heading(name, None));
            for a in apps {
                body = body.child(self.row(a, cx));
            }
        }
        body
    }

    /// The row under the tabs on the apps tab: `[in use N] [all N]` and the filter.
    fn list_bar(&self, cx: &mut Context<Self>) -> Div {
        let (in_use, all) = self
            .list
            .as_ref()
            .map_or((0, 0), |l| model::counts(&l.apps));
        let pick = |show: Show| {
            move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                this.show = show;
                cx.notify();
            }
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .px(px(8.))
            .py(px(6.))
            .border_b_1()
            .border_color(ink())
            .child(Self::choice(
                "apps-in-use",
                format!("in use {in_use}"),
                self.show == Show::InUse,
                cx,
                pick(Show::InUse),
            ))
            .child(Self::choice(
                "apps-all",
                format!("all {all}"),
                self.show == Show::All,
                cx,
                pick(Show::All),
            ))
            .child(div().flex_1())
            .children(self.filter.as_ref().map(|f| {
                ui::ruled(div())
                    .w(px(150.))
                    .px(px(4.))
                    .border_color(muted())
                    .child(
                        Input::new(f)
                            .appearance(false)
                            .bordered(false)
                            .text_size(META_SIZE),
                    )
            }))
    }

    /// The panel: the title bar, the tabs, the body, the note.
    fn card(
        &mut self,
        height: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let refresh = div()
            .id("apps-refresh")
            .flex_none()
            .px(px(4.))
            .cursor_pointer()
            .hover(|s| s.bg(bar_hover()))
            .child("refresh")
            .tooltip(|window, cx| Tooltip::new("look again now").build(window, cx))
            .on_click(cx.listener(|this, _, window, cx| this.reload(true, window, cx)));
        let busy = self.loading || self.keys.loading;
        let bar = ui::title_bar("apps")
            .when(busy, |d| d.child(div().flex_none().child("…")))
            .child(refresh);
        let tabs = div()
            .flex()
            .flex_none()
            .gap(px(4.))
            .px(px(8.))
            .pt(px(6.))
            .child(Self::choice(
                "apps-tab-apps",
                "apps".into(),
                self.tab == Tab::Apps,
                cx,
                |t, window, cx| t.pick_tab(Tab::Apps, window, cx),
            ))
            .child(Self::choice(
                "apps-tab-keys",
                "keys".into(),
                self.tab == Tab::Keys,
                cx,
                |t, window, cx| t.pick_tab(Tab::Keys, window, cx),
            ));
        let scroll = match (self.tab, &self.opened) {
            (Tab::Keys, _) => "apps-scroll-keys".to_owned(),
            (Tab::Apps, Some(o)) => format!("apps-scroll-app-{}", o.id),
            (Tab::Apps, None) => "apps-scroll-list".to_owned(),
        };
        let (top, main): (Option<Div>, AnyElement) = match self.tab {
            Tab::Keys => (None, self.keys_view(window, cx).into_any_element()),
            Tab::Apps if self.opened.is_some() => {
                (None, self.detail_view(window, cx).into_any_element())
            }
            Tab::Apps => (
                Some(self.list_bar(cx)),
                self.list_view(cx).into_any_element(),
            ),
        };
        let note = self.note.clone().map(|n| {
            let (words, color) = match n {
                Note::Said(w) => (w, ink()),
                Note::Failed(w) => (w, bad()),
            };
            div()
                .flex()
                .flex_none()
                .gap(px(8.))
                .px(px(8.))
                .py(px(4.))
                .border_t_1()
                .border_color(ink())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(color)
                        .child(sel("apps-note", words)),
                )
                .child(small_button("apps-note-ok", "ok").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.note = None;
                        cx.notify();
                    },
                )))
        });
        let button = self.button.clone();
        let mut card = ui::ruled(
            div()
                .id("apps-card")
                .relative()
                .occlude()
                .flex()
                .flex_col()
                .w(self.width)
                .h(height)
                .bg(paper())
                .font_family(FONT_UI)
                .text_size(BODY_SIZE)
                .line_height(gpui::relative(1.35))
                .text_color(ink()),
        );
        card.style().box_shadow = Some(theme::hard_shadow());
        card.on_mouse_down_out(cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
            if !button.get().contains(&ev.position) {
                this.close(window, cx);
            }
        }))
        .child(bar)
        .child(tabs)
        .children(top)
        // One scroll per view, so each keeps its own place.
        .child(
            div()
                .id(ElementId::Name(scroll.into()))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(main),
        )
        .children(note)
        .child(self.grip(cx))
    }

    /// The left edge, to drag: the panel's right edge stays at the strip.
    fn grip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let button = self.button.clone();
        resize_handle::<AppsGrip, AppsGrip>("apps-grip", Axis::Horizontal)
            .inside(HandleEdge::Leading)
            .on_drag(AppsGrip, |grip, _, _, cx| cx.new(|_| grip.clone()))
            .on_drag_move::<AppsGrip>(cx.listener(
                move |this, ev: &DragMoveEvent<AppsGrip>, window, cx| {
                    let right = f32::from(button.get().origin.x - GAP);
                    let viewport = f32::from(window.viewport_size().width);
                    this.width = px(dragged(f32::from(ev.event.position.x), right, viewport));
                    cx.notify();
                },
            ))
    }
}

/// Text the mouse can select (and ctrl-c copy); a click on it does nothing.
fn sel(id: impl Into<SharedString>, text: impl Into<SharedString>) -> SelectableText {
    SelectableText::new(ElementId::Name(id.into()), text.into())
}

/// A status as a mark and a word, coloured by its tone.
fn status_mark(m: &model::Mark) -> Div {
    let color = match m.tone {
        Tone::Good => work(),
        Tone::Idle => muted(),
        Tone::Busy => pause(),
        Tone::Bad => bad(),
        Tone::Unknown => done(),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .font_family(FONT_MONO)
        .text_size(META_SIZE)
        .child(div().flex_none().text_color(color).child(m.glyph))
        .child(div().flex_none().child(m.word.clone()))
}

/// A small button: a ruled box with a mono label, pink under the pointer.
fn small_button(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    ui::ruled(div())
        .id(ElementId::Name(id.into()))
        .flex()
        .flex_none()
        .items_center()
        .h(px(20.))
        .px(px(6.))
        .bg(paper())
        .font_family(FONT_MONO)
        .text_size(META_SIZE)
        .line_height(px(14.))
        .text_color(ink())
        .cursor_pointer()
        .hover(|s| s.bg(hover()))
        .child(label.into())
}

/// A [`small_button`] that cannot be used now: muted, no hover, a not-allowed cursor.
fn small_off(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    ui::ruled(div())
        .id(ElementId::Name(id.into()))
        .flex()
        .flex_none()
        .items_center()
        .h(px(20.))
        .px(px(6.))
        .border_color(muted())
        .font_family(FONT_MONO)
        .text_size(META_SIZE)
        .line_height(px(14.))
        .text_color(muted())
        .cursor_not_allowed()
        .child(label.into())
}

/// A muted chip that is not a button: `no admin CLI`.
fn muted_chip(text: impl Into<SharedString>) -> Div {
    ui::ruled(div())
        .flex_none()
        .px(px(5.))
        .border_color(muted())
        .font_family(FONT_MONO)
        .text_size(META_SIZE)
        .text_color(muted())
        .child(text.into())
}

/// A key of the vault, by name.
fn key_named<'a>(keys: &'a [KeyInfo], name: &str) -> Option<&'a KeyInfo> {
    keys.iter().find(|k| k.name == name)
}

impl Render for Apps {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let a = motion::appear("apps-card", self.open, window, cx);
        let measured = self.button.clone();
        let top = GUTTER + TOP_BAR_H + GUTTER;
        let b = self.button.get();
        let up = if b.size.height > px(0.) {
            top - b.origin.y
        } else {
            px(0.)
        };
        let height = window.viewport_size().height - top - GUTTER;
        let height = if height < px(240.) { px(240.) } else { height };
        let width = self.width;
        let shown = a.map(|a| {
            deferred(
                div()
                    .absolute()
                    .top(up)
                    .left(-width - GAP)
                    .opacity(a.opacity())
                    .child(self.card(height, window, cx)),
            )
        });
        div()
            .id("apps")
            .relative()
            .flex_none()
            .child(self.strip_button(cx))
            .child(
                canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .when_some(shown, |d, card| d.child(card))
    }
}

#[cfg(test)]
mod tests {
    use super::dragged;

    #[test]
    fn the_left_edge_drags_between_a_least_width_and_what_the_window_can_spare() {
        assert_eq!(dragged(700., 1300., 1400.), 600.);
        assert_eq!(dragged(1200., 1300., 1400.), 340.);
        assert_eq!(dragged(0., 1300., 1400.), 1080.);
    }
}
