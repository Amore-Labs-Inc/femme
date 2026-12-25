//! The files attached to a user message, and the files the agent shows (`femmed show`), in the
//! transcript: a chip with the file's name for any file, and for an image a thumbnail (a bigger
//! box for the agent's) that opens a larger preview while the pointer is on it, and the whole
//! window's [`crate::lightbox`] on a click. The
//! bytes come from the box (`Req::FsRead`); the thumbnail and the preview both draw a small copy made
//! for their box ([`crate::picture`]), off the window's thread: it keeps the picture's ratio, sits in
//! the middle, and the panel colour shows around it. The copies stay while the chat is open. A GIF
//! stands still here, with a tag that says so, and moves in the lightbox and beside the chat. A markdown file is a chip that opens it rendered (the lightbox),
//! and any other file that is not a picture (a PDF, a text file) a chip that opens it there as the
//! files panel shows it. A right click on a thumbnail opens its menu (`copy image`, `open`),
//! drawn by [`crate::ui::ctx`]: the picture to copy is the one the thumbnail already holds.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    div, px, relative, AnyElement, App, AppContext as _, Context, ElementId, Entity, Image,
    ImageFormat, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Point, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window,
};

use gpui::prelude::FluentBuilder as _;
use gpui::Div;
use gpui_component::WindowExt as _;

use femme_proto::rpc::{Req, Resp};
use femme_proto::Sid;

use super::attach::{self, Attached};
use super::live::Transcript;
use crate::app::dock::{self, Origin};
use crate::lightbox::Lightbox;
use crate::picture::{centred, make_copies, retire, Copies, Fit, Shrunk, Small};
use crate::theme::{self, bad, muted, panel, paper, FONT_MONO};
use crate::ui::ctx::Item;
use crate::ui::{chip as chip_of, clip, meta, ruled, tb};
use crate::video::Clip;

/// Side of a thumbnail's box.
pub const THUMB: f32 = 88.;

/// Size of a picture the agent shows (`femmed show`): big enough to read a screenshot.
pub(super) const SHOWN: (f32, f32) = (360., 240.);

/// Size of the preview.
const PREVIEW: (f32, f32) = (460., 380.);

/// How long the pointer rests on a thumbnail before the preview opens.
const PREVIEW_DELAY: Duration = Duration::from_millis(180);

/// What is known of an attached file.
#[derive(Clone)]
pub(crate) enum Thumb {
    /// The bytes are being fetched.
    Loading,
    /// A picture that can be drawn.
    Ready {
        /// The file as it came: the lightbox and the panel beside the chat read it whole.
        image: Arc<Image>,
        /// Its small copy, for [`thumb_box`].
        copies: Arc<Copies>,
        /// The file's name.
        name: String,
        /// A video's file on this machine (the picture is a still of it): a click plays it.
        clip: Option<Arc<Clip>>,
    },
    /// It could not be fetched, or it is not a picture: a word for its box.
    Failed(&'static str),
}

/// What a thumbnail says when its file did not come, and when it cannot be drawn.
pub(super) const UNAVAILABLE: &str = "unavailable";
const CANNOT_DRAW: &str = "cannot draw";

/// The box a thumbnail of the size `side` is drawn in: inside its rule.
fn thumb_box((w, h): (f32, f32)) -> Fit {
    let rule = 2. * f32::from(theme::RULE);
    Fit::Whole(w - rule, h - rule)
}

/// The box the preview's picture is drawn in: inside its rule and under its title.
fn preview_box() -> Fit {
    let rule = 2. * f32::from(theme::RULE);
    let (w, h) = PREVIEW;
    Fit::Whole(w - rule, h - rule - PREVIEW_TITLE)
}

/// The height of the preview's title: its line and the space above and below it.
const PREVIEW_TITLE: f32 = 28.;

/// The tag on a picture that moves once it is opened: here it is a still of it.
fn gif_mark() -> Div {
    chip_of("GIF")
        .absolute()
        .right(px(4.))
        .bottom(px(4.))
        .h(px(18.))
        .px(px(5.))
}

/// Why a picture is not there: in the middle of the box it would have filled.
pub(crate) fn cannot_draw(why: &str) -> impl IntoElement {
    note(format!("{CANNOT_DRAW}: {why}"), bad())
}

/// The ▶ on a video's still: a dark disc in the middle of the box.
fn play_mark() -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .size(px(40.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::rgba(0x000000a0))
                .text_color(gpui::white())
                .text_size(px(18.))
                .child("▶"),
        )
}

