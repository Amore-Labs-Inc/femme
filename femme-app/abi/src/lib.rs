//! The C interface between FEMME and an app with its own screen.
//!
//! An app is a shared library. FEMME (the host) loads it, hands it a surface inside FEMME's own
//! window and the feed (docs/femme-apps.md), forwards input, and unloads it when the screen is
//! closed. The library exports seven functions, all listed in [`SYMBOLS`]:
//!
//! | Function | What it does |
//! | --- | --- |
//! | [`femme_app_abi`](FemmeAppAbiFn) | says which version of this interface the library speaks |
//! | [`femme_app_start`](FemmeAppStartFn) | starts the app on a surface, with the first feed |
//! | [`femme_app_resize`](FemmeAppResizeFn) | the surface changed size or scale |
//! | [`femme_app_input`](FemmeAppInputFn) | one pointer, key or focus event |
//! | [`femme_app_feed`](FemmeAppFeedFn) | a newer feed |
//! | [`femme_app_intent`](FemmeAppIntentFn) | what the app asks the host to do, if anything |
//! | [`femme_app_stop`](FemmeAppStopFn) | stops the app and frees everything |
//!
//! `femme_app.h` next to this crate is the same interface for a library not written in Rust;
//! a test keeps the two in step.
//!
//! # Rules that hold for every function
//!
//! **Version.** The host calls `femme_app_abi` first, before anything else, and refuses a
//! library whose answer is not exactly [`FEMME_APP_ABI`] ([`check_abi`]). Nothing else is
//! called on a refused library. A change to any type or function here raises the number.
//!
//! **Threads.** The host calls all seven from one thread, its UI thread, never two at once and
//! never from inside one another. The library draws on a thread of its own: no function here
//! is "draw a frame". So every function must return quickly (a millisecond, not a frame): the
//! host's window is frozen while it waits. `femme_app_stop` is the one exception, see there.
//!
//! **Pointers the host passes** (the surface description, the feed text, an input event and
//! its text) are borrowed for the length of the call. The library copies what it keeps. The
//! exception is the windowing handles *inside* [`FemmeSurface`]: the host keeps those alive
//! from `femme_app_start` until `femme_app_stop` has returned.
//!
//! **The handle** ([`FemmeApp`]) belongs to the library. It is valid from the `femme_app_start`
//! that returned it until it is passed to `femme_app_stop`, and is used with no other library.
//! One library runs one app at a time: a second `femme_app_start` before `femme_app_stop`
//! returns null.
//!
//! **Text** is UTF-8 with an explicit length, never NUL-terminated.
//!
//! **Failure** never unwinds or aborts across this interface. A library that cannot go on
//! (it could not get a GPU, its code panicked) stops drawing and raises the intent
//! `{"v":1,"kind":"close","reason":"..."}`; the host then calls `femme_app_stop`.

#![warn(missing_docs)]

use core::ffi::c_void;

mod input;
pub mod intent;
pub mod key;

pub use input::*;

/// The version of this interface. A library answers it from `femme_app_abi`.
pub const FEMME_APP_ABI: u32 = 1;

/// [`FemmeSurface::kind`]: a Wayland `wl_surface`, see [`FemmeWayland`].
pub const FEMME_SURFACE_WAYLAND: u32 = 1;
/// [`FemmeSurface::kind`]: an X11 window reached through Xlib, see [`FemmeXlib`].
pub const FEMME_SURFACE_XLIB: u32 = 2;
/// [`FemmeSurface::kind`]: an X11 window reached through XCB, see [`FemmeXcb`].
pub const FEMME_SURFACE_XCB: u32 = 3;
// Kept free for later, so the numbers never move: 4 AppKit (NSView), 5 Win32 (HWND),
// 6 Android (ANativeWindow), 7 UIKit (UIView).

/// Wayland handles: libwayland-client's C objects, not a Rust wrapper's.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FemmeWayland {
    /// `struct wl_display *`: the host's own connection. The library must not read events
    /// from its default queue or close it; a queue of its own is fine (Vulkan does that).
    pub display: *mut c_void,
    /// `struct wl_surface *`: the surface to draw on. The host has given it a role (a
    /// sub-surface of its window, or a toplevel in the standalone runner) and keeps its
    /// position; the library only attaches buffers, which is what a swapchain does.
    pub surface: *mut c_void,
}

/// X11 handles for a host that uses Xlib.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FemmeXlib {
    /// `Display *`. The host has called `XInitThreads`, since the library draws on another thread.
    pub display: *mut c_void,
    /// The `Window` to draw on (an XID; 64 bits here whatever `unsigned long` is).
    pub window: u64,
    /// Its `VisualID`, or 0 when the host does not know it.
    pub visual_id: u64,
    /// The screen number.
    pub screen: i32,
}

/// X11 handles for a host that uses XCB.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FemmeXcb {
    /// `xcb_connection_t *`.
    pub connection: *mut c_void,
    /// The `xcb_window_t` to draw on.
    pub window: u32,
    /// Its `xcb_visualid_t`, or 0 when the host does not know it.
    pub visual_id: u32,
    /// The screen number.
    pub screen: i32,
}

