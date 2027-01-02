//! One page of the reader: the file it shows, the files before it, and its drawing. The bar over it
//! is its host's (the tile beside the chat, or the lightbox), which asks here for the name, the way
//! back and what the keys do.
//!
//! While it is on screen it asks every few seconds whether its file was written, and reads it again
//! then, at the block that was being read. A file that is not there yet is shown once it is.
//!
//! Only the blocks of a document near the view are built, so that a long report opens, scrolls and lets
//! the chat beside it be typed in as if it were short. How tall the others are is guessed (`laid.rs`) and
//! put right when they come near, without moving what is read. From where text was selected on, all of
//! it is built: what is copied may be longer than the view.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use femme_proto::Sid;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, img, point, px, relative, AnyElement, App, AppContext as _, AsyncApp, Context, Entity,
    EventEmitter, Image, InteractiveElement as _, IntoElement, MouseButton, ObjectFit,
    ParentElement as _, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Subscription, Task, WeakEntity, Window,
};

use gpui_base::TextSelection;

use super::address::{folder_of, name_of, Address, Place};
use super::laid::{Laid, EDGE, GAP};
use super::load::{self, Came, Loaded, Stamped, Word};
use super::{place, Wanted};
use crate::code::Wire;
use crate::files::transfer::{downloads_dir, save_new, tilde};
use crate::picture::{Fit, Shrunk, Small};
use crate::theme::{ink, muted, panel, paper, BODY_SIZE, FONT_MONO, FONT_UI, META_SIZE};
use crate::transcript::attach::image_format;
use crate::transcript::markdown::Doc;
use crate::transcript::md_view;
use crate::transcript::select::Sel;
use crate::ui::{button, ruled};
use crate::video::Clip;
use crate::viewer::{text::LINE_HEIGHT, FileView};

/// How often a page on screen asks whether its file was written.
const EVERY: Duration = Duration::from_secs(3);

/// How many bytes of a file that is written all the time are read for each time it is asked: a growing
/// log of 30 MB is read again every five minutes, and not every time over somebody's line.
const AGAIN: usize = 300_000;

/// How many pages the way back holds.
const PAST: usize = 30;

/// The largest box of a picture in a document, and how many of them are read.
const PICTURE: (f32, f32) = (760., 620.);
const PICTURES: usize = 60;

/// How far over the edges of the view blocks are built.
const AROUND: f32 = 600.;

/// How many frames a page may take to get to its place: one that never settles must not be drawn for
/// ever.
const TRIES: u8 = 8;

/// How far the arrow keys scroll.
const STEP: f32 = 48.;

/// The row of the window's text selection that a page's texts are in: past every row of a chat's,
/// so that what is selected here never takes in the text beside it.
const ROW: usize = 1 << 32;

/// What a page cannot show itself: its host opens it, with the way back to the page.
pub(crate) enum Opens {
    Picture {
        path: String,
        image: Arc<Image>,
        /// Whether the page is still there behind it.
        back: bool,
    },
    Video {
        name: String,
        clip: Arc<Clip>,
        back: bool,
    },
}

enum State {
    Loading,
    Doc { text: Arc<str>, doc: Doc },
    File(Entity<FileView>, Arc<Vec<u8>>),
    Failed { said: String, again: bool },
}

/// Where a page is to stand once it is laid out.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Goal {
    /// This far into a block.
    Block(usize, f32),
    End,
    /// A line of a text, from 1.
    Line(u32),
}

/// A picture of a document.
#[derive(Default)]
struct Pic {
    path: String,
    image: Option<Arc<Image>>,
    small: Option<Entity<Shrunk>>,
    /// The copy that is being made; the one before it stays on the page until then.
    next: Option<(Entity<Shrunk>, Subscription)>,
    failed: Option<String>,
    /// The file's when it was read.
    stamp: Option<String>,
    _load: Option<Task<()>>,
}

/// A text or PDF that was read again, until it can take the place of the one on the page.
struct Next {
    view: Entity<FileView>,
    data: Arc<Vec<u8>>,
    _ready: Subscription,
}

