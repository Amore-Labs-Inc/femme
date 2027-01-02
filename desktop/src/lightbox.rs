//! A picture, a video or a markdown file opened over the whole window, the way the drawing board
//! opens: a dim backdrop and a card with `‹ name` over what it shows (a picture fitted whole, a
//! document rendered and scrolling, which is a page of `crate::reader`). A left click on a transcript
//! thumbnail or on a picture or video in the files panel opens it; Esc, `‹` or a click on the
//! backdrop closes it, and the keyboard goes back to whoever had it. From a file that was opened in a
//! document `‹` goes back to the document first.
//!
//! A video plays in [`crate::video::Player`] with a bar under it: play/pause, the time, a track
//! to click or drag to a place, and the sound. Keys: space plays and pauses, left and right step
//! five seconds, `m` mutes.
//!
//! The shell makes the one entity ([`Lightbox::install`]) and renders it last, like the board; any
//! view opens it with [`Lightbox::show`] or [`Lightbox::play`], without a handle passed down.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    canvas, div, img, px, relative, AnyElement, App, AppContext as _, Bounds, Context, Div, Entity,
    FocusHandle, Global, Image, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    MouseMoveEvent, ObjectFit, ParentElement as _, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription, Window,
};

use crate::app::dock::{self, Origin};
use crate::files::transfer::{downloads_dir, save_new, tilde};
use crate::picture::{fitted, retire, Copies, Picture};
use crate::reader::address::name_of;
use crate::reader::{Opens, Reader};
use crate::theme::{
    self, bad, bar, bar_text, ink, muted, neon, panel, paper, FONT_MONO, FONT_PIXEL, FONT_UI,
    TB_SIZE,
};
use crate::transcript::select;
use crate::ui::{button, ruled, title_button, Glyph};
use crate::video::{clock, Clip, Player};

/// The card's size as a share of the window, as the board's.
const CARD_W: f32 = 0.94;
const CARD_H: f32 = 0.92;

/// How far left and right step, in seconds.
const STEP: f64 = 5.;

/// What the card shows.
enum Body {
    /// A picture, and what redraws the card when it is read and with each frame of one that moves.
    Picture {
        picture: Entity<Picture>,
        _watch: Subscription,
    },
    /// `ffprobe` and the first frame are on their way.
    Opening,
    Video(Player),
    /// A file that is no picture: a markdown document, a PDF, a text. What redraws the card with it,
    /// and hears of a picture that it opens.
    Page {
        reader: Entity<Reader>,
        _watch: [Subscription; 2],
    },
    Failed(String),
}

/// What is open: its name and what it shows.
struct Open {
    name: SharedString,
    body: Body,
    /// Where `↓` put it on this machine, or why it could not.
    saved: Option<Result<String, String>>,
    /// The chat and file the picture came from: its "open beside" button needs it. `None` for a
    /// picture from the files panel or the board.
    from: Option<Origin>,
    /// The page a picture was opened from: `‹` goes back to it.
    back: Option<Entity<Reader>>,
}

/// The layer over the window: empty while nothing is open.
pub struct Lightbox {
    open: Option<Open>,
    focus: FocusHandle,
    /// Who had the keyboard before it opened.
    restore: Option<FocusHandle>,
    /// Just opened: the next frame takes the keyboard.
    want_focus: bool,
    /// Where the video's track was last drawn, for a click on it to find its place.
    track: Rc<Cell<Bounds<Pixels>>>,
    /// The track is being dragged.
    scrubbing: bool,
    /// Counts opens, so a video that finishes opening after another took its place is let go.
    opened: u64,
}

struct Installed(Entity<Lightbox>);

impl Global for Installed {}

fn installed(cx: &App) -> Option<Entity<Lightbox>> {
    cx.try_global::<Installed>().map(|g| g.0.clone())
}

/// Whether a picture or a video is over the window now: what is under it holds still meanwhile.
pub fn is_showing(cx: &App) -> bool {
    installed(cx).is_some_and(|this| this.read(cx).open.is_some())
}

impl Lightbox {
    /// Makes the one lightbox and lets [`Lightbox::show`] find it. The shell renders what this
    /// returns as the last child of its root.
    pub fn install(cx: &mut App) -> Entity<Self> {
        let this = cx.new(|cx| Self {
            open: None,
            focus: cx.focus_handle(),
            restore: None,
            want_focus: false,
            track: Rc::default(),
            scrubbing: false,
            opened: 0,
        });
        cx.set_global(Installed(this.clone()));
        this
    }