/// The preview that opens over a thumbnail: the picture, fitted whole into a titled box. Its copy is
/// made when it opens and goes with it; the thumbnail's, enlarged, stands in until it is there.
struct Preview {
    name: SharedString,
    stand_in: Option<Small>,
    sharp: Entity<Shrunk>,
    _watch: Subscription,
}

impl Preview {
    fn open(name: &str, image: &Arc<Image>, copies: &Copies, cx: &mut App) -> Entity<Self> {
        let sharp = Shrunk::of(image.clone(), copies.sf, vec![preview_box()], cx);
        cx.new(|cx| Preview {
            name: name.to_owned().into(),
            stand_in: copies.in_box(preview_box()),
            _watch: cx.observe(&sharp, |_, _, cx| cx.notify()),
            sharp,
        })
    }
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A quick click opens the lightbox before the preview's delay is over: it stays under it.
        if crate::lightbox::is_showing(cx) {
            return div();
        }
        let (w, h) = PREVIEW;
        let sharp = self.sharp.read(cx).in_box(preview_box());
        let small = sharp.or_else(|| self.stand_in.clone());
        let mut shell = ruled(
            div()
                .w(px(w))
                .h(px(h))
                .flex()
                .flex_col()
                .bg(paper())
                .overflow_hidden(),
        );
        shell.style().box_shadow = Some(theme::hard_shadow());
        shell.child(tb(self.name.clone())).child(
            div()
                .relative()
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .bg(panel())
                .overflow_hidden()
                .children(small.as_ref().map(centred)),
        )
    }
}

/// An attached file as a chip (a file) or a thumbnail (a picture), with `thumb` what is known of
/// it. `id` tells it apart from the other attachments on screen; `sid` is the chat it is in, whose
/// picture an "open beside" button under it opens. `on_menu` hears a right click on a thumbnail
/// that shows its picture.
pub(crate) fn attachment(
    id: String,
    file: &Attached,
    thumb: Option<&Thumb>,
    on_menu: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    sid: Option<Sid>,
    cx: &App,
) -> AnyElement {
    framed(id, file, thumb, on_menu, sid, (THUMB, THUMB), cx)
}

/// A file the agent shows the user: a picture as a readable-sized box, any other file as a chip.
pub(crate) fn shown(
    id: String,
    file: &Attached,
    thumb: Option<&Thumb>,
    on_menu: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    sid: Option<Sid>,
    cx: &App,
) -> AnyElement {
    framed(id, file, thumb, on_menu, sid, SHOWN, cx)
}