/// One file of the history.
struct Sheet {
    id: u64,
    path: String,
    word: Option<Word>,
    state: State,
    next: Option<Next>,
    /// Where the link goes that opened it, until it is read.
    place: Place,
    goal: Option<Goal>,
    /// The frames it took so far to get there.
    tries: u8,
    scroll: ScrollHandle,
    /// Where its blocks are, as far as it is known.
    laid: Option<Laid>,
    pictures: HashMap<String, Pic>,
    stamp: Option<String>,
    /// How often more it is asked for before it is read again, and whether there is something to read.
    rest: usize,
    newer: bool,
    /// It was there, and is no more.
    gone: bool,
    /// Where it was saved on this machine, or why it was not.
    saved: Option<String>,
    load: Option<Task<()>>,
}

impl Sheet {
    fn new(id: u64, address: Address, word: Option<Word>) -> Self {
        Sheet {
            id,
            path: address.path,
            word,
            state: State::Loading,
            next: None,
            place: address.place,
            goal: None,
            tries: 0,
            scroll: ScrollHandle::new(),
            laid: None,
            pictures: HashMap::new(),
            stamp: None,
            rest: 0,
            newer: false,
            gone: false,
            saved: None,
            load: None,
        }
    }

    fn name(&self) -> &str {
        name_of(&self.path)
    }

    /// It is being read, or about to be shown.
    fn is_busy(&self) -> bool {
        self.load.is_some() || self.next.is_some()
    }

    /// Sends the page to the place its link names, once the file is there.
    fn aim(&mut self) {
        let place = match &self.state {
            State::Loading | State::Failed { .. } => return,
            _ => std::mem::take(&mut self.place),
        };
        self.goal = match (&self.state, &place) {
            (State::Doc { text, doc }, _) => {
                let at = place::block_at(&place, text, doc);
                // A little of what is above it shows.
                at.map(|at| Goal::Block(at, -8.))
            }
            (State::File(..), Place::Line(n)) => Some(Goal::Line(*n)),
            _ => None,
        };
        if self.goal.is_none() && place != Place::Top {
            // A heading that is not there: the top.
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
    }

    /// The block at the top of the view and how far the view is into it; `None` at the very top.
    fn reading(&self) -> Option<(usize, f32)> {
        let read = -f32::from(self.scroll.offset().y);
        let laid = self.laid.as_ref().filter(|l| !l.is_empty())?;
        let at = laid.between(read, read).start;
        (read > 0.).then(|| (at, read - laid.top(at)))
    }

    /// The blocks near the view: these are built.
    fn near(&mut self) -> Range<usize> {
        let State::Doc { doc, .. } = &self.state else {
            return 0..0;
        };
        // The width is the last frame's, and a usual one before there was any.
        let page = self.scroll.bounds().size;
        let width = Some(f32::from(page.width)).filter(|w| *w > 0.);
        let laid = self
            .laid
            .get_or_insert_with(|| Laid::guess(&doc.blocks, width.unwrap_or(700.)));
        if laid.is_empty() {
            return 0..0;
        }
        let top = -f32::from(self.scroll.offset().y);
        laid.between(top - AROUND, top + f32::from(page.height) + AROUND)
    }

    /// The blocks `built` were drawn. Whether the page has to be drawn again, as they are not as tall as
    /// it was thought, or the page not as wide. What is read stays where it is.
    fn drawn(&mut self, built: Range<usize>) -> bool {
        let State::Doc { doc, .. } = &self.state else {
            return false;
        };
        let reading = self.reading();
        let width = f32::from(self.scroll.bounds().size.width);
        let Some(laid) = self.laid.as_mut().filter(|l| !l.is_empty()) else {
            return false;
        };
        let other = if laid.width == width {
            // What stands for the blocks above is the first child.
            let before = usize::from(built.start > 0);
            let child = |i| self.scroll.bounds_for_item(i + before);
            let tall = (0..built.len()).map_while(child);
            laid.drawn(built.start, tall.map(|b| f32::from(b.size.height)))
        } else {
            *laid = Laid::guess(&doc.blocks, width);
            true
        };
        if other && self.goal.is_none() {
            if let Some((at, into)) = reading {
                let y = px(-(laid.top(at) + into));
                self.scroll.set_offset(point(px(0.), y));
            }
        }
        other
    }

    /// The page was laid out: it goes where it was sent. `still`: nothing on it moved in this frame;
    /// `read`: a text had its lines in it. Whether it has to be drawn again.
    fn arrive(&mut self, still: bool, read: bool) -> bool {
        let Some(goal) = self.goal else { return false };
        let seen = f32::from(self.scroll.bounds().size.height);
        // Once nothing moves the page is as long as it was laid out, which rounds as we do not.
        let whole = |laid: &Laid| match still {
            true => f32::from(self.scroll.max_offset().y),
            false => laid.whole() - seen,
        };
        let (y, end) = match (goal, &self.laid) {
            (Goal::Line(n), _) => {
                let end = f32::from(self.scroll.max_offset().y);
                // The viewer is as tall as its text only once it has read it. One that fits the view has
                // nowhere to go, later neither.
                if end <= 0. {
                    self.goal = self.goal.filter(|_| !read);
                    return false;
                }
                (n.saturating_sub(4) as f32 * LINE_HEIGHT, end)
            }
            (Goal::Block(at, into), Some(laid)) if !laid.is_empty() => {
                let y = laid.top(at.min(self.last())) + into;
                (y, whole(laid))
            }
            (Goal::End, Some(laid)) => (f32::MAX, whole(laid)),
            _ => return false,
        };
        let y = y.min(end).max(0.);
        let moved = (f32::from(self.scroll.offset().y) + y).abs() > 0.5;
        self.scroll.set_offset(point(px(0.), px(-y)));
        // The blocks around the place are as tall as they are only once they were drawn there.
        self.tries += 1;
        let there = still && !moved || self.tries > TRIES;
        if there {
            self.goal = None;
            self.tries = 0;
        }
        !there
    }

    /// The last block of the document.
    fn last(&self) -> usize {
        match &self.state {
            State::Doc { doc, .. } => doc.blocks.len().saturating_sub(1),
            _ => 0,
        }
    }
}

pub(crate) struct Reader {
    sid: Option<Sid>,
    wire: Wire,
    now: Sheet,
    past: Vec<Sheet>,
    opened: u64,
    sf: f32,
    /// The blocks that text may be selected in: those that were near the view since the mouse was
    /// pressed on the page, until nothing is selected.
    selecting: Option<Range<usize>>,
    held: bool,
    /// How many frames in a row a block was not as tall as thought.
    put_right: u8,
    on: bool,
    _watch: Option<Task<()>>,
}

impl EventEmitter<Opens> for Reader {}

impl Reader {
    fn new(sid: Option<Sid>, now: Sheet, cx: &App) -> Self {
        Reader {
            sid,
            wire: super::wire(cx),
            now,
            past: Vec::new(),
            opened: 0,
            sf: 1.,
            selecting: None,
            held: false,
            put_right: 0,
            on: false,
            _watch: None,
        }
    }

