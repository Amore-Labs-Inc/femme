//! Pictures and the memory they take. gpui keeps every picture drawn with `img(Arc<Image>)`, its
//! decoded copy and its texture alike, until the app closes. So no picture of the user's is drawn
//! that way; it is one of these instead:
//!
//! * [`Small`] copies ([`copies`]): what a chat, a chip or a hover preview draws. Made once, off the
//!   window's thread, at the size of their box on this screen, so they are sharp and light.
//! * a [`Picture`]: the whole picture, for the lightbox and the panel beside the chat. While it is
//!   decoded, off the window's thread, the chat's small copy stands in. An animated GIF or WebP
//!   moves: its frames are decoded one at a time, and at most three are held.
//!
//! What is no longer shown goes to [`retire`], which frees its texture as soon as nothing holds it.

use std::io::{BufRead, Cursor, Seek};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, img, point, px, size, App, AppContext as _, AsyncApp, Bounds, Context, Corners,
    Div, Entity, Global, Image, ImageFormat, IntoElement, ObjectFit, ParentElement as _, Pixels,
    RenderImage, Styled as _, StyledImage as _, Subscription, SvgRenderer, Task, Window,
};
use image::codecs::gif::GifDecoder;
use image::codecs::webp::WebPDecoder;
use image::imageops::{self, FilterType};
use image::{AnimationDecoder, DynamicImage, Frame, ImageDecoder, ImageReader, RgbaImage};
use tokio::sync::Semaphore;

use crate::viewer::{decode_svg, guarded};

/// The longest side a decoded picture keeps, and the most pixels (200 MB of them; the photos of
/// today's phones fit). A bigger one is scaled down.
pub(crate) const MAX_SIDE: u32 = 8192;
const MAX_PIXELS: u64 = 50_000_000;

/// The most pixels of one frame of a moving picture (a 4K screen has 8.3 million): three frames are
/// in memory while it moves, about 100 MB at most. A larger one is shown as a still, with a word
/// that says so.
const MAX_FRAME: u64 = 9_000_000;

/// The most bytes a picture may take while it is read, before it is scaled down. One over this is
/// not read: it would take seconds and most of the memory.
const MAX_RAW: u64 = 512 << 20;

/// How long a picture may take to be read before a word says that it is on its way.
const SLOW: Duration = Duration::from_millis(300);

/// How many pictures are made small at once: a chat full of photos asks for all of them together,
/// and each takes its full size in memory while it is read.
#[cfg(not(test))]
static SHRINKING: Semaphore = Semaphore::const_new(2);

// ---------------------------------------------------------------------------------------------
// Reading

/// A picture's pixels, read whole.
pub(crate) struct Raw {
    /// Four bytes a pixel, straight alpha: RGBA, or BGRA when `bgra` says so.
    pub(crate) buffer: RgbaImage,
    /// The buffer is in the order the screen takes.
    bgra: bool,
    /// The picture's own size, turned the way its EXIF tag says.
    pub(crate) source: (u32, u32),
}

/// The size a picture of `w` by `h` pixels is kept at, its proportions held.
fn kept(w: u32, h: u32) -> (u32, u32) {
    let side = f64::from(MAX_SIDE) / f64::from(w.max(h).max(1));
    let area = (MAX_PIXELS as f64 / (f64::from(w) * f64::from(h)).max(1.)).sqrt();
    let k = side.min(area);
    if k >= 1. {
        return (w, h);
    }
    let part = |v: u32| ((f64::from(v) * k) as u32).max(1);
    (part(w), part(h))
}

