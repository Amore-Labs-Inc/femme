//! The note one writes in: [`super::doc`] on [`super::page`], with the keyboard, the mouse and an input
//! method on it. It draws ticks for `- [ ]`, sizes for headings and styles without their marks; what it holds
//! is the text as docs/notes.md has it.

use std::ops::Range;
use std::time::{Duration, Instant};

use gpui::{
    div, fill, point, prelude::*, px, quad, relative, size, Action, App, BorderStyle, Bounds,
    ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, Hitbox,
    HitboxBehavior, InspectorElementId, KeyBinding, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollHandle, SharedString, Style, Subscription,
    Task, TextAlign, TextRun, UTF16Selection, Window,
};

use super::doc::{Doc, Step, Turn};
use super::page::{Page, Rows};
use super::text::Kind;
use crate::theme::{accent, accent_soft, ink, muted, on_accent, paper, FONT_MONO, FONT_UI};

/// How long the caret is on, and off.
const BLINK: Duration = Duration::from_millis(530);
/// Lines a Page key goes.
const PAGE: isize = 16;
const CONTEXT: &str = "NoteEditor";

/// What a key asks of the note.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press {
    /// A step; `true` holds the selection.
    Walk(Step, bool),
    /// Lines down (up) on the page.
    Lines(isize, bool),
    Erase(Step),
    Enter,
    /// A list line a step in, or out.
    Shift(bool),
    Turn(Turn),
    Wrap(&'static str),
    Undo,
    Redo,
    Copy,
    Cut,
    Paste,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Action)]
#[action(namespace = note, no_json)]
pub struct Key(pub Press);

/// Binds the note's keys. They hold only while a note has the keyboard, and there win over the shell's
/// (mod+b is bold).
pub fn bind_keys(cx: &mut App) {
    use Press::*;
    let (main, word) = match cfg!(target_os = "macos") {
        true => ("cmd", "alt"),
        false => ("ctrl", "ctrl"),
    };
    let mut keys: Vec<(String, Press)> = Vec::new();
    for (shift, hold) in [("", false), ("shift-", true)] {
        let mut walk = |key: &str, press: Press| keys.push((format!("{shift}{key}"), press));
        walk("left", Walk(Step::Left, hold));
        walk("right", Walk(Step::Right, hold));
        walk("up", Lines(-1, hold));
        walk("down", Lines(1, hold));
        walk("pageup", Lines(-PAGE, hold));
        walk("pagedown", Lines(PAGE, hold));
        walk("home", Walk(Step::Home, hold));
        walk("end", Walk(Step::End, hold));
        walk(&format!("{word}-left"), Walk(Step::WordLeft, hold));
        walk(&format!("{word}-right"), Walk(Step::WordRight, hold));
        walk(&format!("{main}-home"), Walk(Step::Top, hold));
        walk(&format!("{main}-end"), Walk(Step::Bottom, hold));
        if cfg!(target_os = "macos") {
            walk("cmd-left", Walk(Step::Home, hold));
            walk("cmd-right", Walk(Step::End, hold));
            walk("cmd-up", Walk(Step::Top, hold));
            walk("cmd-down", Walk(Step::Bottom, hold));
        }
    }
    let mut put = |key: &str, press: Press| keys.push((key.to_owned(), press));
    put("backspace", Erase(Step::Left));
    put("shift-backspace", Erase(Step::Left));
    put("delete", Erase(Step::Right));
    put(&format!("{word}-backspace"), Erase(Step::WordLeft));
    put(&format!("{word}-delete"), Erase(Step::WordRight));
    put("enter", Enter);
    put("shift-enter", Enter);
    put("tab", Shift(true));
    put("shift-tab", Shift(false));
    for (key, press) in [
        ("a", All),
        ("c", Copy),
        ("x", Cut),
        ("v", Paste),
        ("z", Undo),
        ("shift-z", Redo),
        ("y", Redo),
        ("b", Wrap("**")),
        ("i", Wrap("*")),
        ("e", Wrap("`")),
        ("shift-l", Turn(super::doc::Turn::Check)),
    ] {
        put(&format!("{main}-{key}"), press);
    }
    let mut bound = Vec::with_capacity(keys.len());
    // bound once, as the app starts
    for (key, press) in keys {
        bound.push(KeyBinding::new(key.leak(), Key(press), Some(CONTEXT)));
    }
    cx.bind_keys(bound);
}

