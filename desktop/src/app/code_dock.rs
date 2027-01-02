//! Coding mode's tile: the code panel (`crate::code`) in the centre's right part, where a picture
//! stands too (`dock.rs`, whose measures it uses). Every chat keeps its own panel for as long as the
//! app runs: closing it, or going to another chat, keeps its file, its place and the comments that
//! wait, which outlive the chat and the app too (`code/saved.rs`). At most one is drawn, and only that one asks the box anything.
//!
//! A picture opened over it steps in front; when the picture closes, the code is back. The wide
//! layout ("coding mode") folds the sidebar and gives the code most of the room; the sidebar comes
//! back as it was when the code leaves the screen or goes back to its usual width.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use femme_proto::Sid;
use gpui::{
    div, px, App, AppContext as _, Axis, Context, DragMoveEvent, Empty, Entity, EntityId,
    EventEmitter, Global, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, Subscription, Task, Window,
};
use gpui_component::resizable::HandleEdge;
use gpui_component::resize_handle;

use super::dock::{clamp, fits, half, on_screen, span, Room};
use super::FemmeApp;
use crate::code::model::{answer, escaped, Found};
use crate::code::{names, Panel, ToApp, Wire};
use crate::composer::disk;
use crate::frame::Centre;
use crate::lightbox::Lightbox;
use crate::reader::{self, address::Kind};
use crate::sidebar;

/// The part of the centre the code takes in the wide layout when nothing was dragged.
const WIDE: f32 = 0.6;

const NARROW: &str = "the window is too narrow for the code beside the chat";

/// What the tile asks of the app.
pub(super) enum Asks {
    Message(Sid, String),
    /// The wide switch of this chat's panel.
    Wide(Sid),
    /// The chat's own list of its edits, where there is no repository to read.
    Edits,
    /// A word of the message drawn by the view with this id was clicked.
    Word(EntityId, String),
    /// A link to a file was, with its address as it was written.
    File(EntityId, String),
    /// The code of this chat, at a file that its page shows.
    Code(Sid, String),
}

struct Code {
    panel: Entity<Panel>,
    open: bool,
    _sub: Subscription,
}

pub(super) struct CodeDock {
    wire: Wire,
    codes: HashMap<Sid, Code>,
    /// The chat whose panel was opened last: it goes before another open one on screen.
    last: Option<Sid>,
    /// The chat whose panel is drawn, since the last frame's layout.
    on: Option<Sid>,
    room: Room,
    /// The widths dragged to, of the usual layout and of the wide one.
    widths: [Option<f32>; 2],
    /// A link that was clicked once and may be clicked again.
    waiting: Option<Task<()>>,
    /// Where the chats' drafts are, and their comments that are not sent.
    drafts: Option<PathBuf>,
}

impl EventEmitter<Asks> for CodeDock {}

/// Which open panel shows: the one opened last when its chat is on screen, else the first there.
fn chosen(open: &[Sid], last: Option<Sid>, shown: Option<Sid>, splits: &[Sid]) -> Option<Sid> {
    let there = |s: &Sid| open.contains(s) && on_screen(*s, shown, splits);
    last.filter(there)
        .or_else(|| shown.into_iter().chain(splits.iter().copied()).find(there))
}

/// The tile's width: what was dragged to, else [`WIDE`] of the centre or half of it.
fn width(dragged: Option<f32>, wide: bool, centre: f32) -> f32 {
    let usual = if wide { centre * WIDE } else { half(centre) };
    clamp(dragged.unwrap_or(usual), centre)
}

impl CodeDock {
    fn new(wire: Wire) -> Self {
        CodeDock {
            wire,
            codes: HashMap::new(),
            last: None,
            on: None,
            room: Room::default(),
            widths: [None; 2],
            waiting: None,
            // the tests' chats have none of the user's
            drafts: (!cfg!(test)).then(disk::default_dir).flatten(),
        }
    }

    pub(super) fn is_on(&self) -> bool {
        self.on.is_some()
    }

    fn chosen(&self, shown: Option<Sid>, splits: &[Sid]) -> Option<Sid> {
        let open: Vec<Sid> = self
            .codes
            .iter()
            .filter(|(_, c)| c.open)
            .map(|(s, _)| *s)
            .collect();
        chosen(&open, self.last, shown, splits)
    }

    fn is_wide(&self, sid: Option<Sid>, cx: &App) -> bool {
        let panel = sid.and_then(|s| self.codes.get(&s));
        panel.is_some_and(|c| c.panel.read(cx).is_wide())
    }

