//! What the seven exported functions do. [`export!`](crate::export) writes the functions
//! themselves into the app's library; each is one call into here.
//!
//! Two rules shape every function: a pointer from the host is checked before it is read, and
//! no panic leaves (it would unwind into C and abort FEMME).

use crate::input::OwnedInput;
use crate::runtime::{self, Build, Command, Instance};
use crate::surface::ForeignSurface;
use femme_app_abi::{FemmeApp, FemmeInput, FemmeSize, FemmeSurface, FEMME_APP_ABI};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;

/// `femme_app_abi`.
pub fn abi() -> u32 {
    FEMME_APP_ABI
}

// Runs `call`; a panic in it becomes `otherwise`.
fn guarded<T>(otherwise: T, call: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(call)).unwrap_or(otherwise)
}

/// The host's handle as the instance behind it.
///
/// # Safety
/// `app` is null or a handle `start` returned that `stop` has not taken.
unsafe fn instance<'a>(app: *mut FemmeApp) -> Option<&'a Instance> {
    // SAFETY: the caller's promise; the handle is a leaked `Box<Instance>`.
    unsafe { app.cast::<Instance>().as_ref() }
}

/// Host text as a `String`, when there is some and it is UTF-8.
///
/// # Safety
/// `text` is null or points to `len` readable bytes.
unsafe fn text(text: *const u8, len: usize) -> Option<String> {
    if text.is_null() || len == 0 {
        return None;
    }
    // SAFETY: the caller's promise.
    let bytes = unsafe { std::slice::from_raw_parts(text, len) };
    std::str::from_utf8(bytes).ok().map(str::to_owned)
}

/// `femme_app_start`, with the author's `build`.
///
/// # Safety
/// As the interface says: `surface` is null or valid for the call, the handles in it are
/// live until `stop` returns, and `feed_json` is null or points to `feed_len` bytes.
pub unsafe fn start(
    build: Build,
    surface: *const FemmeSurface,
    size: FemmeSize,
    feed_json: *const u8,
    feed_len: usize,
) -> *mut FemmeApp {
    guarded(std::ptr::null_mut(), || {
        // SAFETY: null or valid, by the interface.
        let Some(surface) = (unsafe { surface.as_ref() }).and_then(ForeignSurface::from_abi) else {
            return std::ptr::null_mut();
        };
        // SAFETY: null or `feed_len` bytes, by the interface.
        let feed = unsafe { text(feed_json, feed_len) };
        match runtime::start(build, surface, size, feed, stay_loaded()) {
            Some(instance) => Box::into_raw(Box::new(instance)).cast(),
            None => std::ptr::null_mut(),
        }
    })
}

/// `femme_app_resize`.
///
/// # Safety
/// `app` is null or a live handle.
pub unsafe fn resize(app: *mut FemmeApp, size: FemmeSize) {
    guarded((), || {
        // SAFETY: the caller's promise.
        if let Some(instance) = unsafe { instance(app) } {
            instance.send(Command::Resize(size));
        }
    })
}

/// `femme_app_input`.
///
/// # Safety
/// `app` is null or a live handle; `event` is null or valid for the call, its text included.
pub unsafe fn input(app: *mut FemmeApp, event: *const FemmeInput) {
    guarded((), || {
        // SAFETY: the caller's promise, for both.
        let (Some(instance), Some(event)) = (unsafe { instance(app) }, unsafe { event.as_ref() })
        else {
            return;
        };
        // SAFETY: the event's text is valid for the call.
        instance.send(Command::Input(unsafe { OwnedInput::copy(event) }));
    })
}

/// `femme_app_feed`.
///
/// # Safety
/// `app` is null or a live handle; `feed_json` is null or points to `feed_len` bytes.
pub unsafe fn feed(app: *mut FemmeApp, feed_json: *const u8, feed_len: usize) {
    guarded((), || {
        // SAFETY: the caller's promise, for both.
        let (Some(instance), Some(json)) = (unsafe { instance(app) }, unsafe {
            text(feed_json, feed_len)
        }) else {
            return;
        };
        instance.send(Command::Feed(json));
    })
}