/// A still picture's pixels: its EXIF orientation applied, one over the limits scaled down
/// ([`kept`]); an animation gives its first frame. The error says why there is no picture.
pub(crate) fn still(bytes: &[u8], format: Option<image::ImageFormat>) -> Result<Raw, String> {
    let fail = |e: image::ImageError| e.to_string();
    let reader = match format {
        Some(format) => ImageReader::with_format(Cursor::new(bytes), format),
        None => ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|e| e.to_string())?,
    };
    let mut decoder = reader.into_decoder().map_err(fail)?;
    if decoder.total_bytes() > MAX_RAW {
        let (w, h) = decoder.dimensions();
        return Err(format!("too large to show ({w}×{h})"));
    }
    let orientation = decoder.orientation().map_err(fail)?;
    let mut picture = DynamicImage::from_decoder(decoder).map_err(fail)?;
    picture.apply_orientation(orientation);
    let source = (picture.width(), picture.height());
    let (w, h) = kept(source.0, source.1);
    if (w, h) != source {
        picture = picture.resize_exact(w, h, FilterType::Triangle);
    }
    Ok(Raw {
        buffer: picture.into_rgba8(),
        bgra: false,
        source,
    })
}

/// The pixels of `image`, whatever it is; a vector picture is drawn large.
fn read(image: &Image, svg: &SvgRenderer) -> Result<Raw, String> {
    guarded("the image decoder", || {
        if image.format != ImageFormat::Svg {
            return still(image.bytes(), None);
        }
        let drawn = decode_svg(image.bytes(), svg)?.image;
        let (w, h) = dimensions(&drawn);
        let buffer = drawn
            .as_bytes(0)
            .and_then(|b| RgbaImage::from_raw(w, h, b.to_vec()))
            .ok_or("the drawing does not match its size")?;
        Ok(Raw {
            buffer,
            bgra: true,
            source: (w, h),
        })
    })
}

impl Raw {
    /// The image gpui draws: BGRA, straight alpha.
    fn into_image(self) -> Arc<RenderImage> {
        let mut buffer = self.buffer;
        if !self.bgra {
            swap(&mut buffer);
        }
        Arc::new(RenderImage::new(vec![Frame::new(buffer)]))
    }
}

/// RGBA to BGRA, or back.
fn swap(buffer: &mut RgbaImage) {
    for px in buffer.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
}

/// An image gpui draws, from `bgra` pixels in the order the screen takes.
pub(crate) fn from_bgra(size: (u32, u32), bgra: Vec<u8>) -> Option<Arc<RenderImage>> {
    let buffer = RgbaImage::from_raw(size.0, size.1, bgra)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(buffer)])))
}

/// The size of an image's first frame in its own pixels.
pub(crate) fn dimensions(image: &RenderImage) -> (u32, u32) {
    let s = image.size(0);
    (s.width.0 as u32, s.height.0 as u32)
}

// ---------------------------------------------------------------------------------------------
// Small copies

/// How a small copy sits in its box, a width and a height in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Fit {
    /// The whole picture, as large as the box holds it.
    Whole(f32, f32),
    /// The box is filled; what sticks out of it is cut off.
    Cover(f32, f32),
}

/// A picture made for its box: as many pixels as the box has on this screen.
#[derive(Clone)]
pub(crate) struct Small {
    pub(crate) image: Arc<RenderImage>,
    /// The size it is drawn at, in logical pixels: a whole number of device pixels, so that the
    /// screen shows the copy's own pixels and blends none.
    pub(crate) drawn: (f32, f32),
}

/// The small copies of one picture, for boxes of different sizes, on a screen of scale `sf`.
#[derive(Clone)]
pub(crate) struct Copies {
    /// The picture's own size in pixels.
    pub(crate) source: (u32, u32),
    /// It moves when it is opened; the copies are of its first frame.
    pub(crate) moves: bool,
    /// The scale of the screen they were made for.
    pub(crate) sf: f32,
    /// The boxes they were made for, and the copy for each.
    pub(crate) boxes: Vec<Fit>,
    pub(crate) list: Vec<Small>,
}

