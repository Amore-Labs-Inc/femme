//! The host's half of the interface: load an app library, check its version, and call it.
//!
//! FEMME's desktop and the standalone runner (`femme-app-run`) both go through this crate, so
//! the runner exercises the same loading and the same calls the desktop makes.
//!
//! ```no_run
//! # use femme_app_host::{AppLibrary, Intent};
//! # use femme_app_abi::{FemmeSize, FemmeSurface};
//! # fn surface() -> FemmeSurface { unimplemented!() }
//! let library = unsafe { AppLibrary::open("libtown.so") }?;
//! let size = FemmeSize { width: 1280, height: 720, scale: 1.0 };
//! let app = unsafe { library.start(&surface(), size, Some("{\"v\":1}")) }?;
//! while let Some(intent) = app.intent() {
//!     if let Intent::OpenApp { app } = intent { println!("open {app}"); }
//! }
//! app.stop();
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use femme_app_abi::{
    check_abi, intent, AbiMismatch, FemmeApp, FemmeAppAbiFn, FemmeAppFeedFn, FemmeAppInputFn,
    FemmeAppIntentFn, FemmeAppResizeFn, FemmeAppStartFn, FemmeAppStopFn, FemmeInput, FemmeSize,
    FemmeSurface,
};
use std::ffi::OsStr;
use std::fmt;
use std::marker::PhantomData;
use std::ptr::NonNull;
use std::sync::Arc;

pub use femme_app_abi as abi;

#[cfg(feature = "wayland")]
pub mod wayland;

/// Why a library could not be used.
#[derive(Debug)]
pub enum LoadError {
    /// The file could not be loaded as a shared library.
    Open(libloading::Error),
    /// It is a library, but one of the seven functions is missing.
    Symbol(&'static str, libloading::Error),
    /// It speaks another version of the interface.
    Abi(AbiMismatch),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open(e) => write!(f, "could not load the app: {e}"),
            Self::Symbol(name, e) => write!(f, "not a FEMME app, it has no {name}: {e}"),
            Self::Abi(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for LoadError {}

/// The library answered null from `femme_app_start`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartRefused;

impl fmt::Display for StartRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the app did not start on this surface")
    }
}

impl std::error::Error for StartRefused {}

// The seven functions, looked up once.
struct Loaded {
    start: FemmeAppStartFn,
    resize: FemmeAppResizeFn,
    input: FemmeAppInputFn,
    feed: FemmeAppFeedFn,
    intent: FemmeAppIntentFn,
    stop: FemmeAppStopFn,
    // Kept so the function pointers above stay valid, and never dropped (see `open`).
    _library: std::mem::ManuallyDrop<libloading::Library>,
}

/// A loaded app library whose version has been checked.
#[derive(Clone)]
pub struct AppLibrary(Arc<Loaded>);

impl AppLibrary {
    /// Loads the library at `path` and checks that it speaks this host's interface version.
    ///
    /// A library with another version is refused before any of its other functions is even
    /// looked up. The library is never unloaded again: an app's engine keeps worker threads
    /// for the life of the process, and unmapping the code under them would crash it. So a
    /// rebuilt library is picked up by a new process (or from a new file name), not by
    /// loading the same path twice.
    ///
    /// # Safety
    /// Loading a library runs its code, with this process's rights: there is no sandbox.
    /// The caller vouches for the file.
    pub unsafe fn open(path: impl AsRef<OsStr>) -> Result<Self, LoadError> {
        // SAFETY: the caller's promise.
        let library =
            unsafe { libloading::Library::new(path.as_ref()) }.map_err(LoadError::Open)?;

        // SAFETY (this and the lookups below): the types are the interface's own; a library
        // that exports these names with other signatures breaks the contract it claims.
        let abi: FemmeAppAbiFn = unsafe { symbol(&library, "femme_app_abi") }?;
        // SAFETY: `femme_app_abi` takes nothing and may be called at any time.
        check_abi(unsafe { abi() }).map_err(LoadError::Abi)?;

        // SAFETY: as above.
        let loaded = unsafe {
            Loaded {
                start: symbol(&library, "femme_app_start")?,
                resize: symbol(&library, "femme_app_resize")?,
                input: symbol(&library, "femme_app_input")?,
                feed: symbol(&library, "femme_app_feed")?,
                intent: symbol(&library, "femme_app_intent")?,
                stop: symbol(&library, "femme_app_stop")?,
                _library: std::mem::ManuallyDrop::new(library),
            }
        };
        Ok(Self(Arc::new(loaded)))
    }

