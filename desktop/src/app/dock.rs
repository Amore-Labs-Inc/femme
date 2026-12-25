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

use std::sync::Arc;

use femme_proto::Sid;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, App, AppContext as _, Axis, Context, Div, DragMoveEvent, ElementId, Empty, Entity,
    FocusHandle, Global, Image, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    ParentElement as _, Render, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window,
};
use gpui_component::resizable::HandleEdge;
use gpui_component::resize_handle;
use gpui_component::tooltip::Tooltip;

use super::split::MAX_TILES;
use crate::frame::Centre;
use crate::theme::{panel, GUTTER, STRIP_W};
use crate::transcript::thumb::picture;
use crate::ui::{button_box, button_held, icon, name_bar, win, Glyph};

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
/// as the chat lives, while the decoded image is thrown away and read again on every chat change.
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

/// What a docked tile shows. A picture today.
enum Content {
    Picture {
        name: SharedString,
        image: Arc<Image>,
    },
}

/// The tile: where its content came from, and the content. At most one.
struct Tile {
    origin: Origin,
    content: Content,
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
}

impl Dock {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            tile: None,
            visible: false,
            width: None,
            room: Room::default(),
            focus: cx.focus_handle(),
        }
    }

    /// The app laid out the centre for this frame: `room` for the chat `shown` and the `splits`
    /// beside it. No notify: the tile and the transcripts are drawn after it, in the same frame.
    fn lay_out(&mut self, room: Room, shown: Option<Sid>, splits: &[Sid]) {
        self.room = room;
        let owner = self.tile.as_ref().map(|t| t.origin.sid);
        self.visible = visible(owner, room, shown, splits);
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
                self.tile = Some(Tile {
                    origin,
                    content: Content::Picture {
                        name: name.to_owned().into(),
                        image,
                    },
                });
                cx.notify();
                true
            }
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.tile = None;
        self.visible = false;
        cx.notify();
    }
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(tile) = &self.tile else {
            return div().into_any_element();
        };
        let Content::Picture { name, image } = &tile.content;
        let width = clamp(
            self.width.unwrap_or(half(self.room.centre)),
            self.room.centre,
        );
        let grip = resize_handle::<DockGrip, DockGrip>("dock-grip", Axis::Horizontal)
            .inside(HandleEdge::Leading)
            .on_drag(DockGrip, |grip, _, _, cx| cx.new(|_| grip.clone()))
            .on_drag_move::<DockGrip>(cx.listener(|d, ev: &DragMoveEvent<DockGrip>, _, cx| {
                let x = f32::from(ev.event.position.x);
                d.width = Some(clamp(d.room.right - x, d.room.centre));
                cx.notify();
            }));
        // A paper button on the dark bar, so it is seen as one before the pointer is on it.
        let head = name_bar(name.clone()).pr(px(4.)).child(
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
        let body = div()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .bg(panel())
            .overflow_hidden()
            .child(picture(image));
        // Esc closes it while the tile has the keyboard. Focus is taken by a click on it, and an
        // open floating panel, which intercepts Esc before the keyboard, still gets the key first.
        div()
            .id("dock-tile")
            .relative()
            .flex_none()
            .h_full()
            .w(px(width))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|d, ev: &KeyDownEvent, _, cx| {
                if closes_on(&ev.keystroke.key) {
                    d.close(cx);
                    cx.stop_propagation();
                }
            }))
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
        self.dock.update(cx, |d, _| d.lay_out(room, shown, &splits));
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