fn framed(
    id: String,
    file: &Attached,
    thumb: Option<&Thumb>,
    on_menu: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    sid: Option<Sid>,
    (w, h): (f32, f32),
    cx: &App,
) -> AnyElement {
    if !file.image {
        return chip(&file.name).into_any_element();
    }
    let frame = ruled(
        div()
            .id(id.clone())
            .relative()
            .flex_none()
            .w(px(w))
            .h(px(h))
            .bg(panel())
            .overflow_hidden(),
    );
    match thumb {
        Some(Thumb::Ready {
            image,
            copies,
            name,
            clip,
        }) => {
            let name = SharedString::from(name.clone());
            let small = copies.in_box(thumb_box((w, h)));
            let opened = (name.clone(), image.clone(), copies.clone(), clip.clone());
            let origin = sid.map(|sid| Origin {
                sid,
                path: file.path.clone(),
            });
            let from = origin.clone();
            let frame = frame
                .cursor_pointer()
                .on_mouse_down(MouseButton::Right, on_menu)
                .on_click(move |_, _, cx| {
                    let (name, image, copies, clip) = &opened;
                    match clip {
                        Some(clip) => Lightbox::play(name, clip.clone(), cx),
                        None => {
                            Lightbox::picture_from(from.clone(), name, image.clone(), copies, cx)
                        }
                    }
                })
                .tooltip_show_delay(PREVIEW_DELAY)
                .tooltip({
                    let (name, image, copies) = (name.clone(), image.clone(), copies.clone());
                    move |_, cx: &mut App| Preview::open(&name, &image, &copies, cx).into()
                })
                .children(small.as_ref().map(centred))
                .when(clip.is_some(), |d| d.child(play_mark()))
                .when(copies.moves, |d| d.child(gif_mark()));
            // A picture (not a video) has its button under it, always shown, beside the picture
            // rather than on it, so the picture stays whole. A video's still does not open beside.
            let beside = clip.is_none().then(|| {
                let (name, image, copies) = (name.clone(), image.clone(), copies.clone());
                let held = origin.as_ref().is_some_and(|o| dock::is_beside(o, cx));
                let label = dock::beside_label(held, w < 200.);
                dock::beside_button(format!("{id}-beside"), label, held).on_click(
                    move |_, _, cx| {
                        let docked = origin
                            .clone()
                            .is_some_and(|o| dock::open(o, &name, image.clone(), &copies, cx));
                        if !docked {
                            let from = origin.clone();
                            Lightbox::picture_from(from, &name, image.clone(), &copies, cx);
                        }
                    },
                )
            });
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(4.))
                .flex_none()
                .w(px(w))
                .child(frame)
                .children(beside)
                .into_any_element()
        }
        // The room of the button that comes with the picture is kept, so that nothing under it moves
        // when it arrives.
        Some(Thumb::Failed(why)) => with_room(file, frame.child(note(*why, bad()))),
        Some(Thumb::Loading) | None => with_room(file, frame.child(note("loading", muted()))),
    }
}

/// `frame` in a column as tall as the one of a picture with its button; a video has none.
fn with_room(file: &Attached, frame: impl IntoElement) -> AnyElement {
    let button = !crate::video::is_video(&file.name);
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .flex_none()
        .child(frame)
        .when(button, |d| d.child(div().h(px(dock::BESIDE_H))))
        .into_any_element()
}

/// One row of a thumbnail's menu.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Entry {
    /// The picture, to the clipboard.
    Copy,
    /// The preview, kept on screen.
    Open,
}

impl Entry {
    fn label(self) -> &'static str {
        match self {
            Entry::Copy => "copy image",
            Entry::Open => "open",
        }
    }
}

/// The rows of a thumbnail's menu: `copy image` when the picture can be copied, then `open`.
fn entries(image: &Image) -> &'static [Entry] {
    if clip::copyable(image) {
        &[Entry::Copy, Entry::Open]
    } else {
        &[Entry::Open]
    }
}

impl Transcript {
    /// Reads the picture of the file at `path` from the box, once, for a thumbnail of the size `side`.
    pub(super) fn want_thumb(&mut self, path: &str, side: (f32, f32), cx: &mut Context<Self>) {
        let Some(sid) = self.items.sid() else {
            return;
        };
        if self.thumbs.contains_key(path) {
            return;
        }
        self.thumbs.insert(path.to_owned(), Thumb::Loading);
        let path = path.to_owned();
        let req = Req::FsRead {
            sid,
            path: path.clone(),
        };
        self.request(req, cx, move |this, answer, cx| {
            let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
            match answer {
                Ok(Resp::FsData(bytes)) => this.thumb_from(path, name, bytes, side, cx),
                Ok(_) => this.no_thumb(path, UNAVAILABLE, cx),
                Err(e) => {
                    this.note = Some(format!("{name}: {e}"));
                    this.no_thumb(path, UNAVAILABLE, cx);
                }
            }
        });
    }