    /// The file at `address` of the chat `sid`, read from the machine it runs on.
    pub(crate) fn open(
        sid: Sid,
        address: Address,
        word: Option<Word>,
        cx: &mut App,
    ) -> Entity<Self> {
        cx.new(|cx| {
            let mut this = Self::new(Some(sid), Sheet::new(0, address, word), cx);
            this.load(cx);
            this
        })
    }

    /// The file at `path` that was read already.
    pub(crate) fn given(sid: Option<Sid>, path: &str, data: Vec<u8>, cx: &mut App) -> Entity<Self> {
        let address = Address {
            path: path.to_owned(),
            place: Place::Top,
        };
        cx.new(|cx| {
            let mut this = Self::new(sid, Sheet::new(0, address, None), cx);
            let came = Came {
                path: path.to_owned(),
                stamp: None,
                what: load::made(name_of(path), data),
            };
            this.came(0, Ok(came), cx);
            this
        })
    }

    pub(crate) fn sid(&self) -> Option<Sid> {
        self.sid
    }

    pub(crate) fn path(&self) -> &str {
        &self.now.path
    }

    pub(crate) fn name(&self) -> SharedString {
        self.now.name().to_owned().into()
    }

    /// A word about the file, for the bar.
    pub(crate) fn word(&self) -> Option<String> {
        let gone = || self.now.gone.then(|| "no longer there".to_owned());
        self.now.saved.clone().or_else(gone)
    }

    /// Whether the file was written since it was read, and is not read again yet: it is a big one.
    pub(crate) fn is_behind(&self) -> bool {
        self.now.newer
    }

    /// Reads it now.
    pub(crate) fn read_again(&mut self, cx: &mut Context<Self>) {
        if !self.now.is_busy() {
            self.load(cx);
        }
    }