/// The text changed under the user's hands.
#[derive(Clone, Copy, Debug)]
pub struct Changed;

pub struct NoteEditor {
    doc: Doc,
    focus: FocusHandle,
    scroll: ScrollHandle,
    rows: Rows,
    page: Page,
    /// What `page` was laid out for.
    laid: Option<(u64, Range<usize>, Pixels, bool, bool)>,
    /// Where the page's top left was drawn last.
    origin: Point<Pixels>,
    /// What an input method is composing.
    marked: Option<Range<usize>>,
    /// Changed, and nobody has been told: what is being composed is not written yet.
    unsaid: bool,
    /// The mouse is held down in the text.
    dragging: bool,
    /// The link the mouse went down on, and where.
    pressed: Option<(String, Point<Pixels>)>,
    /// Where up and down want to go back to.
    column: Option<Pixels>,
    /// The caret is to be brought into view with the next frame.
    follow: bool,
    blink: bool,
    blinking: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Changed> for NoteEditor {}

impl Focusable for NoteEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl NoteEditor {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let subs = vec![
            cx.on_focus(&focus, window, |e, _, cx| e.beat(cx)),
            cx.on_blur(&focus, window, |e, _, cx| {
                e.blinking = None;
                e.marked = None;
                e.say(cx);
                cx.notify();
            }),
        ];
        NoteEditor {
            doc: Doc::new(""),
            focus,
            scroll: ScrollHandle::new(),
            rows: Rows::default(),
            page: Page::default(),
            laid: None,
            origin: Point::default(),
            marked: None,
            unsaid: false,
            dragging: false,
            pressed: None,
            column: None,
            follow: false,
            blink: true,
            blinking: None,
            _subs: subs,
        }
    }

    pub fn text(&self) -> &str {
        self.doc.text()
    }

    pub fn typed_over(&mut self) -> Option<String> {
        self.doc.typed_over()
    }

    /// Another note: its text from the top, the caret at its end.
    pub fn open(&mut self, text: &str, cx: &mut Context<Self>) {
        let version = self.doc.version();
        self.doc = Doc::new(text);
        // the page of the note before must not pass for this one's
        self.laid = None;
        debug_assert!(version != u64::MAX);
        self.marked = None;
        self.unsaid = false;
        self.column = None;
        self.pressed = None;
        self.scroll.set_offset(Point::default());
        cx.notify();
    }

    /// Writes `text` at the end, as if typed.
    pub fn add(&mut self, text: &str, cx: &mut Context<Self>) {
        self.change(cx, |d| {
            let end = d.text().len();
            d.replace(end..end, text)
        });
    }

    /// The same note as another device left it.
    pub fn take(&mut self, text: &str, cx: &mut Context<Self>) {
        self.doc.take(text);
        self.marked = None;
        cx.notify();
    }