impl Copies {
    /// Every image it holds, for [`retire`].
    pub(crate) fn images(&self) -> impl Iterator<Item = Arc<RenderImage>> + '_ {
        self.list.iter().map(|s| s.image.clone())
    }

    /// The copy to draw in the box `fit`: the one made for it, or else the largest, at its size.
    pub(crate) fn in_box(&self, fit: Fit) -> Option<Small> {
        if let Some(i) = self.boxes.iter().position(|b| *b == fit) {
            return self.list.get(i).cloned();
        }
        let (Fit::Whole(w, h) | Fit::Cover(w, h)) = fit;
        Some(Small {
            image: self.largest()?.image.clone(),
            drawn: contain(self.source, (w, h)),
        })
    }

    /// The copy with the most pixels: it stands in for the whole picture.
    pub(crate) fn largest(&self) -> Option<&Small> {
        self.list.iter().max_by_key(|s| dimensions(&s.image).0)
    }
}

/// `pic` as large as `boxed` holds it, with its proportions.
pub(crate) fn contain(pic: (u32, u32), boxed: (f32, f32)) -> (f32, f32) {
    let (w, h) = (pic.0.max(1) as f32, pic.1.max(1) as f32);
    let k = (boxed.0 / w).min(boxed.1 / h);
    (w * k, h * k)
}

/// A length in whole device pixels, at least one.
fn whole(v: f32) -> u32 {
    (v.round() as u32).max(1)
}

/// [`contain`] in whole device pixels, never past those the box covers: its rule would cut the last
/// row off.
fn contain_whole(pic: (u32, u32), boxed: (f32, f32)) -> (u32, u32) {
    let (w, h) = contain(pic, boxed);
    (whole(w).min(whole(boxed.0)), whole(h).min(whole(boxed.1)))
}

/// The part of `pic` that fills a box of the proportions of `to`: left, top, width, height.
fn middle(pic: (u32, u32), to: (u32, u32)) -> (u32, u32, u32, u32) {
    let k = (pic.0 as f32 / to.0 as f32).min(pic.1 as f32 / to.1 as f32);
    let w = whole(to.0 as f32 * k).min(pic.0);
    let h = whole(to.1 as f32 * k).min(pic.1);
    ((pic.0 - w) / 2, (pic.1 - h) / 2, w, h)
}

/// `src` at the smaller size `to`. Colours are weighed by how opaque they are, so the edge of a cut
/// out picture gets no dark rim.
fn shrink(src: &RgbaImage, to: (u32, u32)) -> RgbaImage {
    let weighed = (!is_opaque(src)).then(|| {
        let mut weighed = src.clone();
        weigh(&mut weighed);
        weighed
    });
    let src = weighed.as_ref().unwrap_or(src);
    // A big step first with a plain average, which is quick, and the rest with a sharp filter.
    let far = src.width() >= to.0 * 4 && src.height() >= to.1 * 4;
    let near = far.then(|| imageops::thumbnail(src, to.0 * 2, to.1 * 2));
    let near = near.as_ref().unwrap_or(src);
    let mut small = imageops::resize(near, to.0, to.1, FilterType::Lanczos3);
    unweigh(&mut small);
    small
}

fn is_opaque(src: &RgbaImage) -> bool {
    src.as_chunks::<4>().0.iter().all(|px| px[3] == 255)
}

/// Multiplies the colours by the alpha.
fn weigh(buffer: &mut RgbaImage) {
    for px in buffer.as_chunks_mut::<4>().0 {
        let a = u16::from(px[3]);
        if a < 255 {
            for c in &mut px[..3] {
                *c = ((u16::from(*c) * a + 127) / 255) as u8;
            }
        }
    }
}