    /// Saves the file under its name in this machine's Downloads folder, never over another.
    pub(crate) fn save(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.data() else { return };
        let saved = save_new(&downloads_dir(), self.now.name(), data);
        self.now.saved =
            Some(saved.map_or_else(|why| why, |at| format!("saved to {}", tilde(&at))));
        cx.notify();
    }

    /// The bytes of the file, to save them.
    pub(crate) fn data(&self) -> Option<&[u8]> {
        match &self.now.state {
            State::Doc { text, .. } => Some(text.as_bytes()),
            State::File(_, data) => Some(data),
            State::Loading | State::Failed { .. } => None,
        }
    }

    pub(crate) fn can_go_back(&self) -> bool {
        !self.past.is_empty()
    }

    /// The file before this one, where it was left.
    pub(crate) fn back(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(before) = self.past.pop() else {
            return false;
        };
        self.now = before;
        self.look_again(cx);
        cx.notify();
        true
    }

    /// A link of the page was clicked.
    pub(crate) fn follow(&mut self, written: &str, cx: &mut Context<Self>) {
        match super::linked(written, folder_of(&self.now.path)) {
            Some(wanted) => self.turn_to(wanted, cx),
            // A place in the document itself.
            None => {
                if let Some(address) = Address::read(written) {
                    self.go(address, cx);
                }
            }
        }
    }

    /// Goes on to another file, with the way back to this one.
    pub(crate) fn turn_to(&mut self, Wanted { address, word }: Wanted, cx: &mut Context<Self>) {
        if address.path == self.now.path {
            return self.go(address, cx);
        }
        crate::usage::used("reader: follow", cx);
        self.opened += 1;
        let next = Sheet::new(self.opened, address, word);
        let before = std::mem::replace(&mut self.now, next);
        // One that never opened is not a place to go back to.
        if matches!(before.state, State::Doc { .. } | State::File(..)) {
            self.past.push(before);
            if self.past.len() > PAST {
                self.past.remove(0);
            }
        }
        self.load(cx);
        cx.notify();
    }

    /// To a place in the file shown, which is read again when it was written since.
    pub(crate) fn go(&mut self, address: Address, cx: &mut Context<Self>) {
        self.now.place = address.place;
        self.now.aim();
        // Who asks for it gets it as it is now.
        self.now.rest = 0;
        self.look_again(cx);
        cx.notify();
    }

    /// The page is on screen, or it is not: only then it watches its file.
    pub(crate) fn set_on(&mut self, on: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.on, on) != on {
            self.look_again(cx);
        }
    }

    /// Asks now whether the file was written, and every few seconds from then on.
    fn look_again(&mut self, cx: &mut Context<Self>) {
        let Some(sid) = self.sid.filter(|_| self.on) else {
            self._watch = None;
            return;
        };
        self._watch = Some(cx.spawn(async move |this, cx: &mut AsyncApp| loop {
            let asked = this.update(cx, |t, cx| {
                let asks = (!t.now.is_busy()).then(|| load::stamp(&t.wire, sid, &t.now.path, cx));
                (t.now.id, asks)
            });
            let Ok((id, asks)) = asked else { return };
            if let Some(asks) = asks {
                let said = asks.await;
                if !matches!(this.update(cx, |t, cx| t.stamped(id, said, cx)), Ok(true)) {
                    return;
                }
            }
            cx.background_executor().timer(EVERY).await;
        }));
    }

    /// What the box said of the file; whether to ask again.
    fn stamped(&mut self, id: u64, said: Stamped, cx: &mut Context<Self>) -> bool {
        if self.now.id != id || self.now.is_busy() {
            return true;
        }
        let rest = self.now.rest;
        self.now.rest = rest.saturating_sub(1);
        let there = matches!(self.now.state, State::Doc { .. } | State::File(..));
        match said {
            Stamped::Never => return false,
            Stamped::Later => {}
            Stamped::Gone => {
                if there && !self.now.gone {
                    self.now.gone = true;
                    cx.notify();
                }
            }
            // The first word on a file that was read without one.
            Stamped::Is(s) if there && self.now.stamp.is_none() => self.now.stamp = Some(s),
            Stamped::Is(s) => {
                let back = std::mem::take(&mut self.now.gone);
                if back {
                    cx.notify();
                }
                if self.now.stamp.as_ref() == Some(&s) {
                    return true;
                }
                if rest > 0 {
                    if !std::mem::replace(&mut self.now.newer, true) {
                        cx.notify();
                    }
                } else {
                    // One that cannot be read is not tried again until it is written again.
                    self.now.stamp = Some(s);
                    self.load(cx);
                }
            }
        }
        true
    }

