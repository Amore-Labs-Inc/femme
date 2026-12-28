//! The notes button of the right strip and its panel: what is on show, and the traffic with the daemon.
//! [`super::view`] draws it.
//!
//! While the panel is open one request is held at the daemon, which answers it when any note changes, here
//! or on the phone. A change made here goes into the [`Outbox`] and its file with the letter that made it,
//! and is sent when the typing pauses.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use femme_client::Event;
use femme_proto::rpc::{Req, Resp};
use femme_proto::Sid;
use gpui::{
    px, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, Pixels,
    Subscription, Task, Window,
};
use gpui_component::input::{InputEvent, InputState};

use super::editor::{Changed, NoteEditor, Press};
use super::model::{self, Head, List, Note, Place, To, Trouble};
use super::outbox::{Base, Came, Outbox};
use crate::net::{BoxId, ClientEvent, Net};

/// How long after the last letter a note is sent.
const PAUSE: Duration = Duration::from_millis(400);
/// How long until what failed is tried again: twice as long each time, up to the second. A daemon from
/// before notes fails every time, and a link that comes back says so itself.
const AGAIN: Duration = Duration::from_secs(4);
const AGAIN_MAX: Duration = Duration::from_secs(60);
/// How long a list stands before the daemon is asked to hold the next one. A request it holds cannot be
/// taken back, and a connection has 64: going through chats or typing a search must not leave one each.
const REST: Duration = Duration::from_secs(1);
/// How long the list says that a text was put away.
const SAID: Duration = Duration::from_secs(8);
/// How long a search waits for the next letter.
const SEARCH: Duration = Duration::from_millis(150);

const CHANGED: &str = "not deleted: it was changed on another device just now";

/// Go to this chat.
#[derive(Clone, Copy, Debug)]
pub struct OpenChat(pub Sid);

/// The panel closed with the keyboard in it: somebody else has to take it.
#[derive(Clone, Copy, Debug)]
pub struct Closed;

/// Who answers.
pub enum Wire {
    Nobody,
    Net(Entity<Net>),
    #[cfg(test)]
    Fake(Rc<dyn Fn(Req) -> Option<Result<Resp, String>>>),
}

/// The note on show.
pub(super) struct Open {
    pub id: String,
    pub to: To,
    pub local: bool,
    /// What the daemon has of it. `None`: nothing yet.
    pub base: Option<Base>,
    /// Its text is on the way.
    pub loading: bool,
    /// The scope it is in, once the daemon has said it.
    pub scope: String,
    /// The note that has what was typed before the text of this one came: if that never does, the words
    /// stand on their own.
    early: Option<String>,
    /// Its text came while an input method was at work, and was not taken: it is asked for again.
    missed: bool,
}

/// A note that was just deleted.
pub(super) struct Gone {
    pub id: String,
    pub title: String,
    pub local: bool,
    /// On another device.
    pub elsewhere: bool,
}

pub struct Notes {
    wire: Wire,
    out: Outbox,
    pub(super) shown: bool,
    /// The chat or pair in the window's centre.
    here: Option<Place>,
    /// All Notes, not this chat's.
    pub(super) all: bool,
    /// Of those, the ones deleted lately.
    old: bool,
    pub(super) list: Option<List>,
    /// Why there is no list, or an old one.
    pub(super) trouble: Option<Trouble>,
    pub(super) note: Option<Open>,
    /// Why what was typed into a note is not at the daemon yet, by the note's id.
    unsaved: BTreeMap<String, String>,
    /// What else went wrong, until something else is on show.
    pub(super) notice: Option<String>,
    /// Why the file does not have what waits either.
    disk: Option<String>,
    pub(super) gone: Option<Gone>,
    /// While the list says that a text typed over whole is under the deleted ones.
    pub(super) put_away: Option<Task<()>>,
    /// This chat's list has been looked at: an empty one opened a new note, once.
    greeted: bool,
    pub(super) editor: Option<Entity<NoteEditor>>,
    pub(super) search: Option<Entity<InputState>>,
    pub(super) focus: FocusHandle,
    pub(super) width: Pixels,
    pub(super) button: Rc<Cell<Bounds<Pixels>>>,
    watch: Option<Task<()>>,
    pause: Option<Task<()>>,
    retry: Option<Task<()>>,
    /// How long the next retry waits.
    again: Duration,
    looking: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<OpenChat> for Notes {}
impl EventEmitter<Closed> for Notes {}

/// Where what waits is kept between runs.
fn unsaved_file() -> Option<std::path::PathBuf> {
    if cfg!(test) {
        return None;
    }
    let drafts = crate::composer::disk::default_dir()?;
    Some(drafts.parent()?.join("notes-unsaved.json"))
}

impl Notes {
    pub fn new(wire: Wire, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::over(wire, unsaved_file(), window, cx)
    }