/// The reverse of [`weigh`].
fn unweigh(buffer: &mut RgbaImage) {
    for px in buffer.as_chunks_mut::<4>().0 {
        let a = u16::from(px[3]);
        if a > 0 && a < 255 {
            for c in &mut px[..3] {
                *c = ((u16::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

/// One small copy of `src` for `fit` on a screen of scale `sf`. A picture smaller than its box keeps
/// its own pixels and is drawn larger.
fn small(src: &Raw, fit: Fit, sf: f32) -> Small {
    let pic = src.buffer.dimensions();
    let (device, cut) = match fit {
        Fit::Whole(w, h) => (contain_whole(src.source, (w * sf, h * sf)), None),
        Fit::Cover(w, h) => {
            let to = (whole(w * sf), whole(h * sf));
            (to, Some(middle(pic, to)))
        }
    };
    let part = cut.map(|(x, y, w, h)| imageops::crop_imm(&src.buffer, x, y, w, h).to_image());
    let from = part.as_ref().unwrap_or(&src.buffer);
    let buffer = if from.width() > device.0 && from.height() > device.1 {
        shrink(from, device)
    } else {
        from.clone()
    };
    let made = Raw {
        buffer,
        bgra: src.bgra,
        source: src.source,
    };
    Small {
        image: made.into_image(),
        drawn: (device.0 as f32 / sf, device.1 as f32 / sf),
    }
}

/// The small copies of `image` for `boxes`, on a screen of scale `sf`. Slow: see [`make_copies`].
pub(crate) fn copies(
    image: &Image,
    svg: &SvgRenderer,
    sf: f32,
    boxes: Vec<Fit>,
) -> Result<Copies, String> {
    let src = read(image, svg)?;
    Ok(Copies {
        source: src.source,
        moves: moves(image),
        sf,
        list: boxes.iter().map(|b| small(&src, *b, sf)).collect(),
        boxes,
    })
}

/// [`copies`] off the window's thread, a few pictures at a time.
pub(crate) fn make_copies(
    image: Arc<Image>,
    sf: f32,
    boxes: Vec<Fit>,
    cx: &App,
) -> Task<Result<Copies, String>> {
    let svg = cx.svg_renderer();
    cx.background_spawn(async move {
        #[cfg(not(test))]
        let _turn = SHRINKING.acquire().await;
        #[cfg(test)]
        let _turn = tests::shrinking().acquire_owned().await;
        copies(&image, &svg, sf, boxes)
    })
}

/// The small copies of one picture as something to hold: made in the background, freed when the last
/// one that holds them lets go.
pub(crate) struct Shrunk {
    made: Option<Result<Copies, String>>,
    sf: f32,
    _make: Task<()>,
    _release: Subscription,
}

impl Shrunk {
    pub(crate) fn of(image: Arc<Image>, sf: f32, boxes: Vec<Fit>, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let made = make_copies(image, sf, boxes, cx);
            let make = cx.spawn(async move |this, cx| {
                let made = made.await;
                this.update(cx, |s: &mut Self, cx| {
                    s.made = Some(made);
                    cx.notify();
                })
                .ok();
            });
            let release = cx.on_release(|s, cx| {
                if let Some(Ok(copies)) = &s.made {
                    retire(copies.images(), cx);
                }
            });
            Self {
                made: None,
                sf,
                _make: make,
                _release: release,
            }
        })
    }

    /// The scale of the screen it was made for.
    pub(crate) fn sf(&self) -> f32 {
        self.sf
    }

    /// The copy for the box `fit`: none while it is made.
    pub(crate) fn in_box(&self, fit: Fit) -> Option<Small> {
        self.made.as_ref()?.as_ref().ok()?.in_box(fit)
    }

    /// The whole picture's own size, once it was read.
    pub(crate) fn source(&self) -> Option<(u32, u32)> {
        Some(self.made.as_ref()?.as_ref().ok()?.source)
    }

    /// Whether the picture cannot be drawn.
    pub(crate) fn failed(&self) -> bool {
        matches!(self.made, Some(Err(_)))
    }
}

/// A small copy in the middle of the box it is put in, which must have a size.
pub(crate) fn centred(small: &Small) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            img(small.image.clone())
                .flex_none()
                .w(px(small.drawn.0))
                .h(px(small.drawn.1))
                .object_fit(ObjectFit::Fill),
        )
}

/// `image` as large as its parent holds it, with the proportions of `source`: the whole picture and
/// the small copy that stands in for it land on the same pixels, so changing them moves nothing.
pub(crate) fn fitted(image: Arc<RenderImage>, source: (u32, u32)) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, (), window, _| {
            let b = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let (w, h) = contain(source, b);
            let at = Bounds {
                origin: bounds.origin + point(px((b.0 - w) / 2.), px((b.1 - h) / 2.)),
                size: size(px(w), px(h)),
            };
            // The only error is a texture the GPU cannot make; the box then stays empty.
            let _ = window.paint_image(at, at, Corners::default(), image, 0, false);
        },
    )
    .absolute()
    .size_full()
}