    /// Reads the file, for the first time or again; what is shown stays until it came.
    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(sid) = self.sid else { return };
        let sheet = &mut self.now;
        sheet.newer = false;
        let (id, path, word) = (sheet.id, sheet.path.clone(), sheet.word.clone());
        let wire = self.wire.clone();
        sheet.load = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
            let came = load::load(wire, sid, path, word, cx).await;
            this.update(cx, |t, cx| t.came(id, came, cx)).ok();
        }));
    }

    fn sheet(&mut self, id: u64) -> Option<&mut Sheet> {
        let all = self.past.iter_mut().chain([&mut self.now]);
        all.into_iter().find(|s| s.id == id)
    }

    /// The file came, or it did not.
    fn came(&mut self, id: u64, came: Result<Came, String>, cx: &mut Context<Self>) {
        let shown = self.now.id == id;
        let Some(sheet) = self.sheet(id) else { return };
        sheet.load = None;
        cx.notify();
        sheet.next = None;
        let Came { path, stamp, what } = match came {
            Ok(came) => came,
            Err(why) => {
                // What was read before stays on the page.
                if matches!(sheet.state, State::Doc { .. } | State::File(..)) {
                    sheet.gone |= load::is_missing(&why);
                    return;
                }
                let (said, again) = load::sentence(sheet.name(), &why);
                sheet.state = State::Failed { said, again };
                return;
            }
        };
        // It is known by where it was found from now on.
        (sheet.path, sheet.word) = (path, None);
        sheet.gone = false;
        if stamp.is_some() {
            sheet.stamp = stamp;
        }
        match what {
            Loaded::Doc(text, doc) => {
                sheet.rest = text.len() / AGAIN;
                if let State::Doc { doc: old, .. } = &sheet.state {
                    let reading = sheet.goal.is_none().then(|| sheet.reading()).flatten();
                    if let Some((at, into)) = reading {
                        let at = place::moved(old, at, &doc);
                        sheet.goal = at.map(|at| Goal::Block(at, into));
                    }
                }
                sheet.laid = None;
                sheet.state = State::Doc { text, doc };
                self.want_pictures(id, cx);
            }
            Loaded::File(data) => {
                sheet.rest = data.len() / AGAIN;
                let (name, bytes) = (sheet.name().to_owned(), data.to_vec());
                let view = cx.new(|cx| FileView::new(name, bytes, cx));
                if matches!(sheet.state, State::File(..)) {
                    // A new view has no lines yet, and no height: what is read would be lost.
                    let ready = cx.observe(&view, move |t, _, cx| t.take_next(id, cx));
                    sheet.next = Some(Next {
                        view,
                        data,
                        _ready: ready,
                    });
                    self.take_next(id, cx);
                } else {
                    sheet.state = State::File(view, data);
                }
            }
            // Its host shows it. The page goes back to what was there before.
            Loaded::Picture(_) | Loaded::Video(_) if !shown => return,
            Loaded::Picture(image) => {
                let path = sheet.path.clone();
                let back = self.leave();
                return cx.emit(Opens::Picture { path, image, back });
            }
            Loaded::Video(clip) => {
                let name = sheet.name().to_owned();
                let back = self.leave();
                return cx.emit(Opens::Video { name, clip, back });
            }
        }
        if let Some(sheet) = self.sheet(id) {
            if sheet.place != Place::Top {
                sheet.aim();
            }
        }
    }

    /// Puts the file that was read again on the page `id`, once its lines are there. What is read stays
    /// where it is.
    fn take_next(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(sheet) = self.sheet(id) else { return };
        let Some(next) = sheet.next.take_if(|n| n.view.read(cx).is_read(cx)) else {
            return;
        };
        if let State::File(old, _) = &sheet.state {
            let old = old.clone();
            next.view.update(cx, |new, cx| new.follow_on(&old, cx));
        }
        sheet.state = State::File(next.view, next.data);
        cx.notify();
    }

    /// Goes back from a file that is not shown here; whether there was a page to go back to.
    fn leave(&mut self) -> bool {
        let before = self.past.pop();
        let was = before.is_some();
        if let Some(before) = before {
            self.now = before;
        }
        was
    }

    /// Reads the pictures of the document `id`: those it did not have, and those that were written since.
    /// The ones on the page stay until the new ones are made.
    fn want_pictures(&mut self, id: u64, cx: &mut Context<Self>) {
        let (sid, wire) = (self.sid, self.wire.clone());
        let Some(sheet) = self.sheet(id) else { return };
        let State::Doc { doc, .. } = &sheet.state else {
            return;
        };
        let wanted = place::pictures(doc);
        sheet.pictures.retain(|src, _| wanted.contains(src));
        let folder = folder_of(&sheet.path).to_owned();
        for src in wanted.into_iter().take(PICTURES) {
            let Some(address) = Address::read(&src).map(|a| a.from(&folder)) else {
                continue;
            };
            let pic = sheet.pictures.entry(src.clone()).or_default();
            pic.path = address.path.clone();
            let Some(sid) = sid else {
                pic.failed = Some(format!("{} could not be read.", name_of(&pic.path)));
                continue;
            };
            let had = pic.stamp.clone().filter(|_| pic.image.is_some());
            let (wire, path) = (wire.clone(), address.path);
            pic._load = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
                let said = cx.update(|cx| load::stamp(&wire, sid, &path, cx)).await;
                let stamp = match said {
                    Stamped::Is(s) => Some(s),
                    _ => None,
                };
                if had.is_some() && had == stamp {
                    return;
                }
                let data = cx.update(|cx| wire.read(sid, path, cx)).await;
                this.update(cx, |t, cx| t.picture_came(id, &src, stamp, data, cx))
                    .ok();
            }));
        }
    }

    fn picture_came(
        &mut self,
        id: u64,
        src: &str,
        stamp: Option<String>,
        data: Result<Vec<u8>, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(sheet) = self.sheet(id) else { return };
        let Some(pic) = sheet.pictures.get_mut(src) else {
            return;
        };
        pic.stamp = stamp;
        let name = name_of(&pic.path).to_owned();
        let image = data
            .map_err(|why| load::sentence(&name, &why).0)
            .and_then(|data| {
                let format = image_format(&name, &data);
                let format = format.ok_or_else(|| format!("{name} is not a picture."))?;
                Ok(Arc::new(Image::from_bytes(format, data)))
            });
        cx.notify();
        match image {
            Ok(image) => {
                (pic.image, pic.failed) = (Some(image), None);
                self.shrink(id, src, cx);
            }
            Err(why) => (pic.image, pic.small, pic.failed) = (None, None, Some(why)),
        }
    }

    /// Makes the small copy of a picture for the screen the page is on.
    fn shrink(&mut self, id: u64, src: &str, cx: &mut Context<Self>) {
        let sf = self.sf;
        let Some(pic) = self.sheet(id).and_then(|s| s.pictures.get_mut(src)) else {
            return;
        };
        let Some(image) = pic.image.clone() else {
            return;
        };
        let small = Shrunk::of(image, sf, vec![picture_box()], cx);
        let src = src.to_owned();
        let watch = cx.observe(&small, move |t, small, cx| {
            let Some(sheet) = t.sheet(id) else { return };
            if let Some(pic) = sheet.pictures.get_mut(&src) {
                if small.read(cx).failed() {
                    let name = name_of(&pic.path);
                    pic.failed = Some(format!("{name} cannot be drawn."));
                }
                pic.small = Some(small);
                pic.next = None;
            }
            cx.notify();
        });
        pic.next = Some((small, watch));
    }

    /// A picture of the page was clicked: it opens by itself.
    fn enlarge(&mut self, src: &str, cx: &mut Context<Self>) {
        let Some(pic) = self.now.pictures.get(src) else {
            return;
        };
        if let Some(image) = pic.image.clone() {
            cx.emit(Opens::Picture {
                path: pic.path.clone(),
                image,
                back: true,
            });
        }
    }

    /// Scrolls with the keyboard; whether `key` does that.
    pub(crate) fn scroll_by_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let scroll = &self.now.scroll;
        let page = scroll.bounds().size.height * 0.9;
        let (now, end) = (scroll.offset(), -scroll.max_offset().y);
        let y = match key {
            "down" => now.y - px(STEP),
            "up" => now.y + px(STEP),
            "pagedown" | "space" => now.y - page,
            "pageup" => now.y + page,
            "home" => px(0.),
            "end" if matches!(self.now.state, State::Doc { .. }) => {
                // How far down that is may be known only on the way.
                self.now.goal = Some(Goal::End);
                cx.notify();
                return true;
            }
            "end" => end,
            _ => return false,
        };
        self.now.goal = None;
        scroll.set_offset(point(now.x, y.max(end).min(px(0.))));
        cx.notify();
        true
    }

    /// The pictures of the page as this frame draws them.
    fn pictures(&self, cx: &App) -> HashMap<String, Drawn> {
        let one = |(src, pic): (&String, &Pic)| {
            let small = pic.small.as_ref().map(|s| s.read(cx));
            let ready = small.and_then(|s| s.in_box(picture_box()).zip(s.source()));
            let drawn = match (&pic.failed, ready) {
                (Some(why), _) => Drawn::Failed(why.clone()),
                (None, Some((small, source))) => Drawn::Ready(small, source),
                (None, None) => Drawn::Loading,
            };
            (src.clone(), drawn)
        };
        self.now.pictures.iter().map(one).collect()
    }
}

