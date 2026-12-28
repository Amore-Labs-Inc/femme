//! How the notes panel looks: the list, All Notes with its search, and a note with its bar.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    canvas, deferred, div, px, AppContext as _, Axis, Context, Div, DragMoveEvent, Empty,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, Render,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window,
};
use gpui_component::input::Input;
use gpui_component::resizable::HandleEdge;
use gpui_component::resize_handle;
use gpui_component::tooltip::Tooltip;

use super::doc::Turn;
use super::editor::Press;
use super::model::{Head, List, To};
use super::panel::Notes;
use crate::accounts::clock;
use crate::motion;
use crate::theme::{
    self, accent_deep, accent_soft, accent_text, bad, hover, ink, muted, paper, BODY_SIZE,
    FONT_MONO, FONT_UI, GUTTER, META_SIZE, TOP_BAR_H,
};
use crate::ui::{self, meta, Glyph};

/// The narrowest the panel is dragged to, and how much of the window it always leaves.
const CARD_MIN: f32 = 320.;
const LEFT_OVER: f32 = 320.;
/// How many troubles the foot of the list names.
const WRONGS: usize = 3;
/// The gap between the panel and the strip's button.
const GAP: Pixels = px(10.);

/// The payload of a drag of the panel's left edge.
#[derive(Clone)]
struct NotesGrip;

impl Render for NotesGrip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// A small word to press.
fn word(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex_none()
        .px(px(5.))
        .py(px(1.))
        .font_family(FONT_MONO)
        .text_size(META_SIZE)
        .cursor_pointer()
        .hover(|s| s.bg(hover()))
        .child(label.into())
}

/// How long ago a note changed, `age` in seconds.
fn when(age: i64) -> String {
    match age < 60 {
        true => "now".into(),
        false => clock::ago(age),
    }
}

/// A ruled heading of the list.
fn heading(words: String) -> Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(8.))
        .font_family(FONT_MONO)
        .text_size(px(11.))
        .child(div().min_w_0().truncate().child(words))
        .child(div().flex_1().h(px(1.)).bg(muted()))
}