    /// The panel of `sid`, made the first time it is asked for.
    fn panel(&mut self, sid: Sid, cx: &mut Context<Self>) -> Entity<Panel> {
        if let Some(c) = self.codes.get(&sid) {
            return c.panel.clone();
        }
        let wire = self.wire.clone();
        let drafts = self.drafts.as_deref();
        let panel = cx.new(|cx| Panel::new(wire, sid, drafts, cx));
        let sub = cx.subscribe(&panel, move |d, _, ev: &ToApp, cx| match ev {
            ToApp::Message(sid, text) => cx.emit(Asks::Message(*sid, text.clone())),
            ToApp::Close => d.close(sid, cx),
            ToApp::Wide => cx.emit(Asks::Wide(sid)),
            ToApp::Edits => {
                d.close(sid, cx);
                cx.emit(Asks::Edits);
            }
        });
        let code = Code {
            panel: panel.clone(),
            open: false,
            _sub: sub,
        };
        self.codes.insert(sid, code);
        panel
    }

    fn open(&mut self, sid: Sid, cx: &mut Context<Self>) -> Entity<Panel> {
        let panel = self.panel(sid, cx);
        if let Some(c) = self.codes.get_mut(&sid) {
            c.open = true;
        }
        self.last = Some(sid);
        cx.notify();
        panel
    }

    fn close(&mut self, sid: Sid, cx: &mut Context<Self>) {
        if let Some(c) = self.codes.get_mut(&sid) {
            c.open = false;
        }
        cx.notify();
    }

    /// Forgets the panels of chats that are closed. Their comments are on the disk.
    pub(super) fn keep_live(&mut self, live: &[Sid], cx: &mut Context<Self>) {
        let before = self.codes.len();
        self.codes.retain(|sid, _| live.contains(sid));
        if self.codes.len() != before {
            cx.notify();
        }
    }

    /// The app laid out the centre for this frame; `covered`: a picture has the place.
    fn lay_out(
        &mut self,
        room: Room,
        shown: Option<Sid>,
        splits: &[Sid],
        covered: bool,
        cx: &mut Context<Self>,
    ) {
        self.room = room;
        let on = self
            .chosen(shown, splits)
            .filter(|_| !covered && room.holds());
        if on == self.on {
            return;
        }
        self.on = on;
        for (sid, c) in &self.codes {
            c.panel.update(cx, |p, cx| p.set_on(Some(*sid) == on, cx));
        }
    }
}

/// The grip on the tile's left edge: a drag payload only.
#[derive(Clone)]
struct CodeGrip;

impl Render for CodeGrip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl Render for CodeDock {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(code) = self.on.and_then(|sid| self.codes.get(&sid)) else {
            return div().into_any_element();
        };
        let wide = code.panel.read(cx).is_wide();
        let centre = self.room.centre;
        let grip = resize_handle::<CodeGrip, CodeGrip>("code-grip", Axis::Horizontal)
            .inside(HandleEdge::Leading)
            .on_drag(CodeGrip, |grip, _, _, cx| cx.new(|_| grip.clone()))
            .on_drag_move::<CodeGrip>(cx.listener(
                move |d, ev: &DragMoveEvent<CodeGrip>, _, cx| {
                    let x = f32::from(ev.event.position.x);
                    d.widths[usize::from(wide)] = Some(clamp(d.room.right - x, d.room.centre));
                    cx.notify();
                },
            ));
        div()
            .id("code-tile")
            .relative()
            .flex_none()
            .h_full()
            .w(px(width(self.widths[usize::from(wide)], wide, centre)))
            .child(code.panel.clone())
            .child(grip)
            .into_any_element()
    }
}

/// The entity the app installed, found by the messages' links.
struct Installed(Entity<CodeDock>);

impl Global for Installed {}

pub(super) fn install(wire: Wire, cx: &mut App) -> Entity<CodeDock> {
    names::install(wire.clone(), cx);
    reader::install(wire.clone(), cx);
    let dock = cx.new(|_| CodeDock::new(wire));
    cx.set_global(Installed(dock.clone()));
    dock
}

/// How long a second click may take to make the first one a double click.
const DOUBLE: Duration = Duration::from_millis(420);

/// A link that names a file or a commit was clicked in a message that `view` draws. It opens when the
/// click can no longer be the first of two, which select the word; `at_once` (ctrl held) it opens now.
pub(crate) fn clicked(view: EntityId, word: &str, at_once: bool, cx: &mut App) {
    let Some(dock) = cx.try_global::<Installed>().map(|g| g.0.clone()) else {
        return;
    };
    let word = word.to_owned();
    dock.update(cx, |d, cx| {
        d.waiting = (!at_once).then(|| {
            let word = word.clone();
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DOUBLE).await;
                this.update(cx, |_, cx| cx.emit(Asks::Word(view, word)))
                    .ok();
            })
        });
        if at_once {
            cx.emit(Asks::Word(view, word));
        }
    });
}

