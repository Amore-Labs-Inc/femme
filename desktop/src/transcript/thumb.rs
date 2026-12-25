//! The files attached to a user message, and the files the agent shows (`femmed show`), in the
//! transcript: a chip with the file's name for any file, and for an image a thumbnail (a bigger
//! box for the agent's) that opens a larger preview while the pointer is on it, and the whole
//! window's [`crate::lightbox`] on a click. The
//! bytes come from the box (`Req::FsRead`); the thumbnail and the preview both draw the picture
//! with gpui's `img`, fitted whole into their box: it keeps its ratio, sits in the middle, and the
//! panel colour shows around it. A markdown file is a chip that opens it rendered (the lightbox),
//! and any other file that is not a picture (a PDF, a text file) a chip that opens it there as the
//! files panel shows it. A right click on a thumbnail opens its menu (`copy image`, `open`),
//! drawn by [`crate::ui::ctx`]: the picture to copy is the one the thumbnail already holds.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    div, img, px, relative, AnyElement, App, AppContext as _, Context, ElementId, Image, Img,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ObjectFit,
    ParentElement as _, Pixels, Point, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Window,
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
use crate::theme::{self, bad, muted, panel, paper, FONT_MONO};
use crate::ui::ctx::Item;
use crate::ui::{clip, meta, ruled, tb};
use crate::video::Clip;

/// Side of a thumbnail's box.
pub const THUMB: f32 = 88.;

/// Size of a picture the agent shows (`femmed show`): big enough to read a screenshot.
const SHOWN: (f32, f32) = (360., 240.);

/// Size of the preview.
const PREVIEW: (f32, f32) = (460., 380.);

/// How long the pointer rests on a thumbnail before the preview opens.
const PREVIEW_DELAY: Duration = Duration::from_millis(180);

/// What is known of an attached file.
#[derive(Clone)]
pub enum Thumb {
    /// The bytes are being fetched.
    Loading,
    /// A picture gpui can draw.
    Ready {
        /// The decoded-on-demand picture; the preview draws this same one, so gpui decodes it once.
        image: Arc<Image>,
        /// The file's name.
        name: String,
        /// A video's file on this machine (the picture is a still of it): a click plays it.
        clip: Option<Arc<Clip>>,
    },
    /// It could not be fetched, or it is not a picture.
    Failed,
}

impl Thumb {
    /// The state after `bytes` of the file called `name` arrived.
    pub fn from_bytes(name: &str, bytes: Vec<u8>) -> Self {
        match attach::image_format(name, &bytes) {
            Some(format) => Thumb::Ready {
                image: Arc::new(Image::from_bytes(format, bytes)),
                name: name.to_owned(),
                clip: None,
            },
            None => Thumb::Failed,
        }
    }
}

/// The picture fitted whole into the box it is put in: it keeps its ratio and is centred, and the
/// box's own background shows around it. It is placed absolutely and takes the box's size, so the
/// box must have one: an image in the flow is never laid out shorter than its width over its
/// ratio, which leaves a tall one no room to be letterboxed.
pub(crate) fn picture(image: &Arc<Image>) -> Img {
    img(image.clone())
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .object_fit(ObjectFit::Contain)
        .with_loading(|| div().size_full().bg(panel()).into_any_element())
        .with_fallback(|| note("cannot draw", bad()).into_any_element())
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

/// The preview that opens over a thumbnail: the picture, fitted whole into a titled box.
struct Preview {
    name: SharedString,
    image: Arc<Image>,
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (w, h) = PREVIEW;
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
                .child(picture(&self.image)),
        )
    }
}

/// An attached file as a chip (a file) or a thumbnail (a picture), with `thumb` what is known of
/// it. `id` tells it apart from the other attachments on screen; `sid` is the chat it is in, whose
/// picture an "open beside" button under it opens. `on_menu` hears a right click on a thumbnail
/// that shows its picture.
pub fn attachment(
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
pub fn shown(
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
        Some(Thumb::Ready { image, name, clip }) => {
            let (image, name) = (image.clone(), SharedString::from(name.clone()));
            let thumb = picture(&image);
            let opened = (name.clone(), image.clone(), clip.clone());
            let origin = sid.map(|sid| Origin {
                sid,
                path: file.path.clone(),
            });
            let from = origin.clone();
            let frame = frame
                .cursor_pointer()
                .on_mouse_down(MouseButton::Right, on_menu)
                .on_click(move |_, _, cx| match &opened.2 {
                    Some(clip) => Lightbox::play(&opened.0, clip.clone(), cx),
                    None => Lightbox::picture_from(from.clone(), &opened.0, opened.1.clone(), cx),
                })
                .tooltip_show_delay(PREVIEW_DELAY)
                .tooltip({
                    let (name, image) = (name.clone(), image.clone());
                    move |_, cx: &mut App| {
                        let (name, image) = (name.clone(), image.clone());
                        cx.new(|_| Preview { name, image }).into()
                    }
                })
                .child(thumb)
                .when(clip.is_some(), |d| d.child(play_mark()));
            // A picture (not a video) has its button under it, always shown, beside the picture
            // rather than on it, so the picture stays whole. A video's still does not open beside.
            let beside = clip.is_none().then(|| {
                let (name, image) = (name.clone(), image.clone());
                let held = origin.as_ref().is_some_and(|o| dock::is_beside(o, cx));
                let label = dock::beside_label(held, w < 200.);
                dock::beside_button(format!("{id}-beside"), label, held).on_click(
                    move |_, _, cx| {
                        let docked = origin
                            .clone()
                            .is_some_and(|o| dock::open(o, &name, image.clone(), cx));
                        if !docked {
                            Lightbox::picture_from(origin.clone(), &name, image.clone(), cx);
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
        Some(Thumb::Failed) => frame.child(note("unavailable", bad())).into_any_element(),
        Some(Thumb::Loading) | None => frame.child(note("loading", muted())).into_any_element(),
    }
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
        let Some(Thumb::Ready { image, name, .. }) = self.thumbs.get(path) else {
            return;
        };
        if window.has_focused_input(cx) {
            window.prevent_default();
        }
        let preview = cx.new(|_| Preview {
            name: name.clone().into(),
            image: image.clone(),
        });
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
                    let preview = preview.clone();
                    Item::new(
                        entry.label(),
                        cx.listener(move |this, _, _, cx| {
                            let preview = preview.clone();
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
fn note(text: &'static str, color: gpui::Rgba) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(4.))
        .child(meta(text).text_color(color))
}

#[cfg(test)]
mod tests {
    use gpui::ImageFormat;

    use super::*;

    fn picture(format: ImageFormat) -> Image {
        Image::from_bytes(format, Vec::new())
    }

    #[test]
    fn a_picture_is_copied_or_opened() {
        for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Webp] {
            assert_eq!(entries(&picture(format)), [Entry::Copy, Entry::Open]);
        }
    }

    #[test]
    fn a_vector_picture_is_only_opened() {
        assert_eq!(entries(&picture(ImageFormat::Svg)), [Entry::Open]);
    }

    #[test]
    fn the_rows_are_worded_for_the_user() {
        assert_eq!(Entry::Copy.label(), "copy image");
        assert_eq!(Entry::Open.label(), "open");
    }
}