/// `femme_app_intent`.
///
/// # Safety
/// `app` is null or a live handle; `buf` is null or has room for `cap` bytes.
pub unsafe fn intent(app: *mut FemmeApp, buf: *mut u8, cap: usize) -> usize {
    guarded(0, || {
        // SAFETY: the caller's promise.
        let Some(instance) = (unsafe { instance(app) }) else {
            return 0;
        };
        let cap = if buf.is_null() { 0 } else { cap };
        let (len, request) = instance.intents.take(cap);
        if let Some(request) = request {
            // SAFETY: `take` hands a request over only when it is at most `cap` bytes long,
            // and `buf` has room for `cap`.
            unsafe { std::ptr::copy_nonoverlapping(request.as_ptr(), buf, request.len()) };
        }
        len
    })
}

/// `femme_app_stop`.
///
/// # Safety
/// `app` is null or a live handle, and is not used again.
pub unsafe fn stop(app: *mut FemmeApp) {
    guarded((), || {
        if app.is_null() {
            return;
        }
        // SAFETY: a live handle is the `Box<Instance>` leaked in `start`.
        let instance = unsafe { Box::from_raw(app.cast::<Instance>()) };
        instance.stop();
    })
}

/// Keeps this library loaded for the life of the process, and says where its file is.
///
/// Bevy's worker threads are started once and never end. If the host unloaded the library
/// after `femme_app_stop`, their code would be unmapped under them and FEMME would crash at
/// some later moment. Opening the library once more with "never unload" makes a later unload
/// by the host harmless.
#[cfg(unix)]
fn stay_loaded() -> Option<PathBuf> {
    use std::ffi::{CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;

    // SAFETY: `Dl_info` is plain data; `dladdr` fills it for an address in a loaded object,
    // and this function's own address is one.
    let file = unsafe {
        let mut info: libc::Dl_info = std::mem::zeroed();
        if libc::dladdr(stay_loaded as *const libc::c_void, &mut info) == 0
            || info.dli_fname.is_null()
        {
            return None;
        }
        CStr::from_ptr(info.dli_fname)
    };
    // SAFETY: a valid path string; the handle is kept open on purpose (never closed).
    unsafe { libc::dlopen(file.as_ptr(), libc::RTLD_NOW | libc::RTLD_NODELETE) };
    Some(PathBuf::from(OsStr::from_bytes(file.to_bytes())))
}

#[cfg(not(unix))]
fn stay_loaded() -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_handles_and_pointers_are_ignored() {
        let null = std::ptr::null_mut();
        let size = FemmeSize {
            width: 1,
            height: 1,
            scale: 1.0,
        };
        // SAFETY: every pointer is null, which each function accepts.
        unsafe {
            resize(null, size);
            input(null, std::ptr::null());
            feed(null, std::ptr::null(), 0);
            assert_eq!(intent(null, std::ptr::null_mut(), 0), 0);
            stop(null);
            assert!(start(|_| {}, std::ptr::null(), size, std::ptr::null(), 0).is_null());
        }
    }

    #[test]
    fn a_surface_of_an_unknown_kind_does_not_start() {
        let mut later = FemmeSurface::wayland(std::ptr::null_mut(), std::ptr::null_mut());
        later.kind = 99;
        let size = FemmeSize {
            width: 10,
            height: 10,
            scale: 1.0,
        };
        // SAFETY: a valid struct; no handle in it is read for an unknown kind.
        assert!(unsafe { start(|_| {}, &later, size, std::ptr::null(), 0) }.is_null());
    }

    #[test]
    fn a_panic_does_not_leave() {
        assert_eq!(guarded(7, || panic!("inside")), 7);
        assert_eq!(guarded(7, || 8), 8);
    }

    #[test]
    fn host_text_is_copied_only_when_it_is_text() {
        let feed = "{\"v\":1}";
        // SAFETY: pointers into live slices, or null.
        unsafe {
            assert_eq!(text(feed.as_ptr(), feed.len()).as_deref(), Some(feed));
            assert_eq!(text(feed.as_ptr(), 0), None);
            assert_eq!(text(std::ptr::null(), 5), None);
            let not_utf8 = [0xff, 0xfe];
            assert_eq!(text(not_utf8.as_ptr(), 2), None);
        }
    }
}