    /// Opens `image`, called `name`, over the window and gives it the keyboard.
    pub fn show(name: &str, image: Arc<Image>, cx: &mut App) {
        if let Some(this) = installed(cx) {
            crate::usage::used("lightbox: picture", cx);
            this.update(cx, |t, cx| t.picture(None, name, image, None, cx));
        }
    }

    /// [`Lightbox::show`] for a picture of a chat, `from`, which gets the "open beside" button.
    /// `copies` are the chat's small ones: the largest is shown while the picture is read.
    pub(crate) fn picture_from(
        from: Option<Origin>,
        name: &str,
        image: Arc<Image>,
        copies: &Copies,
        cx: &mut App,
    ) {
        if let Some(this) = installed(cx) {
            crate::usage::used("lightbox: picture", cx);
            this.update(cx, |t, cx| t.picture(from, name, image, Some(copies), cx));
        }
    }

    fn picture(
        &mut self,
        from: Option<Origin>,
        name: &str,
        image: Arc<Image>,
        copies: Option<&Copies>,
        cx: &mut Context<Self>,
    ) {
        let picture = Picture::open(image, copies, cx);
        let watch = cx.observe(&picture, |_, _, cx| cx.notify());
        self.set(
            name,
            Body::Picture {
                picture,
                _watch: watch,
            },
            cx,
        );
        if let Some(open) = self.open.as_mut() {
            open.from = from;
        }
    }

    /// Opens the page `reader` of `from`: a markdown file rendered, any other as the files panel
    /// shows it.
    pub(crate) fn page(from: Option<Origin>, reader: Entity<Reader>, cx: &mut App) {
        if let Some(this) = installed(cx) {
            crate::usage::used("lightbox: file", cx);
            this.update(cx, |t, cx| t.show_page(from, reader, cx));
        }
    }

    fn show_page(&mut self, from: Option<Origin>, reader: Entity<Reader>, cx: &mut Context<Self>) {
        let watch = [
            cx.observe(&reader, |_, _, cx| cx.notify()),
            cx.subscribe(&reader, |t, page, ev: &Opens, cx| t.opened_by(page, ev, cx)),
        ];
        let name = reader.read(cx).name();
        reader.update(cx, |r, cx| r.set_on(true, cx));
        let body = Body::Page {
            reader,
            _watch: watch,
        };
        self.set(&name, body, cx);
        if let Some(open) = self.open.as_mut() {
            open.from = from;
        }
    }

    /// The page opened something that is no page.
    fn opened_by(&mut self, page: Entity<Reader>, ev: &Opens, cx: &mut Context<Self>) {
        let from = self.open.as_ref().and_then(|o| o.from.clone());
        match ev {
            Opens::Picture { path, image, back } => {
                let origin = from.map(|o| Origin {
                    path: path.clone(),
                    ..o
                });
                self.picture(origin, name_of(path), image.clone(), None, cx);
                if let Some(open) = self.open.as_mut() {
                    open.back = back.then_some(page);
                }
            }
            Opens::Video { name, clip, .. } => {
                let (name, clip) = (name.clone(), clip.clone());
                cx.defer(move |cx| Lightbox::play(&name, clip, cx));
            }
        }
    }

    /// The page over the window.
    pub(crate) fn page_on(cx: &App) -> Option<Entity<Reader>> {
        installed(cx)?.read(cx).reader().cloned()
    }

    fn reader(&self) -> Option<&Entity<Reader>> {
        match &self.open.as_ref()?.body {
            Body::Page { reader, .. } => Some(reader),
            _ => None,
        }
    }

    /// Closes what is over the window, for what opens under it.
    pub(crate) fn put_away(window: &mut Window, cx: &mut App) {
        if let Some(this) = installed(cx) {
            this.update(cx, |t, cx| t.close(window, cx));
        }
    }