    /// Starts the app on `surface`. Call it on the UI thread; every later call on the
    /// returned [`RunningApp`] happens on that same thread (the type cannot leave it).
    ///
    /// # Safety
    /// The handles in `surface` are live windowing objects of the kind it names, and stay
    /// alive until the returned app has been stopped or dropped.
    pub unsafe fn start(
        &self,
        surface: &FemmeSurface,
        size: FemmeSize,
        feed_json: Option<&str>,
    ) -> Result<RunningApp, StartRefused> {
        let (feed, len) = feed_json.map_or((std::ptr::null(), 0), |f| (f.as_ptr(), f.len()));
        // SAFETY: `surface` and the feed are valid for the call; the rest is the caller's promise.
        let handle = unsafe { (self.0.start)(surface, size, feed, len) };
        NonNull::new(handle)
            .map(|handle| RunningApp {
                handle,
                library: self.clone(),
                _one_thread: PhantomData,
            })
            .ok_or(StartRefused)
    }
}

/// Looks up one exported function.
///
/// # Safety
/// `T` must be the function's real type.
unsafe fn symbol<T: Copy>(
    library: &libloading::Library,
    name: &'static str,
) -> Result<T, LoadError> {
    // SAFETY: the caller names the type.
    unsafe { library.get::<T>(name.as_bytes()) }
        .map(|s| *s)
        .map_err(|e| LoadError::Symbol(name, e))
}

/// An app that is running. Dropping it stops the app.
pub struct RunningApp {
    handle: NonNull<FemmeApp>,
    library: AppLibrary,
    // The interface is one-thread-only; a raw pointer makes this type neither Send nor Sync.
    _one_thread: PhantomData<*mut ()>,
}

impl RunningApp {
    /// The surface changed size or scale.
    pub fn resize(&self, size: FemmeSize) {
        // SAFETY: the handle is live until `stop`, which consumes `self`.
        unsafe { (self.library.0.resize)(self.handle.as_ptr(), size) }
    }

    /// Forwards one input event.
    ///
    /// # Safety
    /// `event.text` is null or points to `event.text_len` readable bytes.
    pub unsafe fn input(&self, event: &FemmeInput) {
        // SAFETY: live handle; the event is valid for the call by the caller's promise.
        unsafe { (self.library.0.input)(self.handle.as_ptr(), event) }
    }

    /// Hands over a newer feed (a whole answer of `GET /api/apps/feed`).
    pub fn feed(&self, feed_json: &str) {
        // SAFETY: live handle; the text is valid for the call.
        unsafe { (self.library.0.feed)(self.handle.as_ptr(), feed_json.as_ptr(), feed_json.len()) }
    }

    /// The next thing the app asks for, if anything. Call it until it answers `None`.
    pub fn intent(&self) -> Option<Intent> {
        let mut buf = [0u8; intent::MAX_LEN];
        // SAFETY: live handle; the library writes at most `buf.len()` bytes.
        let len =
            unsafe { (self.library.0.intent)(self.handle.as_ptr(), buf.as_mut_ptr(), buf.len()) };
        match len {
            0 => None,
            // Longer than the interface allows: the library broke the rule, and asking again
            // would hand back the same one for ever. Say so once instead.
            n if n > buf.len() => Some(Intent::Other(format!(
                "an intent of {n} bytes, over the limit"
            ))),
            n => Some(Intent::parse(&buf[..n])),
        }
    }

