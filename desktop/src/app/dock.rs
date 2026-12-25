//! A picture beside the chat. The centre's right half holds a docked tile with one picture from a
//! chat on screen; the chat and its tiles (`split.rs`) keep the left half. The tile is the reusable
//! docked column of the centre: its content is a picture today, and any other content would be one
//! more [`Content`] variant. Its state lives as long as the app: a restart clears it, as it clears
//! the chats beside the selected one.
//!
//! The rules are plain functions, tested below. This file draws the tile, owns its width drag and
//! its Esc, and answers the "open beside" button of a picture ([`open`], from `transcript/thumb.rs`
//! and the lightbox).

use std::sync::Arc;

use femme_proto::Sid;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, App, AppContext as _, Axis, Context, DragMoveEvent, Empty, Entity, EventEmitter,
    FocusHandle, Global, Image, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window,
};
use gpui::{Div, ElementId};
use gpui_component::resizable::HandleEdge;
use gpui_component::resize_handle;

use super::split::MAX_TILES;
use crate::theme::{muted, panel, BODY_SIZE, GUTTER, STRIP_W};
use crate::transcript::thumb::picture;
use crate::ui::{button_box, icon_button, ruled, Glyph};

/// The least each half of the centre keeps, the chat's composer and the picture alike.
pub const MIN_HALF: f32 = 480.;

/// The height of the "open beside" button, under a picture and in the lightbox's bar.
pub(crate) const BESIDE_H: f32 = 20.;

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

/// What a request for a picture does to the tile: the same picture there closes it, a free room
/// shows it (replacing the one there), and without room the caller opens the lightbox instead.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    Close,
    Replace,
    NoRoom,
}

