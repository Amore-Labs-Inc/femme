//! femme-app-run: open a FEMME app in an ordinary window, with no FEMME.
//!
//! This is the reference host. It does what FEMME's desktop does, with a plain winit window
//! in place of the region inside FEMME: load the library through `femme-app-host` (which
//! refuses another interface version), hand it the window's surface and a feed, forward
//! input and resizes, and ask for intents. An app that runs here runs in FEMME, as far as
//! the interface goes.

mod args;
mod chrome;
mod inside;
mod keys;
mod script;

use args::Args;
use femme_app_abi::*;
use femme_app_host::wayland::Layer;
use femme_app_host::{AppLibrary, Intent, RunningApp};
use inside::Inside;
use script::{Script, Step};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::raw_window_handle::{
    HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use winit::window::{Window, WindowId};

/// Made-up apps in every state, shaped exactly like the daemon's answer.
const SAMPLE_FEED: &str = include_str!("../../sample-feed.json");

/// How often the runner asks for intents and looks at its timers. FEMME asks every frame of
/// its own; a few times a second is all the interface requires.
const TICK: Duration = Duration::from_millis(50);

/// With `--inside --script`: when the app's rectangle moves and changes size inside the
/// window, to see that the app follows.
const REARRANGE_AT: Duration = Duration::from_secs(6);

// Everything the runner says goes to stderr, a line at a time: stdout is buffered when it is
// redirected to a file, and a log that arrives late is no use for watching a run.
macro_rules! say {
    ($($words:tt)*) => { eprintln!("run: {}", format_args!($($words)*)) };
}

fn main() -> ExitCode {
    let args = match Args::parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    let feed = match Feed::open(args.feed.clone()) {
        Ok(feed) => feed,
        Err(message) => {
            say!("{message}");
            return ExitCode::FAILURE;
        }
    };
    // SAFETY: the user named this library on the command line: running it is the request.
    let library = match unsafe { AppLibrary::open(&args.library) } {
        Ok(library) => library,
        Err(e) => {
            say!("{}: {e}", args.library.display());
            return ExitCode::FAILURE;
        }
    };
    say!(
        "loaded {}, interface version {FEMME_APP_ABI}",
        args.library.display()
    );

    let event_loop = match EventLoop::new() {
        Ok(event_loop) => event_loop,
        Err(e) => {
            say!("no window system to open a window on: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut runner = Runner::new(args, library, feed);
    if let Err(e) = event_loop.run_app(&mut runner) {
        say!("the event loop failed: {e}");
        return ExitCode::FAILURE;
    }
    if runner.failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// The feed the app is given: the bundled sample, or a file that is watched for changes.
struct Feed {
    path: Option<PathBuf>,
    changed: Option<SystemTime>,
    text: String,
}

impl Feed {
    fn open(path: Option<PathBuf>) -> Result<Self, String> {
        let Some(path) = path else {
            return Ok(Self {
                path: None,
                changed: None,
                text: SAMPLE_FEED.into(),
            });
        };
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let changed = modified(&path);
        Ok(Self {
            path: Some(path),
            changed,
            text,
        })
    }

    /// The file's new text, when it was written since the last look.
    fn reread(&mut self) -> Option<&str> {
        let path = self.path.as_ref()?;
        let now = modified(path);
        if now == self.changed {
            return None;
        }
        self.changed = now;
        // Half-written or gone for a moment (an editor saving): try again next time.
        self.text = std::fs::read_to_string(path).ok()?;
        Some(&self.text)
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

struct Runner {
    args: Args,
    library: AppLibrary,
    feed: Feed,
    // Before `window`: fields drop in this order, and the app must stop while the surface
    // it draws on still exists.
    app: Option<RunningApp>,
    /// With `--inside`: the app's rectangle and the runner's own drawing around it. After
    /// `app` (the app draws on it) and before `window` (it is a part of the window).
    inside: Option<Inside>,
    rearranged: bool,
    window: Option<Arc<Window>>,
    /// When the app now running was started.
    started: Instant,
    /// Which start this is, from 1.
    cycle: u32,
    script: Option<Script>,
    /// The pointer's last position, for the events that carry it.
    pointer: (f32, f32),
    modifiers: u32,
    /// The size the app was last told, so that it is told a size once.
    told: Option<FemmeSize>,
    failed: bool,
}

impl Runner {
    fn new(args: Args, library: AppLibrary, feed: Feed) -> Self {
        Self {
            args,
            library,
            feed,
            app: None,
            inside: None,
            rearranged: false,
            window: None,
            started: Instant::now(),
            cycle: 0,
            script: None,
            pointer: (0.0, 0.0),
            modifiers: 0,
            told: None,
            failed: false,
        }
    }

    fn size(&self, window: &Window) -> FemmeSize {
        if let Some(inside) = &self.inside {
            return inside.size(self.args.scale);
        }
        let pixels = window.inner_size();
        FemmeSize {
            width: pixels.width,
            height: pixels.height,
            scale: self.args.scale.unwrap_or(window.scale_factor() as f32),
        }
    }

    /// Starts the app on the window. False when it could not.
    fn start(&mut self) -> bool {
        let Some(window) = &self.window else {
            return false;
        };
        let surface = match &self.inside {
            Some(inside) => Ok(inside.surface()),
            None => surface_of(window),
        };
        let surface = match surface {
            Ok(surface) => surface,
            Err(why) => {
                say!("{why}");
                return false;
            }
        };
        let size = self.size(window);
        // SAFETY: the handles are this window's, and `app` is dropped before `window`
        // (field order, and `stop` in `exiting`).
        match unsafe { self.library.start(&surface, size, Some(&self.feed.text)) } {
            Ok(app) => {
                self.cycle += 1;
                self.started = Instant::now();
                self.told = Some(size);
                self.script = self.args.script.then(Script::new);
                self.rearranged = false;
                say!(
                    "started (cycle {}/{}): {}x{} px at scale {}, feed of {} bytes",
                    self.cycle,
                    self.args.cycles,
                    size.width,
                    size.height,
                    size.scale,
                    self.feed.text.len()
                );
                self.app = Some(app);
                true
            }
            Err(e) => {
                say!("{e}");
                false
            }
        }
    }

    fn stop(&mut self) {
        if let Some(app) = self.app.take() {
            let began = Instant::now();
            app.stop();
            say!(
                "stopped (cycle {}/{}) in {} ms; memory in use {}",
                self.cycle,
                self.args.cycles,
                began.elapsed().as_millis(),
                memory_in_use()
            );
        }
    }

    /// Tells the app the window's size now, if it is not the size it was last told.
    fn resized(&mut self) {
        if let Some(inside) = &mut self.inside {
            inside.arrange();
        }
        let (Some(app), Some(window)) = (&self.app, &self.window) else {
            return;
        };
        let size = self.size(window);
        if self.told != Some(size) {
            self.told = Some(size);
            say!(
                "resize: {}x{} px at scale {}",
                size.width,
                size.height,
                size.scale
            );
            app.resize(size);
        }
    }

    fn send(&self, event: FemmeInput) {
        if let Some(app) = &self.app {
            // SAFETY: every caller either leaves `text` null or points it at a string that
            // lives across this call.
            unsafe { app.input(&event) }
        }
    }

    fn event(&self, kind: u32) -> FemmeInput {
        let mut event = FemmeInput::new(kind).at(self.pointer.0, self.pointer.1);
        event.modifiers = self.modifiers;
        event
    }

    /// The work that is not an answer to a window event: intents, timers, the feed file.
    fn tick(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(inside) = &mut self.inside {
            inside.pump();
            if self.args.script && !self.rearranged && self.started.elapsed() >= REARRANGE_AT {
                self.rearranged = true;
                say!("script: moving the app's rectangle inside the window");
                inside.next_layout();
                self.resized();
            }
        }
        let Some(app) = &self.app else {
            return;
        };
        while let Some(intent) = app.intent() {
            match intent {
                // FEMME would show that app's card; here there is nothing to show.
                Intent::OpenApp { app } => say!("intent: open app {app}"),
                Intent::Close { reason } => {
                    say!("intent: close ({reason})");
                    self.failed = true;
                    event_loop.exit();
                    return;
                }
                Intent::Other(text) => say!("intent the runner does not know: {text}"),
            }
        }
        if let Some(text) = self.feed.reread() {
            say!("the feed file changed: handing over {} bytes", text.len());
            app.feed(text);
        }

        let elapsed = self.started.elapsed();
        let due = self
            .script
            .as_mut()
            .map(|s| s.due(elapsed))
            .unwrap_or_default();
        for step in due {
            self.play(step);
        }

        if self.args.seconds.is_some_and(|limit| elapsed >= limit) {
            self.stop();
            if self.cycle >= self.args.cycles || !self.start() {
                event_loop.exit();
            }
        }
    }

    /// Sends one scripted step as the events a person would have caused.
    fn play(&mut self, step: Step) {
        let Some(window) = &self.window else {
            return;
        };
        // Positions are fractions of what the app draws on: the window, or its rectangle.
        let pixels = self.size(window);
        let at = |x: f32, y: f32| (x * pixels.width as f32, y * pixels.height as f32);
        match step {
            Step::Focus => self.send(self.event(FEMME_INPUT_FOCUS_IN)),
            Step::Move(x, y) => {
                self.pointer = at(x, y);
                self.send(self.event(FEMME_INPUT_POINTER_MOVE));
            }
            Step::Wheel(lines) => {
                let mut wheel = self.event(FEMME_INPUT_WHEEL);
                wheel.dy = lines;
                wheel.wheel_unit = FEMME_WHEEL_LINES;
                self.send(wheel);
            }
            Step::Key(key, text) => {
                let mut down = self.event(FEMME_INPUT_KEY_DOWN);
                down.key = key;
                if !text.is_empty() {
                    down.text = text.as_ptr();
                    down.text_len = text.len();
                }
                self.send(down);
                let mut up = self.event(FEMME_INPUT_KEY_UP);
                up.key = key;
                self.send(up);
            }
            Step::Down | Step::Up => {
                let mut press = self.event(if step == Step::Down {
                    FEMME_INPUT_POINTER_DOWN
                } else {
                    FEMME_INPUT_POINTER_UP
                });
                press.button = FEMME_BUTTON_LEFT;
                self.send(press);
            }
            Step::Resize(width, height) => {
                say!("script: asking the window system for {width}x{height}");
                // Some window systems (Wayland) grant it on the spot and send no resize
                // event; the others answer with one later.
                if window
                    .request_inner_size(LogicalSize::new(width, height))
                    .is_some()
                {
                    self.resized();
                }
            }
        }
        if !matches!(step, Step::Resize(..)) {
            say!("script: {step:?}");
        }
    }
}

impl ApplicationHandler for Runner {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let name = self
            .args
            .library
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let attributes = Window::default_attributes()
            .with_title(format!("femme-app-run: {name}"))
            .with_inner_size(LogicalSize::new(self.args.size.0, self.args.size.1))
            // For the app to show from under the window, the window must be allowed to be
            // see-through at all: otherwise it is declared opaque to the compositor.
            .with_transparent(self.args.inside == Some(Layer::Below));
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(e) => {
                say!("could not open a window: {e}");
                self.failed = true;
                event_loop.exit();
                return;
            }
        };
        if let Some(layer) = self.args.inside {
            match Inside::new(window.clone(), layer) {
                Ok(inside) => {
                    say!("inside: the app is {}", inside.describe());
                    self.inside = Some(inside);
                }
                Err(why) => {
                    say!("{why}");
                    self.failed = true;
                    event_loop.exit();
                    return;
                }
            }
        }
        self.window = Some(window);
        if !self.start() {
            self.failed = true;
            event_loop.exit();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                if let Some(inside) = &mut self.inside {
                    inside.paint();
                }
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => self.resized(),
            WindowEvent::Focused(focused) => {
                let kind = if focused {
                    FEMME_INPUT_FOCUS_IN
                } else {
                    FEMME_INPUT_FOCUS_OUT
                };
                self.send(self.event(kind));
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                let state = modifiers.state();
                self.modifiers = [
                    (state.shift_key(), FEMME_MOD_SHIFT),
                    (state.control_key(), FEMME_MOD_CTRL),
                    (state.alt_key(), FEMME_MOD_ALT),
                    (state.super_key(), FEMME_MOD_SUPER),
                ]
                .iter()
                .filter(|(held, _)| *held)
                .fold(0, |bits, (_, bit)| bits | bit);
            }
            WindowEvent::CursorMoved { position, .. } => {
                let PhysicalPosition { x, y } = position;
                // Inside a rectangle the app's positions start at the rectangle's corner,
                // and the pointer over the rest of the window is not over the app.
                let at = match &self.inside {
                    Some(inside) => inside.to_app(x, y),
                    None => Some((x as f32, y as f32)),
                };
                match at {
                    Some(at) => {
                        self.pointer = at;
                        self.send(self.event(FEMME_INPUT_POINTER_MOVE));
                    }
                    None => self.send(self.event(FEMME_INPUT_POINTER_LEAVE)),
                }
            }
            WindowEvent::CursorLeft { .. } => self.send(self.event(FEMME_INPUT_POINTER_LEAVE)),
            WindowEvent::MouseInput { state, button, .. } => {
                let mut press = self.event(match state {
                    ElementState::Pressed => FEMME_INPUT_POINTER_DOWN,
                    ElementState::Released => FEMME_INPUT_POINTER_UP,
                });
                press.button = match button {
                    MouseButton::Left => FEMME_BUTTON_LEFT,
                    MouseButton::Right => FEMME_BUTTON_RIGHT,
                    MouseButton::Middle => FEMME_BUTTON_MIDDLE,
                    MouseButton::Back => FEMME_BUTTON_BACK,
                    MouseButton::Forward => FEMME_BUTTON_FORWARD,
                    MouseButton::Other(_) => return,
                };
                self.send(press);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let mut wheel = self.event(FEMME_INPUT_WHEEL);
                match delta {
                    MouseScrollDelta::LineDelta(x, y) => {
                        (wheel.dx, wheel.dy, wheel.wheel_unit) = (x, y, FEMME_WHEEL_LINES);
                    }
                    MouseScrollDelta::PixelDelta(by) => {
                        (wheel.dx, wheel.dy, wheel.wheel_unit) =
                            (by.x as f32, by.y as f32, FEMME_WHEEL_PIXELS);
                    }
                }
                self.send(wheel);
            }
            WindowEvent::PinchGesture { delta, .. } => {
                let mut pinch = self.event(FEMME_INPUT_PINCH);
                pinch.dx = delta as f32;
                self.send(pinch);
            }
            // winit's made-up key events around a focus change are skipped: the app is told
            // about the focus itself and releases its keys on its own.
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => {
                let down = event.state == ElementState::Pressed;
                let mut key = self.event(if down {
                    FEMME_INPUT_KEY_DOWN
                } else {
                    FEMME_INPUT_KEY_UP
                });
                key.key = keys::usage(event.physical_key);
                key.repeat = u32::from(down && event.repeat);
                // `event.text` lives until the end of this arm, past the call below.
                if let Some(text) = event.text.as_deref().filter(|_| down) {
                    key.text = text.as_ptr();
                    key.text_len = text.len();
                }
                self.send(key);
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.tick(event_loop);
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + TICK));
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        // Before the window goes: the app must let go of the surface first.
        self.stop();
        self.inside = None;
    }
}

/// The window's handles as the interface's surface.
// Xlib's ids are `unsigned long`: 64 bits here, where the conversion below is a no-op, and
// 32 on some other targets, where it is needed.
#[allow(clippy::useless_conversion)]
fn surface_of(window: &Window) -> Result<FemmeSurface, String> {
    let no_handle = |e| format!("the window has no handle to give: {e}");
    let surface = window.window_handle().map_err(no_handle)?.as_raw();
    let display = window.display_handle().map_err(no_handle)?.as_raw();
    let pointer = |p: Option<NonNull<c_void>>| p.map_or(std::ptr::null_mut(), NonNull::as_ptr);
    match (surface, display) {
        (RawWindowHandle::Wayland(s), RawDisplayHandle::Wayland(d)) => Ok(FemmeSurface::wayland(
            d.display.as_ptr(),
            s.surface.as_ptr(),
        )),
        (RawWindowHandle::Xlib(w), RawDisplayHandle::Xlib(d)) => Ok(FemmeSurface::xlib(
            pointer(d.display),
            u64::from(w.window),
            u64::from(w.visual_id),
            d.screen,
        )),
        (RawWindowHandle::Xcb(w), RawDisplayHandle::Xcb(d)) => Ok(FemmeSurface::xcb(
            pointer(d.connection),
            w.window.get(),
            w.visual_id.map_or(0, |id| id.get()),
            d.screen,
        )),
        (other, _) => Err(format!(
            "the runner cannot hand this kind of window to an app yet: {other:?}"
        )),
    }
}

/// The memory this process holds right now and how many threads it has, from the kernel's
/// own count. Both are printed after every stop: a number that climbs from cycle to cycle
/// is a leak in the app (or in the bed).
fn memory_in_use() -> String {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let field = |name: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .map(|value| value.trim().to_owned())
    };
    let memory = match field("VmRSS:") {
        Some(kb) => match kb.trim_end_matches("kB").trim().parse::<u64>() {
            Ok(kb) => format!("{:.1} MB", kb as f64 / 1024.0),
            Err(_) => kb,
        },
        None => return "unknown (no /proc here)".into(),
    };
    match field("Threads:") {
        Some(threads) => format!("{memory}, {threads} threads"),
        None => memory,
    }
}
