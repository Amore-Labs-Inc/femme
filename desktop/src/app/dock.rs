//! A picture or a file beside the chat. The centre's right half holds a docked tile with one picture
//! from a chat on screen, or one file it links to (`crate::reader`); the chat and its tiles
//! (`split.rs`) keep the left half. The tile is the reusable docked column of the centre: any other
//! content would be one more [`Content`] variant. Its state lives as long as the app: a restart clears
//! it, as it clears the chats beside the selected one.
//!
//! The chats come first. When the centre gets too narrow for both, when all six tiles are chats, or
//! when its own chat leaves the screen, the picture steps aside: it stays chosen and comes back by
//! itself once there is room. [`visible`] decides that once a frame, and the drawing, the picture's
//! "close" label and the keyboard all follow it.
//!
//! The rules are plain functions, tested below. This file draws the tile, owns its width drag and
//! its Esc, and answers the "open beside" button of a picture ([`open`], from `transcript/thumb.rs`
//! and the lightbox).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use femme_proto::Sid;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    canvas, div, img, px, App, AppContext as _, Axis, Bounds, ClickEvent, Context, Div,
    DragMoveEvent, ElementId, Empty, Entity, EventEmitter, FocusHandle, Global, Image,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement as _, PinchEvent, Pixels, Point, Render,
    RenderImage, ScrollEvent, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Subscription, Task, Window,
};
use gpui_component::resizable::HandleEdge;
use gpui_component::resize_handle;
use gpui_component::tooltip::Tooltip;

use super::split::MAX_TILES;
use crate::frame::Centre;
use crate::lightbox::Lightbox;
use crate::picture::{dimensions, fitted, from_bgra, retire, Copies, Picture};
use crate::reader::address::name_of;
use crate::reader::{Opens, Reader};
use crate::theme::{muted, panel, GUTTER, STRIP_W};
use crate::transcript::select;
use crate::transcript::thumb::cannot_draw;
use crate::ui::{bar_box, button_box, button_held, icon, win, Glyph};
use crate::zoom::{
    self, act_of_key, apply, wheel_factor, Act, Pointer, Vec2, View, Zoom, WHEEL_LINE,
};

/// The least each half of the centre keeps, the chat's composer and the picture alike.
pub const MIN_HALF: f32 = 480.;

/// The height of the "open beside" button, under a picture and in the lightbox's bar.
pub(crate) const BESIDE_H: f32 = 20.;

/// The height of the tile's close button: easier to hit than a title bar's usual 22 px.
const CLOSE: f32 = 28.;

fn gutter() -> f32 {
    f32::from(GUTTER)
}

/// The centre's left and right edges in the window, for a viewport `viewport` wide and a sidebar
/// `sidebar` wide: each one gutter in from the sidebar and from the strip.
pub fn span(viewport: f32, sidebar: f32) -> (f32, f32) {
    let g = gutter();
    (g + sidebar + g, viewport - g - f32::from(STRIP_W) - g)
}

/// Whether a picture fits beside the chat: both halves keep [`MIN_HALF`], with a gutter between.
pub fn fits(centre: f32) -> bool {
    centre >= 2. * MIN_HALF + gutter()
}

/// The picture's width when nothing was dragged: half the centre, less the gutter.
pub fn half(centre: f32) -> f32 {
    (centre - gutter()) / 2.
}

/// A width asked for, kept inside the room: the picture and the chat each keep [`MIN_HALF`].
pub fn clamp(width: f32, centre: f32) -> f32 {
    width.clamp(MIN_HALF, (centre - gutter() - MIN_HALF).max(MIN_HALF))
}

/// Whether the chat `sid` is on screen: the one shown, or a tile beside it. A picture belongs to its
/// chat, so it shows only then.
pub fn on_screen(sid: Sid, shown: Option<Sid>, splits: &[Sid]) -> bool {
    shown == Some(sid) || splits.contains(&sid)
}

/// Whether one more picture tile fits beside `splits` chats: the chat shown, those and the picture
/// make at most [`MAX_TILES`].
pub fn has_slot(splits: usize) -> bool {
    splits + 2 <= MAX_TILES
}

/// Where a picture came from: the chat it is in and its file there. It names the picture for as long
/// as the chat lives; its copies on the screen are given back while it is not on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Origin {
    pub sid: Sid,
    pub path: String,
}

/// The centre as this frame lays it out.
#[derive(Clone, Copy, Debug, Default)]
pub struct Room {
    pub centre: f32,
    /// The centre's right edge in the window: a drag of the tile's edge is measured from it.
    pub right: f32,
    /// How many chats are beside the one shown.
    pub splits: usize,
}

impl Room {
    /// Whether the centre holds a picture beside its chats: wide enough, and a tile is left for it.
    pub(super) fn holds(self) -> bool {
        fits(self.centre) && has_slot(self.splits)
    }
}

/// Whether the picture of the chat `owner` is drawn: its chat is on screen and there is room. The
/// one place that decides it.
pub fn visible(owner: Option<Sid>, room: Room, shown: Option<Sid>, splits: &[Sid]) -> bool {
    owner.is_some_and(|sid| on_screen(sid, shown, splits)) && room.holds()
}

/// What a request for a picture does to the tile: the same picture on screen there closes it, a
/// room that holds one shows it (replacing the one chosen before), and without room the caller opens
/// the lightbox instead.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    Close,
    Show,
    NoRoom,
}

/// `same`: the picture asked for is the tile's; `visible`: the tile is on screen.
fn step(same: bool, visible: bool, room: Room) -> Step {
    if same && visible {
        Step::Close
    } else if room.holds() {
        Step::Show
    } else {
        Step::NoRoom
    }
}

/// The keys that close a tile that has the keyboard: Esc, and nothing else.
fn closes_on(key: &str) -> bool {
    key == "escape"
}

/// How long the view must stand still before the picture is drawn hard-edged again. While it moves,
/// the picture is drawn smoothed and no copy is made per frame.
const SETTLE: Duration = Duration::from_millis(120);

/// What a docked tile shows.
enum Content {
    Picture {
        name: SharedString,
        picture: Entity<Picture>,
        zoom: Zoom,
        /// The page it was opened from.
        back: Option<(Origin, Entity<Reader>)>,
        /// Redraws the tile when the picture is read, and with each frame of one that moves.
        _watch: Subscription,
    },
    /// A file the chat links to.
    Page {
        reader: Entity<Reader>,
        /// Redraws the tile with its page, and hears of a picture that it opens.
        _watch: [Subscription; 2],
    },
}

/// The tile: where its content came from, and the content. At most one.
struct Tile {
    origin: Origin,
    content: Content,
}

/// What a screen image was drawn for: its size and the view, in device pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drawn {
    size: (u32, u32),
    scale: u32,
    at: (i32, i32),
}

impl Drawn {
    /// The screen's copy of a box of `boxed` device pixels showing `v`, a view on the device grid
    /// (see [`zoom::on_device`]).
    fn new(boxed: Vec2, v: View) -> Self {
        Self {
            size: (boxed.x.round() as u32, boxed.y.round() as u32),
            scale: v.scale.to_bits(),
            at: (v.at.x as i32, v.at.y as i32),
        }
    }

    fn view(self) -> View {
        View {
            scale: f32::from_bits(self.scale),
            at: Vec2::new(self.at.0 as f32, self.at.1 as f32),
        }
    }
}