// ---------------------------------------------------------------------------------------------
// Moving pictures

/// A frame that says it stays this long or less is shown for [`UNSAID`], as browsers do.
const TOO_SHORT: Duration = Duration::from_millis(10);
const UNSAID: Duration = Duration::from_millis(100);

/// How soon to look again when the next frame is not decoded yet.
const LATE: Duration = Duration::from_millis(10);

/// One frame of a moving picture, and how long it stays.
struct Step {
    image: Arc<RenderImage>,
    stays: Duration,
}

/// The bytes of a picture, as a reader wants them.
struct Bytes(Arc<Image>);

impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        self.0.bytes()
    }
}

/// The frames of an animated GIF or WebP after the first, decoded one at a time on a thread of
/// their own, over and over. The thread waits until its frame is taken and ends when this goes.
struct Moving {
    frames: Receiver<Step>,
    next: Option<Step>,
    /// How long the frame on screen stays, and until when.
    stays: Duration,
    due: Option<Instant>,
}

impl Moving {
    /// The first frame of `image` and what moves after it; `None` for a picture that stands still.
    fn start(image: &Arc<Image>) -> Option<(Arc<RenderImage>, Self)> {
        if !matches!(image.format, ImageFormat::Gif | ImageFormat::Webp) {
            return None;
        }
        // No room in between: a frame decoded waits in the thread's hands. With the one shown and
        // the next that makes three at most.
        let (tx, frames) = sync_channel(0);
        let bytes = image.clone();
        std::thread::Builder::new()
            .name("picture".into())
            .spawn(move || loop {
                let data = Cursor::new(Bytes(bytes.clone()));
                let Some(run) = animation(bytes.format, data) else {
                    return;
                };
                let mut sent = 0;
                for frame in run {
                    let Ok(frame) = frame else { break };
                    if tx.send(step(frame)).is_err() {
                        return;
                    }
                    sent += 1;
                }
                if sent < 2 {
                    return;
                }
            })
            .ok()?;
        let first = frames.recv().ok()?;
        let second = frames.recv().ok()?;
        let moving = Moving {
            frames,
            next: Some(second),
            stays: first.stays,
            due: None,
        };
        Some((first.image, moving))
    }

    /// How long the frame on screen still stays.
    fn wait(&mut self, now: Instant) -> Duration {
        let stays = self.stays;
        self.due
            .get_or_insert(now + stays)
            .saturating_duration_since(now)
    }

    /// The next frame, now due; `Err` says whether it is only late.
    fn advance(&mut self, now: Instant) -> Result<Arc<RenderImage>, TryRecvError> {
        let step = match self.next.take() {
            Some(step) => step,
            None => self.frames.try_recv()?,
        };
        self.stays = step.stays;
        // In step with the clock, not with the drawing; after a pause it goes on from now.
        let from = self.due.unwrap_or(now);
        self.due = Some((from + step.stays).max(now));
        Ok(step.image)
    }
}

/// Whether `image` has a second frame.
fn moves(image: &Image) -> bool {
    match image.format {
        ImageFormat::Gif | ImageFormat::Webp => animation(image.format, Cursor::new(image.bytes()))
            .is_some_and(|mut run| matches!(run.nth(1), Some(Ok(_)))),
        _ => false,
    }
}

/// Whether a frame of this size is small enough to be played.
fn plays((w, h): (u32, u32)) -> bool {
    u64::from(w) * u64::from(h) <= MAX_FRAME && w.max(h) <= MAX_SIDE
}

/// Whether `image` would move if its frames were not too large for it.
fn too_large_to_play(image: &Image) -> bool {
    let bytes = Cursor::new(image.bytes());
    match image.format {
        ImageFormat::Gif => GifDecoder::new(bytes)
            .is_ok_and(|gif| !plays(gif.dimensions()) && gif_moves(image.bytes()).is_some()),
        ImageFormat::Webp => WebPDecoder::new(bytes)
            .is_ok_and(|webp| webp.has_animation() && !plays(webp.dimensions())),
        _ => false,
    }
}

