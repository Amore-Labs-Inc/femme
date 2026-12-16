//! What the mail and calendar panels share: the strip button, the card that grows out of the strip
//! to the left of it (the team board's, `tasks.rs`: no scrim, the window's height, its left edge
//! drags), a refresh while open, and the Google sign-in (`google::signin`).
//!
//! A panel is an entity that implements [`Paned`]; the functions here run its open/close, its
//! sign-in and its chrome, so each panel only draws its own body.

use std::cell::Cell;
use std::marker::PhantomData;
use std::rc::Rc;
use std::time::Duration;

use femme_proto::rpc::{GoogleOp, GoogleResp};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    canvas, deferred, div, px, AnyElement, AppContext as _, Axis, Bounds, Context, Div,
    DragMoveEvent, Empty, FocusHandle, InteractiveElement as _, IntoElement, MouseDownEvent,
    ParentElement as _, Pixels, Render, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window,
};
use gpui_component::input::{Input, InputState};
use gpui_component::resizable::HandleEdge;
use gpui_component::resize_handle;
use gpui_component::tooltip::Tooltip;

use crate::google::{signin, Source};
use crate::motion;
use crate::theme::{
    self, accent_text, bad, bar_hover, ink, paper, BODY_SIZE, FONT_MONO, FONT_UI, GUTTER,
    META_SIZE, TOP_BAR_H,
};
use crate::ui::{self, meta, Glyph};

/// Width of a panel until its left edge is dragged.
const CARD_W: Pixels = px(440.);
/// The narrowest a panel is dragged to, and how much of the window it always leaves.
const CARD_MIN: f32 = 320.;
const LEFT_OVER: f32 = 320.;
/// The gap between the panel and the strip's button.
const GAP: Pixels = px(10.);

/// What the daemon said of the Google sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Link {
    /// Not asked yet, or on its way.
    Unknown,
    /// The request failed: the daemon's words.
    Failed(String),
    /// The Google app has no client id and secret in the vault.
    Unset,
    /// The accounts signed in, maybe none.
    Accounts(Vec<String>),
}

/// The state every panel keeps for its chrome and the sign-in.
pub(crate) struct Shell {
    pub open: bool,
    /// The panel's width: its left edge drags. Kept while the app runs.
    pub width: Pixels,
    /// Who had the keyboard before the panel opened: it goes back on close.
    restore: Option<FocusHandle>,
    /// The button's bounds, measured each frame: a press on it is not "outside", and the card
    /// reaches up to the top of the strip from it.
    button: Rc<Cell<Bounds<Pixels>>>,
    pub link: Link,
    /// A sign-in waiting for the browser; dropping it gives up.
    signing: Option<Task<()>>,
    /// The sign-in page, to open again when the browser did not show it.
    sign_in_url: Option<String>,
    /// Why the last call failed, at the bottom of the card.
    pub notice: Option<String>,
    /// The refresh loop while the panel is open.
    ticker: Option<Task<()>>,
    /// The fields for the Google app's id and secret, made the first time it is found not set up.
    setup: Option<Setup>,
    _escape: Subscription,
}

/// Where the Google app's client id and secret are typed in.
struct Setup {
    id: gpui::Entity<InputState>,
    secret: gpui::Entity<InputState>,
    saving: bool,
}

/// Where the Desktop OAuth client is made.
const CONSOLE: &str = "https://console.cloud.google.com/apis/credentials";

/// A panel built on [`Shell`].
pub(crate) trait Paned: Render + Sized + 'static {
    /// How often the panel refreshes while it is open.
    const EVERY: Duration;
    fn shell(&mut self) -> &mut Shell;
    fn shell_ref(&self) -> &Shell;
    fn source(&self) -> &Source;
    /// The panel opened: the keyboard and the first load.
    fn shown(&mut self, window: &mut Window, cx: &mut Context<Self>);
    /// The refresh loop came round, or the accounts signed in changed.
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>);
}