/// The handles of one windowing system; [`FemmeSurface::kind`] says which member is set.
///
/// The padding member fixes the size, so a later kind (macOS, Windows) fits without moving
/// anything a version 1 library reads.
#[repr(C)]
#[derive(Clone, Copy)]
pub union FemmeSurfaceHandles {
    /// When `kind` is [`FEMME_SURFACE_WAYLAND`].
    pub wayland: FemmeWayland,
    /// When `kind` is [`FEMME_SURFACE_XLIB`].
    pub xlib: FemmeXlib,
    /// When `kind` is [`FEMME_SURFACE_XCB`].
    pub xcb: FemmeXcb,
    /// Never read: it only gives the union its size.
    pub reserved: [u64; 6],
}

/// Where the app draws: a surface the host made inside its own window.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FemmeSurface {
    /// One of the `FEMME_SURFACE_*` numbers. A library that does not know the number
    /// returns null from `femme_app_start`.
    pub kind: u32,
    /// Zero. Makes the padding before the union explicit.
    pub reserved: u32,
    /// The handles for that kind.
    pub handles: FemmeSurfaceHandles,
}

impl FemmeSurface {
    /// A Wayland surface.
    pub fn wayland(display: *mut c_void, surface: *mut c_void) -> Self {
        Self::with(FEMME_SURFACE_WAYLAND, |h| {
            h.wayland = FemmeWayland { display, surface }
        })
    }

    /// An Xlib window.
    pub fn xlib(display: *mut c_void, window: u64, visual_id: u64, screen: i32) -> Self {
        Self::with(FEMME_SURFACE_XLIB, |h| {
            h.xlib = FemmeXlib {
                display,
                window,
                visual_id,
                screen,
            }
        })
    }

    /// An XCB window.
    pub fn xcb(connection: *mut c_void, window: u32, visual_id: u32, screen: i32) -> Self {
        Self::with(FEMME_SURFACE_XCB, |h| {
            h.xcb = FemmeXcb {
                connection,
                window,
                visual_id,
                screen,
            }
        })
    }

    // Zero first, then the member: the bytes past the member are then defined, which a host
    // that copies or compares the struct relies on.
    fn with(kind: u32, set: impl FnOnce(&mut FemmeSurfaceHandles)) -> Self {
        let mut handles = FemmeSurfaceHandles { reserved: [0; 6] };
        set(&mut handles);
        Self {
            kind,
            reserved: 0,
            handles,
        }
    }

    /// The Wayland handles, when this is a Wayland surface with both pointers set.
    // In these three, the closure matters: a member is read only when `kind` says it is the
    // one the host wrote. A C host need not have initialised the bytes of the others.
    #[allow(clippy::unnecessary_lazy_evaluations)]
    pub fn as_wayland(&self) -> Option<FemmeWayland> {
        // SAFETY: `kind` names the member the host wrote; every member is plain data.
        let w = (self.kind == FEMME_SURFACE_WAYLAND).then(|| unsafe { self.handles.wayland })?;
        (!w.display.is_null() && !w.surface.is_null()).then_some(w)
    }

    /// The Xlib handles, when this is an Xlib surface with a display and a window.
    #[allow(clippy::unnecessary_lazy_evaluations)]
    pub fn as_xlib(&self) -> Option<FemmeXlib> {
        // SAFETY: as in `as_wayland`.
        let x = (self.kind == FEMME_SURFACE_XLIB).then(|| unsafe { self.handles.xlib })?;
        (!x.display.is_null() && x.window != 0).then_some(x)
    }

    /// The XCB handles, when this is an XCB surface with a connection and a window.
    #[allow(clippy::unnecessary_lazy_evaluations)]
    pub fn as_xcb(&self) -> Option<FemmeXcb> {
        // SAFETY: as in `as_wayland`.
        let x = (self.kind == FEMME_SURFACE_XCB).then(|| unsafe { self.handles.xcb })?;
        (!x.connection.is_null() && x.window != 0).then_some(x)
    }
}

/// The size of the surface.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FemmeSize {
    /// Width in physical pixels (what the GPU draws). 0 is taken as 1.
    pub width: u32,
    /// Height in physical pixels. 0 is taken as 1.
    pub height: u32,
    /// Physical pixels per logical pixel (1.0, 1.25, 2.0, ...). Text and UI sizes multiply
    /// by it; the pixel counts above are already final.
    pub scale: f32,
}

/// The running app, as the host sees it: a pointer it only ever passes back.
#[repr(C)]
pub struct FemmeApp {
    _opaque: [u8; 0],
}

/// `uint32_t femme_app_abi(void)`
///
/// The version of this interface the library was built against. Any thread, any time,
/// no side effects. The host refuses the library unless it is [`FEMME_APP_ABI`].
pub type FemmeAppAbiFn = unsafe extern "C" fn() -> u32;