impl Notes {
    fn strip_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let button = if self.shown {
            ui::icon_button_on("notes", Glyph::Notes)
        } else {
            ui::icon_button("notes", Glyph::Notes)
        };
        button
            .occlude()
            .debug_selector(|| "notes-button".into())
            .tooltip(|window, cx| Tooltip::new("notes").build(window, cx))
            .on_click(cx.listener(|t, _, window, cx| t.toggle(window, cx)))
    }

    /// `this chat` or `all notes`: pink when it is the one on show.
    fn tab(&self, label: &'static str, all: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = self.place().is_all() == all;
        let chip = ui::chip(label)
            .h(px(20.))
            .px(px(6.))
            .font_family(FONT_MONO)
            .text_size(META_SIZE)
            .id(label)
            .debug_selector(move || format!("notes-tab-{all}"))
            .cursor_pointer();
        let chip = match on {
            true => chip.bg(accent_deep()).text_color(paper()),
            false => chip.bg(paper()).hover(|s| s.bg(hover())),
        };
        chip.on_click(cx.listener(move |t, _, window, cx| {
            t.turn(all, window, cx);
        }))
    }

    /// One note of a list: its title, then when it changed and how it goes on.
    fn row(&self, list: &List, n: &Head, cx: &mut Context<Self>) -> Stateful<Div> {
        let (id, scope) = (n.id.clone(), n.scope.clone());
        let title = match n.title.trim() {
            "" => "New note".to_owned(),
            title => title.to_owned(),
        };
        let ticks = (n.total > 0).then(|| {
            div()
                .flex_none()
                .font_family(FONT_MONO)
                .text_size(META_SIZE)
                .text_color(if n.done == n.total {
                    muted()
                } else {
                    accent_text()
                })
                .child(format!("{}/{}", n.done, n.total))
        });
        // In All Notes each says whose it is.
        let sent = n.rev > 0;
        let at = n.deleted.unwrap_or(n.updated);
        let whose = (self.place().is_all() && sent).then(|| list.name(&n.scope).to_owned());
        let whose = whose.or_else(|| (!sent).then(|| "not sent yet".to_owned()));
        let whose = whose.map(|words| {
            div()
                .flex_none()
                .max_w(px(150.))
                .truncate()
                .text_color(accent_text())
                .child(words)
        });
        let back = n.deleted.map(|_| {
            let id = n.id.clone();
            word("note-restore", "bring back")
                .debug_selector({
                    let id = n.id.clone();
                    move || format!("restore-{id}")
                })
                .text_color(accent_text())
                .on_click(cx.listener(move |t, _, window, cx| t.bring_back(&id, false, window, cx)))
        });
        let live = back.is_none();
        div()
            .id(SharedString::from(format!("note-{}", n.id)))
            .debug_selector({
                let id = n.id.clone();
                move || format!("note-{id}")
            })
            .flex()
            .flex_col()
            .px(px(10.))
            .py(px(7.))
            .border_b_1()
            .border_color(theme::current().queue)
            .when(live, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(accent_soft()))
                    .on_click(cx.listener(move |t, _, window, cx| t.show(&id, &scope, window, cx)))
            })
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
                            .font_weight(gpui::FontWeight::BOLD)
                            .child(title),
                    )
                    .children(ticks)
                    .children(back),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .text_size(px(13.))
                    .text_color(muted())
                    .children(sent.then(|| div().flex_none().child(when(clock::now() - at / 1000))))
                    .children(whose)
                    .child(div().min_w_0().truncate().child(n.snippet.clone())),
            )
    }

    /// The list: this chat's notes and its manager's, or all there are.
    fn shelves(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let body = div()
            .id("notes-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pb(px(10.));
        let quiet = |words: &'static str| div().px(px(10.)).py(px(10.)).child(meta(words));
        let old = self.is_old();
        let turn = |id: &'static str, words: &'static str| {
            let word = word(id, words).debug_selector(move || id.into());
            word.on_click(cx.listener(move |t, _, window, cx| t.turn_old(!old, window, cx)))
        };
        let body = match old {
            true => body.child(
                div()
                    .flex()
                    .items_center()
                    .px(px(4.))
                    .py(px(5.))
                    .border_b_1()
                    .border_color(theme::current().queue)
                    .child(turn("notes-all", "← all notes"))
                    .child(div().flex_1())
                    .child(meta("deleted in the last 30 days")),
            ),
            false => body,
        };
        let deleted = (!old && self.place().is_all()).then(|| {
            let word = turn("notes-old", "recently deleted");
            div().flex().px(px(4.)).pt(px(10.)).child(word)
        });
        let Some(list) = self.shelf(cx) else {
            return body.child(quiet("loading…"));
        };
        let all = self.place().is_all();
        let body = match list.notes.is_empty() {
            // The line at the foot says why.
            true if self.list.is_none() => body,
            true if old => body.child(quiet("none")),
            true if all => body.child(quiet("no notes")),
            true => body.child(quiet("no notes on this chat yet")),
            false => body.children(list.notes.iter().map(|n| self.row(&list, n, cx))),
        };
        let Some(theirs) = list.manager.as_ref().filter(|_| !all) else {
            return body.children(deleted);
        };
        let to = To::Scope(theirs.scope.clone());
        let add = word("notes-add-manager", "+ new")
            .on_click(cx.listener(move |t, _, window, cx| t.start(Some(to.clone()), window, cx)));
        let name = list.name(&theirs.scope).to_owned();
        body.child(
            div()
                .debug_selector(|| "manager-notes".into())
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(10.))
                .pt(px(18.))
                .pb(px(4.))
                .child(heading(format!("MANAGER NOTES · {name}")))
                .child(add),
        )
        .children(theirs.notes.iter().map(|n| self.row(&list, n, cx)))
        .when(theirs.notes.is_empty(), |d| d.child(quiet("none yet")))
    }

    /// The line over a note: back, whose it is, how its saving goes, the bin.
    fn note_bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        let open = self.note.as_ref()?;
        let list = self.list.as_ref();
        let scope = list.and_then(|l| l.scopes.get(&open.scope));
        let theirs = list.and_then(|l| l.manager.as_ref());
        // Said when it is not simply this chat's.
        let apart = list.is_some_and(|l| !open.scope.is_empty() && l.scope != open.scope);
        let whose = scope.filter(|_| apart).map(|s| {
            let name = match s.is_manager() {
                true => format!("{} · manager", s.title),
                false => s.title.clone(),
            };
            let label = word("note-whose", name)
                .min_w_0()
                .truncate()
                .text_color(accent_text());
            match s.chat() {
                Some(sid) => label
                    .tooltip(|window, cx| Tooltip::new("go to this chat").build(window, cx))
                    .on_click(cx.listener(move |t, _, _, cx| t.go(sid, cx))),
                None => label.cursor_default(),
            }
        });
        // A chat's first note opens over its manager's: they are one press away.
        let beside = theirs
            .filter(|m| open.base.is_none() && !apart && !m.notes.is_empty())
            .zip(list)
            .map(|(m, l)| {
                let words = format!("{}'s notes · {}", l.name(&m.scope), m.notes.len());
                word("note-manager", words)
                    .debug_selector(|| "note-manager".into())
                    .text_color(accent_text())
                    .on_click(cx.listener(|t, _, window, cx| t.back(window, cx)))
            });
        let state = match self.wrong(&open.id).or_else(|| self.notice.clone()) {
            Some(why) => Some(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(META_SIZE)
                    .text_color(bad())
                    .child(why),
            ),
            None if self.waits(&open.id) => Some(meta("saving…")),
            None => None,
        };
        let bin = word("note-delete", "delete")
            .debug_selector(|| "note-delete".into())
            .on_click(cx.listener(|t, _, window, cx| t.bin(window, cx)));
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .px(px(6.))
                .py(px(5.))
                .border_b_1()
                .border_color(theme::current().queue)
                .child(
                    word("note-back", "← notes")
                        .debug_selector(|| "note-back".into())
                        .on_click(cx.listener(|t, _, window, cx| t.back(window, cx))),
                )
                .children(whose)
                .children(beside)
                .child(div().flex_1())
                .children(state)
                .child(bin),
        )
    }

    /// The buttons under a note.
    fn tools(&self, cx: &mut Context<Self>) -> Div {
        let modkey = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        let tool = |id: &'static str, label: &'static str, tip: String, press: Press| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex()
                .items_center()
                .justify_center()
                .min_w(px(30.))
                .h(px(24.))
                .px(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(hover()))
                .child(label)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                // The caret stays in the note while the button is pressed.
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(cx.listener(move |t, _, window, cx| t.press(press, window, cx)))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .p(px(4.))
            .border_t_1()
            .border_color(ink())
            .child(
                tool(
                    "note-check",
                    "✓",
                    format!("checklist ({modkey}+shift+l)"),
                    Press::Turn(Turn::Check),
                )
                .font_family(FONT_MONO)
                .font_weight(gpui::FontWeight::BOLD),
            )
            .child(tool(
                "note-bullet",
                "•",
                "bullets (or type - )".into(),
                Press::Turn(Turn::Bullet),
            ))
            .child(tool(
                "note-number",
                "1.",
                "numbers (or type 1. )".into(),
                Press::Turn(Turn::Number),
            ))
            .child(tool(
                "note-heading",
                "Aa",
                "heading (or type # )".into(),
                Press::Turn(Turn::Heading),
            ))
            .child(
                tool(
                    "note-bold",
                    "B",
                    format!("bold ({modkey}+b)"),
                    Press::Wrap("**"),
                )
                .font_weight(gpui::FontWeight::BOLD),
            )
            .child(
                tool(
                    "note-italic",
                    "I",
                    format!("italic ({modkey}+i)"),
                    Press::Wrap("*"),
                )
                .italic(),
            )
            .child(
                tool(
                    "note-code",
                    "<>",
                    format!("code ({modkey}+e)"),
                    Press::Wrap("`"),
                )
                .font_family(FONT_MONO)
                .text_size(META_SIZE),
            )
    }

    /// The line at the foot of the list: a note just deleted, or what went wrong.
    fn foot(&self, cx: &mut Context<Self>) -> Option<Div> {
        let line = || {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .px(px(10.))
                .py(px(5.))
        };
        if let Some(gone) = &self.gone {
            let title = match gone.title.trim() {
                "" => "a note".to_owned(),
                title => format!("“{title}”"),
            };
            let words = match gone.elsewhere {
                true => format!("{title} was deleted on another device"),
                false => format!("deleted {title}"),
            };
            let undo = word("notes-undo", "bring it back")
                .debug_selector(|| "notes-undo".into())
                .text_color(accent_text())
                .on_click(cx.listener(|t, _, window, cx| t.undo(window, cx)));
            return Some(line().child(meta(words).min_w_0().truncate()).child(undo));
        }
        let trouble = self.trouble.as_ref().map(|t| match t.is_old_daemon() {
            true => "the box's FEMME is older than notes: they come with its update".to_owned(),
            false => format!("no notes from the box: {}", t.words()),
        });
        let mut wrong: Vec<String> = trouble.into_iter().chain(self.notice.clone()).collect();
        wrong.extend(self.wrongs());
        if wrong.is_empty() {
            self.put_away.as_ref()?;
            let words = meta("the earlier text is under recently deleted");
            return Some(line().child(words.min_w_0().truncate()));
        }
        let more = wrong.len().saturating_sub(WRONGS);
        wrong.truncate(WRONGS);
        wrong.extend((more > 0).then(|| format!("and {more} more")));
        let lines = wrong.into_iter().map(|w| div().truncate().child(w));
        Some(line().child(div().min_w_0().text_color(bad()).children(lines)))
    }

    /// The panel.
    fn card(&self, height: Pixels, cx: &mut Context<Self>) -> Stateful<Div> {
        let bar = ui::title_bar("notes").child(
            ui::title_button("notes-close", Glyph::Close)
                .on_click(cx.listener(|t, _, window, cx| t.close(window, cx))),
        );
        let all = self.place().is_all();
        let tabs = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .px(px(8.))
            .py(px(6.))
            .border_b_1()
            .border_color(ink())
            .when(self.has_here(), |d| {
                d.child(self.tab("this chat", false, cx))
            })
            .child(self.tab("all notes", true, cx))
            .child(div().flex_1())
            .when(self.has_here(), |d| {
                d.child(
                    word("notes-new", "+ new note")
                        .debug_selector(|| "notes-new".into())
                        .on_click(cx.listener(|t, _, window, cx| {
                            // From All Notes: one on the chat in the window.
                            if t.all {
                                t.turn(false, window, cx);
                            }
                            t.start(None, window, cx)
                        })),
                )
            });
        let search = self.search.as_ref().filter(|_| all).map(|s| {
            div()
                .flex_none()
                // the box has the rest of the 10 px the rows have
                .px(px(0.))
                .py(px(4.))
                .border_b_1()
                .border_color(theme::current().queue)
                .child(
                    Input::new(s)
                        .appearance(false)
                        .bordered(false)
                        .text_size(BODY_SIZE),
                )
        });
        let loading = self.note.as_ref().is_some_and(|o| o.loading);
        let editor = self.editor.as_ref().filter(|_| self.note.is_some());
        let mut card = ui::ruled(
            div()
                .id("notes-card")
                .debug_selector(|| "notes-card".into())
                .relative()
                .track_focus(&self.focus)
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
        let card = card.child(bar);
        let card = match editor {
            Some(editor) => card
                .children(self.note_bar(cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .when(loading, |d| d.opacity(0.))
                        .child(editor.clone()),
                )
                .child(self.tools(cx)),
            None => card
                .child(tabs)
                .children(search)
                .child(self.shelves(cx))
                .children(self.foot(cx)),
        };
        card.child(self.grip(cx))
    }

    /// The left edge, to drag: the panel's right edge stays at the strip.
    fn grip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let button = self.button.clone();
        resize_handle::<NotesGrip, NotesGrip>("notes-grip", Axis::Horizontal)
            .inside(HandleEdge::Leading)
            .on_drag(NotesGrip, |grip, _, _, cx| cx.new(|_| grip.clone()))
            .on_drag_move::<NotesGrip>(cx.listener(
                move |t, ev: &DragMoveEvent<NotesGrip>, window, cx| {
                    let right = f32::from(button.get().origin.x - GAP);
                    let most = (f32::from(window.viewport_size().width) - LEFT_OVER).max(CARD_MIN);
                    let wide = right - f32::from(ev.event.position.x);
                    t.width = px(wide.clamp(CARD_MIN, most));
                    cx.notify();
                },
            ))
    }
}

impl Render for Notes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let a = motion::appear("notes-card", self.shown, window, cx);
        let measured = self.button.clone();
        // From the top of the strip to the window's bottom gutter, wherever the button is.
        let top = GUTTER + TOP_BAR_H + GUTTER;
        let b = self.button.get();
        let up = match b.size.height > px(0.) {
            true => top - b.origin.y,
            false => px(0.),
        };
        let height = (window.viewport_size().height - top - GUTTER).max(px(240.));
        div()
            .id("notes-root")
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