/// A link to the file at `address` was clicked in a text that `view` draws.
pub(crate) fn followed(view: EntityId, address: &str, cx: &mut App) {
    ask(Asks::File(view, address.to_owned()), cx);
}

/// The code of the chat `sid` is to open at `path`.
pub(crate) fn show_code(sid: Sid, path: &str, cx: &mut App) {
    ask(Asks::Code(sid, path.to_owned()), cx);
}

fn ask(what: Asks, cx: &mut App) {
    if let Some(dock) = cx.try_global::<Installed>().map(|g| g.0.clone()) {
        dock.update(cx, |_, cx| cx.emit(what));
    }
}

/// It was the first of two clicks: nothing opens.
pub(crate) fn unclick(cx: &mut App) {
    if let Some(dock) = cx.try_global::<Installed>().map(|g| g.0.clone()) {
        dock.update(cx, |d, _| d.waiting = None);
    }
}

/// What the wide layout did to the sidebar, while it is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fold {
    /// It was folded for the code and is unfolded after it.
    Ours,
    /// The user had it folded.
    Theirs,
}

/// What a frame does with the sidebar: the fold kept from now on, and whether the sidebar is to be
/// folded (`true`), unfolded or left. A sidebar the user unfolds in the wide layout stays so.
fn fold(was: Option<Fold>, wide: bool, collapsed: bool) -> (Option<Fold>, Option<bool>) {
    match (was, wide) {
        (None, true) if collapsed => (Some(Fold::Theirs), None),
        (None, true) => (Some(Fold::Ours), Some(true)),
        (Some(Fold::Ours), false) if collapsed => (None, Some(false)),
        (Some(_), false) => (None, None),
        (was, _) => (was, None),
    }
}

impl FemmeApp {
    /// The chat the centre shows and those beside it, as the docked tiles see them.
    fn chats_on_screen(&self, cx: &App) -> (Option<Sid>, Vec<Sid>) {
        match self.centre_now(cx) {
            Centre::Org => (None, Vec::new()),
            Centre::Transcript(sid) => (Some(sid), self.split_sids()),
            _ => (None, self.split_sids()),
        }
    }

    /// Before the centre is measured: folds the sidebar for the wide layout, or gives it back.
    pub(super) fn fold_for_code(&mut self, cx: &mut Context<Self>) {
        let (shown, splits) = self.chats_on_screen(cx);
        let dock = self.code.read(cx);
        let wide = dock.is_wide(dock.chosen(shown, &splits), cx);
        let (next, act) = fold(self.code_fold, wide, self.sidebar.read(cx).collapsed());
        self.code_fold = next;
        if let Some(collapsed) = act {
            self.sidebar
                .update(cx, |s, cx| s.set_collapsed(collapsed, cx));
        }
    }

    /// After the picture's tile was laid out: decides whether the code is on screen in this frame.
    pub(super) fn lay_out_code(
        &mut self,
        room: Room,
        shown: Option<Sid>,
        splits: &[Sid],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut beside: Vec<_> = self.splits.iter().map(|s| (s.view(), s.sid)).collect();
        // The words of a page are its chat's.
        let pages = [super::dock::page(cx), Lightbox::page_on(cx)];
        let pages = pages.into_iter().flatten();
        beside.extend(pages.filter_map(|p| Some((p.entity_id(), p.read(cx).sid()?))));
        names::on_screen(self.shown.sid, beside, cx);
        let covered = self.dock.read(cx).is_visible();
        let held = self.code_panel(cx);
        self.code
            .update(cx, |d, cx| d.lay_out(room, shown, splits, covered, cx));
        // A panel that left the screen with the keyboard gives it back to the centre.
        let gone = held.filter(|p| self.code_panel(cx).as_ref() != Some(p));
        if gone.is_some_and(|p| p.read(cx).has_keyboard(window, cx)) {
            self.land_focus(window, cx);
        }
    }

    /// The panel on screen.
    fn code_panel(&self, cx: &App) -> Option<Entity<Panel>> {
        let dock = self.code.read(cx);
        dock.on
            .and_then(|s| dock.codes.get(&s))
            .map(|c| c.panel.clone())
    }