    fn no_thumb(&mut self, path: String, why: &'static str, cx: &mut Context<Self>) {
        self.thumbs.insert(path, Thumb::Failed(why));
        cx.notify();
    }

    /// The thumbnail of the file `name` at `path`, made of its `bytes` off the window's thread; for
    /// a video, of a still of it (`ffmpeg`), with its file kept on this machine.
    pub(super) fn thumb_from(
        &mut self,
        path: String,
        name: String,
        bytes: Vec<u8>,
        side: (f32, f32),
        cx: &mut Context<Self>,
    ) {
        let still = if crate::video::is_video(&name) {
            let name = name.clone();
            cx.background_spawn(async move {
                let clip = Clip::from_bytes(&name, &bytes).map_err(|e| e.to_string())?;
                let image = Image::from_bytes(ImageFormat::Png, clip.poster()?);
                Ok::<_, String>((Arc::new(image), Some(clip)))
            })
        } else {
            match attach::image_format(&name, &bytes) {
                Some(f) => Task::ready(Ok((Arc::new(Image::from_bytes(f, bytes)), None))),
                None => return self.no_thumb(path, UNAVAILABLE, cx),
            }
        };
        let sf = self.sf;
        let making = cx.spawn(async move |this, cx| {
            let (image, clip) = match still.await {
                Ok(still) => still,
                Err(why) => {
                    this.update(cx, |this, cx| {
                        this.note = Some(format!("{path}: {why}"));
                        this.no_thumb(path, UNAVAILABLE, cx);
                    })
                    .ok();
                    return;
                }
            };
            let made = cx.update(|cx| make_copies(image.clone(), sf, vec![thumb_box(side)], cx));
            let made = made.await;
            this.update(cx, |this, cx| {
                let Ok(copies) = made else {
                    return this.no_thumb(path, CANNOT_DRAW, cx);
                };
                let copies = Arc::new(copies);
                this.thumbs.insert(
                    path,
                    Thumb::Ready {
                        image,
                        copies,
                        name,
                        clip,
                    },
                );
                // The window went to another screen while this one was made.
                if this.sf != sf {
                    this.remake_thumbs(cx);
                }
                cx.notify();
            })
            .ok();
        });
        self.making.push(making);
    }

