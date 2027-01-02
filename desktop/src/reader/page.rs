//! One page of the reader: the file it shows, the files before it, and its drawing. The bar over it
//! is its host's (the tile beside the chat, or the lightbox), which asks here for the name, the way
//! back and what the keys do.
//!
//! While it is on screen it asks every few seconds whether its file was written, and reads it again
//! then, at the block that was being read. A file that is not there yet is shown once it is.
//!
//! A document is laid out whole once, which says where its blocks are; after that only those near the
//! view are built, so that a long report scrolls, and the chat beside it is typed in, as if it were
//! short. While text is being selected it is whole again: what is copied may be longer than the view.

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
    ParentElement as _, Pixels, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription, Task, WeakEntity,
    Window,
};

use gpui_base::TextSelection;

use super::address::{folder_of, name_of, Address, Place};
use super::load::{self, Came, Loaded, Stamped, Word};
use super::{place, Wanted};
use crate::code::Wire;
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

/// How many pages the way back holds.
const PAST: usize = 30;

/// The space around a document.
const EDGE: f32 = 16.;

/// The largest box of a picture in a document, and how many of them are read.
const PICTURE: (f32, f32) = (760., 620.);
const PICTURES: usize = 60;

/// The space between two blocks of a document.
const GAP: f32 = 8.;

/// How far over the edges of the view blocks are built.
const AROUND: f32 = 600.;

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
    Block(usize, Pixels),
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
    _load: Option<Task<()>>,
}

/// Where the blocks of a document are, from its top, on a page this wide.
struct Laid {
    width: Pixels,
    /// The top of each block and its height.
    blocks: Vec<(Pixels, Pixels)>,
}

impl Laid {
    /// The blocks between `from` and `to`, at least one.
    fn between(&self, from: Pixels, to: Pixels) -> Range<usize> {
        let last = self.blocks.len().saturating_sub(1);
        let first = self.blocks.partition_point(|(top, h)| *top + *h < from);
        let end = self.blocks.partition_point(|(top, _)| *top <= to);
        let first = first.min(last);
        first..end.clamp(first + 1, last + 1)
    }

    /// The bottom of the block `at`.
    fn bottom(&self, at: usize) -> Pixels {
        let (top, h) = self.blocks[at];
        top + h
    }
}

/// One file of the history.
struct Sheet {
    id: u64,
    path: String,
    word: Option<Word>,
    state: State,
    /// Where the link goes that opened it, until it is read.
    place: Place,
    goal: Option<Goal>,
    scroll: ScrollHandle,
    /// Known once it was drawn whole, until something changes its height.
    laid: Option<Laid>,
    pictures: HashMap<String, Pic>,
    stamp: Option<String>,
    /// It was there, and is no more.
    gone: bool,
    load: Option<Task<()>>,
}

impl Sheet {
    fn new(id: u64, address: Address, word: Option<Word>) -> Self {
        Sheet {
            id,
            path: address.path,
            word,
            state: State::Loading,
            place: address.place,
            goal: None,
            scroll: ScrollHandle::new(),
            laid: None,
            pictures: HashMap::new(),
            stamp: None,
            gone: false,
            load: None,
        }
    }

