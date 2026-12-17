//! `team board`: the team's task board (the web app's `/api/team/tasks`, through the daemon's
//! `Req::BoardApi`). The button sits under diffs' in the right strip; the panel it opens grows out
//! of the strip like btw's and diffs' (no scrim, no modality) but runs the height of the window:
//! filter chips, the tasks grouped by status, and a one-line input that adds one.
//!
//! The round tick of a row marks the task done (a right click: back to not started) and the `↗ output` link
//! of a done one opens it; a press anywhere else on a row opens the task: its notes (the board's
//! `description`, saved when the task is left) and its comments, with a box to add one.

mod model;

use std::cell::Cell;
use std::rc::Rc;

use femme_proto::rpc::Req;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    canvas, deferred, div, linear_color_stop, linear_gradient, px, AppContext as _, Axis, Bounds,
    Context, Div, DragMoveEvent, Empty, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    MouseDownEvent, ParentElement as _, Pixels, Render, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::resizable::HandleEdge;
use gpui_component::resize_handle;

use crate::accounts::clock;
use crate::motion;
use crate::net::Net;
use crate::theme::{
    self, accent_deep, accent_soft, accent_text, bad, bar_hover, hover, ink, muted, paper,
    BODY_SIZE, FONT_MONO, FONT_UI, GUTTER, META_SIZE, TOP_BAR_H,
};
use crate::ui::{self, meta, Glyph};
use model::{Board, Comment, Filter, Status, Task, Tone};

/// Width of the panel until its left edge is dragged.
const CARD_W: Pixels = px(430.);
/// The narrowest the panel is dragged to, and how much of the window it always leaves.
const CARD_MIN: f32 = 320.;
const LEFT_OVER: f32 = 320.;
/// The gap between the panel and the strip's button.
const GAP: Pixels = px(10.);

/// The payload of a drag of the panel's left edge.
#[derive(Clone)]
struct TasksGrip;

impl Render for TasksGrip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// The panel's width with its left edge dragged to `pointer` and its right edge at `right`, in a
/// window `viewport` wide: never narrower than [`CARD_MIN`], never over all but [`LEFT_OVER`].
fn dragged(pointer: f32, right: f32, viewport: f32) -> f32 {
    let most = (viewport - LEFT_OVER).max(CARD_MIN);
    (right - pointer).clamp(CARD_MIN, most)
}
/// The board's tasks, as the web app serves them.
const PATH: &str = "/api/team/tasks";

/// The team board button and its panel.
pub(crate) struct Tasks {
    net: Option<Entity<Net>>,
    open: bool,
    /// The last board that came in; kept when a reload fails.
    board: Option<Board>,
    /// Whose tasks are shown.
    filter: Filter,
    /// How wide the panel is: its left edge drags. Kept while the app runs.
    width: Pixels,
    /// A load is on its way.
    loading: bool,
    /// Why the last call failed, under the list.
    notice: Option<String>,
    /// The new-task input, made when the panel first opens (an `InputState` needs a `Window`).
    input: Option<Entity<InputState>>,
    /// Who had the keyboard before the panel opened: it goes back on close.
    restore: Option<FocusHandle>,
    /// The button's bounds, measured each frame, so a press on it does not count as "outside",
    /// and the panel can reach up to the top of the strip.
    button: Rc<Cell<Bounds<Pixels>>>,
    /// The task shown in place of the list, by id.
    opened: Option<String>,
    /// The opened task's notes and the new-comment box, made with the input.
    notes: Option<Entity<TextareaState>>,
    reply: Option<Entity<TextareaState>>,
    _subs: Vec<Subscription>,
}

impl Tasks {
    /// A closed panel that asks `net`'s daemon for the board.
    pub(crate) fn new(net: Option<Entity<Net>>, cx: &mut Context<Self>) -> Self {
        let mut subs = Vec::new();
        // Esc closes it wherever the keyboard is; the panel takes nothing else.
        let this = cx.weak_entity();
        subs.push(cx.intercept_keystrokes(move |ev, window, cx| {
            if ev.keystroke.key != "escape" {
                return;
            }
            this.update(cx, |this, cx| {
                // Esc in an opened task goes back to the list first.
                if this.open && this.opened.is_some() {
                    this.back(window, cx);
                    cx.stop_propagation();
                } else if this.open {
                    this.close(window, cx);
                    cx.stop_propagation();
                }
            })
            .ok();
        }));
        Tasks {
            net,
            open: false,
            board: None,
            filter: Filter::default(),
            width: CARD_W,
            loading: false,
            notice: None,
            input: None,
            restore: None,
            button: Rc::new(Cell::new(Bounds::default())),
            opened: None,
            notes: None,
            reply: None,
            _subs: subs,
        }
    }

