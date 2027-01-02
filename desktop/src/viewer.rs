//! Renders one file from the box by name and bytes: images (raster and SVG), PDF pages, text and
//! source code with syntax highlighting, markdown as highlighted text, and a hex dump for anything
//! else. Owned by the viewer agent (docs/desktop-ui.md §viewer). Used by the files panel and by the
//! composer's attachment previews.
//!
//! A [`FileView`] is as wide as the space it is given and as tall as its content, so the host puts
//! it in a vertical scroll area of its own (a long file, a PDF and a tall picture all work that
//! way, and so does a small hover preview). Only what is wider than the space scrolls inside: code
//! lines, a picture shown at 1:1. Pictures and PDF pages are fitted to the width.
//!
//! What a file is comes from its magic bytes first and its extension second ([`detect`]). Decoding
//! and rendering never run on the UI thread: each kind has a view of its own that shows a spinner
//! until the background work is done.

mod bitmap;
mod chrome;
mod hex;
pub(crate) mod highlight;
mod kind;
mod pdf;
pub(crate) mod text;

pub(crate) use bitmap::decode_svg;

use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::Arc;

use gpui::{
    div, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render,
    Styled as _, Window,
};

pub use kind::{detect, Kind, Raster};

/// How much of a binary file the hex dump shows.
const HEX_BYTES: usize = 256;

/// Runs `f`, turning a panic inside a decoder into an error message, so that one hostile file does
/// not take the window down. (The release profile has `panic = "abort"`, where a panic still ends
/// the process: the guard is for dev builds and tests.)
pub(crate) fn guarded<T>(what: &str, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err(format!("{what} crashed on this file")))
}

/// What the view shows.
enum Body {
    Image(Entity<bitmap::ImageView>),
    Pdf(Entity<pdf::PdfView>),
    Text(Entity<text::TextView>),
    /// A file that cannot be shown: a headline and the lines under it (the hex dump).
    Notice {
        headline: String,
        lines: Vec<String>,
    },
}

/// One file, rendered by what it is: a PNG, JPEG, GIF, WebP, BMP, TIFF, ICO or SVG as a picture
/// fitted into the view (a click toggles 1:1), a PDF as lazily rendered pages, UTF-8 text with line
/// numbers and syntax highlighting, anything else as a notice with a hex dump of its first bytes.
///
/// It takes the width it is placed in and is as tall as its content (at least as tall as the space,
/// so the backdrop fills a short file's panel): put it in a vertical scroll area. Only the parts of
/// a long file or document that are near the screen are built, so size does not slow it down.
pub struct FileView {
    name: String,
    len: usize,
    kind: Kind,
    body: Body,
}

impl FileView {
    /// Views the file `name` whose content is `data`. The kind is worked out here, at once; decoding
    /// starts in the background and the view shows a spinner until it is done.
    pub fn new(name: String, data: Vec<u8>, cx: &mut Context<Self>) -> Self {
        let kind = detect(&name, &data);
        let len = data.len();
        let body = match &kind {
            Kind::Raster(_) | Kind::Svg => {
                let kind = kind.clone();
                Body::Image(cx.new(|cx| bitmap::ImageView::new(kind, Arc::new(data), cx)))
            }
            // Who waits for the file to be read watches this view, not the one in it.
            Kind::Pdf => {
                let view = cx.new(|cx| pdf::PdfView::new(Arc::new(data), cx));
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Body::Pdf(view)
            }
            Kind::Text => {
                let name = name.clone();
                let view = cx.new(|cx| text::TextView::new(name, Arc::new(data), cx));
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Body::Text(view)
            }
            Kind::Binary(what) => {
                let mut lines = hex::hex_dump(&data, HEX_BYTES);
                if len > HEX_BYTES {
                    lines.push(format!("... {} more bytes", len - HEX_BYTES));
                }
                Body::Notice {
                    headline: format!("binary file · {len} bytes · {what}"),
                    lines,
                }
            }
        };
        FileView {
            name,
            len,
            kind,
            body,
        }
    }

    /// Reads `path` and views it under its file name. For tools and proofs that have a file rather
    /// than bytes.
    pub fn from_path(path: impl AsRef<Path>, cx: &mut Context<Self>) -> io::Result<Self> {
        let path = path.as_ref();
        let data = std::fs::read(path)?;
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        Ok(Self::new(name, data, cx))
    }

    /// The file's name, as given.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The file's size in bytes.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the file has no bytes.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Whether it is as tall as it will be: read, or known not to be readable.
    pub(crate) fn is_read(&self, cx: &App) -> bool {
        match &self.body {
            Body::Pdf(view) => view.read(cx).is_read(),
            Body::Text(view) => view.read(cx).is_read(),
            Body::Image(_) | Body::Notice { .. } => true,
        }
    }

    /// Whether nothing more comes, colours included.
    pub(crate) fn is_done(&self, cx: &App) -> bool {
        match &self.body {
            Body::Text(view) => view.read(cx).is_done(),
            _ => self.is_read(cx),
        }
    }

    /// Takes the place of `old`, which shows an earlier state of the file, in the same scroll area: the
    /// first frame has the part that is on screen.
    pub(crate) fn follow_on(&self, old: &Entity<FileView>, cx: &mut App) {
        match (&self.body, &old.read(cx).body) {
            (Body::Text(new), Body::Text(old)) => {
                let seen = old.read(cx).seen();
                new.update(cx, |v, cx| v.see(seen, cx));
            }
            (Body::Pdf(new), Body::Pdf(old)) => {
                let seen = old.read(cx).seen();
                new.update(cx, |v, cx| v.see(seen, cx));
            }
            _ => {}
        }
    }

    /// What the file was detected to be.
    pub fn kind(&self) -> &Kind {
        &self.kind
    }
}

impl Render for FileView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.body {
            Body::Image(view) => view.clone().into_any_element(),
            Body::Pdf(view) => view.clone().into_any_element(),
            Body::Text(view) => view.clone().into_any_element(),
            Body::Notice { headline, lines } => chrome::notice(
                ("viewer-notice", cx.entity_id()),
                headline.clone(),
                lines.clone(),
            )
            .into_any_element(),
        };
        div().w_full().min_h_full().flex().flex_col().child(body)
    }
}