fn picture_box() -> Fit {
    Fit::Whole(PICTURE.0, PICTURE.1)
}

#[derive(Clone)]
enum Drawn {
    Loading,
    Ready(Small, (u32, u32)),
    Failed(String),
}

/// A picture of a document: as large as the page holds it and never larger than it is.
fn picture(page: &WeakEntity<Reader>, src: &str, alt: &str, drawn: Option<&Drawn>) -> AnyElement {
    let words = |said: &str| {
        let alt = Some(alt).filter(|a| !a.is_empty());
        let said = alt.map_or(said.to_owned(), |alt| format!("{alt} ({said})"));
        ruled(div().px(px(10.)).py(px(6.)).bg(panel()))
            .font_family(FONT_MONO)
            .text_size(META_SIZE)
            .text_color(muted())
            .child(said)
            .into_any_element()
    };
    match drawn {
        None | Some(Drawn::Loading) => words("the picture is on its way"),
        Some(Drawn::Failed(why)) => words(why.trim_end_matches('.')),
        Some(Drawn::Ready(small, source)) => {
            let (w, h) = small.drawn;
            let k = (source.0 as f32 / w).min(1.);
            let (page, src) = (page.clone(), src.to_owned());
            let mut frame = div()
                .id(SharedString::from(format!("page-picture-{src}")))
                .w(px(w * k))
                .max_w(relative(1.));
            // In a narrow page it is lower, too.
            frame.style().aspect_ratio = Some(w / h);
            frame
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    page.update(cx, |t, cx| t.enlarge(&src, cx)).ok();
                })
                .child(
                    img(small.image.clone())
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element()
        }
    }
}