    fn name(&self) -> &str {
        name_of(&self.path)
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
                at.map(|at| Goal::Block(at, px(-8.)))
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
    fn reading(&self) -> Option<(usize, Pixels)> {
        let read = -self.scroll.offset().y;
        let laid = self.laid.as_ref().filter(|l| !l.blocks.is_empty())?;
        let at = laid.between(read, read).start;
        (read > px(0.)).then(|| (at, read - laid.blocks[at].0))
    }

    /// Something of the page is about to get taller or shorter: what is read stays where it is.
    fn hold(&mut self) {
        if self.goal.is_none() {
            self.goal = self.reading().map(|(at, into)| Goal::Block(at, into));
        }
        self.laid = None;
    }

    /// The blocks to build in this frame; `None` is all of them.
    fn near(&self) -> Option<Range<usize>> {
        let laid = self.laid.as_ref().filter(|l| !l.blocks.is_empty())?;
        let top = -self.scroll.offset().y;
        let end = top + self.scroll.bounds().size.height;
        Some(laid.between(top - px(AROUND), end + px(AROUND)))
    }

    /// The document was drawn with the blocks `built`. Whether it has to be drawn again: whole, when a
    /// block is no longer as tall as it was, or the page as wide.
    fn drawn(&mut self, built: Option<Range<usize>>) -> bool {
        let State::Doc { doc, .. } = &self.state else {
            return false;
        };
        let page = self.scroll.bounds();
        let Some(built) = built else {
            let at = |i| {
                // Bounds are as if nothing was scrolled.
                let b = self.scroll.bounds_for_item(i)?;
                Some((b.top() - page.top(), b.size.height))
            };
            let blocks: Option<Vec<_>> = (0..doc.blocks.len()).map(at).collect();
            self.laid = blocks.map(|blocks| Laid {
                width: page.size.width,
                blocks,
            });
            return false;
        };
        let Some(laid) = &self.laid else { return true };
        // What stands for the blocks above is the first child.
        let before = usize::from(built.start > 0);
        let same = |i: usize| {
            let b = self.scroll.bounds_for_item(i - built.start + before);
            b.is_some_and(|b| (b.size.height - laid.blocks[i].1).abs() < px(0.5))
        };
        let still = laid.width == page.size.width && built.clone().all(same);
        if !still {
            self.hold();
        }
        !still
    }

    /// The page was laid out: it goes where it was sent.
    fn arrive(&mut self) -> bool {
        let y = match self.goal {
            None => return false,
            Some(Goal::Block(at, into)) => {
                let Some(laid) = &self.laid else { return false };
                match laid.blocks.get(at) {
                    Some((top, _)) => -(*top + into),
                    None => self.scroll.offset().y,
                }
            }
            Some(Goal::Line(n)) => {
                // The viewer is as tall as its text only once it has read it.
                if self.scroll.max_offset().y <= px(0.) {
                    return false;
                }
                px(-(n.saturating_sub(4) as f32) * LINE_HEIGHT)
            }
        };
        self.goal = None;
        let least = -self.scroll.max_offset().y;
        let y = y.max(least).min(px(0.));
        let moved = y != self.scroll.offset().y;
        self.scroll.set_offset(point(px(0.), y));
        moved
    }
}

pub(crate) struct Reader {
    sid: Option<Sid>,
    wire: Wire,
    now: Sheet,
    past: Vec<Sheet>,
    opened: u64,
    sf: f32,
    /// The mouse was pressed on the page: text may be selected on it until nothing is.
    selecting: bool,
    held: bool,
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
            selecting: false,
            held: false,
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
    pub(crate) fn word(&self) -> Option<&'static str> {
        self.now.gone.then_some("no longer there")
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
                let busy = t.now.load.is_some();
                let asks = (!busy).then(|| load::stamp(&t.wire, sid, &t.now.path, cx));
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
        if self.now.id != id || self.now.load.is_some() {
            return true;
        }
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
                if self.now.stamp.as_ref() != Some(&s) {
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
                let name = sheet.name().to_owned();
                let bytes = data.to_vec();
                sheet.state = State::File(cx.new(|cx| FileView::new(name, bytes, cx)), data);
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

    /// Goes back from a file that is not shown here; whether there was a page to go back to.
    fn leave(&mut self) -> bool {
        let before = self.past.pop();
        let was = before.is_some();
        if let Some(before) = before {
            self.now = before;
        }
        was
    }

    /// Reads the pictures of the document `id`. The ones on the page stay until the new ones are made.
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
            let read = wire.read(sid, address.path, cx);
            pic._load = Some(cx.spawn(async move |this, cx: &mut AsyncApp| {
                let data = read.await;
                this.update(cx, |t, cx| t.picture_came(id, &src, data, cx))
                    .ok();
            }));
        }
    }

    fn picture_came(
        &mut self,
        id: u64,
        src: &str,
        data: Result<Vec<u8>, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(sheet) = self.sheet(id) else { return };
        sheet.hold();
        let Some(pic) = sheet.pictures.get_mut(src) else {
            return;
        };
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
            Err(why) => (pic.small, pic.failed) = (None, Some(why)),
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
            // Its box is another one than the room that was kept for it.
            sheet.hold();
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
        self.selecting &= self.held || TextSelection::has_selection(window, cx);
        let built = self.now.near().filter(|_| !self.selecting);
        // Where its blocks are is known once this frame laid them out.
        let (page, id, was) = (cx.entity().downgrade(), self.now.id, built.clone());
        cx.defer(move |cx| {
            let after = |t: &mut Self, cx: &mut Context<Self>| {
                // Both: it is sent to its place in the frame that is drawn next.
                if t.now.id == id && (t.now.drawn(was) | t.now.arrive()) {
                    cx.notify();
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
                let all = 0..doc.blocks.len();
                let near = built.unwrap_or(all.clone());
                // The room of the blocks that are not built.
                let room = |h: Pixels| div().flex_none().h((h - px(GAP)).max(px(0.)));
                let laid = sheet.laid.as_ref();
                let above = laid.filter(|_| near.start > 0);
                let above = above.map(|l| room(l.blocks[near.start].0 - px(EDGE)));
                let below = laid.filter(|_| near.end < all.end);
                let below = below.map(|l| room(l.bottom(all.end - 1) - l.bottom(near.end - 1)));
                let blocks = near.map(|i| {
                    // Each block has the texts of a row of its own, wherever the view is.
                    let sel = sel(i);
                    let block = md_view::one(&doc.blocks[i], ink(), &sel);
                    div().flex_none().child(block)
                });
                let blocks: Vec<_> = blocks.collect();
                scroller("page-doc")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|t, _, _, _| (t.selecting, t.held) = (true, true)),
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

    pub(super) fn offset(&self) -> Pixels {
        self.now.scroll.offset().y
    }

    /// The block that is read: the first that shows more than the space around it.
    pub(super) fn top(&self) -> String {
        let (State::Doc { doc, .. }, Some(laid)) = (&self.now.state, &self.now.laid) else {
            return String::new();
        };
        let at = laid
            .blocks
            .iter()
            .position(|b| b.0 + self.offset() >= px(1.));
        at.map_or(String::new(), |at| format!("{:?}", doc.blocks[at]))
    }

    /// How many blocks the next frame builds.
    pub(super) fn builds(&self) -> usize {
        let State::Doc { doc, .. } = &self.now.state else {
            return 0;
        };
        let near = self.now.near().filter(|_| !self.selecting);
        near.map_or(doc.blocks.len(), |r| r.len())
    }
}