fn step(same_on_tile: bool, room: Room) -> Step {
    if same_on_tile {
        Step::Close
    } else if room.free && fits(room.centre) {
        Step::Replace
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

/// The tile: the chat it belongs to and what it shows. At most one.
struct Tile {
    sid: Sid,
    content: Content,
}

/// The centre as the last frame laid it out, and whether a picture may take a slot now.
#[derive(Clone, Copy, Default)]
pub struct Room {
    pub centre: f32,
    /// The centre's right edge in the window: a drag of the tile's edge is measured from it.
    pub right: f32,
    /// A new picture may open: a tile is free, or the one on screen is replaced.
    pub free: bool,
}

/// Sent when the tile closes. The app gives the keyboard back to the centre: the tile may have had it.
pub enum DockEvent {
    Closed,
}

/// The docked tile, and the picture it holds.
pub struct Dock {
    tile: Option<Tile>,
    /// The width the user dragged to, kept while the app runs; `None` is half the centre.
    width: Option<f32>,
    room: Room,
    focus: FocusHandle,
}

impl EventEmitter<DockEvent> for Dock {}

impl Dock {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            tile: None,
            width: None,
            room: Room::default(),
            focus: cx.focus_handle(),
        }
    }

    /// The app measured the centre for this frame. No notify: the tile is drawn after it.
    pub fn set_room(&mut self, room: Room) {
        self.room = room;
    }

    /// Whether the tile is on screen now: its chat is shown or is a tile beside it.
    pub fn on_screen(&self, shown: Option<Sid>, splits: &[Sid]) -> bool {
        self.tile
            .as_ref()
            .is_some_and(|t| on_screen(t.sid, shown, splits))
    }

    /// Drops the tile when its chat is no longer live.
    pub fn keep_live(&mut self, live: &[Sid], cx: &mut Context<Self>) {
        if self.tile.as_ref().is_some_and(|t| !live.contains(&t.sid)) {
            self.tile = None;
            cx.notify();
        }
    }

    /// The picture `image`, called `name`, of the chat `sid`, beside the chat. The same picture
    /// there already closes it. False when there is no room.
    fn offer(
        &mut self,
        sid: Sid,
        name: &str,
        image: Arc<Image>,
        toggle: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let same = self.tile.as_ref().is_some_and(|t| match &t.content {
            Content::Picture { image: shown, .. } => Arc::ptr_eq(shown, &image),
        });
        match step(same, self.room) {
            Step::Close if toggle => {
                self.close(cx);
                true
            }
            // Already beside the chat, and asked to show it there: it stays.
            Step::Close => true,
            Step::NoRoom => false,
            Step::Replace => {
                self.tile = Some(Tile {
                    sid,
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
        cx.emit(DockEvent::Closed);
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
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(24.))
            .child(
                icon_button("dock-close", Glyph::Close)
                    .size(px(18.))
                    .on_click(cx.listener(|d, _, _, cx| d.close(cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(BODY_SIZE)
                    .text_color(muted())
                    .child(name.clone()),
            );
        let shown = ruled(
            div()
                .relative()
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .bg(panel())
                .overflow_hidden(),
        )
        .child(picture(image));
        // Esc closes it while the tile has the keyboard. Focus is taken by a click on it, and an
        // open floating panel, which intercepts Esc before the keyboard, still gets the key first.
        div()
            .id("dock-tile")
            .relative()
            .flex_none()
            .h_full()
            .w(px(width))
            .flex()
            .flex_col()
            .gap(px(4.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|d, ev: &KeyDownEvent, _, cx| {
                if closes_on(&ev.keystroke.key) {
                    d.close(cx);
                    cx.stop_propagation();
                }
            }))
            .child(head)
            .child(shown)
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

/// Opens the picture `image`, called `name`, of the chat `sid` beside the chat. False when there is
/// no room: the caller then opens the lightbox. The same picture pressed again closes the tile.
pub(crate) fn open(sid: Sid, name: &str, image: Arc<Image>, cx: &mut App) -> bool {
    let Some(dock) = docked(cx) else {
        return false;
    };
    dock.update(cx, |d, cx| d.offer(sid, name, image, true, cx))
}

/// Shows the picture `image`, called `name`, of the chat `sid` beside the chat, and leaves it there
/// when it is there already (the lightbox's button). False when there is no room.
pub(crate) fn show_beside(sid: Sid, name: &str, image: Arc<Image>, cx: &mut App) -> bool {
    let Some(dock) = docked(cx) else {
        return false;
    };
    dock.update(cx, |d, cx| d.offer(sid, name, image, false, cx))
}

/// Whether a picture would open beside the chat now. The lightbox's button shows only then.
pub(crate) fn can_open(cx: &App) -> bool {
    docked(cx).is_some_and(|d| {
        let room = d.read(cx).room;
        room.free && fits(room.centre)
    })
}

/// The "open beside" button of a picture: an ordinary paper button with an ink label, so it reads on
/// the chat's white and on the lightbox's bar alike. `label` is "open beside", or "beside" where a
/// small thumbnail cannot hold the whole word. Its click is its own: it never reaches the picture it
/// sits under.
pub(crate) fn beside_button(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    button_box(id).h(px(BESIDE_H)).child(label)
}

impl super::FemmeApp {
    /// The centre's content with the docked picture beside it, when the picture's chat is on screen:
    /// `grid` (the chat and its tiles) keeps the left, the picture's tile the right. The grid stays
    /// the first child either way, so opening and closing the picture never moves it.
    pub(super) fn beside(&self, grid: gpui::AnyElement, cx: &App) -> gpui::AnyElement {
        let docked = self
            .dock
            .read(cx)
            .on_screen(self.shown.sid, &self.split_sids());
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

    #[test]
    fn a_request_replaces_closes_or_finds_no_room() {
        let free = Room {
            centre: 2000.,
            right: 2000.,
            free: true,
        };
        assert_eq!(
            step(false, free),
            Step::Replace,
            "a free room shows the picture"
        );
        assert_eq!(
            step(true, free),
            Step::Close,
            "the same picture again closes the tile"
        );
        assert_eq!(
            step(
                true,
                Room {
                    free: false,
                    ..free
                }
            ),
            Step::Close,
            "closing needs no room"
        );
        let full = Room {
            free: false,
            ..free
        };
        assert_eq!(
            step(false, full),
            Step::NoRoom,
            "all tiles taken: the lightbox"
        );
        let narrow = Room {
            centre: 950.,
            ..free
        };
        assert_eq!(
            step(false, narrow),
            Step::NoRoom,
            "too narrow for both: the lightbox"
        );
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