    /// Opens the panel, puts the keyboard in its input and loads the board afresh.
    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return;
        }
        self.open = true;
        self.restore = window.focused(cx);
        let input = self.ensure_input(window, cx);
        input.update(cx, |input, cx| input.focus(window, cx));
        self.load(window, cx);
        cx.notify();
    }

    /// Closes the panel and gives the keyboard back to whoever had it.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.back(window, cx);
        self.open = false;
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

    fn ensure_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(input) = &self.input {
            return input.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx));
        self._subs
            .push(cx.subscribe_in(&input, window, Self::on_input));
        self.input = Some(input.clone());
        self.notes = Some(cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 14)
                .placeholder("notes…")
        }));
        let reply = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 4)
                .placeholder("comment… (enter sends)")
        });
        self._subs
            .push(cx.subscribe_in(&reply, window, Self::on_reply));
        self.reply = Some(reply);
        self.sync_placeholder(window, cx);
        input
    }

    fn on_reply(
        &mut self,
        _: &Entity<TextareaState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let InputEvent::PressEnter { shift: false, .. } = event {
            self.comment(window, cx);
        }
    }

    /// The opened task, if it is still on the board.
    fn opened_task(&self) -> Option<&Task> {
        let id = self.opened.as_deref()?;
        self.board.as_ref()?.tasks.iter().find(|t| t.id == id)
    }

    /// Shows task `id` in place of the list, its notes in the notes box.
    fn show(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.back(window, cx);
        self.opened = Some(id);
        let notes = self
            .opened_task()
            .map(|t| t.notes.clone())
            .unwrap_or_default();
        if let Some(n) = &self.notes {
            n.update(cx, |n, cx| n.set_value(notes, window, cx));
        }
        if let Some(r) = &self.reply {
            r.update(cx, |r, cx| {
                r.set_value("", window, cx);
                r.focus(window, cx)
            });
        }
        cx.notify();
    }

    /// Back to the list, saving the notes when they changed.
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.opened.is_none() {
            return;
        }
        let typed = self
            .notes
            .as_ref()
            .map(|n| n.read(cx).value().to_string())
            .unwrap_or_default();
        if let Some(task) = self.opened_task().cloned() {
            if typed.trim_end() != task.notes.trim_end() {
                self.save_notes(task, typed, window, cx);
            }
        }
        self.opened = None;
        cx.notify();
    }

    /// Sets `task`'s notes to `notes`: shown at once, put back with the reason when refused.
    fn save_notes(
        &mut self,
        before: Task,
        notes: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut now = before.clone();
        now.notes = notes.clone();
        if let Some(b) = self.board.as_mut() {
            b.put(now);
        }
        let path = format!("{PATH}/{}", before.id);
        self.call(
            "PATCH",
            path,
            model::notes_body(&notes),
            window,
            cx,
            move |this, answer, _, _| {
                let Some(board) = this.board.as_mut() else {
                    return;
                };
                match answer {
                    Ok(body) => {
                        if let Some(task) = model::parse_task_answer(&body) {
                            board.put(task);
                        }
                        this.notice = None;
                    }
                    Err(why) => {
                        board.put(before);
                        this.notice = Some(format!("notes not saved: {why}"));
                    }
                }
            },
        );
    }

    /// Posts the comment box's text under the opened task.
    fn comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(id), Some(reply)) = (self.opened.clone(), self.reply.clone()) else {
            return;
        };
        let text = reply.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        reply.update(cx, |r, cx| r.set_value("", window, cx));
        let path = format!("{PATH}/{id}/comments");
        self.call(
            "POST",
            path,
            model::comment_body(&text),
            window,
            cx,
            move |this, answer, window, cx| match answer.map(|b| model::parse_comment_answer(&b)) {
                Ok(Some(c)) => {
                    if let Some(t) = this
                        .board
                        .as_mut()
                        .and_then(|b| b.tasks.iter_mut().find(|t| t.id == id))
                    {
                        t.comments.push(c);
                    }
                    this.notice = None;
                }
                Ok(None) => this.notice = Some("the board's answer has no comment".into()),
                Err(why) => {
                    // Give the text back so nothing typed is lost.
                    if let Some(r) = &this.reply {
                        r.update(cx, |r, cx| r.set_value(text.clone(), window, cx));
                    }
                    this.notice = Some(why);
                }
            },
        );
    }

    fn on_input(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let InputEvent::PressEnter { .. } = event {
            self.add(window, cx);
        }
    }

    /// My key, once the board has said it.
    fn me(&self) -> &str {
        self.board.as_ref().map_or("", Board::me_key)
    }

    /// The input names who a new task is for: the person picked, else me.
    fn sync_placeholder(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = &self.input else { return };
        let who = self.filter.assignee(self.me());
        let text = if who.is_empty() {
            "new task…".to_owned()
        } else {
            format!("new task for {who}…")
        };
        input.update(cx, |input, cx| input.set_placeholder(text, window, cx));
    }

    /// Sends one board call; `done` runs on the panel with the body, or why there is none.
    fn call(
        &mut self,
        method: &str,
        path: String,
        body: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<String, String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(net) = self.net.clone() else {
            done(self, Err("no daemon connection".into()), window, cx);
            return;
        };
        let req = Req::BoardApi {
            method: method.into(),
            path,
            body,
        };
        let sent = net.update(cx, |n, cx| n.try_run(req, cx));
        cx.spawn_in(window, async move |this, cx| {
            let answer = model::answer_body(sent.await);
            this.update_in(cx, |this, window, cx| {
                done(this, answer, window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks for the whole board again. A failure keeps the list there is and says why.
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        self.call(
            "GET",
            PATH.into(),
            String::new(),
            window,
            cx,
            |this, answer, window, cx| {
                this.loading = false;
                match answer.and_then(|body| model::parse_board(&body)) {
                    Ok(board) => {
                        // A person no longer on the team is no filter.
                        if let Filter::Person(key) = &this.filter {
                            if !board.team.iter().any(|p| &p.key == key) {
                                this.filter = Filter::Mine;
                            }
                        }
                        this.board = Some(board);
                        this.notice = None;
                        this.sync_placeholder(window, cx);
                    }
                    Err(why) => this.notice = Some(why),
                }
            },
        );
        cx.notify();
    }

    fn pick(&mut self, filter: Filter, window: &mut Window, cx: &mut Context<Self>) {
        self.filter = filter;
        self.sync_placeholder(window, cx);
        cx.notify();
    }

    /// Moves task `id` to `to`: shown at once, then replaced by what the board answers, or put
    /// back with the reason when it refuses.
    fn tick(&mut self, id: &str, to: Status, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self
            .board
            .as_mut()
            .and_then(|b| b.tasks.iter_mut().find(|t| t.id == id))
        else {
            return;
        };
        if task.status == to {
            return;
        }
        let before = task.clone();
        task.status = to;
        // Finished just now: it shows under done this week until the board says when.
        task.completed_at = None;
        let body = model::status_body(task.status);
        let path = format!("{PATH}/{id}");
        self.call(
            "PATCH",
            path,
            body,
            window,
            cx,
            move |this, answer, _, _| {
                let Some(board) = this.board.as_mut() else {
                    return;
                };
                match answer {
                    Ok(body) => {
                        if let Some(task) = model::parse_task_answer(&body) {
                            board.put(task);
                        }
                        this.notice = None;
                    }
                    Err(why) => {
                        board.put(before);
                        this.notice = Some(why);
                    }
                }
            },
        );
        cx.notify();
    }

    /// Adds the input's text as a task for the person picked (me under `mine` and `all`).
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.input.clone() else {
            return;
        };
        let title = input.read(cx).value().trim().to_owned();
        if title.is_empty() {
            return;
        }
        let who = self.filter.assignee(self.me()).to_owned();
        if who.is_empty() {
            self.notice = Some("the board has not said who you are yet".into());
            cx.notify();
            return;
        }
        input.update(cx, |input, cx| input.set_value("", window, cx));
        let body = model::create_body(&title, &who);
        self.call(
            "POST",
            PATH.into(),
            body,
            window,
            cx,
            |this, answer, _, _| match answer {
                Ok(body) => {
                    if let (Some(task), Some(board)) =
                        (model::parse_task_answer(&body), this.board.as_mut())
                    {
                        board.put(task);
                    }
                    this.notice = None;
                }
                Err(why) => this.notice = Some(why),
            },
        );
    }

    /// The button: pink while the panel is open, occluding the strip under it like the board's.
    fn button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let button = if self.open {
            ui::icon_button_on("tasks", Glyph::Tasks)
        } else {
            ui::icon_button("tasks", Glyph::Tasks)
        };
        button
            .occlude()
            .tooltip(|window, cx| {
                gpui_component::tooltip::Tooltip::new("team board").build(window, cx)
            })
            .on_click(cx.listener(|this, _, window, cx| this.toggle(window, cx)))
    }

    /// One filter chip: pink when picked.
    fn chip(&self, filter: Filter, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = self.filter == filter;
        let label = filter.label().to_owned();
        let chip = ui::chip(label.clone())
            .h(px(20.))
            .px(px(6.))
            .font_family(FONT_MONO)
            .text_size(META_SIZE)
            .id(SharedString::from(format!("tasks-chip-{label}")))
            .cursor_pointer();
        let chip = if on {
            chip.bg(accent_deep()).text_color(paper())
        } else {
            chip.bg(paper()).hover(|s| s.bg(hover()))
        };
        chip.on_click(cx.listener(move |this, _, window, cx| this.pick(filter.clone(), window, cx)))
    }

    /// The round tick: empty to do, half pink in progress, filled done.
    fn tick_mark(status: Status) -> Div {
        let mark = div()
            .flex_none()
            .size(px(13.))
            .rounded_full()
            .border_1()
            .border_color(ink());
        match status {
            Status::Todo => mark.bg(paper()),
            Status::InProgress => mark.bg(linear_gradient(
                90.,
                linear_color_stop(hover(), 0.49),
                linear_color_stop(paper(), 0.51),
            )),
            Status::Done => mark.bg(ink()),
        }
    }

    /// One task's row: the tick (the only control), the title, its marks and its date or output.
    fn row(&self, board: &Board, task: &Task, today: i64, cx: &mut Context<Self>) -> Stateful<Div> {
        let done = task.status == Status::Done;
        let (id, back_id) = (task.id.clone(), task.id.clone());
        let tip = "click: done · right click: not started";
        let tick = div()
            .id(SharedString::from(format!("task-tick-{}", task.id)))
            .flex_none()
            .p(px(3.))
            .cursor_pointer()
            .hover(|s| s.bg(hover()))
            .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(tip).build(window, cx))
            .child(Self::tick_mark(task.status))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.tick(&id, Status::Done, window, cx)
            }))
            .on_aux_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                if ev.is_right_click() {
                    cx.stop_propagation();
                    this.tick(&back_id, Status::Todo, window, cx)
                }
            }));
        let title = div()
            .min_w_0()
            .truncate()
            .child(task.title.clone())
            .when(done, |d| d.line_through().text_color(muted()));
        let category = board.category(task.category_id.as_deref()).map(|name| {
            ui::ruled(div())
                .flex_none()
                .border_color(muted())
                .px(px(4.))
                .font_family(FONT_MONO)
                .text_size(px(10.))
                .line_height(px(13.))
                .text_color(muted())
                .child(name.to_owned())
        });
        let right = if done {
            task.output_url.clone().map(|url: String| {
                div()
                    .id(SharedString::from(format!("task-out-{}", task.id)))
                    .flex_none()
                    .font_family(FONT_MONO)
                    .text_size(META_SIZE)
                    .text_color(accent_text())
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child("↗ output")
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        cx.open_url(&url)
                    })
                    .into_any_element()
            })
        } else {
            let (words, tone) = model::due_label(task.due_date.as_deref(), today);
            let color = match tone {
                Tone::Overdue => bad(),
                Tone::Today => accent_deep(),
                Tone::Later => ink(),
                Tone::Undated => muted(),
            };
            Some(
                div()
                    .flex_none()
                    .font_family(FONT_MONO)
                    .text_size(META_SIZE)
                    .text_color(color)
                    .child(words)
                    .into_any_element(),
            )
        };
        let open_id = task.id.clone();
        let said = !task.notes.trim().is_empty() || !task.comments.is_empty();
        div()
            .id(SharedString::from(format!("task-{}", task.id)))
            .flex()
            .items_center()
            .gap(px(6.))
            .min_h(px(30.))
            .px(px(6.))
            .border_b_1()
            .border_color(theme::border())
            .cursor_pointer()
            .hover(|s| s.bg(accent_soft()))
            .on_click(
                cx.listener(move |this, _, window, cx| this.show(open_id.clone(), window, cx)),
            )
            .child(tick)
            .child(title)
            .when(task.recurring, |d| d.child(div().flex_none().child("↻")))
            .when(said, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_color(muted())
                        .child(match task.comments.len() {
                            0 => "✎".to_owned(),
                            n => format!("✎{n}"),
                        }),
                )
            })
            .children(category)
            .child(div().flex_1())
            .children(right)
    }

    /// A ruled heading of the list or of an opened task.
    fn heading(words: String) -> Div {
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
            .child(words)
            .child(div().flex_1().h(px(1.)).bg(muted()))
    }

    /// One comment: who and when, then what it says.
    fn comment_row(c: &Comment, now: i64) -> Div {
        let when = c
            .created_at
            .as_deref()
            .and_then(clock::parse_iso)
            .map(|at| clock::ago(now - at))
            .unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .px(px(6.))
            .py(px(4.))
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .font_family(FONT_MONO)
                    .text_size(META_SIZE)
                    .text_color(muted())
                    .child(format!("{} · {when}", c.author)),
            )
            .child(div().child(c.body.clone()))
    }

    /// The opened task in place of the list: back, its title, its notes and its comments.
    fn detail(&self, task: &Task, cx: &mut Context<Self>) -> Stateful<Div> {
        let back = div()
            .id("task-back")
            .flex_none()
            .px(px(4.))
            .font_family(FONT_MONO)
            .text_size(META_SIZE)
            .cursor_pointer()
            .hover(|s| s.bg(hover()))
            .child("← tasks")
            .on_click(cx.listener(|this, _, window, cx| this.back(window, cx)));
        let now = clock::now();
        let mut whose = vec![
            task.assignee.clone(),
            task.status.as_str().replace('_', " "),
        ];
        whose.extend(task.due_date.clone());
        let notes = self.notes.as_ref().map(|n| {
            ui::ruled(div())
                .mx(px(6.))
                .px(px(6.))
                .py(px(4.))
                .border_color(muted())
                .child(
                    Textarea::new(n)
                        .appearance(false)
                        .bordered(false)
                        .text_size(BODY_SIZE),
                )
        });
        div()
            .id("task-detail")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(4.))
            .pb(px(8.))
            .child(div().flex().pt(px(6.)).child(back))
            .child(
                div()
                    .px(px(6.))
                    .pt(px(4.))
                    .text_size(px(15.))
                    .child(task.title.clone()),
            )
            .child(div().px(px(6.)).child(meta(whose.join(" · "))))
            .child(Self::heading("NOTES · saved when you go back".into()))
            .children(notes)
            .child(Self::heading(format!("COMMENTS · {}", task.comments.len())))
            .when(task.comments.is_empty(), |d| {
                d.child(div().px(px(6.)).py(px(4.)).child(meta("none yet")))
            })
            .children(task.comments.iter().map(|c| Self::comment_row(c, now)))
    }

    /// The list under the chips: the groups with their ruled headings.
    fn list(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let body = div()
            .id("tasks-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(4.))
            .pb(px(8.));
        let Some(board) = self.board.clone() else {
            let words = if self.loading {
                "loading…"
            } else {
                "nothing here"
            };
            return body.child(div().p(px(8.)).child(meta(words)));
        };
        let now = clock::now();
        let today = model::today(now, clock::local_offset(now));
        let shown = model::shown(&board.tasks, &self.filter, board.me_key());
        let groups = model::grouped(shown, now);
        if groups.is_empty() {
            return body.child(div().p(px(8.)).child(meta("nothing here")));
        }
        let mut body = body;
        for (group, tasks) in groups {
            body = body.child(Self::heading(format!(
                "{} · {}",
                group.heading(),
                tasks.len()
            )));
            for task in tasks {
                body = body.child(self.row(&board, task, today, cx));
            }
        }
        body
    }

    /// The panel: the title bar, the chips, the list, the notice and the new-task row.
    fn card(&self, height: Pixels, cx: &mut Context<Self>) -> Stateful<Div> {
        let open = self.board.as_ref().map_or(0, |b| {
            model::shown(&b.tasks, &self.filter, b.me_key())
                .iter()
                .filter(|t| t.status != Status::Done)
                .count()
        });
        let refresh = div()
            .id("tasks-refresh")
            .flex_none()
            .px(px(4.))
            .cursor_pointer()
            .hover(|s| s.bg(bar_hover()))
            .child("refresh")
            .on_click(cx.listener(|this, _, window, cx| this.load(window, cx)));
        let bar = ui::title_bar("team board")
            .child(
                div()
                    .flex_none()
                    .child(format!("{open} open · {}", self.filter.label())),
            )
            .child(refresh);
        let mut filters = vec![Filter::Mine];
        if let Some(board) = &self.board {
            filters.extend(
                board
                    .team
                    .iter()
                    .filter(|p| p.key != board.me_key())
                    .map(|p| Filter::Person(p.key.clone())),
            );
        }
        filters.push(Filter::All);
        let chips = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .gap(px(4.))
            .px(px(8.))
            .py(px(6.))
            .border_b_1()
            .border_color(ink())
            .children(filters.into_iter().map(|f| self.chip(f, cx)));
        let notice = match (&self.notice, self.loading && self.board.is_some()) {
            (Some(why), _) => Some(div().text_color(bad()).child(why.clone())),
            (None, true) => Some(meta("loading…")),
            (None, false) => None,
        };
        let add = ui::icon_button("tasks-add", Glyph::Plus)
            .flex_none()
            .tooltip(|window, cx| {
                gpui_component::tooltip::Tooltip::new("add the task").build(window, cx)
            })
            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx)));
        let opened = self.opened_task().cloned();
        let main = match &opened {
            Some(task) => self.detail(task, cx),
            None => self.list(cx),
        };
        let send = ui::icon_button("task-send", Glyph::Plus)
            .flex_none()
            .tooltip(|window, cx| {
                gpui_component::tooltip::Tooltip::new("add the comment").build(window, cx)
            })
            .on_click(cx.listener(|this, _, window, cx| this.comment(window, cx)));
        let reply = self.reply.as_ref().map(|r| {
            div().flex_1().min_w_0().child(
                Textarea::new(r)
                    .appearance(false)
                    .bordered(false)
                    .text_size(BODY_SIZE),
            )
        });
        let input = self.input.as_ref().map(|input| {
            div().flex_1().min_w_0().child(
                Input::new(input)
                    .appearance(false)
                    .bordered(false)
                    .text_size(BODY_SIZE),
            )
        });
        let button = self.button.clone();
        let mut card = ui::ruled(
            div()
                .id("tasks-card")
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
            // A press on the button is its own: it toggles, and must not read as "outside".
            if !button.get().contains(&ev.position) {
                this.close(window, cx);
            }
        }))
        .child(bar)
        .when(opened.is_none(), |d| d.child(chips))
        .child(main)
        .children(notice.map(|n| div().flex_none().px(px(8.)).py(px(4.)).child(n)))
        .child(div().flex_none().h(px(1.)).bg(ink()))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .p(px(6.))
                .map(|d| match opened {
                    Some(_) => d.child(send).children(reply),
                    None => d.child(add).children(input),
                }),
        )
        .child(self.grip(cx))
    }

    /// The left edge, to drag: the panel's right edge stays at the strip.
    fn grip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let button = self.button.clone();
        resize_handle::<TasksGrip, TasksGrip>("tasks-grip", Axis::Horizontal)
            .inside(HandleEdge::Leading)
            .on_drag(TasksGrip, |grip, _, _, cx| cx.new(|_| grip.clone()))
            .on_drag_move::<TasksGrip>(cx.listener(
                move |this, ev: &DragMoveEvent<TasksGrip>, window, cx| {
                    let right = f32::from(button.get().origin.x - GAP);
                    let viewport = f32::from(window.viewport_size().width);
                    this.width = px(dragged(f32::from(ev.event.position.x), right, viewport));
                    cx.notify();
                },
            ))
    }
}

impl Render for Tasks {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let a = motion::appear("tasks-card", self.open, window, cx);
        let measured = self.button.clone();
        // The panel runs from the top of the strip (where the right panel starts) to the window's
        // bottom gutter, whatever the button's place in the strip.
        let top = GUTTER + TOP_BAR_H + GUTTER;
        let b = self.button.get();
        let up = if b.size.height > px(0.) {
            top - b.origin.y
        } else {
            px(0.)
        };
        let height = window.viewport_size().height - top - GUTTER;
        let height = if height < px(240.) { px(240.) } else { height };
        div()
            .id("tasks")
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
                        .top(up)
                        .left(-self.width - GAP)
                        .opacity(a.opacity())
                        .child(self.card(height, cx)),
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::dragged;

    #[test]
    fn the_left_edge_drags_between_a_least_width_and_what_the_window_can_spare() {
        // right edge at 1300 in a 1400 window
        assert_eq!(dragged(700., 1300., 1400.), 600.);
        assert_eq!(dragged(1200., 1300., 1400.), 320.);
        assert_eq!(dragged(0., 1300., 1400.), 1080.);
        // a window too small to spare anything still shows the least width
        assert_eq!(dragged(0., 500., 600.), 320.);
    }
}