    /// Stops the app and waits until it has let go of the surface.
    pub fn stop(self) {
        // Drop does it, so that a forgotten app is stopped too.
    }
}

impl Drop for RunningApp {
    fn drop(&mut self) {
        // SAFETY: the handle is live and is not used again.
        unsafe { (self.library.0.stop)(self.handle.as_ptr()) }
    }
}

/// What an app asked the host to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Intent {
    /// Show this app's own card. `app` is an id from the feed, as the app wrote it: the
    /// host checks that it knows the id before acting.
    OpenApp {
        /// The app's id.
        app: String,
    },
    /// The app is done or cannot go on: stop it and close its screen.
    Close {
        /// Why, in plain words; may be empty.
        reason: String,
    },
    /// A kind this host does not know, or text that is not an intent: to be ignored.
    /// Holds what arrived, for a log line.
    Other(String),
}

impl Intent {
    /// Reads one intent as `femme_app_intent` hands it over.
    pub fn parse(json: &[u8]) -> Self {
        let other = || Self::Other(String::from_utf8_lossy(json).into_owned());
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(json) else {
            return other();
        };
        let text = |field: &str| value.get(field).and_then(|v| v.as_str()).map(str::to_owned);
        match value.get("kind").and_then(|k| k.as_str()) {
            Some(intent::OPEN_APP) => match text("app") {
                Some(app) if !app.is_empty() => Self::OpenApp { app },
                _ => other(),
            },
            Some(intent::CLOSE) => Self::Close {
                reason: text("reason").unwrap_or_default(),
            },
            _ => other(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intents_are_read() {
        assert_eq!(
            Intent::parse(br#"{"v":1,"kind":"open_app","app":"exposure-ai"}"#),
            Intent::OpenApp {
                app: "exposure-ai".into()
            }
        );
        assert_eq!(
            Intent::parse(br#"{"v":1,"kind":"close","reason":"no GPU"}"#),
            Intent::Close {
                reason: "no GPU".into()
            }
        );
        assert_eq!(
            Intent::parse(br#"{"kind":"close"}"#),
            Intent::Close {
                reason: String::new()
            }
        );
    }

    #[test]
    fn extra_fields_are_fine_and_unknown_kinds_are_kept_aside() {
        assert_eq!(
            Intent::parse(br#"{"v":2,"kind":"open_app","app":"mail","new":true}"#),
            Intent::OpenApp { app: "mail".into() }
        );
        for odd in [
            &br#"{"v":1,"kind":"deploy","app":"mail"}"#[..],
            br#"{"v":1,"kind":"open_app"}"#,
            br#"{"v":1,"kind":"open_app","app":""}"#,
            br#"{"v":1,"kind":"open_app","app":7}"#,
            b"not json",
            b"",
        ] {
            assert!(matches!(Intent::parse(odd), Intent::Other(_)), "{odd:?}");
        }
    }

    #[test]
    fn a_file_that_is_not_a_library_is_refused() {
        let path = std::env::temp_dir().join(format!("femme-app-host-{}.so", std::process::id()));
        std::fs::write(&path, b"not a shared library").unwrap();
        // SAFETY: the file holds no code; the loader rejects it.
        let result = unsafe { AppLibrary::open(&path) };
        std::fs::remove_file(&path).ok();
        assert!(matches!(result, Err(LoadError::Open(_))));
    }

    #[test]
    fn a_library_without_the_interface_is_refused() {
        // libc is a real library and has none of the seven functions.
        for libc in ["libc.so.6", "libSystem.B.dylib"] {
            // SAFETY: the C library is already part of this process.
            match unsafe { AppLibrary::open(libc) } {
                Err(LoadError::Symbol(name, _)) => {
                    assert_eq!(name, "femme_app_abi");
                    return;
                }
                Err(LoadError::Open(_)) => continue,
                Err(LoadError::Abi(e)) => panic!("{e}"),
                Ok(_) => panic!("{libc} was taken for an app"),
            }
        }
        panic!("no C library could be opened on this system");
    }
}