/// The picture as the screen draws it at 100% or more: each device pixel shows its own picture
/// pixel. Made once the view stands still; given up as soon as the view moves or the picture goes.
fn screen(
    shown: &mut Option<(Drawn, Arc<RenderImage>)>,
    src: &RenderImage,
    key: Drawn,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    if let Some((old, img)) = shown {
        if *old == key {
            return Some(img.clone());
        }
    }
    let bgra = zoom::sample(src.as_bytes(0)?, dimensions(src), key.view(), key.size);
    let img = from_bgra(key.size, bgra)?;
    if let Some((_, old)) = shown.replace((key, img.clone())) {
        retire([old], cx);
    }
    Some(img)
}

/// Looks again once the view has stood still for [`SETTLE`], so the sharp copy is drawn then. One
/// timer at a time; it stops itself when the view stands still.
fn settle(slot: &mut Option<Task<()>>, cx: &mut Context<Dock>) {
    if slot.is_some() {
        return;
    }
    *slot = Some(cx.spawn(async move |this, cx| loop {
        cx.background_executor().timer(SETTLE).await;
        let moving = this.update(cx, |d, cx| {
            let moving = d.moved.is_some_and(|t| t.elapsed() < SETTLE);
            if !moving {
                d.settling = None;
                cx.notify();
            }
            moving
        });
        if !matches!(moving, Ok(true)) {
            break;
        }
    }));
}

/// The docked tile, and the picture it holds.
pub struct Dock {
    tile: Option<Tile>,
    /// The tile is on screen, by [`visible`], since the last frame's layout.
    visible: bool,
    /// The width the user dragged to, kept while the app runs; `None` is half the centre.
    width: Option<f32>,
    room: Room,
    focus: FocusHandle,
    /// The picture's box as the last frame measured it on screen.
    body: Rc<Cell<Option<Bounds<Pixels>>>>,
    pointer: Pointer,
    /// The display's scale: the box and the zoom are in device pixels, so 100% is one picture pixel
    /// per screen pixel whatever the scale.
    sf: f32,
    /// The picture at 100% or more, as the screen draws it now: at most one, made once the view
    /// stands still.
    shown: Option<(Drawn, Arc<RenderImage>)>,
    /// The view the last frame drew; a change of it is motion.
    last: Option<Drawn>,
    /// When the view last changed.
    moved: Option<Instant>,
    /// The timer that waits for the view to stand still, while one runs.
    settling: Option<Task<()>>,
}

/// The tile opened, closed, took another picture, or came on or left the screen. Not sent for a
/// zoom or a pan: the chats beside it label their pictures' buttons after this, and need not be
/// drawn again for those.
pub(crate) struct Changed;

impl EventEmitter<Changed> for Dock {}