/// `Some` when a GIF has a second frame. Its blocks are walked over and nothing is decoded: at this
/// size one frame takes tens of megabytes.
fn gif_moves(gif: &[u8]) -> Option<()> {
    // The colour table that a byte of flags announces.
    let table = |flags: u8| match flags & 0x80 {
        0 => 0,
        _ => 3 << ((flags & 7) + 1),
    };
    let mut at = 13 + table(*gif.get(10)?);
    let mut frames = 0;
    loop {
        match *gif.get(at)? {
            0x21 => at += 2,
            0x2C => {
                frames += 1;
                if frames == 2 {
                    return Some(());
                }
                at += 11 + table(*gif.get(at + 9)?);
            }
            _ => return None,
        }
        // The data, in pieces that each say their length; an empty one ends it.
        loop {
            let piece = usize::from(*gif.get(at)?);
            at += 1 + piece;
            if piece == 0 {
                break;
            }
        }
    }
}

/// The frames of an animation, from its first to its last; `None` when `bytes` are none, or when
/// one frame is over the limits (its first is then shown, scaled down).
fn animation<'a>(
    format: ImageFormat,
    bytes: impl BufRead + Seek + 'a,
) -> Option<image::Frames<'a>> {
    match format {
        ImageFormat::Gif => {
            let decoder = GifDecoder::new(bytes).ok()?;
            plays(decoder.dimensions()).then(|| decoder.into_frames())
        }
        ImageFormat::Webp => {
            let mut decoder = WebPDecoder::new(bytes).ok()?;
            if !decoder.has_animation() || !plays(decoder.dimensions()) {
                return None;
            }
            // As browsers do: the background is the page's, not the file's.
            let _ = decoder.set_background_color(image::Rgba([0; 4]));
            Some(decoder.into_frames())
        }
        _ => None,
    }
}

fn step(frame: Frame) -> Step {
    let stays = Duration::from(frame.delay());
    let mut buffer = frame.into_buffer();
    swap(&mut buffer);
    Step {
        image: Arc::new(RenderImage::new(vec![Frame::new(buffer)])),
        stays: if stays <= TOO_SHORT { UNSAID } else { stays },
    }
}

// ---------------------------------------------------------------------------------------------
// The whole picture

/// The whole picture, decoded.
struct Full {
    image: Arc<RenderImage>,
    source: (u32, u32),
    moving: Option<Moving>,
    /// It would move, but its frames are too large for that.
    too_large_to_play: bool,
}

fn full(image: &Arc<Image>, svg: &SvgRenderer) -> Result<Full, String> {
    if let Some((first, moving)) = Moving::start(image) {
        return Ok(Full {
            source: dimensions(&first),
            image: first,
            moving: Some(moving),
            too_large_to_play: false,
        });
    }
    let src = read(image, svg)?;
    Ok(Full {
        source: src.source,
        image: src.into_image(),
        moving: None,
        too_large_to_play: too_large_to_play(image),
    })
}

enum State {
    Reading,
    Ready(Full),
    Failed(String),
}

/// One picture opened in the lightbox or beside the chat. Whoever shows it holds it and observes it;
/// when the last one lets go, its texture is freed.
pub(crate) struct Picture {
    file: Arc<Image>,
    /// The chat's small copy, shown until the whole picture is there. The chat frees it.
    stand_in: Option<Arc<RenderImage>>,
    /// The picture's own size, known from the start when a small copy came with it.
    source: Option<(u32, u32)>,
    state: State,
    /// Waits for the frame on screen to have had its time.
    tick: Option<Task<()>>,
    /// Reading takes long enough to say so.
    slow: bool,
    _slow: Task<()>,
    _read: Task<()>,
    _release: Subscription,
}