    /// The transcript is drawn on a screen of scale `sf`: on another one than before, the small
    /// copies are made again for it, and the ones there are stay until then.
    pub(super) fn on_screen_of(&mut self, sf: f32, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.sf, sf) != sf {
            self.remake_thumbs(cx);
        }
    }

    fn remake_thumbs(&mut self, cx: &mut Context<Self>) {
        let sf = self.sf;
        for (path, thumb) in &self.thumbs {
            let Thumb::Ready { image, copies, .. } = thumb else {
                continue;
            };
            if copies.sf == sf {
                continue;
            }
            let made = make_copies(image.clone(), sf, copies.boxes.clone(), cx);
            let path = path.clone();
            self.making.push(cx.spawn(async move |this, cx| {
                let Ok(made) = made.await else { return };
                this.update(cx, |this, cx| {
                    // Another screen again: copies for that one are on their way.
                    if this.sf != sf {
                        return;
                    }
                    if let Some(Thumb::Ready { copies, .. }) = this.thumbs.get_mut(&path) {
                        let old = std::mem::replace(copies, Arc::new(made));
                        retire(old.images(), cx);
                        cx.notify();
                    }
                })
                .ok();
            }));
        }
    }

    /// The chat is left: its small copies and their textures go, and those still being made are not
    /// waited for.
    pub(super) fn drop_thumbs(&mut self, cx: &mut App) {
        self.making.clear();
        for (_, thumb) in self.thumbs.drain() {
            if let Thumb::Ready { copies, .. } = thumb {
                retire(copies.images(), cx);
            }
        }
    }

    /// Opens a shown or attached file that is not a picture (a PDF, a text file, a spreadsheet) in
    /// the lightbox, as the files panel would show it: read from the box, then shown.
    pub(super) fn open_file(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(sid) = self.items.sid() else {
            return;
        };
        let path = path.to_owned();
        let req = Req::FsRead {
            sid,
            path: path.clone(),
        };
        self.request(req, cx, move |this, answer, cx| {
            let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
            match answer {
                Ok(Resp::FsData(bytes)) => Lightbox::file(&name, bytes, cx),
                Ok(_) => this.note = Some(format!("{name}: no data")),
                Err(e) => this.note = Some(format!("{name}: {e}")),
            }
            cx.notify();
        });
    }

    /// A right click at `at` on the thumbnail of the file at `path`: its menu opens. A file whose
    /// picture is not there (yet) has none. The click leaves the keyboard where it is.
    pub(super) fn thumb_menu(
        &mut self,
        path: &str,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Thumb::Ready {
            image,
            copies,
            name,
            ..
        }) = self.thumbs.get(path)
        else {
            return;
        };
        if window.has_focused_input(cx) {
            window.prevent_default();
        }
        let items = entries(image)
            .iter()
            .map(|entry| match entry {
                Entry::Copy => {
                    let (name, image) = (name.clone(), image.clone());
                    Item::new(
                        entry.label(),
                        cx.listener(move |this, _, _, cx| this.copy_thumb(&name, &image, cx)),
                    )
                }
                Entry::Open => {
                    let (name, image, copies) = (name.clone(), image.clone(), copies.clone());
                    Item::new(
                        entry.label(),
                        cx.listener(move |this, _, _, cx| {
                            let preview = Preview::open(&name, &image, &copies, cx);
                            this.ctx.update(cx, |menu, cx| {
                                menu.pin(at, move |_, _| preview.clone().into_any_element(), cx)
                            });
                        }),
                    )
                }
            })
            .collect();
        self.ctx.update(cx, |menu, cx| menu.open(at, items, cx));
    }

    /// `copy image`: the picture goes to the clipboard; a helper that fails is said in the note.
    fn copy_thumb(&mut self, name: &str, image: &Arc<Image>, cx: &mut Context<Self>) {
        let copied = clip::copy_image(image, cx);
        let name = name.to_owned();
        cx.spawn(async move |this, cx| {
            if let Err(why) = copied.await {
                this.update(cx, |this, cx| {
                    this.note = Some(format!("could not copy {name}: {why}"));
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }
}

/// A file that is not shown as a picture: its name in a small box.
/// A markdown attachment: a chip that reads `name` and opens the document when clicked.
pub fn doc_chip(id: impl Into<ElementId>, name: &str) -> gpui::Stateful<Div> {
    ruled(
        div()
            .id(id.into())
            .flex_none()
            .max_w(relative(1.))
            .px(px(8.))
            .py(px(3.))
            .bg(paper())
            .font_family(FONT_MONO)
            .text_size(theme::META_SIZE)
            .whitespace_nowrap()
            .overflow_hidden()
            .text_ellipsis()
            .cursor_pointer()
            .hover(|s| s.bg(theme::hover())),
    )
    .child(SharedString::from(format!("▤ {name}")))
}

fn chip(name: &str) -> impl IntoElement {
    ruled(
        div()
            .flex_none()
            .max_w(relative(1.))
            .px(px(8.))
            .py(px(3.))
            .bg(paper())
            .font_family(FONT_MONO)
            .text_size(theme::META_SIZE)
            .whitespace_nowrap()
            .overflow_hidden()
            .text_ellipsis(),
    )
    .child(SharedString::from(name.to_owned()))
}

/// A word in the middle of a thumbnail's box.
fn note(text: impl Into<SharedString>, color: gpui::Rgba) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(4.))
        .child(meta(text).text_color(color))
}

#[cfg(test)]
mod tests;