    /// [`Notes::new`] with what waits kept in `file`.
    fn over(
        wire: Wire,
        file: Option<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = cx.weak_entity();
        let mut subs = vec![
            cx.intercept_keystrokes(move |ev, window, cx| {
                if ev.keystroke.key != "escape" || ev.keystroke.modifiers.modified() {
                    return;
                }
                this.update(cx, |t, cx| {
                    if t.shown && t.focus.contains_focused(window, cx) {
                        t.escape(window, cx);
                        cx.stop_propagation();
                    }
                })
                .ok();
            }),
            cx.on_app_quit(|t: &mut Notes, _| {
                t.keep();
                async {}
            }),
            // The same when the panel goes with its window: should the last write have failed, once more.
            cx.on_release(|t: &mut Notes, _| t.keep()),
        ];
        if let Wire::Net(net) = &wire {
            subs.push(
                cx.subscribe_in(net, window, |t, _, ev: &ClientEvent, window, cx| {
                    if matches!(ev.0, Event::Connected { .. }) {
                        t.linked(window, cx);
                    }
                }),
            );
        }
        let mut notes = Notes {
            wire,
            out: Outbox::open(file),
            shown: false,
            here: None,
            all: false,
            old: false,
            list: None,
            trouble: None,
            note: None,
            unsaved: BTreeMap::new(),
            notice: None,
            disk: None,
            gone: None,
            put_away: None,
            greeted: false,
            editor: None,
            search: None,
            focus: cx.focus_handle(),
            width: px(430.),
            button: Rc::new(Cell::new(Bounds::default())),
            watch: None,
            pause: None,
            retry: None,
            again: AGAIN,
            looking: None,
            _subs: subs,
        };
        // What the last run could not send.
        if !notes.out.ids().is_empty() {
            notes.try_again(window, cx);
        }
        notes
    }

    /// What the list on show is of.
    pub(super) fn place(&self) -> Place {
        match &self.here {
            Some(here) if !self.all => here.clone(),
            _ if self.old => Place::Deleted,
            _ => Place::All,
        }
    }

    /// Whether there is a chat (or pair) whose notes could be on show.
    pub(super) fn has_here(&self) -> bool {
        self.here.is_some()
    }

    /// Another chat, or none, is in the window's centre.
    pub fn on_show(&mut self, here: Option<Place>, window: &mut Window, cx: &mut Context<Self>) {
        if here == self.here {
            return;
        }
        self.here = here;
        // In All Notes one looks through the notes of many chats: going to one leaves them open.
        if self.all && self.here.is_some() {
            return;
        }
        self.leave(window, cx);
        self.turn(false, window, cx);
    }

    pub fn is_shown(&self) -> bool {
        self.shown
    }

    pub(super) fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown {
            return self.close(window, cx);
        }
        crate::usage::used("notes panel", cx);
        self.shown = true;
        self.ensure_fields(window, cx);
        self.focus_in(window, cx);
        self.watch(window, cx);
        cx.notify();
    }