impl Shell {
    pub(crate) fn new<T: Paned>(cx: &mut Context<T>) -> Self {
        // Esc closes the panel wherever the keyboard is.
        let this = cx.weak_entity();
        let escape = cx.intercept_keystrokes(move |ev, window, cx| {
            if ev.keystroke.key != "escape" {
                return;
            }
            this.update(cx, |this, cx| {
                if this.shell_ref().open {
                    close(this, window, cx);
                    cx.stop_propagation();
                }
            })
            .ok();
        });
        Shell {
            open: false,
            width: CARD_W,
            restore: None,
            button: Rc::new(Cell::new(Bounds::default())),
            link: Link::Unknown,
            signing: None,
            sign_in_url: None,
            notice: None,
            ticker: None,
            setup: None,
            _escape: escape,
        }
    }

    /// The accounts signed in; none until the daemon has said.
    pub(crate) fn accounts(&self) -> &[String] {
        match &self.link {
            Link::Accounts(a) => a,
            _ => &[],
        }
    }
}

pub(crate) fn open<T: Paned>(this: &mut T, window: &mut Window, cx: &mut Context<T>) {
    if this.shell_ref().open {
        return;
    }
    let shell = this.shell();
    shell.open = true;
    shell.restore = window.focused(cx);
    shell.ticker = Some(cx.spawn_in(window, async move |weak, cx| loop {
        cx.background_executor().timer(T::EVERY).await;
        let alive = weak.update_in(cx, |t, window, cx| {
            let open = t.shell_ref().open;
            if open && matches!(t.shell_ref().link, Link::Accounts(_)) {
                t.reload(window, cx);
            }
            open
        });
        if !matches!(alive, Ok(true)) {
            break;
        }
    }));
    this.shown(window, cx);
    status(this, window, cx);
    cx.notify();
}

pub(crate) fn close<T: Paned>(this: &mut T, window: &mut Window, cx: &mut Context<T>) {
    let shell = this.shell();
    if !shell.open {
        return;
    }
    shell.open = false;
    shell.ticker = None;
    if let Some(handle) = shell.restore.take() {
        window.focus(&handle, cx);
    }
    cx.notify();
}

fn toggle<T: Paned>(this: &mut T, window: &mut Window, cx: &mut Context<T>) {
    if this.shell_ref().open {
        close(this, window, cx)
    } else {
        open(this, window, cx)
    }
}