impl Picture {
    /// The picture `file`, being read; `copies` are the small ones there are of it already.
    pub(crate) fn open(file: Arc<Image>, copies: Option<&Copies>, cx: &mut App) -> Entity<Self> {
        let stand_in = copies.and_then(|c| Some(c.largest()?.image.clone()));
        let source = copies.map(|c| c.source);
        cx.new(|cx| {
            let (svg, bytes) = (cx.svg_renderer(), file.clone());
            let read = cx.background_spawn(async move { full(&bytes, &svg) });
            let read = cx.spawn(async move |this, cx| {
                let read = read.await;
                this.update(cx, |p: &mut Self, cx| p.take(read, cx)).ok();
            });
            let slow = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SLOW).await;
                this.update(cx, |p: &mut Self, cx| {
                    p.slow = matches!(p.state, State::Reading);
                    if p.slow {
                        cx.notify();
                    }
                })
                .ok();
            });
            let release = cx.on_release(|p, cx| {
                if let State::Ready(full) = &p.state {
                    retire([full.image.clone()], cx);
                }
            });
            Self {
                file,
                stand_in,
                source,
                state: State::Reading,
                tick: None,
                slow: false,
                _slow: slow,
                _read: read,
                _release: release,
            }
        })
    }

    fn take(&mut self, read: Result<Full, String>, cx: &mut Context<Self>) {
        self.stand_in = None;
        self.state = match read {
            Ok(full) => {
                self.source = Some(full.source);
                State::Ready(full)
            }
            Err(why) => State::Failed(why),
        };
        cx.notify();
    }

    /// The file as it came.
    pub(crate) fn file(&self) -> &Arc<Image> {
        &self.file
    }

    /// The picture's own size in pixels, once known.
    pub(crate) fn source(&self) -> Option<(u32, u32)> {
        self.source
    }

    /// Whether it can be looked at pixel by pixel: a drawing (SVG) has no pixels of its own.
    pub(crate) fn has_pixels(&self) -> bool {
        self.file.format != ImageFormat::Svg
    }

    /// What to draw now: the whole picture, or the small copy until it is there.
    pub(crate) fn now(&self) -> Option<&Arc<RenderImage>> {
        match &self.state {
            State::Ready(full) => Some(&full.image),
            _ => self.stand_in.as_ref(),
        }
    }

    /// The whole picture, once it is there.
    pub(crate) fn full(&self) -> Option<&Arc<RenderImage>> {
        match &self.state {
            State::Ready(full) => Some(&full.image),
            _ => None,
        }
    }

    /// The whole picture when each of its pixels can be drawn on its own: it stands still, and was
    /// not scaled down on reading.
    pub(crate) fn pixels(&self) -> Option<&Arc<RenderImage>> {
        match &self.state {
            State::Ready(full) if full.moving.is_none() => {
                (dimensions(&full.image) == full.source).then_some(&full.image)
            }
            _ => None,
        }
    }

    /// A word on the picture, when there is one: that it is still being read (`opening`), that it
    /// stands still because it is too large to play, or that it is not shown in its own size.
    pub(crate) fn word(&self) -> Option<String> {
        match &self.state {
            State::Reading if self.slow => Some("opening…".into()),
            State::Ready(full) if self.has_pixels() => {
                let (at, of) = (dimensions(&full.image), full.source);
                let still = full
                    .too_large_to_play
                    .then(|| "too large to play".to_owned());
                let small =
                    (at != of).then(|| format!("shown at {}×{} of {}×{}", at.0, at.1, of.0, of.1));
                match (still, small) {
                    (Some(still), Some(small)) => Some(format!("{still}, {small}")),
                    (still, small) => still.or(small),
                }
            }
            _ => None,
        }
    }

    /// Why it cannot be drawn.
    pub(crate) fn failed(&self) -> Option<&str> {
        match &self.state {
            State::Failed(why) => Some(why),
            _ => None,
        }
    }

    /// Called by whoever draws it, each time: a moving picture changes its frame when that is due.
    /// It stands still when nobody draws it, when the window is not the active one, and when the
    /// user asked for less motion or the app runs in low power.
    pub(crate) fn keep_moving(&mut self, window: &Window, cx: &mut Context<Self>) {
        let still = cx.reduce_motion() || crate::power::low() || !window.is_window_active();
        if self.tick.is_some() || still {
            return;
        }
        let State::Ready(Full {
            moving: Some(moving),
            ..
        }) = &mut self.state
        else {
            return;
        };
        let mut wait = moving.wait(Instant::now());
        self.tick = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(wait).await;
            match this.update(cx, |p, cx| p.advance(cx)) {
                Ok(Some(again)) => wait = again,
                _ => break,
            }
        }));
    }

    /// Nobody shows it now: the frame that was due does not come. The next [`Picture::keep_moving`]
    /// goes on from here.
    pub(crate) fn rest(&mut self) {
        self.tick = None;
    }

    /// Shows the next frame; the time to wait when it is not there yet.
    fn advance(&mut self, cx: &mut Context<Self>) -> Option<Duration> {
        if let State::Ready(full) = &mut self.state {
            match full.moving.as_mut().map(|m| m.advance(Instant::now())) {
                Some(Ok(frame)) => {
                    let old = std::mem::replace(&mut full.image, frame);
                    retire([old], cx);
                    cx.notify();
                }
                Some(Err(TryRecvError::Empty)) => return Some(LATE),
                // It cannot be read further: it stays as it is.
                Some(Err(TryRecvError::Disconnected)) => full.moving = None,
                None => {}
            }
        }
        self.tick = None;
        None
    }
}

