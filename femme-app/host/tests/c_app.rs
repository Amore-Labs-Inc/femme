//! An app written in C against `femme_app.h`, loaded and driven by the host crate.
//!
//! This is the check that the header and the Rust types describe the same interface: the C
//! side reads the structs by its own layout and reports what it saw. It also shows the
//! loader refusing a library that speaks another version, with no GPU or window involved.
//!
//! The tests need a C compiler (`cc`). Without one they say so and pass.

use femme_app_abi::*;
use femme_app_host::{AppLibrary, Intent, LoadError};
use std::path::PathBuf;
use std::process::Command;

/// A whole app in C. It draws nothing: it remembers what the host told it and says it back
/// as an `open_app` intent after every call, so the test can read its side of the story.
const APP_C: &str = r#"
#include "femme_app.h"
#include <stdio.h>
#include <string.h>

struct FemmeApp {
  FemmeSize size;
  int inputs;
  uint32_t kind, key, button, modifiers, repeat;
  float x, y, dy;
  char typed[16];
  size_t feed_len;
  int to_say;
};

static struct FemmeApp the_app;
static int running;

uint32_t femme_app_abi(void) { return ABI; }

FemmeApp *femme_app_start(const FemmeSurface *surface, FemmeSize size,
                          const uint8_t *feed_json, size_t feed_len) {
  (void)feed_json;
  if (running || !surface || surface->kind != FEMME_SURFACE_WAYLAND ||
      !surface->handles.wayland.display || !surface->handles.wayland.surface)
    return NULL;
  memset(&the_app, 0, sizeof the_app);
  the_app.size = size;
  the_app.feed_len = feed_len;
  the_app.to_say = 1;
  running = 1;
  return &the_app;
}

void femme_app_resize(FemmeApp *app, FemmeSize size) {
  if (!app) return;
  app->size = size;
  app->to_say = 1;
}

void femme_app_input(FemmeApp *app, const FemmeInput *e) {
  if (!app || !e) return;
  app->inputs++;
  app->kind = e->kind; app->key = e->key; app->button = e->button;
  app->modifiers = e->modifiers; app->repeat = e->repeat;
  app->x = e->x; app->y = e->y; app->dy = e->dy;
  size_t n = e->text && e->text_len < sizeof app->typed ? e->text_len : 0;
  if (n) memcpy(app->typed, e->text, n);
  app->typed[n] = 0;
  app->to_say = 1;
}

void femme_app_feed(FemmeApp *app, const uint8_t *feed_json, size_t feed_len) {
  (void)feed_json;
  if (!app) return;
  app->feed_len = feed_len;
  app->to_say = 1;
}

size_t femme_app_intent(FemmeApp *app, uint8_t *buf, size_t cap) {
  char text[FEMME_INTENT_MAX_LEN];
  if (!app || !app->to_say) return 0;
  int n = snprintf(text, sizeof text,
      "{\"v\":1,\"kind\":\"open_app\",\"app\":\"size=%ux%u@%.2f inputs=%d kind=%u key=%u "
      "button=%u mods=%u repeat=%u at=%.1f,%.1f dy=%.1f typed=%s feed=%zu\"}",
      app->size.width, app->size.height, (double)app->size.scale, app->inputs, app->kind,
      app->key, app->button, app->modifiers, app->repeat, (double)app->x, (double)app->y,
      (double)app->dy, app->typed, app->feed_len);
  if ((size_t)n > cap || !buf) return (size_t)n;
  memcpy(buf, text, (size_t)n);
  app->to_say = 0;
  return (size_t)n;
}

#ifndef NO_STOP
void femme_app_stop(FemmeApp *app) {
  if (app) running = 0;
}
#endif
"#;