impl Dock {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            tile: None,
            visible: false,
            width: None,
            room: Room::default(),
            focus: cx.focus_handle(),
            body: Rc::new(Cell::new(None)),
            pointer: Pointer::default(),
            sf: 1.,
            shown: None,
            last: None,
            moved: None,
            settling: None,
        }
    }

    /// The app laid out the centre for this frame: `room` for the chat `shown` and the `splits`
    /// beside it. No notify: the tile is drawn after it, in the same frame.
    fn lay_out(
        &mut self,
        room: Room,
        shown: Option<Sid>,
        splits: &[Sid],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.room = room;
        let owner = self.tile.as_ref().map(|t| t.origin.sid);
        let was = std::mem::replace(&mut self.visible, visible(owner, room, shown, splits));
        if self.visible != was {
            cx.emit(Changed);
        }
        if let Some(page) = self.page().cloned() {
            // Under the lightbox it is not read.
            let on = self.visible && !crate::lightbox::is_showing(cx);
            page.update(cx, |p, cx| p.set_on(on, cx));
        }
        if !self.visible {
            self.forget_view(cx);
            if was {
                self.rest(window, cx);
            }
        }
    }

    /// A picture that steps aside stands still and gives its texture back. It stays decoded: when it comes back it is
    /// drawn at once, with nothing to read and no copy to make.
    fn rest(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Content::Picture { picture, .. }) = self.tile.as_ref().map(|t| &t.content) else {
            return;
        };
        let full = picture.update(cx, |p, _| {
            p.rest();
            p.full().cloned()
        });
        if let Some(full) = full {
            cx.drop_image(full, Some(window));
        }
    }

    /// Lets the screen's copy of the picture go, and what is known of the view's motion.
    fn forget_view(&mut self, cx: &mut Context<Self>) {
        retire(self.shown.take().map(|(_, img)| img), cx);
        self.last = None;
        self.moved = None;
    }

    /// Drops the tile when its chat is no longer live.
    pub fn keep_live(&mut self, live: &[Sid], cx: &mut Context<Self>) {
        if self
            .tile
            .as_ref()
            .is_some_and(|t| !live.contains(&t.origin.sid))
        {
            self.close(cx);
        }
    }

    /// Whether the picture of `origin` is the one on screen here.
    fn shows(&self, origin: &Origin) -> bool {
        self.visible && self.tile.as_ref().is_some_and(|t| t.origin == *origin)
    }

    /// The picture that `open` gives, called `name`, of `origin`, beside the chat. With `toggle`, the
    /// picture on screen there already is closed; without, it stays. False when there is no room.
    fn offer(
        &mut self,
        origin: Origin,
        name: &str,
        toggle: bool,
        open: impl FnOnce(&mut App) -> Entity<Picture>,
        cx: &mut Context<Self>,
    ) -> bool {
        let same = self.tile.as_ref().is_some_and(|t| t.origin == origin);
        match step(same, self.visible, self.room) {
            Step::Close => {
                if toggle {
                    self.close(cx);
                }
                true
            }
            Step::NoRoom => false,
            Step::Show => {
                // A new picture starts fitted, whatever the one before it was.
                self.forget_view(cx);
                self.pointer = Pointer::default();
                let picture = open(cx);
                let watch = cx.observe(&picture, |_, _, cx| cx.notify());
                self.tile = Some(Tile {
                    origin,
                    content: Content::Picture {
                        name: name.to_owned().into(),
                        picture,
                        zoom: Zoom::Fit,
                        back: None,
                        _watch: watch,
                    },
                });
                cx.emit(Changed);
                cx.notify();
                true
            }
        }
    }

    /// The page on the tile, drawn or not.
    fn page(&self) -> Option<&Entity<Reader>> {
        match &self.tile.as_ref()?.content {
            Content::Page { reader, .. } => Some(reader),
            Content::Picture { .. } => None,
        }
    }

    /// The page `reader` of `origin`, beside the chat, in the place of what was there.
    fn show_page(&mut self, origin: Origin, reader: Entity<Reader>, cx: &mut Context<Self>) {
        self.forget_view(cx);
        self.pointer = Pointer::default();
        let from = origin.clone();
        let watch = [
            cx.observe(&reader, |_, _, cx| cx.notify()),
            cx.subscribe(&reader, move |d, page, ev: &Opens, cx| {
                d.opened_by(&from, page, ev, cx)
            }),
        ];
        self.tile = Some(Tile {
            origin,
            content: Content::Page {
                reader,
                _watch: watch,
            },
        });
        cx.emit(Changed);
        cx.notify();
    }

    /// The page opened something that is no page: a picture takes its place, with the way back to it.
    fn opened_by(
        &mut self,
        from: &Origin,
        page: Entity<Reader>,
        ev: &Opens,
        cx: &mut Context<Self>,
    ) {
        match ev {
            Opens::Picture { path, image, back } => {
                let origin = Origin {
                    sid: from.sid,
                    path: path.clone(),
                };
                let picture = Picture::open(image.clone(), None, cx);
                self.forget_view(cx);
                let watch = cx.observe(&picture, |_, _, cx| cx.notify());
                page.update(cx, |p, cx| p.set_on(false, cx));
                self.tile = Some(Tile {
                    origin,
                    content: Content::Picture {
                        name: name_of(path).to_owned().into(),
                        picture,
                        zoom: Zoom::Fit,
                        back: back.then(|| (from.clone(), page)),
                        _watch: watch,
                    },
                });
                cx.emit(Changed);
                cx.notify();
            }
            Opens::Video { name, clip, back } => {
                Lightbox::play(name, clip.clone(), cx);
                if !back {
                    self.close(cx);
                }
            }
        }
    }

    /// One step back: from a picture to its page, from a page to the one before it. Whether there was
    /// one.
    fn back(&mut self, cx: &mut Context<Self>) -> bool {
        match self.tile.as_mut().map(|t| &mut t.content) {
            Some(Content::Page { reader, .. }) => {
                let reader = reader.clone();
                reader.update(cx, |r, cx| r.back(cx))
            }
            Some(Content::Picture { back, .. }) => match back.take() {
                Some((origin, reader)) => {
                    self.show_page(origin, reader, cx);
                    true
                }
                None => false,
            },
            None => false,
        }
    }

    fn can_go_back(&self, cx: &App) -> bool {
        match self.tile.as_ref().map(|t| &t.content) {
            Some(Content::Page { reader, .. }) => reader.read(cx).can_go_back(),
            Some(Content::Picture { back, .. }) => back.is_some(),
            None => false,
        }
    }

    /// The button of the way back, where there is one.
    fn back_button(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        self.can_go_back(cx).then(|| {
            button_box("dock-back")
                .h(px(CLOSE))
                .px(px(6.))
                .gap(px(2.))
                .child(icon(Glyph::Back))
                .child("back")
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .tooltip(|window, cx| {
                    Tooltip::new("back to the page before (alt+left)").build(window, cx)
                })
                .on_click(cx.listener(|d, _, _, cx| {
                    d.back(cx);
                }))
        })
    }

    fn close_button(&self, tip: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        // A paper button on the dark bar, so it is seen as one before the pointer is on it.
        button_box("dock-close")
            .h(px(CLOSE))
            .px(px(6.))
            .gap(px(2.))
            .child(icon(Glyph::Close))
            .child("close")
            // The press leaves the keyboard where it is: in a message box, or on this tile.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
            .on_click(cx.listener(|d, _, _, cx| d.close(cx)))
    }

    /// The bar over a page, and the page.
    fn draw_page(&self, reader: &Entity<Reader>, cx: &mut Context<Self>) -> (Div, Stateful<Div>) {
        let page = reader.read(cx);
        let (name, word, sid) = (page.name(), page.word(), page.sid());
        let (path, can_save) = (page.path().to_owned(), page.data().is_some());
        let behind = page.is_behind();
        // The code of a file is one press away where a repository of the chat has it.
        let code = sid.filter(|_| crate::code::names::is_there(reader.entity_id(), &path, cx));
        let tip = SharedString::from(path.clone());
        let title = div()
            .id("dock-name")
            .min_w_0()
            .flex_1()
            .truncate()
            .child(name)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));
        let head = bar_box()
            .pr(px(4.))
            .children(self.back_button(cx))
            .child(title)
            .children(word.map(|w| div().flex_none().text_color(muted()).child(w)))
            .children(behind.then(|| {
                let page = reader.clone();
                button_box("dock-again")
                    .h(px(CLOSE))
                    .px(px(7.))
                    .child("read again")
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .tooltip(|window, cx| {
                        Tooltip::new("written since; a big file is read again only now and then")
                            .build(window, cx)
                    })
                    .on_click(move |_, _, cx| page.update(cx, |p, cx| p.read_again(cx)))
            }))
            .children(code.map(|sid| {
                button_box("dock-code")
                    .h(px(CLOSE))
                    .px(px(7.))
                    .child("code")
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .tooltip(|window, cx| {
                        Tooltip::new("this file in the code panel").build(window, cx)
                    })
                    .on_click(move |_, _, cx| super::code_dock::show_code(sid, &path, cx))
            }))
            .children(can_save.then(|| {
                let page = reader.clone();
                button_box("dock-save")
                    .h(px(CLOSE))
                    .px(px(7.))
                    .child(icon(Glyph::Download))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .tooltip(|window, cx| {
                        Tooltip::new("save it in this machine's Downloads").build(window, cx)
                    })
                    .on_click(move |_, _, cx| page.update(cx, |p, cx| p.save(cx)))
            }))
            .child(self.close_button("close the file", cx));
        let body = div()
            .id("dock-body")
            .relative()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .bg(panel())
            .overflow_hidden()
            .child(reader.clone());
        (head, body)
    }

    /// A key while the tile has the keyboard; whether it was for the tile.
    fn key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (key, m) = (ev.keystroke.key.as_str(), &ev.keystroke.modifiers);
        let plain = !(m.control || m.alt || m.platform);
        if closes_on(key) {
            // The selected text goes first, as in the chat.
            if self.page().is_none() || !select::clear(window, cx) {
                self.close(cx);
            }
            return true;
        }
        if key == "left" && m.alt {
            return self.back(cx);
        }
        match self.page().cloned() {
            Some(page) => plain && page.update(cx, |p, cx| p.scroll_by_key(key, cx)),
            None => act_of_key(key, plain).is_some_and(|a| self.act(a, cx)),
        }
    }

    pub(super) fn is_visible(&self) -> bool {
        self.visible
    }

    /// The code is to stand here: a picture that does now goes.
    pub(super) fn leave(&mut self, cx: &mut Context<Self>) {
        if self.visible {
            self.close(cx);
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.forget_view(cx);
        self.tile = None;
        self.visible = false;
        self.pointer = Pointer::default();
        cx.emit(Changed);
        cx.notify();
    }

    /// The picture's box as the last frame measured it, when it has a size.
    fn box_size(&self) -> Option<Vec2> {
        let b = self.body.get()?;
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        (w > 0. && h > 0.).then(|| zoom::device(Vec2::new(w, h), self.sf))
    }

    /// A window position as the picture's box sees it.
    fn local(&self, at: Point<Pixels>) -> Option<Vec2> {
        let b = self.body.get()?;
        Some(Vec2::new(
            (f32::from(at.x) - f32::from(b.origin.x)) * self.sf,
            (f32::from(at.y) - f32::from(b.origin.y)) * self.sf,
        ))
    }

    /// The box, the picture's size and its zoom, when the picture can be zoomed.
    fn frame(&self, cx: &App) -> Option<(Vec2, Vec2, Zoom)> {
        let boxed = self.box_size()?;
        let Content::Picture { picture, zoom, .. } = &self.tile.as_ref()?.content else {
            return None;
        };
        Some((boxed, zoomed_size(picture.read(cx))?, *zoom))
    }

    fn set_zoom(&mut self, z: Zoom, cx: &mut Context<Self>) {
        if let Some(Tile {
            content: Content::Picture { zoom, .. },
            ..
        }) = self.tile.as_mut()
        {
            *zoom = z;
            cx.notify();
        }
    }

    /// A button or a key: what it does to the zoom now.
    fn act(&mut self, a: Act, cx: &mut Context<Self>) -> bool {
        let Some((boxed, size, zoom)) = self.frame(cx) else {
            return false;
        };
        // The keys' moves are logical pixels; the zoom works in device pixels.
        let a = match a {
            Act::Move(x, y) => Act::Move(x * self.sf, y * self.sf),
            other => other,
        };
        let next = apply(a, zoom, boxed, size);
        self.set_zoom(next, cx);
        true
    }

    /// A press in the picture: a double click after a clean click fits it; any other press may start a
    /// pan. What the press means is decided by [`Pointer`].
    fn press(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let at = Vec2::new(f32::from(ev.position.x), f32::from(ev.position.y));
        let zoom = self.frame(cx).map(|(_, _, zoom)| zoom);
        if self.pointer.press(at, zoom, ev.click_count) {
            self.act(Act::Fit, cx);
        }
    }

    /// The pointer moved: a held picture follows it.
    fn drag_to(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        if ev.pressed_button != Some(MouseButton::Left) {
            self.pointer.hover();
            return;
        }
        let Some((boxed, size, _)) = self.frame(cx) else {
            return;
        };
        let to = Vec2::new(f32::from(ev.position.x), f32::from(ev.position.y));
        if let Some(z) = self.pointer.moved_to(to, boxed, size, self.sf) {
            self.set_zoom(z, cx);
        }
    }

    /// The wheel over the picture zooms about the pointer; the chat behind it does not scroll.
    fn wheel(&mut self, ev: &ScrollEvent, cx: &mut Context<Self>) {
        let dy = f32::from(ev.delta.pixel_delta(px(WHEEL_LINE)).y);
        self.zoom_about(ev.position, wheel_factor(dy), cx);
        cx.stop_propagation();
    }

    /// A pinch on a trackpad zooms about the fingers.
    fn pinch(&mut self, ev: &PinchEvent, cx: &mut Context<Self>) {
        self.zoom_about(ev.position, (1.0 + ev.delta).max(0.05), cx);
        cx.stop_propagation();
    }

    fn zoom_about(&mut self, at: Point<Pixels>, factor: f32, cx: &mut Context<Self>) {
        let Some((boxed, size, zoom)) = self.frame(cx) else {
            return;
        };
        let Some(local) = self.local(at) else {
            return;
        };
        let next = zoom::zoom_at(zoom, boxed, size, local, factor);
        self.set_zoom(next, cx);
    }
}