    /// The caret shows and starts blinking from there.
    fn beat(&mut self, cx: &mut Context<Self>) {
        self.blink = true;
        cx.notify();
        if cx.reduce_motion() || crate::power::low() {
            self.blinking = None;
            return;
        }
        self.blinking = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(BLINK).await;
            let going = this.update(cx, |e, cx| {
                e.blink = !e.blink;
                cx.notify();
            });
            if going.is_err() {
                return;
            }
        }));
    }

    /// Runs `f` on the text, and says so when it changed it.
    fn change(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Doc)) {
        let before = self.doc.version();
        f(&mut self.doc);
        self.column = None;
        self.follow = true;
        self.beat(cx);
        self.unsaid |= self.doc.version() != before;
        self.say(cx);
    }

    fn say(&mut self, cx: &mut Context<Self>) {
        if self.marked.is_none() && std::mem::take(&mut self.unsaid) {
            cx.emit(Changed);
        }
    }

    /// Whether an input method is at work: what it has so far stands in the text and may still go.
    pub fn is_composing(&self) -> bool {
        self.marked.is_some()
    }

    /// Ends that where it is. Whether there is something in the text that nobody was told of.
    pub fn finish(&mut self) -> bool {
        self.marked = None;
        std::mem::take(&mut self.unsaid)
    }

    pub fn press(&mut self, press: Press, cx: &mut Context<Self>) {
        // While an input method composes, the keys are its own.
        if self.marked.is_some() {
            return;
        }
        let now = Instant::now();
        match press {
            Press::Walk(step, hold) => self.change(cx, |d| d.walk(step, hold)),
            Press::Lines(lines, hold) => {
                if self.page.rows.is_empty() {
                    return;
                }
                let at = self.doc.caret();
                let x = self.column.unwrap_or(self.page.caret(at).origin.x);
                let to = self.page.below(at, lines, x);
                self.change(cx, |d| d.go(to, hold));
                self.column = Some(x);
            }
            Press::Erase(step) => self.change(cx, |d| d.erase(step, now)),
            Press::Enter => self.change(cx, Doc::enter),
            Press::Shift(inward) => self.change(cx, |d| d.shift(inward)),
            Press::Turn(turn) => self.change(cx, |d| d.turn(turn)),
            Press::Wrap(mark) => self.change(cx, |d| d.wrap(mark)),
            Press::Undo => self.change(cx, Doc::undo),
            Press::Redo => self.change(cx, Doc::redo),
            Press::All => self.change(cx, Doc::select_all),
            Press::Copy | Press::Cut => {
                if self.doc.selection().is_empty() {
                    return;
                }
                cx.write_to_clipboard(ClipboardItem::new_string(self.doc.selected().to_owned()));
                if press == Press::Cut {
                    let sel = self.doc.selection();
                    self.change(cx, |d| d.replace(sel, ""));
                }
            }
            Press::Paste => {
                let text = cx.read_from_clipboard().and_then(|item| item.text());
                if let Some(text) = text.filter(|t| !t.is_empty()) {
                    self.change(cx, |d| d.paste(&text));
                }
            }
        }
    }

    /// Lays the note out for `width`, when something changed since.
    fn lay(&mut self, width: Pixels, window: &Window) -> Pixels {
        let typing = self.focus.is_focused(window);
        let key = (
            self.doc.version(),
            self.doc.selection(),
            width,
            typing,
            crate::theme::is_dark(),
        );
        if self.laid.as_ref() != Some(&key) {
            self.page = Page::new(&self.doc, width, typing, &mut self.rows, window);
            self.laid = Some(key);
        }
        self.page.height
    }

    /// Brings the caret into view: the page is at `origin` in a box that scrolls.
    fn follow(&mut self, origin: Point<Pixels>, window: &mut Window) {
        if !std::mem::take(&mut self.follow) {
            return;
        }
        let view = self.scroll.bounds();
        if view.size.height <= px(0.) {
            return;
        }
        let caret = self.page.caret(self.doc.caret()) + origin;
        let room = px(6.);
        let up = view.top() + room - caret.top();
        let down = caret.bottom() + room - view.bottom();
        let by = if up > px(0.) {
            up
        } else if down > px(0.) {
            -down
        } else {
            return;
        };
        let mut offset = self.scroll.offset();
        offset.y = (offset.y + by).min(px(0.));
        self.scroll.set_offset(offset);
        window.on_next_frame(|window, _| window.refresh());
    }

    fn on_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let p = ev.position - self.origin;
        if let Some(line) = self.page.tick_at(p) {
            // A tick is a button: the caret and the keyboard stay where they are.
            window.prevent_default();
            let before = self.doc.version();
            if self.doc.tick(line) && self.doc.version() != before {
                cx.emit(Changed);
                cx.notify();
            }
            return;
        }
        window.focus(&self.focus, cx);
        window.prevent_default();
        self.marked = None;
        self.say(cx);
        self.dragging = true;
        self.pressed = None;
        if ev.click_count == 1 && !ev.modifiers.shift {
            if let Some(url) = self.page.link_at(p) {
                self.pressed = Some((url, ev.position));
                return;
            }
        }
        let at = self.page.near(p);
        self.change(cx, |d| match ev.click_count {
            1 => d.go(at, ev.modifiers.shift),
            2 => d.select_word(at),
            _ => d.select_line(at),
        });
    }

    fn on_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.dragging {
            return;
        }
        if ev.pressed_button != Some(MouseButton::Left) {
            self.dragging = false;
            self.pressed = None;
            return;
        }
        if let Some((_, from)) = &self.pressed {
            let far = (ev.position.x - from.x).abs() + (ev.position.y - from.y).abs();
            if far < px(4.) {
                return;
            }
            // Not a press on the link: its words are being selected.
            let at = self.page.near(*from - self.origin);
            self.pressed = None;
            self.change(cx, |d| d.go(at, false));
        }
        let at = self.page.near(ev.position - self.origin);
        self.change(cx, |d| d.go(at, true));
    }

    fn on_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.dragging = false;
        if let Some((url, _)) = self.pressed.take() {
            cx.open_url(&url);
        }
    }

    fn to_utf16(&self, at: usize) -> usize {
        self.doc.text()[..at].encode_utf16().count()
    }

    fn of_utf16(&self, at: usize) -> usize {
        let mut units = 0;
        for (i, c) in self.doc.text().char_indices() {
            if units >= at {
                return i;
            }
            units += c.len_utf16();
        }
        self.doc.text().len()
    }

    fn range_from(&self, r: &Range<usize>) -> Range<usize> {
        let start = self.of_utf16(r.start);
        start..self.of_utf16(r.end).max(start)
    }

    fn range_to(&self, r: &Range<usize>) -> Range<usize> {
        self.to_utf16(r.start)..self.to_utf16(r.end)
    }
}

