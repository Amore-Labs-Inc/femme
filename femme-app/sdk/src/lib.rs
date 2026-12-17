//! Write a FEMME app with its own screen as a normal Bevy app.
//!
//! A FEMME app is a shared library that FEMME loads and draws inside its own window
//! (docs/femme-apps.md, "Building an app"). This crate is the part every such app would
//! otherwise write itself:
//!
//! - **The surface.** Bevy draws on the surface FEMME hands over instead of opening a
//!   window. There is no winit: the bed spawns Bevy's primary window on FEMME's handles and
//!   keeps its size and scale right ([`FemmeWindow`]).
//! - **Input.** FEMME keeps the mouse and keyboard and forwards events; they arrive as
//!   Bevy's own (`ButtonInput<KeyCode>`, `ButtonInput<MouseButton>`, `MouseWheel`, cursor
//!   position, picking), plus [`Modifiers`].
//! - **The feed.** Every app FEMME knows, as the resource [`Feed`], with the message
//!   [`FeedChanged`] when it changes; and [`Intents`] to ask FEMME for something.
//!
//! An app is then one function and one line:
//!
//! ```ignore
//! use bevy::prelude::*;
//! use femme_app::prelude::*;
//!
//! fn build(app: &mut App) {
//!     app.add_systems(Startup, setup).add_systems(Update, show_apps);
//! }
//!
//! fn show_apps(feed: Res<Feed>, mut changed: MessageReader<FeedChanged>) {
//!     for change in changed.read() {
//!         info!("{} apps, {} new events", feed.apps.len(), change.events.len());
//!     }
//! }
//!
//! femme_app::export!(build);
//! ```
//!
//! built as a `cdylib`. `femme-app-run <library>` opens it in an ordinary window with a
//! sample feed, through the same interface FEMME uses.
//!
//! # What the bed has already done when `build` runs
//!
//! Bevy's `DefaultPlugins` are added (for the Cargo features the app turned on), without a
//! window of Bevy's own, without the Ctrl-C handler, and with the asset folder set to
//! `assets` next to the library. [`Feed`] already holds the first feed. Do not add
//! `DefaultPlugins` again, and do not turn on Bevy's `bevy_winit` feature.
//!
//! # What an app must not do
//!
//! It runs on a thread of its own inside FEMME's process. A panic is caught and closes the
//! screen; `std::process::exit`, an abort or a crash in native code takes FEMME's window
//! with it. Send `AppExit` to end; build with unwinding panics (the default).

#![warn(missing_docs)]

pub use femme_app_abi as abi;

mod feed;
#[doc(hidden)]
pub mod ffi;
mod gpu;
mod input;
mod intent;
mod keys;
mod runtime;
mod surface;

pub use feed::{
    Feed, FeedApp, FeedChanged, FeedDeploy, FeedEvent, FeedSize, FeedUsage, Status, EVENTS_KEPT,
};
pub use input::Modifiers;
pub use intent::Intents;
pub use runtime::{BedPlugin, Build};
pub use surface::FemmeWindow;

/// What an app usually imports.
pub mod prelude {
    pub use crate::{
        Feed, FeedApp, FeedChanged, FeedEvent, FemmeWindow, Intents, Modifiers, Status,
    };
}

/// Makes this library a FEMME app: exports the seven functions of the interface, running
/// the Bevy app that `$build` (a `fn(&mut App)`) sets up.
///
/// Use it once, at the top level of a crate built as a `cdylib`.
///
/// ```ignore
/// fn build(app: &mut bevy::prelude::App) { /* add plugins and systems */ }
/// femme_app::export!(build);
/// ```
#[macro_export]
macro_rules! export {
    ($build:path) => {
        #[doc(hidden)]
        #[unsafe(no_mangle)]
        pub extern "C" fn femme_app_abi() -> u32 {
            $crate::ffi::abi()
        }

        #[doc(hidden)]
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn femme_app_start(
            surface: *const $crate::abi::FemmeSurface,
            size: $crate::abi::FemmeSize,
            feed_json: *const u8,
            feed_len: usize,
        ) -> *mut $crate::abi::FemmeApp {
            unsafe { $crate::ffi::start($build, surface, size, feed_json, feed_len) }
        }

        #[doc(hidden)]
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn femme_app_resize(
            app: *mut $crate::abi::FemmeApp,
            size: $crate::abi::FemmeSize,
        ) {
            unsafe { $crate::ffi::resize(app, size) }
        }

        #[doc(hidden)]
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn femme_app_input(
            app: *mut $crate::abi::FemmeApp,
            event: *const $crate::abi::FemmeInput,
        ) {
            unsafe { $crate::ffi::input(app, event) }
        }

        #[doc(hidden)]
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn femme_app_feed(
            app: *mut $crate::abi::FemmeApp,
            feed_json: *const u8,
            feed_len: usize,
        ) {
            unsafe { $crate::ffi::feed(app, feed_json, feed_len) }
        }

        #[doc(hidden)]
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn femme_app_intent(
            app: *mut $crate::abi::FemmeApp,
            buf: *mut u8,
            cap: usize,
        ) -> usize {
            unsafe { $crate::ffi::intent(app, buf, cap) }
        }

        #[doc(hidden)]
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn femme_app_stop(app: *mut $crate::abi::FemmeApp) {
            unsafe { $crate::ffi::stop(app) }
        }

        // The functions above must have exactly the interface's types: if this crate and
        // the interface crate ever disagree, the app does not compile.
        const _: $crate::abi::FemmeAppAbiFn = femme_app_abi;
        const _: $crate::abi::FemmeAppStartFn = femme_app_start;
        const _: $crate::abi::FemmeAppResizeFn = femme_app_resize;
        const _: $crate::abi::FemmeAppInputFn = femme_app_input;
        const _: $crate::abi::FemmeAppFeedFn = femme_app_feed;
        const _: $crate::abi::FemmeAppIntentFn = femme_app_intent;
        const _: $crate::abi::FemmeAppStopFn = femme_app_stop;
    };
}