/// The size of a picture that can be zoomed, in its own pixels.
fn zoomed_size(picture: &Picture) -> Option<Vec2> {
    let (w, h) = picture.source().filter(|_| picture.has_pixels())?;
    Some(Vec2::new(w as f32, h as f32))
}

/// A button of the picture's title bar that keeps the keyboard where it is.
fn zoom_button(
    id: &'static str,
    label: &'static str,
    tip: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button_box(id)
        .h(px(CLOSE))
        .px(px(7.))
        .child(label)
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
        .on_click(on_click)
}

/// The grip on the tile's left edge: a drag payload only.
#[derive(Clone)]
struct DockGrip;

impl Render for DockGrip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl Render for Dock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sf = window.scale_factor();
        let (head, body) = match self.page().cloned() {
            Some(page) => self.draw_page(&page, cx),
            None => match self.draw_picture(window, cx) {
                Some(drawn) => drawn,
                None => return div().into_any_element(),
            },
        };
        self.frame_of(head, body, cx).into_any_element()
    }
}

impl Dock {
    /// The bar over a picture, and the picture.
    fn draw_picture(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Div, Stateful<Div>)> {
        let sf = self.sf;
        let boxed = self.box_size();
        let body_cell = self.body.clone();
        // The box may start between device pixels: the screen copy is moved onto the device grid, so
        // its pixels are not blended with their neighbours.
        let (snap_x, snap_y) = match self.body.get() {
            Some(b) => (
                zoom::snap(f32::from(b.origin.x), sf),
                zoom::snap(f32::from(b.origin.y), sf),
            ),
            None => (0., 0.),
        };
        let Content::Picture {
            name,
            picture,
            zoom,
            ..
        } = &self.tile.as_ref()?.content
        else {
            return None;
        };
        // Under the lightbox it stands still, as everything there does.
        if !crate::lightbox::is_showing(cx) {
            picture.update(cx, |p, cx| p.keep_moving(window, cx));
        }
        let seen = picture.read(cx);
        let size = zoomed_size(seen);
        let (image, pixels) = (seen.now().cloned(), seen.pixels().cloned());
        let (source, word) = (seen.source(), seen.word());
        let failed = seen.failed().map(str::to_owned);
        let percent = match (boxed, size) {
            (Some(b), Some(s)) => Some((zoom::scale_of(*zoom, b, s) * 100.).round() as u32),
            _ => None,
        };
        let layer = match (boxed, size) {
            (Some(b), Some(s)) => {
                // The view on the device grid: the screen's copy and the smoothed picture land on the
                // same device pixels, so the switch between them does not move the picture.
                let v = zoom::on_device(zoom::view(*zoom, b, s));
                let key = Drawn::new(b, v);
                let now = Instant::now();
                if self.last != Some(key) {
                    // The view moved: the sharp copy is out of date and goes. The smoothed picture
                    // stands in until the view has stood still.
                    if self.last.is_some() {
                        self.moved = Some(now);
                        retire(self.shown.take().map(|(_, img)| img), cx);
                        settle(&mut self.settling, cx);
                    }
                    self.last = Some(key);
                }
                let still = self.moved.is_none_or(|t| now.duration_since(t) >= SETTLE);
                let sharp = pixels
                    .filter(|_| zoom::crisp(v.scale) && still)
                    .and_then(|src| screen(&mut self.shown, &src, key, cx));
                match sharp {
                    Some(rendered) => div()
                        .absolute()
                        .left(px(snap_x))
                        .top(px(snap_y))
                        .w(px(key.size.0 as f32 / sf))
                        .h(px(key.size.1 as f32 / sf))
                        .child(img(rendered).size_full().object_fit(ObjectFit::Fill))
                        .into_any_element(),
                    // Smoothed, and the chat's small copy while the picture is read: in the same place.
                    None => div()
                        .absolute()
                        .left(px(snap_x + v.at.x / sf))
                        .top(px(snap_y + v.at.y / sf))
                        .w(px(s.x * v.scale / sf))
                        .h(px(s.y * v.scale / sf))
                        .children(image.map(|i| img(i).size_full().object_fit(ObjectFit::Fill)))
                        .into_any_element(),
                }
            }
            _ => match (image, source) {
                (Some(image), Some(source)) => fitted(image, source).into_any_element(),
                _ => div().size_full().into_any_element(),
            },
        };
        let layer = match failed {
            Some(why) => cannot_draw(&why).into_any_element(),
            None => layer,
        };
        // The zoom controls come before the close button; a picture that cannot be zoomed has none.
        let name = div().min_w_0().flex_1().truncate().child(name.clone());
        let mut head = bar_box()
            .pr(px(4.))
            .children(self.back_button(cx))
            .child(name)
            .children(word.map(|w| div().flex_none().text_color(muted()).child(w)));
        if let Some(p) = percent {
            head = head.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(zoom_button(
                        "dock-out",
                        "−",
                        "zoom out",
                        cx.listener(|d, _, _, cx| {
                            d.act(Act::Out, cx);
                        }),
                    ))
                    .child(div().min_w(px(44.)).text_center().child(format!("{p}%")))
                    .child(zoom_button(
                        "dock-in",
                        "+",
                        "zoom in",
                        cx.listener(|d, _, _, cx| {
                            d.act(Act::In, cx);
                        }),
                    ))
                    .child(zoom_button(
                        "dock-fit",
                        "fit",
                        "fit the picture (0)",
                        cx.listener(|d, _, _, cx| {
                            d.act(Act::Fit, cx);
                        }),
                    )),
            );
        }
        let head = head.child(self.close_button("close the picture", cx));
        // The picture's box: a press in it pans or fits, the wheel and a pinch zoom about the pointer,
        // and a canvas records the box for the next frame's zoom.
        let body = div()
            .id("dock-body")
            .relative()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .bg(panel())
            .overflow_hidden()
            .child(
                canvas(
                    move |bounds, window, _| {
                        if body_cell.get() != Some(bounds) {
                            body_cell.set(Some(bounds));
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|d, ev: &MouseDownEvent, _, cx| d.press(ev, cx)),
            )
            .on_scroll(cx.listener(|d, ev: &ScrollEvent, _, cx| d.wheel(ev, cx)))
            .on_pinch(cx.listener(|d, ev: &PinchEvent, _, cx| d.pinch(ev, cx)))
            .child(layer);
        Some((head, body))
    }

    /// The tile around its bar and what it shows, as wide as it was dragged, with the grip.
    fn frame_of(
        &mut self,
        head: Div,
        body: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let centre = self.room.centre;
        let width = clamp(self.width.unwrap_or(half(centre)), centre);
        let grip = resize_handle::<DockGrip, DockGrip>("dock-grip", Axis::Horizontal)
            .inside(HandleEdge::Leading)
            .on_drag(DockGrip, |grip, _, _, cx| cx.new(|_| grip.clone()))
            .on_drag_move::<DockGrip>(cx.listener(|d, ev: &DragMoveEvent<DockGrip>, _, cx| {
                d.pointer.edge();
                let x = f32::from(ev.event.position.x);
                d.width = Some(clamp(d.room.right - x, d.room.centre));
                cx.notify();
            }));
        // Esc closes it while the tile has the keyboard. Focus is taken by a click on it, and an
        // open floating panel, which intercepts Esc before the keyboard, still gets the key first.
        // The zoom keys act on the picture only while it has the keyboard, never in a message box.
        div()
            .id("dock-tile")
            .relative()
            .flex_none()
            .h_full()
            .w(px(width))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|d, ev: &KeyDownEvent, window, cx| {
                if d.key(ev, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_mouse_move(cx.listener(|d, ev: &MouseMoveEvent, _, cx| d.drag_to(ev, cx)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|d, ev: &MouseUpEvent, _, _| {
                    let at = Vec2::new(f32::from(ev.position.x), f32::from(ev.position.y));
                    d.pointer.release(at);
                }),
            )
            .child(win().size_full().overflow_hidden().child(head).child(body))
            .child(grip)
    }
}

/// The entity the app installed, found by the thumbnails and the lightbox.
struct Docked(Entity<Dock>);

impl Global for Docked {}

fn docked(cx: &App) -> Option<Entity<Dock>> {
    cx.try_global::<Docked>().map(|g| g.0.clone())
}

/// Makes the one docked tile and lets [`open`] find it. The app renders it beside the chat.
pub fn install(cx: &mut App) -> Entity<Dock> {
    let dock = cx.new(Dock::new);
    cx.set_global(Docked(dock.clone()));
    dock
}

/// Redraws the entity of `cx` whenever the tile opens, closes or changes its picture ([`Changed`]): a
/// transcript labels its pictures' buttons after it.
pub(crate) fn watch<T: 'static>(cx: &mut Context<T>) -> Option<Subscription> {
    let dock = docked(cx)?;
    Some(cx.subscribe(&dock, |_, _, _: &Changed, cx| cx.notify()))
}

/// Opens the picture `image`, called `name`, of `origin` beside its chat; `copies` are the chat's
/// small ones of it. False when there is no room: the caller then opens the lightbox. The picture on
/// screen there, pressed again, closes.
pub(crate) fn open(
    origin: Origin,
    name: &str,
    image: Arc<Image>,
    copies: &Copies,
    cx: &mut App,
) -> bool {
    let Some(dock) = docked(cx) else {
        return false;
    };
    let read = |cx: &mut App| Picture::open(image, Some(copies), cx);
    dock.update(cx, |d, cx| d.offer(origin, name, true, read, cx))
}

/// Shows `picture`, called `name`, of `origin` beside its chat, and leaves it there when it is there
/// already (the lightbox's button: the picture it holds moves over as it is). False when there is no
/// room.
pub(crate) fn show_beside(
    origin: Origin,
    name: &str,
    picture: Entity<Picture>,
    cx: &mut App,
) -> bool {
    let Some(dock) = docked(cx) else {
        return false;
    };
    dock.update(cx, |d, cx| d.offer(origin, name, false, |_| picture, cx))
}

/// The page of the file at `path` of the chat `sid`, when it is on screen beside it.
pub(crate) fn page_of(sid: Sid, path: &str, cx: &App) -> Option<Entity<Reader>> {
    let dock = docked(cx)?;
    let page = dock.read(cx).page().filter(|_| dock.read(cx).visible)?;
    let same = page.read(cx).sid() == Some(sid) && page.read(cx).path() == path;
    same.then(|| page.clone())
}

/// The page on the tile.
pub(crate) fn page(cx: &App) -> Option<Entity<Reader>> {
    docked(cx)?.read(cx).page().cloned()
}

/// Shows the page `reader` of `origin` beside its chat. False when there is no room.
pub(crate) fn show_page(origin: Origin, reader: Entity<Reader>, cx: &mut App) -> bool {
    let Some(dock) = docked(cx).filter(|d| d.read(cx).room.holds()) else {
        return false;
    };
    dock.update(cx, |d, cx| d.show_page(origin, reader, cx));
    true
}

/// Whether the picture of `origin` is on screen beside its chat: its button then closes it.
pub(crate) fn is_beside(origin: &Origin, cx: &App) -> bool {
    docked(cx).is_some_and(|d| d.read(cx).shows(origin))
}

/// Whether a picture would open beside the chat now. The lightbox's button shows only then.
pub(crate) fn can_open(cx: &App) -> bool {
    docked(cx).is_some_and(|d| d.read(cx).room.holds())
}

/// The words on a picture's button: what a press does now. `small`: a thumbnail that cannot hold
/// "open beside".
pub(crate) fn beside_label(is_beside: bool, small: bool) -> &'static str {
    match (is_beside, small) {
        (true, _) => "close",
        (false, true) => "beside",
        (false, false) => "open beside",
    }
}

/// The "open beside" button of a picture: an ordinary paper button with an ink label, as wide as its
/// words, so it reads on the chat's white and on the lightbox's bar alike. `held` while its picture
/// is on screen beside the chat: it looks pressed, and a press closes the picture. Its click is its
/// own: it never reaches the picture it sits under.
pub(crate) fn beside_button(
    id: impl Into<ElementId>,
    label: &'static str,
    held: bool,
) -> Stateful<Div> {
    let button = if held {
        button_held(id)
    } else {
        button_box(id)
    };
    button.h(px(BESIDE_H)).child(label)
}

impl super::FemmeApp {
    /// Called from `render`, before anything of the centre is drawn: measures the centre and decides
    /// whether the picture is on screen in this frame. A tile that left the screen with the keyboard
    /// gives it back to the centre.
    pub(super) fn lay_out_dock(
        &mut self,
        viewport: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.fold_for_code(cx);
        // The org covers every chat; an app's screen, a terminal or a card covers the one shown.
        let (shown, splits) = match self.centre_now(cx) {
            Centre::Org => (None, Vec::new()),
            Centre::Transcript(sid) => (Some(sid), self.split_sids()),
            _ => (None, self.split_sids()),
        };
        let (left, right) = span(viewport, f32::from(self.sidebar.read(cx).width()));
        let room = Room {
            centre: right - left,
            right,
            splits: splits.len(),
        };
        self.dock.update(cx, |d, cx| {
            d.lay_out(room, shown, &splits, window, cx);
        });
        let dock = self.dock.read(cx);
        if !dock.visible && dock.focus.is_focused(window) {
            self.land_focus(window, cx);
        }
        self.lay_out_code(room, shown, &splits, window, cx);
    }

