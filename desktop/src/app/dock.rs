//! A picture beside the chat. The centre's right half holds a docked tile with one picture from a
//! chat on screen; the chat and its tiles (`split.rs`) keep the left half. The tile is the reusable
//! docked column of the centre: its content is a picture today, and any other content would be one
//! more [`Content`] variant. Its state lives as long as the app: a restart clears it, as it clears
//! the chats beside the selected one.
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
use std::io::Cursor;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use femme_proto::Sid;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    canvas, div, img, px, App, AppContext as _, Axis, Bounds, ClickEvent, Context, Div,
    DragMoveEvent, ElementId, Empty, Entity, FocusHandle, Global, Image, ImageSource,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement as _, PinchEvent, Pixels, Point, Render,
    RenderImage, ScrollEvent, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Subscription, Task, Window,
};
use gpui_component::resizable::HandleEdge;
use gpui_component::resize_handle;
use gpui_component::tooltip::Tooltip;
use image::{Frame, ImageBuffer, ImageReader, RgbaImage};

use super::split::MAX_TILES;
use crate::frame::Centre;
use crate::theme::{panel, GUTTER, STRIP_W};
use crate::transcript::thumb::picture;
use crate::ui::{button_box, button_held, icon, name_bar, win, Glyph};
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
    fn holds(self) -> bool {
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

/// Where a picture's pixels are: read once, the first time it is shown. `whole` is the picture as
/// gpui draws it (smoothed), made when the picture is on screen and given back to the app when it
/// goes or steps aside; the pixels stay, so it comes back without a read.
enum Source {
    Unread,
    Read {
        rgba: Arc<RgbaImage>,
        whole: Option<Arc<RenderImage>>,
    },
    /// Not readable as pixels (an SVG, say): such a picture is drawn fitted, as it always was.
    Unreadable,
}

/// What a docked tile shows. A picture today.
enum Content {
    Picture {
        name: SharedString,
        image: Arc<Image>,
        /// The picture's size in its own pixels. `None` when its header cannot be read: the picture
        /// is then drawn fitted, with no zoom.
        size: Option<Vec2>,
        zoom: Zoom,
        pixels: Source,
    },
}

/// The tile: where its content came from, and the content. At most one.
struct Tile {
    origin: Origin,
    content: Content,
}

/// The picture's size in its own pixels, from its header.
fn picture_size(image: &Image) -> Option<Vec2> {
    let reader = ImageReader::new(Cursor::new(image.bytes()))
        .with_guessed_format()
        .ok()?;
    let (w, h) = reader.into_dimensions().ok()?;
    Some(Vec2::new(w as f32, h as f32))
}

/// A picture's pixels, and the whole picture as gpui draws it. Runs off the main thread (see
/// [`Dock::read_pixels`]); `None` when the pixels cannot be read.
fn decode(image: &Image) -> Option<(Arc<RgbaImage>, Arc<RenderImage>)> {
    let rgba = Arc::new(image::load_from_memory(image.bytes()).ok()?.to_rgba8());
    let whole = bgra(rgba.dimensions(), rgba.as_raw().clone())?;
    Some((rgba, whole))
}

/// The picture's pixels and the whole picture as gpui draws it, once they are read. `None` until
/// the background read has finished (gpui draws the picture meanwhile) and when they cannot be read.
fn pixels_of(pixels: &mut Source) -> Option<(Arc<RgbaImage>, Arc<RenderImage>)> {
    let Source::Read { rgba, whole } = pixels else {
        return None;
    };
    let made = match whole {
        Some(made) => made.clone(),
        None => {
            let made = bgra(rgba.dimensions(), rgba.as_raw().clone())?;
            *whole = Some(made.clone());
            made
        }
    };
    Some((rgba.clone(), made))
}

/// A screen image from RGBA pixels: the BGRA order the screen takes.
fn bgra(size: (u32, u32), mut rgba: Vec<u8>) -> Option<Arc<RenderImage>> {
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    let buffer = ImageBuffer::from_raw(size.0, size.1, rgba)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(buffer)])))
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
/// pixel. Made once the view stands still; dropped as soon as the view moves or the picture goes.
fn screen(
    shown: &mut Option<(Drawn, Arc<RenderImage>)>,
    src: &RgbaImage,
    key: Drawn,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    if let Some((old, img)) = shown {
        if *old == key {
            return Some(img.clone());
        }
    }
    let rgba = zoom::sample(src.as_raw(), src.dimensions(), key.view(), key.size);
    let img = bgra(key.size, rgba)?;
    if let Some((_, old)) = shown.replace((key, img.clone())) {
        cx.drop_image(old, Some(window));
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
    /// Copies of pictures that left the tile, waiting for a frame: gpui frees a texture only with a
    /// window to free it from, and an event has none. Freed by [`Dock::release_retired`].
    retired: Vec<Arc<RenderImage>>,
}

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
            retired: Vec::new(),
        }
    }

    /// The app laid out the centre for this frame: `room` for the chat `shown` and the `splits`
    /// beside it. No notify: the tile and the transcripts are drawn after it, in the same frame.
    fn lay_out(&mut self, room: Room, shown: Option<Sid>, splits: &[Sid]) {
        self.room = room;
        let owner = self.tile.as_ref().map(|t| t.origin.sid);
        self.visible = visible(owner, room, shown, splits);
        if !self.visible {
            self.hide_copies();
            self.last = None;
            self.moved = None;
        }
    }

    /// While the picture is not on screen, its copies on the screen go back to the app: the sharp
    /// copy and the whole picture as gpui draws it. Its pixels stay, so it comes back without a read.
    fn hide_copies(&mut self) {
        if let Some((_, img)) = self.shown.take() {
            self.retired.push(img);
        }
        if let Some(Tile {
            content:
                Content::Picture {
                    pixels: Source::Read { whole, .. },
                    ..
                },
            ..
        }) = self.tile.as_mut()
        {
            if let Some(img) = whole.take() {
                self.retired.push(img);
            }
        }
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

    /// The picture `image`, called `name`, of `origin`, beside the chat. With `toggle`, the picture
    /// on screen there already is closed; without, it stays. False when there is no room.
    fn offer(
        &mut self,
        origin: Origin,
        name: &str,
        image: Arc<Image>,
        toggle: bool,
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
                let size = picture_size(&image);
                self.drop_shown();
                self.last = None;
                self.moved = None;
                self.pointer = Pointer::default();
                self.read_pixels(image.clone(), cx);
                self.tile = Some(Tile {
                    origin,
                    content: Content::Picture {
                        name: name.to_owned().into(),
                        image,
                        size,
                        zoom: Zoom::Fit,
                        pixels: Source::Unread,
                    },
                });
                cx.notify();
                true
            }
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.drop_shown();
        self.tile = None;
        self.visible = false;
        self.pointer = Pointer::default();
        self.last = None;
        self.moved = None;
        cx.notify();
    }

    /// Hands the picture's copies to [`Dock::release_retired`]: the screen's copy and the whole
    /// picture as gpui draws it. Called before the tile goes or takes another picture.
    fn drop_shown(&mut self) {
        if let Some((_, img)) = self.shown.take() {
            self.retired.push(img);
        }
        if let Some(Tile {
            content: Content::Picture { pixels, .. },
            ..
        }) = self.tile.as_mut()
        {
            if let Source::Read {
                whole: Some(whole), ..
            } = std::mem::replace(pixels, Source::Unread)
            {
                self.retired.push(whole);
            }
        }
    }

    /// Frees the pictures that left the tile. Called by the app each frame, with the window that
    /// draws it: a texture is freed from that window, and one taken out during an event is kept.
    fn release_retired(&mut self, window: &mut Window, cx: &mut App) {
        for img in self.retired.drain(..) {
            cx.drop_image(img, Some(window));
        }
    }

    /// Reads the picture's pixels in the background, then hands them to the tile if it still shows
    /// that picture. Until then the picture is drawn by gpui, as before.
    fn read_pixels(&self, image: Arc<Image>, cx: &mut Context<Self>) {
        let for_read = image.clone();
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { decode(&for_read) })
                .await;
            this.update(cx, |d, cx| {
                if let Some(Tile {
                    content:
                        Content::Picture {
                            image: now,
                            pixels: pixels @ Source::Unread,
                            ..
                        },
                    ..
                }) = d.tile.as_mut()
                {
                    if Arc::ptr_eq(now, &image) {
                        *pixels = match read {
                            Some((rgba, whole)) => Source::Read {
                                rgba,
                                whole: Some(whole),
                            },
                            None => Source::Unreadable,
                        };
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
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
    fn frame(&self) -> Option<(Vec2, Vec2, Zoom)> {
        let boxed = self.box_size()?;
        let Content::Picture { size, zoom, .. } = &self.tile.as_ref()?.content;
        Some((boxed, (*size)?, *zoom))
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
        let Some((boxed, size, zoom)) = self.frame() else {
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
        let zoom = self.zoom_now();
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
        let Some((boxed, size, _)) = self.frame() else {
            return;
        };
        let to = Vec2::new(f32::from(ev.position.x), f32::from(ev.position.y));
        if let Some(z) = self.pointer.moved_to(to, boxed, size, self.sf) {
            self.set_zoom(z, cx);
        }
    }

    /// The zoom of the picture, when it can be zoomed (its size is known).
    fn zoom_now(&self) -> Option<Zoom> {
        let Content::Picture { size, zoom, .. } = &self.tile.as_ref()?.content;
        size.map(|_| *zoom)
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
        let Some((boxed, size, zoom)) = self.frame() else {
            return;
        };
        let Some(local) = self.local(at) else {
            return;
        };
        let next = zoom::zoom_at(zoom, boxed, size, local, factor);
        self.set_zoom(next, cx);
    }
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
        let sf = self.sf;
        let boxed = self.box_size();
        let width = clamp(
            self.width.unwrap_or(half(self.room.centre)),
            self.room.centre,
        );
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
        let Some(tile) = self.tile.as_mut() else {
            return div().into_any_element();
        };
        let Content::Picture {
            name,
            image,
            size,
            zoom,
            pixels,
        } = &mut tile.content;
        let grip = resize_handle::<DockGrip, DockGrip>("dock-grip", Axis::Horizontal)
            .inside(HandleEdge::Leading)
            .on_drag(DockGrip, |grip, _, _, cx| cx.new(|_| grip.clone()))
            .on_drag_move::<DockGrip>(cx.listener(|d, ev: &DragMoveEvent<DockGrip>, _, cx| {
                d.pointer.edge();
                let x = f32::from(ev.event.position.x);
                d.width = Some(clamp(d.room.right - x, d.room.centre));
                cx.notify();
            }));
        let percent = match (boxed, *size) {
            (Some(b), Some(s)) => Some((zoom::scale_of(*zoom, b, s) * 100.).round() as u32),
            _ => None,
        };
        let layer = match (boxed, *size) {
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
                        if let Some((_, old)) = self.shown.take() {
                            cx.drop_image(old, Some(window));
                        }
                        settle(&mut self.settling, cx);
                    }
                    self.last = Some(key);
                }
                let still = self.moved.is_none_or(|t| now.duration_since(t) >= SETTLE);
                let decoded = pixels_of(pixels);
                let sharp = match &decoded {
                    Some((rgba, _)) if zoom::crisp(v.scale) && still => {
                        screen(&mut self.shown, rgba, key, window, cx)
                    }
                    _ => None,
                };
                match sharp {
                    Some(rendered) => div()
                        .absolute()
                        .left(px(snap_x))
                        .top(px(snap_y))
                        .w(px(key.size.0 as f32 / sf))
                        .h(px(key.size.1 as f32 / sf))
                        .child(img(rendered).size_full().object_fit(ObjectFit::Fill))
                        .into_any_element(),
                    None => {
                        let source: ImageSource = match decoded {
                            Some((_, whole)) => whole.into(),
                            None => image.clone().into(),
                        };
                        div()
                            .absolute()
                            .left(px(snap_x + v.at.x / sf))
                            .top(px(snap_y + v.at.y / sf))
                            .w(px(s.x * v.scale / sf))
                            .h(px(s.y * v.scale / sf))
                            .child(img(source).size_full().object_fit(ObjectFit::Fill))
                            .into_any_element()
                    }
                }
            }
            _ => picture(image).into_any_element(),
        };
        // The zoom controls come before the close button; a picture that cannot be zoomed has none.
        let mut head = name_bar(name.clone()).pr(px(4.));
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
        // A paper button on the dark bar, so it is seen as one before the pointer is on it.
        let head = head.child(
            button_box("dock-close")
                .h(px(CLOSE))
                .px(px(6.))
                .gap(px(2.))
                .child(icon(Glyph::Close))
                .child("close")
                // The press leaves the keyboard where it is: in a message box, or on this tile.
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .tooltip(|window, cx| Tooltip::new("close the picture").build(window, cx))
                .on_click(cx.listener(|d, _, _, cx| d.close(cx))),
        );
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
            .on_key_down(cx.listener(|d, ev: &KeyDownEvent, _, cx| {
                let m = &ev.keystroke.modifiers;
                let plain = !(m.control || m.alt || m.platform);
                if closes_on(&ev.keystroke.key) {
                    d.close(cx);
                    cx.stop_propagation();
                } else if let Some(a) = act_of_key(&ev.keystroke.key, plain) {
                    if d.act(a, cx) {
                        cx.stop_propagation();
                    }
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
            .into_any_element()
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

/// Redraws the entity of `cx` whenever the tile opens, closes or changes its picture: a transcript
/// labels its pictures' buttons after it.
pub(crate) fn watch<T: 'static>(cx: &mut Context<T>) -> Option<Subscription> {
    let dock = docked(cx)?;
    Some(cx.observe(&dock, |_, _, cx| cx.notify()))
}

/// Opens the picture `image`, called `name`, of `origin` beside its chat. False when there is no
/// room: the caller then opens the lightbox. The picture on screen there, pressed again, closes.
pub(crate) fn open(origin: Origin, name: &str, image: Arc<Image>, cx: &mut App) -> bool {
    let Some(dock) = docked(cx) else {
        return false;
    };
    dock.update(cx, |d, cx| d.offer(origin, name, image, true, cx))
}

/// Shows the picture `image`, called `name`, of `origin` beside its chat, and leaves it there when
/// it is there already (the lightbox's button). False when there is no room.
pub(crate) fn show_beside(origin: Origin, name: &str, image: Arc<Image>, cx: &mut App) -> bool {
    let Some(dock) = docked(cx) else {
        return false;
    };
    dock.update(cx, |d, cx| d.offer(origin, name, image, false, cx))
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
            d.lay_out(room, shown, &splits);
            d.release_retired(window, cx);
        });
        let dock = self.dock.read(cx);
        if !dock.visible && dock.focus.is_focused(window) {
            self.land_focus(window, cx);
        }
    }

    /// The centre's content with the docked picture beside it, while the picture is on screen:
    /// `grid` (the chat and its tiles) keeps the left, the picture's tile the right. The grid stays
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
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use femme_proto::Id;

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

    #[test]
    fn the_tiles_are_six_with_the_picture_among_them() {
        assert!(has_slot(0));
        assert!(has_slot(4), "the chat, four beside it and the picture: six");
        assert!(!has_slot(5), "the picture would be a seventh tile");
    }
}