impl NoteEditor {
    /// `text` from the keyboard or an input method, which may still be `composing` it. Where it starts.
    fn enter(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        composing: bool,
        cx: &mut Context<Self>,
    ) -> usize {
        let was = self.marked.take();
        let going_on = was.is_some();
        let range = range.or(was).unwrap_or(self.doc.selection());
        let start = range.start;
        self.marked = (composing && !text.is_empty()).then(|| start..start + text.len());
        self.change(cx, |d| match going_on {
            true => d.compose(range, text, Instant::now()),
            false => d.type_text(Some(range), text, Instant::now()),
        });
        start
    }
}

impl EntityInputHandler for NoteEditor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from(&range);
        actual.replace(self.range_to(&range));
        Some(self.doc.text()[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to(&self.doc.selection()),
            reversed: self.doc.reversed(),
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.range_to(r))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        self.say(cx);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|r| self.range_from(&r));
        self.enter(range, text, false, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|r| self.range_from(&r));
        let start = self.enter(range, text, true, cx);
        if let Some(sel) = selected {
            let within = |units: usize| {
                let mut seen = 0;
                let at = text.char_indices().find(|(_, c)| {
                    let here = seen >= units;
                    seen += c.len_utf16();
                    here
                });
                start + at.map_or(text.len(), |(i, _)| i)
            };
            self.doc.select(within(sel.start)..within(sel.end));
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if self.page.rows.is_empty() {
            return None;
        }
        let range = self.range_from(&range);
        Some(self.page.caret(range.start) + self.origin)
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.to_utf16(self.page.near(p - self.origin)))
    }
}

impl Render for NoteEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("note-editor")
            .debug_selector(|| "note-editor".into())
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(|e, key: &Key, _, cx| e.press(key.0, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_down))
            .on_mouse_move(cx.listener(Self::on_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_up))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|e, _, _, _| {
                    e.dragging = false;
                    e.pressed = None;
                }),
            )
            .child(
                div()
                    .px(px(16.))
                    .pt(px(12.))
                    .pb(px(24.))
                    .child(Sheet(cx.entity())),
            )
    }
}

/// The note's page as an element.
struct Sheet(Entity<NoteEditor>);

struct Drawn {
    /// What the pointer is a hand over.
    hands: Vec<Hitbox>,
}