    /// The centre's content with the docked picture, or the code, beside it while that is on screen:
    /// `grid` (the chat and its tiles) keeps the left, the tile the right. The grid stays
    /// the first child either way, so opening and closing the picture never moves it.
    pub(super) fn beside(&self, grid: gpui::AnyElement, cx: &App) -> gpui::AnyElement {
        let docked = self.dock.read(cx).visible;
        div()
            .id("centre-beside")
            .size_full()
            .flex()
            .gap(GUTTER)
            .child(div().flex_1().min_w_0().h_full().child(grid))
            .when(docked, |d| d.child(self.dock.clone()))
            .when(self.code.read(cx).is_on(), |d| d.child(self.code.clone()))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::tests::{colour, gif, pass, png, png_of, textures, trace, GREEN, RED};
    use femme_proto::Id;
    use gpui::{size, TestAppContext, VisualTestContext};

    #[test]
    fn the_centre_is_measured_between_sidebar_and_strip() {
        // A 2560 window with a 300 px sidebar: the chat starts a gutter past the sidebar and ends
        // a gutter before the strip.
        let (left, right) = span(2560., 300.);
        assert_eq!(left, 312.);
        assert_eq!(right, 2560. - 6. - 28. - 6.);
    }

    #[test]
    fn both_halves_keep_their_minimum_or_there_is_no_room() {
        assert!(fits(2. * MIN_HALF + 6.));
        assert!(!fits(2. * MIN_HALF + 5.), "one pixel short");
        // The narrow window of 1280 px, sidebar open: the centre is about 950 px.
        assert!(!fits(950.));
    }

    #[test]
    fn half_is_the_default_and_a_drag_is_held_in_the_room() {
        assert_eq!(half(2000.), 997.);
        assert_eq!(
            clamp(100., 2000.),
            MIN_HALF,
            "the picture keeps its minimum"
        );
        assert_eq!(
            clamp(1900., 2000.),
            2000. - 6. - MIN_HALF,
            "the chat keeps its minimum"
        );
        assert_eq!(clamp(700., 2000.), 700., "a width the room holds stands");
    }

    #[test]
    fn a_picture_belongs_to_its_chat_on_screen() {
        let (a, b, c) = (Id(1), Id(2), Id(3));
        assert!(on_screen(a, Some(a), &[]), "the chat shown");
        assert!(on_screen(b, Some(a), &[b]), "a tile beside it");
        assert!(!on_screen(c, Some(a), &[b]), "another chat hides it");
        assert!(!on_screen(a, None, &[]), "no chat shown");
    }

    /// A centre `centre` wide with `splits` chats beside the one shown.
    fn room(centre: f32, splits: usize) -> Room {
        Room {
            centre,
            right: centre,
            splits,
        }
    }

    const WIDE: f32 = 2000.;
    const NARROW: f32 = 950.;

    #[test]
    fn a_request_shows_closes_or_finds_no_room() {
        let wide = room(WIDE, 0);
        assert_eq!(step(false, false, wide), Step::Show, "nothing there yet");
        assert_eq!(step(false, true, wide), Step::Show, "another one: replaced");
        assert_eq!(step(true, true, wide), Step::Close, "the same one again");
        assert_eq!(
            step(false, false, room(WIDE, 5)),
            Step::NoRoom,
            "six chats: the lightbox"
        );
        assert_eq!(
            step(false, false, room(NARROW, 0)),
            Step::NoRoom,
            "too narrow for both: the lightbox"
        );
    }

    #[test]
    fn the_button_of_a_picture_that_stepped_aside_opens_the_lightbox() {
        assert_eq!(step(true, false, room(NARROW, 0)), Step::NoRoom);
        assert_eq!(step(true, false, room(WIDE, 5)), Step::NoRoom);
        assert_eq!(step(true, false, room(WIDE, 0)), Step::Show, "room again");
    }

    #[test]
    fn a_narrow_window_hides_the_picture_and_a_wide_one_brings_it_back() {
        let a = Id(1);
        let seen = |centre| visible(Some(a), room(centre, 0), Some(a), &[]);
        assert!(seen(WIDE));
        assert!(!seen(NARROW), "the chat keeps the whole centre");
        assert!(!seen(2. * MIN_HALF + 5.), "one pixel short");
        assert!(seen(2. * MIN_HALF + 6.), "the narrowest that holds both");
        assert!(seen(WIDE), "wide again: back by itself");
    }

    #[test]
    fn a_picture_never_makes_a_seventh_tile() {
        let (a, b) = (Id(1), Id(2));
        let others: Vec<Sid> = (3..8).map(Id).collect();
        // Its chat A left the screen for B, and five chats were opened beside B: six tiles.
        assert!(!visible(Some(a), room(WIDE, 5), Some(b), &others));
        // Back to A with the five still there, or A added as the last of them.
        assert!(!visible(Some(a), room(WIDE, 5), Some(a), &others));
        let with_a = [&others[..4], &[a]].concat();
        assert!(!visible(Some(a), room(WIDE, 5), Some(b), &with_a));
        // One of them closed: the picture is the sixth.
        assert!(visible(Some(a), room(WIDE, 4), Some(a), &others[..4]));
    }

    #[test]
    fn a_picture_is_hidden_without_its_chat_or_any_chosen() {
        let (a, b) = (Id(1), Id(2));
        assert!(!visible(Some(a), room(WIDE, 0), Some(b), &[]));
        assert!(!visible(Some(a), room(WIDE, 0), None, &[]), "the org view");
        assert!(visible(Some(a), room(WIDE, 1), Some(b), &[a]));
        assert!(!visible(None, room(WIDE, 0), Some(a), &[]), "none chosen");
    }

    #[test]
    fn a_button_says_what_its_press_does() {
        assert_eq!(beside_label(false, false), "open beside");
        assert_eq!(beside_label(false, true), "beside");
        assert_eq!(beside_label(true, false), "close");
        assert_eq!(beside_label(true, true), "close");
    }

    #[test]
    fn only_esc_closes_the_tile() {
        assert!(closes_on("escape"));
        assert!(!closes_on("enter"));
        assert!(!closes_on("space"));
        assert!(!closes_on("backspace"));
    }

    /// The app, as far as the tile sees it: it lays the centre out and draws the tile beside a chat.
    struct Shell {
        dock: Entity<Dock>,
        shown: Option<Sid>,
    }

    impl Render for Shell {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let shown = self.shown;
            self.dock
                .update(cx, |d, cx| d.lay_out(room(WIDE, 0), shown, &[], window, cx));
            let visible = self.dock.read(cx).visible;
            div()
                .size_full()
                .flex()
                .children(visible.then(|| self.dock.clone()))
        }
    }