/// Sends `op`; `done` runs on the panel with the answer, then it is drawn again.
pub(crate) fn call<T: Paned>(
    this: &T,
    op: GoogleOp,
    window: &mut Window,
    cx: &mut Context<T>,
    done: impl FnOnce(&mut T, Result<GoogleResp, String>, &mut Window, &mut Context<T>) + 'static,
) {
    let sent = this.source().send(op, cx);
    cx.spawn_in(window, async move |weak, cx| {
        let answer = sent.await;
        weak.update_in(cx, |t, window, cx| {
            done(t, answer, window, cx);
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// Takes in a `Status` answer; the panel loads again when the accounts changed.
fn take_status<T: Paned>(
    this: &mut T,
    answer: Result<GoogleResp, String>,
    window: &mut Window,
    cx: &mut Context<T>,
) {
    let link = match answer {
        Ok(GoogleResp::Status {
            configured: false, ..
        }) => Link::Unset,
        Ok(GoogleResp::Status { accounts, .. }) => Link::Accounts(accounts),
        Ok(_) => Link::Failed("the daemon answered something else than its sign-in".into()),
        Err(why) => Link::Failed(why),
    };
    let changed = this.shell_ref().link != link;
    if link == Link::Unset && this.shell_ref().setup.is_none() {
        let id = cx.new(|cx| InputState::new(window, cx).placeholder("client ID"));
        let secret = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("client secret")
                .masked(true)
        });
        this.shell().setup = Some(Setup {
            id,
            secret,
            saving: false,
        });
    }
    this.shell().link = link;
    if changed && matches!(this.shell_ref().link, Link::Accounts(_)) {
        this.reload(window, cx);
    }
}

/// Asks the daemon who is signed in.
pub(crate) fn status<T: Paned>(this: &mut T, window: &mut Window, cx: &mut Context<T>) {
    call(this, GoogleOp::Status, window, cx, take_status);
}

/// Adds an account: listens on a loopback port, opens the daemon's sign-in page in the browser,
/// and hands what the browser comes back with to the daemon.
pub(crate) fn sign_in<T: Paned>(this: &mut T, window: &mut Window, cx: &mut Context<T>) {
    if this.shell_ref().signing.is_some() {
        return;
    }
    let lb = match signin::Loopback::bind() {
        Ok(lb) => lb,
        Err(e) => {
            this.shell().notice = Some(format!("no port to sign in on: {e}"));
            cx.notify();
            return;
        }
    };
    let url = this.source().send(
        GoogleOp::SignInUrl {
            redirect: lb.redirect(),
        },
        cx,
    );
    let task = cx.spawn_in(window, async move |weak, cx| {
        let result: Result<GoogleResp, String> = async {
            let url = match url.await? {
                GoogleResp::SignInUrl { url } => url,
                _ => return Err("the daemon answered something else than a sign-in page".into()),
            };
            weak.update(cx, |t, cx| {
                t.shell().sign_in_url = Some(url.clone());
                cx.open_url(&url);
                cx.notify();
            })
            .map_err(|e| e.to_string())?;
            let code = lb
                .spawn_wait(signin::WAIT)
                .await
                .map_err(|_| "the sign-in stopped".to_owned())??;
            let done = weak
                .update(cx, |t, cx| {
                    t.source().send(
                        GoogleOp::SignIn {
                            code: code.code,
                            state: code.state,
                        },
                        cx,
                    )
                })
                .map_err(|e| e.to_string())?;
            done.await
        }
        .await;
        weak.update_in(cx, |t, window, cx| {
            let shell = t.shell();
            shell.signing = None;
            shell.sign_in_url = None;
            let before = t.shell_ref().accounts().to_vec();
            match result {
                Ok(answer) => {
                    take_status(t, Ok(answer), window, cx);
                    if !before.is_empty() && t.shell_ref().accounts() == before.as_slice() {
                        t.shell().notice = Some(
                            "Google signed in an account already here: pick the other one in Google's account chooser".into(),
                        );
                    }
                }
                Err(why) => t.shell().notice = Some(why),
            }
            cx.notify();
        })
        .ok();
    });
    let shell = this.shell();
    shell.signing = Some(task);
    shell.notice = None;
    cx.notify();
}

/// Saves the typed id and secret into the daemon's key vault, then asks again who is signed in:
/// the panel turns into the sign-in.
fn save_app<T: Paned>(this: &mut T, window: &mut Window, cx: &mut Context<T>) {
    let Some(s) = this.shell_ref().setup.as_ref() else {
        return;
    };
    if s.saving {
        return;
    }
    let id = s.id.read(cx).value().trim().to_string();
    let secret = s.secret.read(cx).value().trim().to_string();
    if id.is_empty() || secret.is_empty() {
        this.shell().notice = Some("paste both the client ID and the client secret".into());
        cx.notify();
        return;
    }
    let saved = this.source().save_app(id, secret, cx);
    if let Some(s) = this.shell().setup.as_mut() {
        s.saving = true;
    }
    this.shell().notice = None;
    cx.spawn_in(window, async move |weak, cx| {
        let result = saved.await;
        weak.update_in(cx, |t, window, cx| {
            if let Some(s) = t.shell().setup.as_mut() {
                s.saving = false;
            }
            match result {
                Ok(()) => {
                    // The secret leaves the app's memory with its field.
                    t.shell().setup = None;
                    status(t, window, cx);
                    sign_in(t, window, cx);
                }
                Err(why) => t.shell().notice = Some(why),
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
    cx.notify();
}

/// The Google app's setup: what to make in the Google Cloud console, and where to paste it.
fn setup_body<T: Paned>(this: &T, what: &str, cx: &mut Context<T>) -> Div {
    let field = |state: &gpui::Entity<InputState>| {
        div()
            .w_full()
            .border_1()
            .border_color(ink())
            .px(px(6.))
            .child(Input::new(state).appearance(false))
    };
    let step = |n: &str, words: &str| {
        div()
            .flex()
            .gap(px(6.))
            .child(
                div()
                    .flex_none()
                    .font_family(FONT_MONO)
                    .text_size(META_SIZE)
                    .child(n.to_owned()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(META_SIZE)
                    .child(words.to_owned()),
            )
    };
    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .w_full()
        .child(div().child(format!(
            "Connect Google to see your {what} here. FEMME signs in through a Google app of your own: make it once in the Google Cloud console (about 10 minutes; Google cannot make it for you), then paste its ID and secret below."
        )))
        .child(step("1", "Make a project; enable the Gmail API and the Google Calendar API."))
        .child(step("2", "OAuth consent screen: External, add each of your addresses as a test user, then Publish app (in Testing, sign-ins end after 7 days)."))
        .child(step("3", "Credentials, Create credentials, OAuth client ID, type Desktop app."))
        .child(
            link_button("g-console", "open the Google Cloud console ↗")
                .on_click(|_, _, cx| cx.open_url(CONSOLE)),
        );
    if let Some(s) = this.shell_ref().setup.as_ref() {
        body = body
            .child(field(&s.id))
            .child(field(&s.secret))
            .child(if s.saving {
                meta("saving…").into_any_element()
            } else {
                ui::button_dark("g-save-app", "Save and sign in")
                    .flex_none()
                    .on_click(cx.listener(|t, _, window, cx| save_app(t, window, cx)))
                    .into_any_element()
            });
    }
    body
}

/// Gives up waiting for the browser.
fn cancel_sign_in<T: Paned>(this: &mut T, cx: &mut Context<T>) {
    let shell = this.shell();
    shell.signing = None;
    shell.sign_in_url = None;
    cx.notify();
}

/// Signs `account` out.
pub(crate) fn sign_out<T: Paned>(
    this: &mut T,
    account: String,
    window: &mut Window,
    cx: &mut Context<T>,
) {
    call(this, GoogleOp::SignOut { account }, window, cx, take_status);
}

/// A small text button: mono, accent, underlined under the pointer.
pub(crate) fn link_button(
    id: impl Into<SharedString>,
    words: impl Into<SharedString>,
) -> Stateful<Div> {
    div()
        .id(gpui::ElementId::Name(id.into()))
        .flex_none()
        .font_family(FONT_MONO)
        .text_size(META_SIZE)
        .text_color(accent_text())
        .cursor_pointer()
        .hover(|s| s.underline())
        .child(words.into())
}

/// What the card shows instead of its body while there is no account to show: the daemon's
/// error, the app not set up, or the sign-in. `None` once an account is signed in.
pub(crate) fn link_body<T: Paned>(this: &T, what: &str, cx: &mut Context<T>) -> Option<AnyElement> {
    let shell = this.shell_ref();
    let body = div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(10.))
        .p(px(14.));
    let body = match &shell.link {
        Link::Accounts(a) if !a.is_empty() => return None,
        Link::Unknown => body.child(meta("asking the daemon…")),
        Link::Failed(why) => body
            .child(div().text_color(bad()).child(why.clone()))
            .child(
                ui::button("g-retry", "try again")
                    .on_click(cx.listener(|t, _, window, cx| status(t, window, cx))),
            ),
        Link::Unset => body.child(setup_body(this, what, cx)),
        Link::Accounts(_) => body
            .child(div().child(format!("Sign in to see your {what} here.")))
            .child(sign_in_row(this, "Sign in with Google", cx)),
    };
    Some(body.into_any_element())
}

/// The sign-in button, or while one waits for the browser: what it waits for, and a way out.
pub(crate) fn sign_in_row<T: Paned>(this: &T, words: &str, cx: &mut Context<T>) -> AnyElement {
    let shell = this.shell_ref();
    if shell.signing.is_none() {
        let words = SharedString::from(words.to_owned());
        let b = if words.starts_with('+') {
            ui::button("g-sign-in", words)
                .h(px(20.))
                .px(px(6.))
                .font_family(FONT_MONO)
                .text_size(META_SIZE)
        } else {
            ui::button_dark("g-sign-in", words)
        };
        return b
            .flex_none()
            .on_click(cx.listener(|t, _, window, cx| sign_in(t, window, cx)))
            .into_any_element();
    }
    let again = shell.sign_in_url.clone().map(|url| {
        link_button("g-sign-in-again", "open the page again")
            .on_click(move |_, _, cx| cx.open_url(&url))
    });
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(10.))
        .child(meta("waiting for the browser…"))
        .children(again)
        .child(
            link_button("g-sign-in-cancel", "cancel")
                .on_click(cx.listener(|t, _, _, cx| cancel_sign_in(t, cx))),
        )
        .into_any_element()
}

/// The strip button: pink while the panel is open, occluding the strip under it.
pub(crate) fn button<T: Paned>(
    this: &T,
    id: &'static str,
    glyph: Glyph,
    tip: &'static str,
    cx: &mut Context<T>,
) -> Stateful<Div> {
    let b = if this.shell_ref().open {
        ui::icon_button_on(id, glyph)
    } else {
        ui::icon_button(id, glyph)
    };
    b.occlude()
        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
        .on_click(cx.listener(|t, _, window, cx| toggle(t, window, cx)))
}

/// The payload of a drag of a panel's left edge; one type per panel, so a drag moves only its own.
struct Grip<T>(PhantomData<fn() -> T>);

impl<T> Clone for Grip<T> {
    fn clone(&self) -> Self {
        Grip(PhantomData)
    }
}

impl<T: 'static> Render for Grip<T> {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// The panel's width with its left edge dragged to `pointer` and its right edge at `right`, in a
/// window `viewport` wide.
fn dragged(pointer: f32, right: f32, viewport: f32) -> f32 {
    let most = (viewport - LEFT_OVER).max(CARD_MIN);
    (right - pointer).clamp(CARD_MIN, most)
}

fn grip<T: Paned>(this: &T, id: &'static str, cx: &mut Context<T>) -> impl IntoElement {
    let button = this.shell_ref().button.clone();
    resize_handle::<Grip<T>, Grip<T>>(id, Axis::Horizontal)
        .inside(HandleEdge::Leading)
        .on_drag(Grip::<T>(PhantomData), |grip, _, _, cx| {
            cx.new(|_| grip.clone())
        })
        .on_drag_move::<Grip<T>>(
            cx.listener(move |t, ev: &DragMoveEvent<Grip<T>>, window, cx| {
                let right = f32::from(button.get().origin.x - GAP);
                let viewport = f32::from(window.viewport_size().width);
                t.shell().width = px(dragged(f32::from(ev.event.position.x), right, viewport));
                cx.notify();
            }),
        )
}

/// The card: the title bar with `bar` on its right, the body, the notice, the grip.
fn card<T: Paned>(
    this: &T,
    id: &'static str,
    title: String,
    bar: Vec<AnyElement>,
    body: AnyElement,
    height: Pixels,
    cx: &mut Context<T>,
) -> Stateful<Div> {
    let shell = this.shell_ref();
    let refresh = div()
        .id(SharedString::from(format!("{id}-refresh")))
        .flex_none()
        .px(px(4.))
        .cursor_pointer()
        .hover(|s| s.bg(bar_hover()))
        .child("refresh")
        .on_click(cx.listener(|t, _, window, cx| {
            if matches!(t.shell_ref().link, Link::Accounts(_)) {
                t.reload(window, cx);
            }
            status(t, window, cx);
        }));
    let notice = shell.notice.clone().map(|why| {
        div()
            .flex()
            .flex_none()
            .gap(px(8.))
            .px(px(8.))
            .py(px(4.))
            .border_t_1()
            .border_color(ink())
            .child(div().flex_1().min_w_0().text_color(bad()).child(why))
            .child(
                link_button(format!("{id}-notice-x"), "ok").on_click(cx.listener(|t, _, _, cx| {
                    t.shell().notice = None;
                    cx.notify();
                })),
            )
    });
    let button = shell.button.clone();
    let mut card = ui::ruled(
        div()
            .id(id)
            .relative()
            .occlude()
            .flex()
            .flex_col()
            .w(shell.width)
            .h(height)
            .bg(paper())
            .font_family(FONT_UI)
            .text_size(BODY_SIZE)
            .line_height(gpui::relative(1.35))
            .text_color(ink()),
    );
    card.style().box_shadow = Some(theme::hard_shadow());
    card.on_mouse_down_out(cx.listener(move |t, ev: &MouseDownEvent, window, cx| {
        // A press on the button is its own: it toggles, and must not read as "outside".
        if !button.get().contains(&ev.position) {
            close(t, window, cx);
        }
    }))
    .child(ui::title_bar(title).children(bar).child(refresh))
    .child(div().flex().flex_col().flex_1().min_h_0().child(body))
    .children(notice)
    .child(grip(
        this,
        match id {
            "mail-card" => "mail-grip",
            _ => "calendar-grip",
        },
        cx,
    ))
}

/// The button with the card growing out of the strip to its left: what a panel's `render` returns.
/// `body` draws the card's title bar extras and body when it shows.
pub(crate) fn render<T: Paned>(
    this: &mut T,
    id: &'static str,
    button: Stateful<Div>,
    title: String,
    body: impl FnOnce(&mut T, &mut Context<T>) -> (Vec<AnyElement>, AnyElement),
    window: &mut Window,
    cx: &mut Context<T>,
) -> Stateful<Div> {
    let card_id = if id == "mail" {
        "mail-card"
    } else {
        "calendar-card"
    };
    let a = motion::appear(card_id, this.shell_ref().open, window, cx);
    let measured = this.shell_ref().button.clone();
    // The card runs from the top of the strip to the window's bottom gutter.
    let top = GUTTER + TOP_BAR_H + GUTTER;
    let b = measured.get();
    let up = if b.size.height > px(0.) {
        top - b.origin.y
    } else {
        px(0.)
    };
    let height = window.viewport_size().height - top - GUTTER;
    let height = if height < px(240.) { px(240.) } else { height };
    let width = this.shell_ref().width;
    let shown = a.map(|a| {
        let (bar, inner) = body(this, cx);
        let card = card(this, card_id, title, bar, inner, height, cx);
        deferred(
            div()
                .absolute()
                .top(up)
                .left(-width - GAP)
                .opacity(a.opacity())
                .child(card),
        )
    });
    div()
        .id(id)
        .relative()
        .flex_none()
        .child(button)
        .child(
            canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {})
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
        )
        .when_some(shown, |d, card| d.child(card))
}

#[cfg(test)]
mod tests {
    use super::dragged;

    #[test]
    fn the_left_edge_drags_between_a_least_width_and_what_the_window_can_spare() {
        assert_eq!(dragged(700., 1300., 1400.), 600.);
        assert_eq!(dragged(1200., 1300., 1400.), 320.);
        assert_eq!(dragged(0., 1300., 1400.), 1080.);
        assert_eq!(dragged(0., 500., 600.), 320.);
    }
}