    /// Whether the centre holds the code beside the chats, with the sidebar as it is or folded.
    fn code_fits(&self, folded: bool, window: &Window, cx: &App) -> bool {
        let column = match folded {
            true => sidebar::STRIP,
            false => f32::from(self.sidebar.read(cx).width()),
        };
        let (left, right) = span(f32::from(window.viewport_size().width), column);
        let room = Room {
            centre: right - left,
            right,
            splits: self.splits.len(),
        };
        room.holds()
    }

    /// The strip's button and its keys: the code of the chat on show opens, or closes.
    pub(super) fn toggle_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (shown, _) = self.chats_on_screen(cx);
        let Some(sid) = shown else {
            return self.say("open a chat first: the code stands beside it", cx);
        };
        if self.code.read(cx).on == Some(sid) {
            return self.code.update(cx, |d, cx| d.close(sid, cx));
        }
        crate::usage::used("code: open", cx);
        if let Some(panel) = self.open_code(sid, window, cx) {
            panel.update(cx, |p, cx| p.take_keyboard(window, cx));
        }
    }

    /// Opens the code of `sid`, in the wide layout when there is no room otherwise.
    fn open_code(
        &mut self,
        sid: Sid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Panel>> {
        let wide = !self.code_fits(false, window, cx);
        if wide && !self.code_fits(true, window, cx) {
            self.say(NARROW, cx);
            return None;
        }
        // The user asked for the code: a picture in its place goes.
        self.dock.update(cx, |d, cx| d.leave(cx));
        let panel = self.code.update(cx, |d, cx| d.open(sid, cx));
        if wide {
            panel.update(cx, |p, cx| p.set_wide(true, cx));
        }
        cx.notify();
        Some(panel)
    }

    pub(super) fn on_code(&mut self, ev: &Asks, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            Asks::Message(sid, text) => self.code_message(*sid, text, window, cx),
            Asks::Wide(sid) => {
                let panel = self.code.update(cx, |d, cx| d.panel(*sid, cx));
                let wide = !panel.read(cx).is_wide();
                // Without the fold the code would have no room and be gone.
                let column = sidebar::WIDTH;
                let (left, right) = span(f32::from(window.viewport_size().width), column);
                if !wide && self.code_fold == Some(Fold::Ours) && !fits(right - left) {
                    return self.say("the window is too narrow for the code and the sidebar", cx);
                }
                if wide {
                    crate::usage::used("code: coding mode", cx);
                }
                panel.update(cx, |p, cx| p.set_wide(wide, cx));
                cx.notify();
            }
            Asks::Edits => self.diffs.update(cx, |d, cx| d.open(cx)),
            Asks::Word(view, word) => {
                let Some(sid) = self.chat_of(*view, cx) else {
                    return;
                };
                match reader::named(word) {
                    // A document is read as one, in a repository too.
                    Some(wanted) => match reader::of_view(*view, cx) {
                        Some(page) => page.update(cx, |p, cx| p.turn_to(wanted, cx)),
                        None => reader::open(sid, wanted, cx),
                    },
                    None => self.code_at(sid, word, window, cx),
                }
            }
            Asks::Code(sid, path) => {
                Lightbox::put_away(window, cx);
                self.code_at(*sid, path, window, cx);
            }
            Asks::File(view, address) => self.follow(*view, address, window, cx),
        }
    }

    /// The chat whose text the view `view` draws.
    fn chat_of(&self, view: EntityId, cx: &App) -> Option<Sid> {
        let page = reader::of_view(view, cx).and_then(|p| p.read(cx).sid());
        let split = || self.splits.iter().find(|s| s.shows(view)).map(|s| s.sid);
        page.or_else(split).or(self.shown.sid)
    }

    /// The code of `sid` opens at the file or commit `word`.
    fn code_at(&mut self, sid: Sid, word: &str, window: &mut Window, cx: &mut Context<Self>) {
        crate::usage::used("code: open from a message", cx);
        if let Some(panel) = self.open_code(sid, window, cx) {
            panel.update(cx, |p, cx| p.find(word, cx));
        }
    }

    /// A link to a file was clicked. In a page it is followed there. From a chat, source that one of
    /// its repositories has opens the code, and every other file a page.
    fn follow(
        &mut self,
        view: EntityId,
        written: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(page) = reader::of_view(view, cx) {
            return page.update(cx, |p, cx| p.follow(written, cx));
        }
        let Some(sid) = self.chat_of(view, cx) else {
            return;
        };
        let folder = self.net.as_ref().and_then(|net| {
            let sessions = &net.read(cx).model.sessions;
            sessions.get(&sid).map(|s| s.cwd.clone())
        });
        let Some(wanted) = reader::linked(written, &folder.unwrap_or_default()) else {
            return;
        };
        if Kind::of(&wanted.address.path) != Kind::Code {
            return reader::open(sid, wanted, cx);
        }
        let query = format!("/api/code/find?sid={sid}&text={}", escaped(written));
        let said = self.code.read(cx).wire.clone().get(sid, query, cx);
        let written = written.to_owned();
        self.following = Some(cx.spawn_in(window, async move |this, cx| {
            let found = answer::<Found>(said.await);
            this.update_in(cx, |t, window, cx| match found {
                Ok(Found::File { .. }) => t.code_at(sid, &written, window, cx),
                _ => reader::open(sid, wanted, cx),
            })
            .ok();
        }));
    }

    /// The comments, as one message, into the box of the chat they were written beside. The user
    /// reads it over and sends it.
    fn code_message(&mut self, sid: Sid, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        crate::usage::used("code: comments to the chat", cx);
        let split = self.splits.iter().find(|s| s.sid == sid);
        let composer = split.map_or(&self.composer, |s| s.composer()).clone();
        composer.update(cx, |c, cx| c.add_text(sid, text, window, cx));
        if split.is_none() {
            self.land_focus(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use femme_proto::Id;
    use gpui::TestAppContext;

    use super::*;

    #[test]
    fn the_panel_opened_last_goes_first_while_its_chat_is_there() {
        let [a, b, c] = [1, 2, 3].map(Id);
        let open = [a, b];
        assert_eq!(chosen(&open, Some(b), Some(a), &[b]), Some(b));
        assert_eq!(chosen(&open, Some(b), Some(a), &[]), Some(a));
        assert_eq!(chosen(&open, None, Some(c), &[b, a]), Some(b));
        assert_eq!(chosen(&open, Some(a), Some(c), &[]), None);
        assert_eq!(chosen(&[], Some(a), Some(a), &[]), None);
    }

    #[gpui::test]
    fn a_link_opens_after_one_click_and_not_after_two(cx: &mut TestAppContext) {
        let opened = Rc::new(RefCell::new(Vec::new()));
        let dock = cx.update(|cx| install(Wire::Nobody, cx));
        let opens = opened.clone();
        let _sub = cx.update(|cx| {
            cx.subscribe(&dock, move |_, ev: &Asks, _| {
                if let Asks::Word(_, word) = ev {
                    opens.borrow_mut().push(word.clone());
                }
            })
        });
        let click = |cx: &mut TestAppContext, word: &str, ctrl: bool| {
            cx.update(|cx| clicked(dock.entity_id(), word, ctrl, cx));
            cx.run_until_parked();
        };
        let wait = |cx: &mut TestAppContext| {
            cx.executor().advance_clock(DOUBLE);
            cx.run_until_parked();
        };
        click(cx, "a.rs", false);
        assert!(opened.borrow().is_empty());
        cx.update(unclick);
        wait(cx);
        assert!(opened.borrow().is_empty(), "the word was selected");
        click(cx, "b.rs", false);
        wait(cx);
        click(cx, "c.rs", true);
        assert_eq!(*opened.borrow(), ["b.rs", "c.rs"]);
        wait(cx);
        assert_eq!(opened.borrow().len(), 2);
    }

    #[test]
    fn the_wide_layout_takes_most_of_the_room_and_leaves_the_chat_its_own() {
        assert_eq!(width(None, true, 2000.), 1200.);
        assert_eq!(width(None, false, 2000.), half(2000.));
        assert_eq!(width(Some(700.), true, 2000.), 700.);
        // the chat keeps its least width
        assert_eq!(width(None, true, 1000.), clamp(600., 1000.));
        assert!(width(Some(5000.), true, 1500.) <= 1500. - 480.);
    }

    #[test]
    fn the_sidebar_comes_back_only_when_it_was_folded_for_the_code() {
        use Fold::*;
        assert_eq!(fold(None, false, false), (None, None));
        assert_eq!(fold(None, true, false), (Some(Ours), Some(true)));
        assert_eq!(fold(Some(Ours), true, true), (Some(Ours), None));
        assert_eq!(fold(Some(Ours), false, true), (None, Some(false)));
        // folded by the user before: it stays folded
        assert_eq!(fold(None, true, true), (Some(Theirs), None));
        assert_eq!(fold(Some(Theirs), false, true), (None, None));
        // unfolded by the user meanwhile: neither folded again nor touched after
        assert_eq!(fold(Some(Ours), true, false), (Some(Ours), None));
        assert_eq!(fold(Some(Ours), false, false), (None, None));
    }
}