/// `FemmeApp *femme_app_start(const FemmeSurface *surface, FemmeSize size,
///                             const uint8_t *feed_json, size_t feed_len)`
///
/// Starts the app on `surface`. Host UI thread. Returns at once: the library starts its own
/// thread, which sets up the GPU and then draws until `femme_app_stop`.
///
/// - `surface` is read during the call; the handles in it stay valid until
///   `femme_app_stop` has returned (the host guarantees it).
/// - `feed_json`/`feed_len`: the feed (docs/femme-apps.md) as UTF-8 JSON, borrowed for the
///   call. Null or length 0 means "no feed yet": the app starts with an empty one.
/// - Returns the app's handle, owned by the library. **Null** means it did not start
///   (unknown surface kind, null handles, an app already running); nothing was left
///   behind and `femme_app_stop` must not be called.
/// - A failure after the return (no usable GPU, say) is raised as a `close` intent.
pub type FemmeAppStartFn = unsafe extern "C" fn(
    surface: *const FemmeSurface,
    size: FemmeSize,
    feed_json: *const u8,
    feed_len: usize,
) -> *mut FemmeApp;

/// `void femme_app_resize(FemmeApp *app, FemmeSize size)`
///
/// The surface is now this size and scale. Host UI thread. The library draws its next frame
/// at the new size; until then the compositor shows the old one. A null `app` is ignored.
pub type FemmeAppResizeFn = unsafe extern "C" fn(app: *mut FemmeApp, size: FemmeSize);

/// `void femme_app_input(FemmeApp *app, const FemmeInput *event)`
///
/// One input event. Host UI thread, in the order the events happened. `event` and the text
/// it points to are borrowed for the call. An event whose `kind` the library does not know
/// is ignored. A null `app` or `event` is ignored.
pub type FemmeAppInputFn = unsafe extern "C" fn(app: *mut FemmeApp, event: *const FemmeInput);

/// `void femme_app_feed(FemmeApp *app, const uint8_t *feed_json, size_t feed_len)`
///
/// A newer feed: a whole answer of `GET /api/apps/feed` as UTF-8 JSON, borrowed for the
/// call. Host UI thread. The apps in it replace the ones the app had; the events are the
/// ones after the `since` the host asked with. Text that is not a feed is ignored.
/// A null `app` is ignored.
pub type FemmeAppFeedFn =
    unsafe extern "C" fn(app: *mut FemmeApp, feed_json: *const u8, feed_len: usize);

/// `size_t femme_app_intent(FemmeApp *app, uint8_t *buf, size_t cap)`
///
/// What the app asks the host to do: the oldest request not yet handed over, as UTF-8 JSON
/// (see [`intent`]). Host UI thread; the host calls it often (every frame of its own, or at
/// least a few times a second), and again until it answers 0.
///
/// - `buf`/`cap` is the host's buffer; the library writes at most `cap` bytes into it and
///   keeps no pointer to it.
/// - Returns the length of the request. **0** means there is none. A length **greater than
///   `cap`** means nothing was written and the request is still waiting: call again with a
///   buffer that large. Requests are never longer than [`intent::MAX_LEN`].
/// - A null `app` returns 0. A null `buf` is treated as `cap` 0.
pub type FemmeAppIntentFn =
    unsafe extern "C" fn(app: *mut FemmeApp, buf: *mut u8, cap: usize) -> usize;

/// `void femme_app_stop(FemmeApp *app)`
///
/// Stops the app. Host UI thread. Unlike the others this one waits: it returns only when the
/// library's threads have stopped using the surface and everything the app held is freed, so
/// the host can destroy the surface and unload the library straight after. That is normally a
/// few frames. `app` is invalid afterwards. A null `app` is ignored.
pub type FemmeAppStopFn = unsafe extern "C" fn(app: *mut FemmeApp);

/// The seven exported names, in the order of the table above.
pub const SYMBOLS: [&str; 7] = [
    "femme_app_abi",
    "femme_app_start",
    "femme_app_resize",
    "femme_app_input",
    "femme_app_feed",
    "femme_app_intent",
    "femme_app_stop",
];

/// A library speaks another version of the interface than this host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AbiMismatch {
    /// What the library answered.
    pub library: u32,
    /// What the host was built against.
    pub host: u32,
}

impl core::fmt::Display for AbiMismatch {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "the app was built for interface version {}, this FEMME speaks version {}",
            self.library, self.host
        )
    }
}

impl std::error::Error for AbiMismatch {}

/// Whether a library that answered `library` from `femme_app_abi` may be used.
///
/// Exact match only: version 1 makes no promise about what a version 2 would keep.
pub fn check_abi(library: u32) -> Result<(), AbiMismatch> {
    if library == FEMME_APP_ABI {
        Ok(())
    } else {
        Err(AbiMismatch {
            library,
            host: FEMME_APP_ABI,
        })
    }
}

#[cfg(test)]
mod tests;