/// Compiles the C app as `lib<name>.so` with the given `-D` flags. `None` when this machine
/// has no C compiler.
fn compile(name: &str, defines: &[&str]) -> Option<PathBuf> {
    let dir = std::env::temp_dir().join(format!("femme-app-c-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("app.c");
    let library = dir.join(format!("lib{name}.so"));
    std::fs::write(&source, APP_C).unwrap();

    let header_folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../abi");
    let mut cc = Command::new("cc");
    cc.args([
        "-shared",
        "-fPIC",
        "-std=c11",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-I",
        header_folder,
    ]);
    cc.args(defines.iter().map(|d| format!("-D{d}")));
    cc.arg("-o").arg(&library).arg(&source);
    match cc.output() {
        Err(_) => {
            eprintln!("skipped: no C compiler (cc) on this machine");
            None
        }
        Ok(out) if !out.status.success() => {
            panic!(
                "the C app does not compile against femme_app.h:\n{}",
                String::from_utf8_lossy(&out.stderr)
            )
        }
        Ok(_) => Some(library),
    }
}

/// What the C app last said about itself.
fn said(app: &femme_app_host::RunningApp) -> String {
    match app.intent() {
        Some(Intent::OpenApp { app }) => app,
        other => panic!("the C app said {other:?}"),
    }
}

fn surface() -> FemmeSurface {
    // The C app only checks that the handles are there; it never follows them.
    let p = std::ptr::NonNull::<u8>::dangling().as_ptr().cast();
    FemmeSurface::wayland(p, p)
}

const SIZE: FemmeSize = FemmeSize {
    width: 1600,
    height: 900,
    scale: 1.25,
};

#[test]
fn a_c_app_sees_what_the_host_sends() {
    let Some(path) = compile("capp", &["ABI=FEMME_APP_ABI"]) else {
        return;
    };
    // SAFETY: the library was compiled from the source above a moment ago.
    let library = unsafe { AppLibrary::open(&path) }.expect("the C app loads");
    // SAFETY: the C app does not use the handles.
    let app = unsafe { library.start(&surface(), SIZE, Some("{\"v\":1}")) }.expect("it starts");
    assert_eq!(
        said(&app),
        "size=1600x900@1.25 inputs=0 kind=0 key=0 button=0 mods=0 repeat=0 at=0.0,0.0 dy=0.0 typed= feed=7"
    );
    assert_eq!(app.intent(), None, "one intent per change, then nothing");

    app.resize(FemmeSize {
        width: 800,
        height: 450,
        scale: 2.0,
    });
    assert!(said(&app).starts_with("size=800x450@2.00 "));

    let typed = "ş";
    let mut key = FemmeInput::new(FEMME_INPUT_KEY_DOWN);
    key.key = key::W;
    key.modifiers = FEMME_MOD_SHIFT | FEMME_MOD_ALT;
    key.repeat = 1;
    key.text = typed.as_ptr();
    key.text_len = typed.len();
    // SAFETY: `typed` outlives the call.
    unsafe { app.input(&key) };
    assert!(
        said(&app)
            .contains("inputs=1 kind=7 key=26 button=0 mods=5 repeat=1 at=0.0,0.0 dy=0.0 typed=ş "),
        "the C side reads the key fields where Rust wrote them"
    );

    let mut wheel = FemmeInput::new(FEMME_INPUT_WHEEL).at(12.5, 700.0);
    wheel.dy = -3.0;
    wheel.button = FEMME_BUTTON_MIDDLE;
    // SAFETY: no text.
    unsafe { app.input(&wheel) };
    assert!(said(&app)
        .contains("inputs=2 kind=5 key=0 button=3 mods=0 repeat=0 at=12.5,700.0 dy=-3.0 typed= "));

    app.feed(&"x".repeat(5000));
    assert!(said(&app).ends_with(" feed=5000"));
}

#[test]
fn one_app_at_a_time_and_again_after_a_stop() {
    let Some(path) = compile("capp_twice", &["ABI=FEMME_APP_ABI"]) else {
        return;
    };
    // SAFETY: as in the first test, for all of these.
    let library = unsafe { AppLibrary::open(&path) }.unwrap();
    let first = unsafe { library.start(&surface(), SIZE, None) }.expect("starts");
    assert!(
        unsafe { library.start(&surface(), SIZE, None) }.is_err(),
        "a second start is refused"
    );
    first.stop();
    let again =
        unsafe { library.start(&surface(), SIZE, None) }.expect("starts again after a stop");
    assert!(
        said(&again).ends_with(" feed=0"),
        "no feed is a length of 0"
    );
    drop(again);
    assert!(
        unsafe { library.start(&surface(), SIZE, None) }.is_ok(),
        "dropping stops it too"
    );
}

#[test]
fn a_surface_the_app_cannot_use_is_a_refused_start() {
    let Some(path) = compile("capp_surface", &["ABI=FEMME_APP_ABI"]) else {
        return;
    };
    // SAFETY: as in the first test.
    let library = unsafe { AppLibrary::open(&path) }.unwrap();
    let p = std::ptr::NonNull::<u8>::dangling().as_ptr().cast();
    for unusable in [
        FemmeSurface::xcb(p, 5, 0, 0),
        FemmeSurface::wayland(p, std::ptr::null_mut()),
    ] {
        // SAFETY: the C app returns before using any handle.
        assert!(unsafe { library.start(&unusable, SIZE, None) }.is_err());
    }
}

#[test]
fn a_library_with_another_interface_version_is_refused() {
    for other in [0, FEMME_APP_ABI + 1] {
        let Some(path) = compile(&format!("capp_v{other}"), &[&format!("ABI={other}")]) else {
            return;
        };
        // SAFETY: only `femme_app_abi` is called on it, which takes and touches nothing.
        match unsafe { AppLibrary::open(&path) } {
            Err(LoadError::Abi(mismatch)) => {
                assert_eq!((mismatch.library, mismatch.host), (other, FEMME_APP_ABI));
            }
            Err(e) => panic!("refused for the wrong reason: {e}"),
            Ok(_) => panic!("a version {other} library was accepted"),
        }
    }
}

#[test]
fn a_library_missing_one_of_the_seven_is_refused() {
    let Some(path) = compile("capp_nostop", &["ABI=FEMME_APP_ABI", "NO_STOP"]) else {
        return;
    };
    // SAFETY: nothing but `femme_app_abi` runs before the missing symbol is found.
    match unsafe { AppLibrary::open(&path) } {
        Err(LoadError::Symbol(name, _)) => assert_eq!(name, "femme_app_stop"),
        Err(e) => panic!("refused for the wrong reason: {e}"),
        Ok(_) => panic!("a library with no femme_app_stop was accepted"),
    }
}