impl Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sf = window.scale_factor();
        if std::mem::replace(&mut self.sf, sf) != sf {
            // Another screen: the copies are made again for it.
            let (id, all) = (self.now.id, self.now.pictures.keys().cloned());
            for src in all.collect::<Vec<_>>() {
                self.shrink(id, &src, cx);
            }
        }
        let mut built = self.now.near();
        if !self.held && !TextSelection::has_selection(window, cx) {
            self.selecting = None;
        }
        if let Some(from) = &mut self.selecting {
            // A page that was read again may be shorter than it was.
            from.end = from.end.min(self.now.last() + 1);
            built = built.start.min(from.start)..built.end.max(from.end);
            if self.held {
                *from = built.clone();
            }
        }
        // Where its blocks are is known once this frame laid them out.
        let (page, id, was) = (cx.entity().downgrade(), self.now.id, built.clone());
        let read = match &self.now.state {
            State::File(view, _) => view.read(cx).is_read(cx),
            _ => false,
        };
        cx.defer(move |cx| {
            let after = |t: &mut Self, cx: &mut Context<Self>| {
                if t.now.id == id {
                    let other = t.now.drawn(was);
                    t.put_right = if other {
                        t.put_right.saturating_add(1)
                    } else {
                        0
                    };
                    if t.now.arrive(!other, read) || (other && t.put_right < TRIES) {
                        cx.notify();
                    }
                }
            };
            page.update(cx, after).ok();
        });
        let sheet = &self.now;
        let scroller = |name: &'static str| {
            div()
                .id((name, sheet.id))
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&sheet.scroll)
                .bg(paper())
        };
        match &sheet.state {
            State::Loading => note(format!("opening {}", sheet.name())).into_any_element(),
            State::Failed { said, again } => note(said.clone())
                .child(
                    div()
                        .font_family(FONT_MONO)
                        .text_size(META_SIZE)
                        .text_color(muted())
                        .max_w_full()
                        .child(SharedString::from(sheet.path.clone())),
                )
                .when(*again, |d| {
                    d.child(button("page-again", "try again").on_click(cx.listener(
                        |t, _, _, cx| {
                            t.now.state = State::Loading;
                            t.load(cx);
                            cx.notify();
                        },
                    )))
                })
                .into_any_element(),
            State::Doc { doc, .. } => {
                let (page, drawn) = (cx.entity().downgrade(), Rc::new(self.pictures(cx)));
                let sel = |i: usize| {
                    let (page, drawn) = (page.clone(), drawn.clone());
                    Sel::new(ROW + i, (sheet.id << 24) + i as u64)
                        .with_pictures(move |src, alt| picture(&page, src, alt, drawn.get(src)))
                };
                // The room of the blocks that are not built.
                let room = |h: f32| div().flex_none().h(px((h - GAP).max(0.)));
                let laid = sheet.laid.as_ref().filter(|l| !l.is_empty());
                let above = laid.filter(|_| built.start > 0);
                let above = above.map(|l| room(l.top(built.start) - EDGE));
                let below = laid.filter(|_| built.end < doc.blocks.len());
                let below = below.map(|l| room(l.whole() - EDGE - l.bottom(built.end - 1)));
                let blocks = built.map(|i| {
                    // Each block has the texts of a row of its own, wherever the view is.
                    let sel = sel(i);
                    let block = md_view::one(&doc.blocks[i], ink(), &sel);
                    div().flex_none().child(block)
                });
                let blocks: Vec<_> = blocks.collect();
                scroller("page-doc")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|t, _, _, _| {
                            t.held = true;
                            t.selecting = Some(t.now.near());
                        }),
                    )
                    .on_mouse_up(MouseButton::Left, cx.listener(|t, _, _, _| t.held = false))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|t, _, _, _| t.held = false))
                    .flex()
                    .flex_col()
                    .gap(px(GAP))
                    .p(px(EDGE))
                    .font_family(FONT_UI)
                    .text_size(BODY_SIZE)
                    .text_color(ink())
                    .children(above)
                    .children(blocks)
                    .children(below)
                    .into_any_element()
            }
            // As tall as its content (viewer.rs): the scroller is ours.
            State::File(view, _) => scroller("page-file").child(view.clone()).into_any_element(),
        }
    }
}