    /// Counts how often it is told that the tile changed.
    struct Listener {
        told: usize,
        _dock: Option<Subscription>,
    }

    struct Stage<'a> {
        cx: &'a mut VisualTestContext,
        shell: Entity<Shell>,
        dock: Entity<Dock>,
        listener: Entity<Listener>,
    }

    const CHAT: Sid = Id(1);

    /// The tile on a screen of scale `sf`, with `file` beside [`CHAT`].
    fn stage(cx: &mut TestAppContext, sf: f32, file: Arc<Image>) -> Stage<'_> {
        cx.update(gpui_component::init);
        let dock = cx.update(install);
        let listener = cx.new(|cx| Listener {
            told: 0,
            _dock: watch(cx),
        });
        cx.update(|cx| {
            cx.observe(&listener, |l, cx| l.update(cx, |l, _| l.told += 1))
                .detach()
        });
        let inner = dock.clone();
        let (shell, cx) = cx.add_window_view(|_, cx| {
            cx.observe(&inner, |_, _, cx| cx.notify()).detach();
            Shell {
                dock: inner,
                shown: Some(CHAT),
            }
        });
        cx.simulate_resize(size(px(1111.), px(777.)));
        let window = cx.update(|window, _| {
            window.activate_window();
            window.window_handle()
        });
        cx.simulate_window_scale_factor_change(window, sf);
        cx.run_until_parked();
        let mut stage = Stage {
            cx,
            shell,
            dock,
            listener,
        };
        assert!(stage.show(1, file));
        stage
    }

    impl Stage<'_> {
        fn show(&mut self, n: u32, file: Arc<Image>) -> bool {
            let shown = self.cx.update(|_, cx| {
                let origin = Origin {
                    sid: CHAT,
                    path: n.to_string(),
                };
                let copies = Copies {
                    source: (1, 1),
                    moves: false,
                    sf: 1.,
                    boxes: Vec::new(),
                    list: Vec::new(),
                };
                open(origin, "a.png", file, &copies, cx)
            });
            self.cx.run_until_parked();
            // The box is measured in one frame and used in the next.
            self.cx.update(|window, _| window.refresh());
            self.cx.run_until_parked();
            shown
        }

        fn picture(&self) -> Entity<Picture> {
            self.dock
                .read_with(&*self.cx, |d, _| match &d.tile.as_ref().unwrap().content {
                    Content::Picture { picture, .. } => picture.clone(),
                    Content::Page { .. } => panic!("a page"),
                })
        }

        fn full(&self) -> Arc<RenderImage> {
            let picture = self.picture();
            picture.read_with(&*self.cx, |p, _| p.full().unwrap().clone())
        }

        fn zoom(&self) -> Zoom {
            self.dock
                .read_with(&*self.cx, |d, _| match &d.tile.as_ref().unwrap().content {
                    Content::Picture { zoom, .. } => *zoom,
                    Content::Page { .. } => panic!("a page"),
                })
        }

        fn act(&mut self, a: Act) {
            self.dock.update(self.cx, |d, cx| d.act(a, cx));
            self.cx.run_until_parked();
        }

        /// The chat goes, or comes back.
        fn chat(&mut self, shown: bool) {
            self.shell.update(self.cx, |s, cx| {
                s.shown = shown.then_some(CHAT);
                cx.notify();
            });
            self.cx.run_until_parked();
        }

        fn told(&self) -> usize {
            self.listener.read_with(&*self.cx, |l, _| l.told)
        }

        /// The middle of the picture's box in the window.
        fn middle(&self) -> Point<Pixels> {
            self.dock
                .read_with(&*self.cx, |d, _| d.body.get().unwrap().center())
        }
    }

    #[gpui::test]
    fn a_zoom_or_a_pan_is_no_news_for_the_chats(cx: &mut TestAppContext) {
        let mut s = stage(cx, 1., png(1600, 1200, RED));
        let opened = s.told();
        assert!(opened > 0, "opening is");
        for a in [Act::In, Act::In, Act::Move(9., 9.), Act::Out, Act::Fit] {
            s.act(a);
        }
        pass(500, s.cx);
        assert_eq!(s.told(), opened);
        s.show(2, png(20, 20, RED));
        let other = s.told();
        assert!(other > opened, "another picture is");
        s.chat(false);
        let hidden = s.told();
        assert!(hidden > other, "a picture that steps aside is");
        s.chat(true);
        let back = s.told();
        assert!(back > hidden, "and one that comes back");
        s.dock.update(s.cx, |d, cx| d.close(cx));
        s.cx.run_until_parked();
        assert!(s.told() > back, "closing is");
    }

    #[gpui::test]
    fn a_picture_that_steps_aside_gives_its_texture_back_and_returns_as_it_was(
        cx: &mut TestAppContext,
    ) {
        // Larger than its box: it is drawn smoothed, from the whole picture's own texture.
        let mut s = stage(cx, 1., png(1600, 1200, RED));
        let full = s.full();
        assert_eq!(textures(&[trace(&full)], s.cx), 1);
        s.chat(false);
        assert_eq!(textures(&[trace(&full)], s.cx), 0);
        s.chat(true);
        assert_eq!(textures(&[trace(&full)], s.cx), 1);
        assert!(Arc::ptr_eq(&full, &s.full()), "no copy was made of it");
    }

    #[gpui::test]
    fn pictures_that_were_replaced_or_closed_leave_no_texture(cx: &mut TestAppContext) {
        let mut s = stage(cx, 1., png(300, 200, RED));
        let mut seen = vec![trace(&s.full())];
        for n in 2..8 {
            assert!(s.show(n, png(300 + n, 200, RED)));
            s.act(Act::In);
            pass(500, s.cx);
            seen.push(trace(&s.full()));
        }
        assert_eq!(textures(&seen, s.cx), 1, "the one on screen");
        s.dock.update(s.cx, |d, cx| d.close(cx));
        s.cx.run_until_parked();
        pass(500, s.cx);
        assert_eq!(textures(&seen, s.cx), 0);
    }

    /// A picture in which every pixel is another colour than its neighbours.
    fn grain(w: u32, h: u32) -> image::RgbaImage {
        image::RgbaImage::from_fn(w, h, |x, y| {
            image::Rgba([
                (x % 251) as u8,
                (y % 241) as u8,
                ((x * 7 + y * 3) % 239) as u8,
                255,
            ])
        })
    }

    #[gpui::test]
    fn a_hundred_percent_is_one_picture_pixel_per_device_pixel_on_any_screen(
        cx: &mut TestAppContext,
    ) {
        let grain = grain(4000, 2500);
        let file = png_of(&grain);
        let mut s = stage(cx, 1., file);
        for sf in [1., 1.25, 1.5, 1.75, 2.] {
            let window = s.cx.update(|window, _| window.window_handle());
            s.cx.simulate_window_scale_factor_change(window, sf);
            s.cx.run_until_parked();
            s.act(Act::Fit);
            while zoom_scale(&s) < 0.999 {
                s.act(Act::In);
            }
            let off = (zoom_scale(&s) - 1.).abs();
            assert!(off < 1e-6, "a whole step stops at 100 % at {sf}");
            // The view must stand still by the clock on the wall too.
            std::thread::sleep(SETTLE);
            pass(500, s.cx);
            let (key, copy) = s.dock.read_with(&*s.cx, |d, _| {
                let (key, copy) = d.shown.as_ref().expect("the sharp copy is there");
                (*key, copy.clone())
            });
            let (w, h) = dimensions(&copy);
            let boxed = s.dock.read_with(&*s.cx, |d, _| d.box_size().unwrap());
            assert_eq!((w, h), (boxed.x.round() as u32, boxed.y.round() as u32));
            let bytes = copy.as_bytes(0).unwrap();
            for (x, y) in [(0, 0), (1, 0), (w / 2, h / 2), (w - 1, h - 1)] {
                let px = &bytes[((y * w + x) * 4) as usize..][..4];
                let (sx, sy) = (x as i32 - key.at.0, y as i32 - key.at.1);
                let want = grain.get_pixel(sx as u32, sy as u32).0;
                assert_eq!([px[2], px[1], px[0], px[3]], want, "at {x},{y}, scale {sf}");
            }
        }
    }

    fn zoom_scale(s: &Stage) -> f32 {
        s.dock.read_with(&*s.cx, |d, cx| {
            let (boxed, size, zoom) = d.frame(cx).unwrap();
            zoom::scale_of(zoom, boxed, size)
        })
    }

    /// Presses and lets go at `at`, as the `clicks`th of a series.
    fn click(s: &mut Stage, at: Point<Pixels>, clicks: usize) {
        s.cx.simulate_event(MouseDownEvent {
            position: at,
            button: MouseButton::Left,
            click_count: clicks,
            ..Default::default()
        });
        s.cx.simulate_event(MouseUpEvent {
            position: at,
            button: MouseButton::Left,
            click_count: clicks,
            ..Default::default()
        });
    }

    #[gpui::test]
    fn a_double_click_fits_though_the_hand_is_not_still(cx: &mut TestAppContext) {
        let mut s = stage(cx, 1., png(1600, 1200, RED));
        s.act(Act::In);
        assert_ne!(s.zoom(), Zoom::Fit);
        let at = s.middle();
        click(&mut s, at, 1);
        for d in [1., 2.] {
            let to = at + gpui::point(px(d), px(0.));
            s.cx.simulate_mouse_move(to, None, gpui::Modifiers::default());
        }
        click(&mut s, at + gpui::point(px(2.), px(0.)), 2);
        assert_eq!(s.zoom(), Zoom::Fit);
    }

    #[gpui::test]
    fn a_drag_pans_and_its_end_starts_no_double_click(cx: &mut TestAppContext) {
        let mut s = stage(cx, 1., png(1600, 1200, RED));
        s.act(Act::In);
        s.act(Act::In);
        let (at, before) = (s.middle(), s.zoom());
        let to = at + gpui::point(px(50.), px(0.));
        let left = MouseButton::Left;
        s.cx.simulate_mouse_down(at, left, gpui::Modifiers::default());
        s.cx.simulate_mouse_move(to, Some(left), gpui::Modifiers::default());
        s.cx.simulate_mouse_up(to, left, gpui::Modifiers::default());
        let panned = s.zoom();
        assert_ne!(panned, before);
        click(&mut s, to, 2);
        assert_eq!(s.zoom(), panned, "not a double click: it stays where it is");
    }

    /// A page of the chat on the tile: a document with a picture beside it.
    fn page_stage(cx: &mut TestAppContext) -> (Stage<'_>, Entity<Reader>) {
        use crate::code::Wire;
        let s = stage(cx, 1., png(20, 20, RED));
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"/>"#;
        let wire = Wire::Fake(Rc::new(move |path, _| match path {
            "read:/w/a.md" => (200, "# A\n\n[b](b.md) ![c](c.svg)".to_owned()),
            "read:/w/b.md" => (200, "# B".to_owned()),
            "read:/w/c.svg" => (200, svg.to_owned()),
            p if p.contains("stamp") => (200, r#"{"stamp":"1"}"#.to_owned()),
            _ => (404, "no such file or folder".to_owned()),
        }));
        s.cx.update(|_, cx| {
            crate::reader::install(wire, cx);
            let wanted = crate::reader::linked("a.md", "/w").unwrap();
            crate::reader::open(CHAT, wanted, cx);
        });
        s.cx.run_until_parked();
        let page = s.cx.update(|_, cx| page(cx)).expect("a page");
        (s, page)
    }

    impl Stage<'_> {
        fn press(&mut self, key: &str) {
            let focus = self.dock.read_with(&*self.cx, |d, _| d.focus.clone());
            self.cx.update(|window, cx| window.focus(&focus, cx));
            self.cx.simulate_keystrokes(key);
            self.cx.run_until_parked();
        }

        fn follow(&mut self, page: &Entity<Reader>, link: &str) {
            page.update(self.cx, |p, cx| p.follow(link, cx));
            self.cx.run_until_parked();
        }

        fn has_page(&mut self) -> bool {
            self.cx.update(|_, cx| page(cx).is_some())
        }

        fn steps_back(&mut self) -> bool {
            self.dock.read_with(&*self.cx, |d, cx| d.can_go_back(cx))
        }
    }

    #[gpui::test]
    fn a_file_stands_where_a_picture_does_and_esc_closes_it(cx: &mut TestAppContext) {
        let (mut s, page) = page_stage(cx);
        assert_eq!(
            page.read_with(&*s.cx, |p, _| p.path().to_owned()),
            "/w/a.md"
        );
        assert!(!s.steps_back(), "the picture before it was the chat's");
        // The same link again: the same page.
        s.cx.update(|_, cx| {
            let again = crate::reader::linked("a.md#a", "/w").unwrap();
            crate::reader::open(CHAT, again, cx);
        });
        assert_eq!(s.cx.update(|_, cx| super::page(cx)), Some(page));
        s.press("escape");
        assert!(!s.has_page());
        assert!(!s.dock.read_with(&*s.cx, |d, _| d.visible));
    }

    #[gpui::test]
    fn a_picture_of_a_page_has_the_way_back_to_it(cx: &mut TestAppContext) {
        let (mut s, page) = page_stage(cx);
        s.follow(&page, "b.md");
        s.follow(&page, "c.svg");
        assert!(!s.has_page(), "the picture is there");
        assert_eq!(s.zoom(), Zoom::Fit);
        assert!(s.steps_back());
        s.press("alt-left");
        assert!(s.has_page());
        let path = |s: &Stage| page.read_with(&*s.cx, |p, _| p.path().to_owned());
        assert_eq!(path(&s), "/w/b.md");
        s.press("alt-left");
        assert_eq!(path(&s), "/w/a.md");
        assert!(!s.steps_back());
        s.press("alt-left");
        assert!(s.has_page(), "nothing before it: it stays");
    }

    #[gpui::test]
    fn a_page_goes_and_comes_with_its_chat(cx: &mut TestAppContext) {
        let (mut s, page) = page_stage(cx);
        s.chat(false);
        assert!(!s.dock.read_with(&*s.cx, |d, _| d.visible));
        s.chat(true);
        assert!(s.dock.read_with(&*s.cx, |d, _| d.visible));
        assert_eq!(s.cx.update(|_, cx| super::page(cx)), Some(page));
    }

    #[gpui::test]
    fn a_gif_moves_beside_the_chat_and_rests_while_it_is_hidden(cx: &mut TestAppContext) {
        let mut s = stage(cx, 1., gif(&[RED, GREEN], 40));
        assert_eq!(colour(&s.full()), RED);
        pass(45, s.cx);
        assert_eq!(colour(&s.full()), GREEN);
        s.chat(false);
        let resting = s.full().id;
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(2));
            pass(50, s.cx);
        }
        assert_eq!(s.full().id, resting);
    }

    #[test]
    fn the_tiles_are_six_with_the_picture_among_them() {
        assert!(has_slot(0));
        assert!(has_slot(4), "the chat, four beside it and the picture: six");
        assert!(!has_slot(5), "the picture would be a seventh tile");
    }
}