// ---------------------------------------------------------------------------------------------
// Freeing

/// How long after an image was given up it is first looked at, and the longest wait between looks.
const SWEEP: Duration = Duration::from_millis(50);
const SWEEP_MAX: Duration = Duration::from_millis(250);

/// The images given up and not freed yet.
#[derive(Default)]
struct Retired {
    images: Vec<Arc<RenderImage>>,
    /// How long until the next look: longer each time something is still held, short again when
    /// something new is given up.
    wait: Duration,
    sweep: Option<Task<()>>,
}

impl Global for Retired {}

/// Gives `images` up: each leaves every window's textures once nothing else holds it. The last frame
/// drawn may still hold one, and so may a card on screen or a lightbox it stands in for; an image
/// drawn again after it was freed would be uploaded again and stay for good. So it is not freed at
/// once but looked at from a timer until it is free: a timer never runs while a window is drawn.
pub(crate) fn retire(images: impl IntoIterator<Item = Arc<RenderImage>>, cx: &mut App) {
    let retired = cx.default_global::<Retired>();
    let before = retired.images.len();
    for image in images {
        // Twice in the list, an image would hold itself.
        if !retired.images.iter().any(|i| Arc::ptr_eq(i, &image)) {
            retired.images.push(image);
        }
    }
    // Some callers have nothing to give up, frame after frame: that must not hurry the looks.
    if retired.images.len() == before {
        return;
    }
    retired.wait = SWEEP;
    if retired.sweep.is_some() {
        return;
    }
    let task = cx.spawn(async move |cx: &mut AsyncApp| loop {
        let wait = cx.update(|cx| cx.default_global::<Retired>().wait);
        cx.background_executor().timer(wait).await;
        if cx.update(sweep) == 0 {
            break;
        }
    });
    cx.default_global::<Retired>().sweep = Some(task);
}

/// Frees what nothing holds any more, and says how many are left.
fn sweep(cx: &mut App) -> usize {
    let retired = cx.default_global::<Retired>();
    let images = std::mem::take(&mut retired.images);
    let (free, held): (Vec<_>, Vec<_>) = images
        .into_iter()
        .partition(|image| Arc::strong_count(image) == 1);
    let left = held.len();
    retired.images = held;
    retired.wait = (retired.wait * 2).min(SWEEP_MAX);
    if left == 0 {
        retired.sweep = None;
    }
    for image in free {
        cx.drop_image(image, None);
    }
    left
}

#[cfg(test)]
pub(crate) mod tests;