/// A sentence in the middle of the page.
fn note(text: String) -> gpui::Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.))
        .p(px(EDGE))
        .bg(panel())
        .font_family(FONT_UI)
        .text_size(BODY_SIZE)
        .text_color(ink())
        .text_center()
        .child(text)
}

#[cfg(test)]
impl Reader {
    /// What is on the page, in a word.
    pub(super) fn says(&self) -> String {
        match &self.now.state {
            State::Loading => "loading".to_owned(),
            State::Doc { doc, .. } => format!("doc {}", doc.blocks.len()),
            State::File(..) => "file".to_owned(),
            State::Failed { said, .. } => said.clone(),
        }
    }

    pub(super) fn offset(&self) -> gpui::Pixels {
        self.now.scroll.offset().y
    }

    /// The block that is read: the first that shows more than the space around it.
    pub(super) fn top(&self) -> String {
        let (State::Doc { doc, .. }, Some(laid)) = (&self.now.state, &self.now.laid) else {
            return String::new();
        };
        let read = 1. - f32::from(self.offset());
        let at = (0..doc.blocks.len()).find(|i| laid.top(*i) >= read);
        at.map_or(String::new(), |at| format!("{:?}", doc.blocks[at]))
    }

    /// How many blocks the next frame builds.
    pub(super) fn builds(&self) -> usize {
        let State::Doc { doc, .. } = &self.now.state else {
            return 0;
        };
        let near = self.now.laid.as_ref().unwrap();
        let top = -f32::from(self.offset());
        let height = f32::from(self.now.scroll.bounds().size.height);
        let near = near.between(top - AROUND, top + height + AROUND);
        let from = self.selecting.clone().unwrap_or(near.clone());
        (near.start.min(from.start)..near.end.max(from.end).min(doc.blocks.len())).len()
    }
}