impl IntoElement for Sheet {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl gpui::Element for Sheet {
    type RequestLayoutState = ();
    type PrepaintState = Drawn;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let editor = self.0.clone();
        let id = window.request_measured_layout(style, move |known, available, window, cx| {
            let width = known.width.unwrap_or(match available.width {
                gpui::AvailableSpace::Definite(w) => w,
                _ => px(320.),
            });
            let height = editor.update(cx, |e, _| e.lay(width, window));
            size(width, height)
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Drawn {
        let view = window.content_mask().bounds;
        self.0.update(cx, |e, _| {
            e.lay(bounds.size.width, window);
            e.origin = bounds.origin;
            e.follow(bounds.origin, window);
            let mut hands = Vec::new();
            for (i, r) in e.page.rows.iter().enumerate() {
                let top = bounds.top() + r.top;
                if top > view.bottom() || top + r.row.height() < view.top() {
                    continue;
                }
                let tick = matches!(r.row.kind, Kind::Check(_));
                let mark = e.page.mark(i).filter(|_| tick);
                let links = e.page.links(i).into_iter().flat_map(|(boxes, _)| boxes);
                for b in mark.into_iter().chain(links) {
                    let b = b + bounds.origin;
                    hands.push(window.insert_hitbox(b, HitboxBehavior::Normal));
                }
            }
            Drawn { hands }
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        drawn: &mut Drawn,
        window: &mut Window,
        cx: &mut App,
    ) {
        for hand in &drawn.hands {
            window.set_cursor_style(CursorStyle::PointingHand, hand);
        }
        let focus = self.0.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.0.clone()), cx);
        let e = self.0.read(cx);
        let focused = focus.is_focused(window);
        let (page, sel, caret) = (e.page.clone(), e.doc.selection(), e.doc.caret());
        let (marked, on, empty) = (e.marked.clone(), e.blink, e.doc.text().is_empty());
        let origin = bounds.origin;
        for b in page.boxes(&sel) {
            window.paint_quad(fill(b + origin, accent_soft()));
        }
        if empty {
            words(
                "New note",
                px(21.),
                true,
                crate::theme::current().muted_text.into(),
                window,
            )
            .paint(origin, px(30.), TextAlign::Left, None, window, cx)
            .ok();
        }
        let view = window.content_mask().bounds;
        for (i, r) in page.rows.iter().enumerate() {
            let top = origin.y + r.top;
            if top > view.bottom() || top + r.row.height() < view.top() {
                continue;
            }
            if let Some(b) = page.mark(i) {
                paint_mark(r.row.kind, b + origin, window, cx);
            }
            let at = point(origin.x + r.row.left, top);
            let (high, left) = (r.row.high, TextAlign::Left);
            let line = &r.row.shaped;
            line.paint_background(at, high, left, None, window, cx).ok();
            line.paint(at, high, left, None, window, cx).ok();
        }
        if let Some(marked) = marked {
            for b in page.boxes(&marked) {
                let b = b + origin;
                let line = Bounds::new(
                    point(b.left(), b.bottom() - px(3.)),
                    size(b.size.width, px(1.)),
                );
                window.paint_quad(fill(line, ink()));
            }
        }
        if focused && on && sel.is_empty() {
            let mut b = page.caret(caret) + origin;
            let trim = px(3.);
            b.origin.y += trim;
            b.size.height -= trim * 2.;
            window.paint_quad(fill(b, accent()));
        }
    }
}

/// A few words shaped on one line.
fn words(
    text: &str,
    at: Pixels,
    bold: bool,
    color: gpui::Hsla,
    window: &Window,
) -> gpui::ShapedLine {
    let mut font = gpui::font(FONT_UI);
    if bold {
        font.weight = gpui::FontWeight::BOLD;
    }
    shape(text, at, font, color, window)
}

fn shape(
    text: &str,
    at: Pixels,
    font: gpui::Font,
    color: gpui::Hsla,
    window: &Window,
) -> gpui::ShapedLine {
    let run = TextRun {
        len: text.len(),
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let text = SharedString::from(text.to_owned());
    window.text_system().shape_line(text, at, &[run], None)
}

/// The tick, dot or number of a list line, in its box.
fn paint_mark(kind: Kind, b: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let middle = b.top() + b.size.height / 2.;
    match kind {
        Kind::Check(done) => {
            let d = px(16.);
            let ring = Bounds::new(point(b.left(), middle - d / 2.), size(d, d));
            let (inside, rim) = match done {
                true => (accent(), accent()),
                false => (paper(), muted()),
            };
            window.paint_quad(quad(
                ring,
                d / 2.,
                inside,
                px(1.4),
                rim,
                BorderStyle::default(),
            ));
            if done {
                let mut font = gpui::font(FONT_MONO);
                font.weight = gpui::FontWeight::BOLD;
                let tick = shape("✓", px(12.), font, on_accent().into(), window);
                let at = point(ring.left() + (d - tick.width()) / 2., ring.top());
                tick.paint(at, d, TextAlign::Left, None, window, cx).ok();
            }
        }
        Kind::Bullet => {
            let d = px(5.);
            let dot = Bounds::new(point(b.left() + px(6.), middle - d / 2.), size(d, d));
            window.paint_quad(quad(
                dot,
                d / 2.,
                ink(),
                px(0.),
                ink(),
                BorderStyle::default(),
            ));
        }
        Kind::Number(n) => {
            let number = words(&format!("{n}."), px(14.), false, muted().into(), window);
            // to the words, so that 9. and 10. end at one line
            let x = b.right() - px(6.) - number.width();
            number
                .paint(
                    point(x, b.top()),
                    b.size.height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                )
                .ok();
        }
        _ => {}
    }
}