    /// `‹`: from a picture to its page, from a page to the one before it, and then closed.
    fn step_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.open.as_mut().and_then(|o| o.back.take());
        if let Some(page) = page {
            let sid = page.read(cx).sid();
            let path = page.read(cx).path().to_owned();
            return self.show_page(sid.map(|sid| Origin { sid, path }), page, cx);
        }
        let back = self.reader().cloned();
        if !back.is_some_and(|r| r.update(cx, |r, cx| r.back(cx))) {
            self.close(window, cx);
        }
    }

    /// Opens the video `clip`, called `name`, and plays it.
    pub fn play(name: &str, clip: Arc<Clip>, cx: &mut App) {
        let Some(this) = installed(cx) else {
            return;
        };
        crate::usage::used("lightbox: video", cx);
        let opened = this.update(cx, |t, cx| {
            t.set(name, Body::Opening, cx);
            t.opened
        });
        let player = cx
            .background_executor()
            .spawn(async move { Player::open(clip) });
        cx.spawn(async move |cx| {
            let player = player.await;
            this.update(cx, |t, cx| {
                let Some(open) = t.open.as_mut().filter(|_| t.opened == opened) else {
                    return;
                };
                open.body = match player {
                    Ok(p) => Body::Video(p),
                    Err(why) => Body::Failed(why),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn set(&mut self, name: &str, body: Body, cx: &mut Context<Self>) {
        self.forget(cx);
        self.want_focus |= self.open.is_none();
        self.opened += 1;
        self.open = Some(Open {
            name: name.to_owned().into(),
            body,
            saved: None,
            from: None,
            back: None,
        });
        cx.notify();
    }

    /// `↓`: the picture's bytes or the video's file, saved under its name in this machine's
    /// Downloads folder (a free name, never over an older one).
    fn download(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let name = open.name.to_string();
        let saved = match &open.body {
            Body::Picture { picture, .. } => {
                save_new(&downloads_dir(), &name, picture.read(cx).file().bytes())
            }
            Body::Video(p) => std::fs::read(p.path())
                .map_err(|e| format!("{}: {e}", p.path().display()))
                .and_then(|data| save_new(&downloads_dir(), &name, &data)),
            Body::Page { reader, .. } => {
                let reader = reader.clone();
                return reader.update(cx, |r, cx| r.save(cx));
            }
            Body::Opening | Body::Failed(_) => return,
        };
        open.saved = Some(saved.map(|at| format!("saved to {}", tilde(&at))));
        cx.notify();
    }

    /// Lets go of what is open: a video stops and its frames leave the sprite atlas. A picture frees
    /// itself.
    fn forget(&mut self, cx: &mut App) {
        self.scrubbing = false;
        if let Some(page) = self.reader().cloned() {
            page.update(cx, |p, cx| p.set_on(false, cx));
        }
        if let Some(Open {
            body: Body::Video(mut p),
            ..
        }) = self.open.take()
        {
            retire(p.images(), cx);
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.is_none() {
            return;
        }
        self.forget(cx);
        if let Some(back) = self.restore.take() {
            window.focus(&back, cx);
        }
        cx.notify();
    }

    fn player(&mut self) -> Option<&mut Player> {
        match self.open.as_mut().map(|o| &mut o.body) {
            Some(Body::Video(p)) => Some(p),
            _ => None,
        }
    }

    /// Runs `f` on the video, and shows what went wrong in its place.
    fn with_player(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Player) -> Result<(), String>,
    ) {
        let Some(p) = self.player() else { return };
        if let Err(why) = f(p) {
            if let Some(open) = self.open.as_mut() {
                open.body = Body::Failed(why);
            }
        }
        cx.notify();
    }

    fn key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // its keys stay here: the composer behind it must not type
        cx.stop_propagation();
        let (key, m) = (ev.keystroke.key.as_str(), &ev.keystroke.modifiers);
        if key == "left" && m.alt {
            return self.step_back(window, cx);
        }
        if let Some(page) = self.reader().cloned() {
            // The selected text goes first, as in the chat.
            if key != "escape" {
                page.update(cx, |p, cx| p.scroll_by_key(key, cx));
            } else if !select::clear(window, cx) {
                self.close(window, cx);
            }
            return;
        }
        match key {
            "escape" => self.close(window, cx),
            "space" => self.with_player(cx, Player::toggle),
            "left" => self.with_player(cx, |p| p.seek(p.position() - STEP)),
            "right" => self.with_player(cx, |p| p.seek(p.position() + STEP)),
            "m" => self.with_player(cx, |p| {
                p.toggle_mute();
                Ok(())
            }),
            _ => {}
        }
    }

    /// The place on the track under `at`, in seconds.
    fn track_at(&self, at: Point<Pixels>, duration: f64) -> f64 {
        let b = self.track.get();
        let w = f32::from(b.size.width).max(1.);
        f64::from(((f32::from(at.x) - f32::from(b.origin.x)) / w).clamp(0., 1.)) * duration
    }

    fn scrub(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(d) = self.player().map(|p| p.duration()) else {
            return;
        };
        let to = self.track_at(at, d);
        self.with_player(cx, |p| p.seek(to));
    }

    /// The video's frame, fitted, and the bar under it.
    fn video(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(p) = self.player() else {
            return div();
        };
        let (frame, gone) = p.frame();
        for image in gone {
            cx.drop_image(image, Some(window));
        }
        let (playing, decoding, at, length, silent, sound) = (
            p.playing(),
            p.decoding(),
            p.position(),
            p.duration(),
            p.muted(),
            p.has_sound(),
        );
        if playing || decoding {
            window.request_animation_frame();
        }
        let picture = div()
            .id("lightbox-video")
            .relative()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .bg(gpui::black())
            .cursor_pointer()
            .on_click(cx.listener(|t, _, _, cx| t.with_player(cx, Player::toggle)))
            .when_some(frame, |d, frame| {
                d.child(
                    img(frame)
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
            });
        let share = if length > 0. {
            (at / length) as f32
        } else {
            0.
        };
        let track = self.track.clone();
        let rail = div()
            .id("lightbox-track")
            .relative()
            .flex_1()
            .h(px(18.))
            .cursor_pointer()
            .child(
                canvas(move |bounds, _, _| track.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(7.))
                    .h(px(4.))
                    .bg(muted()),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(7.))
                    .h(px(4.))
                    .w(relative(share.clamp(0., 1.)))
                    .bg(neon()),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|t, ev: &gpui::MouseDownEvent, _, cx| {
                    t.scrubbing = true;
                    t.scrub(ev.position, cx);
                }),
            )
            .on_mouse_move(cx.listener(|t, ev: &MouseMoveEvent, _, cx| {
                if t.scrubbing && ev.dragging() {
                    t.scrub(ev.position, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|t, _, _, _| t.scrubbing = false),
            );
        let controls = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .px(px(8.))
            .py(px(5.))
            .bg(panel())
            .font_family(FONT_MONO)
            .text_size(px(13.))
            .child(
                button("lightbox-play", if playing { "pause" } else { "play" })
                    .on_click(cx.listener(|t, _, _, cx| t.with_player(cx, Player::toggle))),
            )
            .child(
                div()
                    .flex_none()
                    .child(format!("{} / {}", clock(at), clock(length))),
            )
            .child(rail)
            .when(sound, |d| {
                d.child(
                    button(
                        "lightbox-mute",
                        if silent { "sound off" } else { "sound on" },
                    )
                    .on_click(cx.listener(|t, _, _, cx| {
                        t.with_player(cx, |p| {
                            p.toggle_mute();
                            Ok(())
                        })
                    })),
                )
            });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .child(picture)
            .child(controls)
    }
}

/// A line in the middle of the card: what is on its way, or what went wrong.
fn note(text: impl Into<SharedString>, color: gpui::Rgba) -> Div {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .bg(panel())
        .font_family(FONT_MONO)
        .text_color(color)
        .child(text.into())
}

impl Render for Lightbox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.open.is_some() && std::mem::take(&mut self.want_focus) {
            self.restore = window.focused(cx);
            window.focus(&self.focus, cx);
        }
        let Some(open) = &self.open else {
            return div().into_any_element();
        };
        // A page goes on to other files under the same bar.
        let page = self.reader().map(|r| r.read(cx));
        let name = page.map_or(open.name.clone(), |p| p.name());
        let has_data = page.is_some_and(|p| p.data().is_some());
        let steps = open.back.is_some() || page.is_some_and(|p| p.can_go_back());
        let saved = open.saved.clone();
        // A picture of a chat opens beside it when there is room; the button is there only then.
        let beside = match (&open.from, &open.body) {
            (Some(from), Body::Picture { picture, .. }) if dock::can_open(cx) => {
                Some((from.clone(), picture.downgrade(), name.clone()))
            }
            _ => None,
        };
        // A file too, with its way back.
        let page_beside = match (&open.from, &open.body) {
            (Some(from), Body::Page { reader, .. }) if dock::can_open(cx) => {
                Some((from.clone(), reader.clone()))
            }
            _ => None,
        };
        let word = match &open.body {
            Body::Picture { picture, .. } => picture.read(cx).word(),
            Body::Page { reader, .. } => reader.read(cx).word(),
            _ => None,
        };
        let behind = match &open.body {
            Body::Page { reader, .. } => Some(reader.clone()).filter(|r| r.read(cx).is_behind()),
            _ => None,
        };
        let can_save = has_data || matches!(open.body, Body::Picture { .. } | Body::Video(_));
        let body: AnyElement = match &open.body {
            Body::Picture { picture, .. } => {
                picture.update(cx, |p, cx| p.keep_moving(window, cx));
                let picture = picture.read(cx);
                let now = picture.now().cloned().zip(picture.source());
                if let Some(why) = picture.failed() {
                    note(format!("cannot draw it: {why}"), bad()).into_any_element()
                } else {
                    div()
                        .relative()
                        .flex_1()
                        .min_h(px(0.))
                        .w_full()
                        .bg(panel())
                        .children(now.map(|(image, source)| fitted(image, source)))
                        .into_any_element()
                }
            }
            Body::Page { reader, .. } => div()
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .child(reader.clone())
                .into_any_element(),
            Body::Opening => note("opening the video", muted()).into_any_element(),
            Body::Failed(why) => note(format!("can't play it: {why}"), bad()).into_any_element(),
            Body::Video(_) => self.video(window, cx).into_any_element(),
        };
        let title = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .py(px(3.))
            .bg(bar())
            .text_color(bar_text())
            .font_family(FONT_PIXEL)
            .text_size(TB_SIZE)
            .line_height(relative(1.))
            .child(
                title_button("lightbox-close", Glyph::Back)
                    .on_click(cx.listener(|t, _, window, cx| t.step_back(window, cx))),
            )
            .child(div().flex_1().truncate().child(name))
            .children(word.map(|w| div().flex_none().text_color(muted()).child(w)))
            .when_some(behind, |d, page| {
                d.child(
                    dock::beside_button("lightbox-again", "read again", false)
                        .on_click(move |_, _, cx| page.update(cx, |p, cx| p.read_again(cx))),
                )
            })
            .when_some(beside, |d, (from, picture, name)| {
                d.child(
                    dock::beside_button("lightbox-beside", dock::beside_label(false, false), false)
                        .on_click(cx.listener(move |t, _, window, cx| {
                            let Some(picture) = picture.upgrade() else {
                                return;
                            };
                            if dock::show_beside(from.clone(), &name, picture, cx) {
                                t.close(window, cx);
                            }
                        })),
                )
            })
            .when_some(page_beside, |d, (from, page)| {
                d.child(
                    dock::beside_button("lightbox-beside", dock::beside_label(false, false), false)
                        .on_click(cx.listener(move |t, _, window, cx| {
                            t.close(window, cx);
                            dock::show_page(from.clone(), page.clone(), cx);
                        })),
                )
            })
            // `‹` only steps back while there is a page before this one.
            .when(steps, |d| {
                d.child(
                    title_button("lightbox-shut", Glyph::Close)
                        .on_click(cx.listener(|t, _, window, cx| t.close(window, cx))),
                )
            })
            .when_some(saved, |d, s| match s {
                Ok(where_) => d.child(div().flex_none().text_color(muted()).child(where_)),
                Err(why) => d.child(div().flex_none().text_color(bad()).child(why)),
            })
            .when(can_save, |d| {
                d.child(
                    title_button("lightbox-download", Glyph::Download)
                        .on_click(cx.listener(|t, _, _, cx| t.download(cx))),
                )
            });
        let card = ruled(div().flex().flex_col().bg(paper()))
            .shadow(theme::hard_shadow())
            .w(relative(CARD_W))
            .h(relative(CARD_H))
            .overflow_hidden()
            // a click on the card is not a click on the backdrop
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(title)
            .child(body);
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::scrim())
            .occlude()
            .track_focus(&self.focus)
            .font_family(FONT_UI)
            .text_color(ink())
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|t, _, window, cx| t.close(window, cx)),
            )
            .child(card)
            .into_any_element()
    }
}