    pub(super) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shown {
            return;
        }
        self.leave(window, cx);
        let had = self.focus.contains_focused(window, cx);
        self.shown = false;
        self.watch = None;
        self.gone = None;
        self.notice = None;
        // The deleted ones must not stand as All Notes when it opens again.
        if std::mem::take(&mut self.old) {
            self.list = None;
        }
        self.greeted = false;
        if had {
            cx.emit(Closed);
        }
        cx.notify();
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let alone = self.shelf(cx).is_none_or(|l| {
            let theirs = l.manager.as_ref().map_or(0, |m| m.notes.len());
            l.notes.is_empty() && theirs == 0
        });
        match self.note {
            None if self.old => self.turn_old(false, window, cx),
            Some(_) if !(alone && self.is_blank(cx)) => self.back(window, cx),
            _ => self.close(window, cx),
        }
    }

    fn ensure_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_some() {
            return;
        }
        let editor = cx.new(|cx| NoteEditor::new(window, cx));
        self._subs.push(
            cx.subscribe_in(&editor, window, |t, _, _: &Changed, window, cx| {
                t.typed(window, cx)
            }),
        );
        self.editor = Some(editor);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("search all notes…"));
        self._subs.push(
            cx.subscribe_in(&search, window, |t, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::Change) {
                    t.looking = Some(cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(SEARCH).await;
                        this.update_in(cx, |t, window, cx| t.watch(window, cx)).ok();
                    }));
                }
            }),
        );
        self.search = Some(search);
    }

    /// The keyboard goes to what one would type into.
    fn focus_in(&self, window: &mut Window, cx: &mut Context<Self>) {
        let own = match (&self.note, &self.editor, &self.search) {
            (Some(_), Some(editor), _) => editor.focus_handle(cx),
            (None, _, Some(search)) if self.place().is_all() => search.focus_handle(cx),
            _ => self.focus.clone(),
        };
        window.focus(&own, cx);
    }

    /// The same, if the keyboard is in the panel: another chat's box is not robbed of it.
    fn keep_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus.contains_focused(window, cx) {
            self.focus_in(window, cx);
        }
    }

    /// All Notes, or this chat's.
    pub(super) fn turn(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.all = all;
        self.old = false;
        self.fresh(window, cx);
    }

    /// From All Notes to those deleted lately, or back.
    pub(super) fn turn_old(&mut self, old: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.old = old;
        self.fresh(window, cx);
    }

    pub(super) fn is_old(&self) -> bool {
        self.place() == Place::Deleted
    }

    /// Another list is on show.
    fn fresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list = None;
        self.gone = None;
        self.notice = None;
        self.greeted = false;
        if self.shown {
            self.leave(window, cx);
            self.keep_focus(window, cx);
            self.watch(window, cx);
        }
        cx.notify();
    }

    fn searched(&self, cx: &Context<Self>) -> String {
        match &self.search {
            Some(s) if self.place().is_all() => s.read(cx).value().trim().to_owned(),
            _ => String::new(),
        }
    }

    /// Whether the notes of `place` are with the daemon on this machine.
    fn is_local(&self, place: &Place, cx: &Context<Self>) -> bool {
        match (&self.wire, place) {
            (Wire::Net(net), Place::Chat(sid)) => net.read(cx).model.is_local(*sid),
            _ => false,
        }
    }

    fn send(&self, req: Req, local: bool, cx: &mut Context<Self>) -> Task<Result<Resp, String>> {
        match &self.wire {
            Wire::Nobody => Task::ready(Err("no daemon connection".into())),
            Wire::Net(net) => {
                let to = if local { BoxId::Local } else { BoxId::Remote };
                net.update(cx, |n, cx| n.try_run_on(to, req, cx))
            }
            #[cfg(test)]
            Wire::Fake(fake) => match fake(req) {
                Some(answer) => Task::ready(answer),
                None => cx.spawn(async |_, _| std::future::pending().await),
            },
        }
    }

    /// The link to a daemon is back.
    fn linked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.again = AGAIN;
        if !self.out.ids().is_empty() {
            self.flush(window, cx);
        }
        self.watch(window, cx);
    }

    /// Asks for the list on show, and again each time it is news.
    pub(super) fn watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shown {
            return;
        }
        let (place, search) = (self.place(), self.searched(cx));
        let local = self.is_local(&place, cx);
        self.watch = Some(cx.spawn_in(window, async move |this, cx| {
            let mut since = None;
            let mut again = AGAIN;
            loop {
                if since.is_some() {
                    cx.background_executor().timer(REST).await;
                }
                let sent = this.update(cx, |t, cx| t.send(place.ask(&search, since), local, cx));
                let Ok(sent) = sent else { return };
                let list = model::list_of(sent.await);
                since = list.as_ref().ok().map(|l| l.rev);
                if this
                    .update_in(cx, |t, window, cx| t.came(list, window, cx))
                    .is_err()
                {
                    return;
                }
                if since.is_none() {
                    cx.background_executor().timer(again).await;
                    again = (again * 2).min(AGAIN_MAX);
                } else {
                    again = AGAIN;
                }
            }
        }));
    }

    fn came(&mut self, list: Result<List, Trouble>, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let list = match list {
            Ok(list) => list,
            Err(why) => {
                self.trouble = Some(why);
                return;
            }
        };
        self.trouble = None;
        let first = !std::mem::replace(&mut self.greeted, true);
        self.follow(&list, window, cx);
        // Deleted on another device, and brought back since.
        let back = |g: &mut Gone| g.elsewhere && list.head(&g.id).is_some();
        if !self.old {
            self.gone.take_if(back);
        }
        self.list = Some(list);
        let empty = self.shelf(cx).is_none_or(|l| l.notes.is_empty());
        // A chat without a note opens on a new one: it is made with its first letter.
        if first && empty && !self.all && self.note.is_none() {
            self.start(None, window, cx);
        }
    }

    /// The list on show, with the notes that were made here and are not at the daemon yet. Without an
    /// answer from it, those alone.
    pub(super) fn shelf(&self, cx: &Context<Self>) -> Option<List> {
        let mut list = match &self.list {
            Some(list) => list.clone(),
            None => {
                self.trouble.as_ref()?;
                List {
                    scope: self.place().key(),
                    ..List::default()
                }
            }
        };
        if self.is_old() {
            return Some(list);
        }
        for id in self.out.binned() {
            list.cut(id);
        }
        // What a search finds, the daemon says.
        if !self.searched(cx).is_empty() {
            return Some(list);
        }
        let here = self.place().key();
        for (id, d) in self.out.unmade() {
            if list.head(id).is_none() {
                // A manager's chat has the manager's notes: the daemon says so, the draft names the chat.
                let scope = match d.to.key() {
                    key if key == here => list.scope.clone(),
                    key => key,
                };
                list.put(Head {
                    id: id.clone(),
                    scope,
                    title: super::text::title(&d.text),
                    snippet: super::text::snippet(&d.text),
                    ..Head::default()
                });
            }
        }
        Some(list)
    }

    /// Whether the note on show is another one by now.
    fn follow(&mut self, list: &List, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.note else { return };
        let Some(base) = &open.base else { return };
        // What is typed here is sent, and merged there.
        if open.loading || self.out.get(&open.id).is_some() {
            return;
        }
        let news = match list.head(&open.id) {
            Some(head) => head.rev > base.rev,
            None => list.rev > base.rev,
        };
        if news {
            let (id, local) = (open.id.clone(), open.local);
            self.fetch(id, local, window, cx);
        }
    }

    /// Asks for the text of the note on show.
    fn fetch(&mut self, id: String, local: bool, window: &mut Window, cx: &mut Context<Self>) {
        let sent = self.send(model::read(&id), local, cx);
        cx.spawn_in(window, async move |this, cx| {
            let note = model::note_of(sent.await);
            this.update_in(cx, |t, window, cx| t.fetched(&id, note, window, cx))
                .ok();
        })
        .detach();
    }

    fn fetched(
        &mut self,
        id: &str,
        note: Result<Note, Trouble>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let typed = self.out.get(id).is_some();
        let composing = self.is_composing(cx);
        let Some(open) = self.note.as_mut().filter(|o| o.id == id) else {
            return;
        };
        if composing && note.is_ok() {
            open.missed = true;
            return;
        }
        let note = match note {
            Ok(note) => note,
            Err(why) => {
                if open.loading {
                    self.leave(window, cx);
                    self.trouble = Some(why);
                    self.keep_focus(window, cx);
                }
                return;
            }
        };
        let base = open.base.as_ref().map_or(0, |b| b.rev);
        if note.head.rev < base {
            // An answer that was overtaken by a save.
            return;
        }
        if note.head.deleted.is_some() && !typed {
            self.gone = Some(Gone {
                id: id.to_owned(),
                title: note.head.title,
                local: open.local,
                elsewhere: true,
            });
            self.leave_as_is(window, cx);
            return self.keep_focus(window, cx);
        }
        let first = std::mem::take(&mut open.loading);
        open.scope = note.head.scope.clone();
        if typed {
            return;
        }
        open.base = Some(Base::of(&note));
        if let Some(early) = open.early.take() {
            self.out.forget(&early);
        }
        if let Some(editor) = &self.editor {
            editor.update(cx, |e, cx| {
                if !first {
                    return e.take(&note.body, cx);
                }
                // Typed while the text was on its way: the caret stands at its end, so there it goes.
                let early = e.text().to_owned();
                e.open(&note.body, cx);
                if !early.is_empty() {
                    e.add(&early, cx);
                }
            });
        }
        if first {
            self.keep_focus(window, cx);
        }
    }

    /// A new note, in `to` or where the list on show is of.
    pub(super) fn start(&mut self, to: Option<To>, window: &mut Window, cx: &mut Context<Self>) {
        let here = || self.here.as_ref().and_then(Place::to);
        let Some(to) = to.or_else(|| self.place().to()).or_else(here) else {
            return;
        };
        self.leave(window, cx);
        let local = !self.all && self.is_local(&self.place(), cx);
        self.gone = None;
        self.notice = None;
        self.note = Some(Open {
            id: ulid::Ulid::generate().to_string(),
            to,
            local,
            base: None,
            loading: false,
            scope: String::new(),
            early: None,
            missed: false,
        });
        if let Some(editor) = &self.editor {
            editor.update(cx, |e, cx| e.open("", cx));
        }
        self.keep_focus(window, cx);
        cx.notify();
    }

    /// Opens note `id` of `scope`.
    pub(super) fn show(
        &mut self,
        id: &str,
        scope: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave(window, cx);
        self.gone = None;
        self.notice = None;
        self.out.spare(id);
        self.keep();
        let local = !self.all && self.is_local(&self.place(), cx);
        let waiting = self.out.get(id).cloned();
        self.note = Some(Open {
            id: id.to_owned(),
            to: To::Scope(scope.to_owned()),
            local: waiting.as_ref().map_or(local, |d| d.local),
            base: waiting.as_ref().and_then(|d| d.base.clone()),
            loading: waiting.is_none(),
            scope: scope.to_owned(),
            early: None,
            missed: false,
        });
        if let Some(editor) = &self.editor {
            let text = waiting.as_ref().map_or("", |d| &d.text);
            editor.update(cx, |e, cx| e.open(text, cx));
        }
        if waiting.is_none() {
            self.fetch(id.to_owned(), local, window, cx);
        }
        self.focus_in(window, cx);
        cx.notify();
    }

    fn is_blank(&self, cx: &Context<Self>) -> bool {
        let text = self.editor.as_ref().map(|e| e.read(cx).text());
        text.is_none_or(|t| t.trim().is_empty())
    }

    /// The note on show is left: what was typed is sent, and one with nothing in it goes.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish(window, cx);
        let known = |o: &Open| o.base.is_some() || self.out.get(&o.id).is_some();
        let empty = self.note.as_ref().is_some_and(|o| known(o) && !o.loading) && self.is_blank(cx);
        match self.note.take_if(|_| empty) {
            Some(open) => {
                if let Some(words) = self.out.words(&open.id) {
                    self.gone = Some(Gone {
                        id: open.id.clone(),
                        title: super::text::title(words),
                        local: open.local,
                        elsewhere: false,
                    });
                }
                self.drop_note(open, window, cx)
            }
            None => self.leave_as_is(window, cx),
        }
    }

    fn is_composing(&self, cx: &Context<Self>) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|e| e.read(cx).is_composing())
    }

    /// What an input method has so far is what was typed.
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref().filter(|_| self.note.is_some()) else {
            return;
        };
        if editor.update(cx, |e, _| e.finish()) {
            self.typed(window, cx);
        }
    }

    /// The note on show is left, whatever is in it.
    fn leave_as_is(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.note.take() else { return };
        self.left(&open.id, window, cx);
        if let Some(early) = &open.early {
            self.out.hold(early, false);
            if self.out.words(early).is_some() {
                self.out.bin(early);
            }
        }
        self.flush(window, cx);
    }

    /// From a note to the list.
    pub(super) fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(window, cx);
        self.keep_focus(window, cx);
        cx.notify();
    }

    /// A button under the note.
    pub(super) fn press(&mut self, press: Press, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else { return };
        window.focus(&editor.focus_handle(cx), cx);
        editor.update(cx, |e, cx| e.press(press, cx));
    }

    /// The note on show was changed here.
    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(open), Some(editor)) = (&mut self.note, &self.editor) else {
            return;
        };
        let over = editor.update(cx, |e, _| e.typed_over());
        let text = editor.read(cx).text();
        if open.loading {
            let new = || ulid::Ulid::generate().to_string();
            let early = open.early.get_or_insert_with(new);
            self.out.write(early, &open.to, open.local, None, text);
            self.out.hold(early, true);
            if std::mem::take(&mut open.missed) {
                let (id, local) = (open.id.clone(), open.local);
                self.fetch(id, local, window, cx);
            }
            return self.keep();
        }
        // Emptied before, in whatever way: what is typed now is typed over all it had.
        let had = self.out.cleared(&open.id).map(str::to_owned);
        self.out
            .write(&open.id, &open.to, open.local, open.base.as_ref(), text);
        if let Some(old) = had.or(over).filter(|_| !text.trim().is_empty()) {
            let new = ulid::Ulid::generate().to_string();
            let to = (&open.to, open.local);
            self.out.typed_over(&open.id, new, to, old, text);
        }
        // With something to save, the answer to that has the other words.
        if std::mem::take(&mut open.missed) && self.out.get(&open.id).is_none() {
            let (id, local) = (open.id.clone(), open.local);
            self.fetch(id, local, window, cx);
        }
        // At once, not with the pause: a window that is closed takes the panel with it before anything
        // is asked to save.
        self.keep();
        self.pause = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            this.update_in(cx, |t, window, cx| t.flush(window, cx)).ok();
        }));
        cx.notify();
    }

    fn keep(&mut self) {
        let kept = self.out.keep();
        if let Err(e) = &kept {
            eprintln!("femme-desktop: unsaved notes not saved: {e}");
        }
        self.disk = kept.err().map(|e| e.to_string());
    }

    /// What is wrong with the saving of `id`.
    pub(super) fn wrong(&self, id: &str) -> Option<String> {
        let waits = self.out.get(id).is_some();
        match (&self.disk, self.unsaved.get(id)) {
            (Some(why), _) if waits => Some(format!("not sent, and not on this disk: {why}")),
            (_, Some(why)) if waits => Some(format!("kept here, not sent yet: {why}")),
            _ => None,
        }
    }

    /// The same for all that wait, each by its title.
    pub(super) fn wrongs(&self) -> Vec<String> {
        let of = |id: String| {
            let title = match super::text::title(&self.out.get(&id)?.text) {
                t if t.is_empty() => "a note".to_owned(),
                t => format!("“{t}”"),
            };
            Some(format!("{title}: {}", self.wrong(&id)?))
        };
        let binned: Vec<_> = self.out.binned().cloned().collect();
        let ids = self.out.ids().into_iter();
        ids.filter(|id| !binned.contains(id))
            .filter_map(of)
            .collect()
    }

    /// Sends what waits.
    fn flush(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pause = None;
        for id in self.out.ids() {
            self.post(id, window, cx);
        }
        self.keep();
    }

    fn post(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(local) = self.out.get(&id).map(|d| d.local) else {
            return;
        };
        let Some(req) = self.out.next(&id) else {
            return;
        };
        let sent = self.send(req, local, cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = model::note_of(sent.await);
            this.update_in(cx, |t, window, cx| t.answered(id, answer, window, cx))
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn answered(
        &mut self,
        id: String,
        answer: Result<Note, Trouble>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let was = self.out.get(&id).map(|d| d.text.clone());
        match self.out.answered(&id, answer) {
            Came::Saved(note) => {
                self.sent(&id);
                self.settle(*note, was, cx);
            }
            Came::Bin(note, local) => {
                self.sent(&id);
                if note.head.deleted.is_none() {
                    self.delete(id, note.head.rev, local, window, cx);
                }
            }
            Came::Kept(note) => {
                self.sent(&id);
                self.gone = None;
                self.notice = Some(CHANGED.into());
                self.put(note.head);
            }
            Came::More => {
                self.sent(&id);
                self.post(id, window, cx);
            }
            Came::Not(_, false) if self.give_up(&id, window, cx) => {}
            Came::Not(why, may_pass) => {
                self.unsaved.insert(id, why);
                if may_pass {
                    self.try_again(window, cx);
                }
            }
        }
        self.keep();
    }

    /// The list says it at once, not when its own answer is here.
    fn put(&mut self, head: Head) {
        if let Some(list) = self.list.as_mut().filter(|_| !self.old) {
            list.put(head);
        }
    }

    /// A call for `id` got through.
    fn sent(&mut self, id: &str) {
        self.unsaved.remove(id);
        self.again = AGAIN;
    }

    fn try_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wait = self.again;
        self.retry = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update_in(cx, |t, window, cx| {
                t.again = (wait * 2).min(AGAIN_MAX);
                t.flush(window, cx)
            })
            .ok();
        }));
    }

    /// The daemon has all that was typed into `note`: `was`.
    fn settle(&mut self, note: Note, was: Option<String>, cx: &mut Context<Self>) {
        let id = note.head.id.clone();
        let composing = self.is_composing(cx);
        if let Some(open) = self.note.as_mut().filter(|o| o.id == id) {
            let was = was.filter(|was| composing && *was != note.body);
            if let Some(text) = was {
                // Somebody else's words came with it, and cannot go into the text now. What is composed is
                // typed over what was sent; with an old rev the next save is merged.
                open.base = Some(Base { text, rev: 0 });
                open.missed = true;
                return self.put(note.head);
            }
            open.base = Some(Base::of(&note));
            open.scope = note.head.scope.clone();
            if let Some(editor) = &self.editor {
                // Somebody else's words came with it.
                if !composing && editor.read(cx).text() != note.body {
                    editor.update(cx, |e, cx| e.take(&note.body, cx));
                }
            }
        }
        self.put(note.head);
    }

    /// The bin over the note on show.
    pub(super) fn bin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.note.as_ref().is_some_and(|o| o.loading) {
            // Nobody has seen yet what it says.
            return self.back(window, cx);
        }
        self.finish(window, cx);
        let Some(open) = self.note.take() else { return };
        let text = self.editor.as_ref().map(|e| e.read(cx).text().to_owned());
        let words = self.out.words(&open.id).map(str::to_owned).or(text);
        let title = super::text::title(&words.unwrap_or_default());
        if open.base.is_some() || self.out.get(&open.id).is_some() {
            self.gone = Some(Gone {
                id: open.id.clone(),
                title,
                local: open.local,
                elsewhere: false,
            });
            self.drop_note(open, window, cx);
        }
        self.keep_focus(window, cx);
        cx.notify();
    }

    /// Whether `id` is binned with words the daemon does not take. Then it goes without them.
    fn give_up(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((rev, local)) = self.out.given_up(id) else {
            return false;
        };
        self.unsaved.remove(id);
        if let Some(rev) = rev {
            self.delete(id.to_owned(), rev, local, window, cx);
        }
        true
    }

    /// Deletes `open`: at once, or when what was typed last is there (so that it can be brought back).
    fn drop_note(&mut self, open: Open, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(list) = &mut self.list {
            list.cut(&open.id);
        }
        let waits = self.out.bin(&open.id);
        self.left(&open.id, window, cx);
        if waits {
            self.give_up(&open.id, window, cx);
            self.flush(window, cx);
        } else if let Some(base) = open.base {
            self.delete(open.id, base.rev, open.local, window, cx);
            self.flush(window, cx);
        }
    }

    fn left(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.out.left(id) {
            self.put_away = Some(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(SAID).await;
                this.update(cx, |t, cx| {
                    t.put_away = None;
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    fn delete(
        &mut self,
        id: String,
        rev: u64,
        local: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sent = self.send(model::delete(&id, rev), local, cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = model::note_of(sent.await);
            this.update_in(cx, |t, window, cx| {
                if t.out.is_put_away(&id) {
                    match answer {
                        Err(Trouble::Lost(_)) => t.try_again(window, cx),
                        Err(Trouble::No(500.., _)) => t.try_again(window, cx),
                        _ => t.out.forget(&id),
                    }
                    t.keep();
                } else if let Err(why) = answer {
                    // It stays: changed on another device since, or no answer.
                    t.gone = None;
                    t.out.spare(&id);
                    t.keep();
                    t.notice = Some(match why {
                        Trouble::No(409, _) => CHANGED.into(),
                        why => format!("not deleted: {}", why.words()),
                    });
                    t.watch(window, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Brings the note back that was just deleted, and opens it.
    pub(super) fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gone) = self.gone.take() else { return };
        // Not gone yet: then it need not go at all.
        if let Some(scope) = self.out.get(&gone.id).map(|d| d.to.key()) {
            // But where its last words were refused it went without them.
            let there = self.out.given_up(&gone.id);
            self.show(&gone.id, &scope, window, cx);
            if there.is_some_and(|(rev, _)| rev.is_some()) {
                self.unmark(&gone.id, gone.local, window, cx);
            }
            return;
        }
        self.bring_back(&gone.id, gone.local, window, cx);
    }

    /// Takes the mark off deleted note `id`, which is on show already.
    fn unmark(&mut self, id: &str, local: bool, window: &mut Window, cx: &mut Context<Self>) {
        let sent = self.send(model::restore(id), local, cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = model::note_of(sent.await);
            this.update(cx, |t, cx| {
                match answer {
                    Ok(note) => t.put(note.head),
                    Err(why) => t.notice = Some(format!("not brought back: {}", why.words())),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Takes the mark off deleted note `id`, and opens it.
    pub(super) fn bring_back(
        &mut self,
        id: &str,
        local: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.out.is_put_away(id) {
            // The box has it, though the answer was lost: asked again it would be deleted again.
            self.out.forget(id);
            self.keep();
        }
        let sent = self.send(model::restore(id), local, cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = model::note_of(sent.await);
            this.update_in(cx, |t, window, cx| {
                match answer {
                    Ok(note) => {
                        let (id, scope) = (note.head.id.clone(), note.head.scope.clone());
                        if t.old {
                            t.turn_old(false, window, cx);
                        }
                        t.put(note.head);
                        t.show(&id, &scope, window, cx);
                    }
                    Err(why) => t.notice = Some(format!("not brought back: {}", why.words())),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Whether something typed is on its way to the daemon.
    pub(super) fn waits(&self, id: &str) -> bool {
        self.out.get(id).is_some() && self.out.words(id).is_none()
    }

    /// To the chat the note on show belongs to.
    pub(super) fn go(&mut self, sid: Sid, cx: &mut Context<Self>) {
        cx.emit(OpenChat(sid));
    }
}

#[cfg(test)]
#[path = "panel_tests.rs"]
mod tests;
