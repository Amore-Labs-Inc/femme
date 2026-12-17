//! The app's own thread: where the Bevy app is built, runs and ends.
//!
//! The host calls the interface from its UI thread and must get an answer at once, so every
//! call only puts a message on a queue. This thread owns the Bevy `App`: it takes the
//! messages just before each frame and applies them to the world, then runs a frame. Frames
//! are paced by the swapchain (vsync), which is how the app runs at the display's rate
//! without the host driving it.

use crate::input::{self, HeldKeys, Modifiers, OwnedInput};
use crate::surface::{self, FemmeWindow, ForeignSurface};
use crate::{feed, gpu, Feed, FeedChanged, Intents};
use bevy::app::{PluginGroupBuilder, PluginsState, TerminalCtrlCHandlerPlugin};
use bevy::asset::AssetPlugin;
use bevy::log::LogPlugin;
use bevy::prelude::*;
use bevy::window::ExitCondition;
use femme_app_abi::FemmeSize;
use std::any::Any;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// What the author's function looks like: it adds the app's own plugins and systems.
pub type Build = fn(&mut App);

// One app at a time per library: Bevy's task pools and the logger are shared by the process.
static RUNNING: AtomicBool = AtomicBool::new(false);
// The logger can be installed once per process; a second app start must not try again.
static LOGGER_INSTALLED: AtomicBool = AtomicBool::new(false);

// With vsync a frame takes a display refresh, far longer than this. The floor is for the
// cases where presenting does not wait (no swapchain yet, a driver that reports the surface
// as hidden straight away): without it the loop would spin a whole core.
const SHORTEST_FRAME: Duration = Duration::from_millis(1);

/// What the host's calls become on their way to the app's thread.
pub(crate) enum Command {
    Resize(FemmeSize),
    Input(OwnedInput),
    Feed(String),
    Stop,
}

/// A running app, as the interface's handle points to it.
pub(crate) struct Instance {
    commands: Sender<Command>,
    pub(crate) intents: Intents,
    thread: Option<JoinHandle<()>>,
}

impl Instance {
    /// Queues a call for the app's thread. If that thread is gone the call is dropped: the
    /// app has ended, and has said so with a `close` intent.
    pub(crate) fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    /// Stops the app and waits until its thread no longer uses the surface.
    pub(crate) fn stop(mut self) {
        self.send(Command::Stop);
        if let Some(thread) = self.thread.take() {
            // The thread catches the app's panics itself; an error here would be a panic in
            // the few lines around that, and the thread is gone either way.
            let _ = thread.join();
        }
        give_memory_back();
        RUNNING.store(false, Ordering::SeqCst);
    }
}

/// Hands the memory the app just freed back to the system.
///
/// An app allocates on threads that end with it, and glibc keeps a separate pool of memory
/// for each thread it has seen: freed, but still counted against the process. Without this
/// the host's memory use climbed by hundreds of megabytes over fifty open-and-close rounds
/// of the reference app (measured), though nothing was leaked.
fn give_memory_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: `malloc_trim` only releases free pages; it is safe to call at any time.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// Starts the app's thread. `None` when an app is already running or no thread could start.
pub(crate) fn start(
    build: Build,
    surface: ForeignSurface,
    size: FemmeSize,
    first_feed: Option<String>,
    library: Option<PathBuf>,
) -> Option<Instance> {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return None;
    }
    let (commands, queue) = mpsc::channel();
    let intents = Intents::default();
    let for_thread = intents.clone();
    let spawned = std::thread::Builder::new()
        .name("femme-app".into())
        .spawn(move || run(build, surface, size, first_feed, library, queue, for_thread));
    match spawned {
        Ok(thread) => Some(Instance {
            commands,
            intents,
            thread: Some(thread),
        }),
        Err(_) => {
            RUNNING.store(false, Ordering::SeqCst);
            None
        }
    }
}

// How the app ended, other than by a panic.
enum Ended {
    /// The host asked.
    Stopped,
    /// The app ended itself or could not start; the words go to the host.
    Closed(String),
}

fn run(
    build: Build,
    surface: ForeignSurface,
    size: FemmeSize,
    first_feed: Option<String>,
    library: Option<PathBuf>,
    queue: Receiver<Command>,
    intents: Intents,
) {
    let app = || drive(build, surface, size, first_feed, library, &queue, &intents);
    supervise(app, &queue, &intents);
}

/// Runs the app and deals with every way it can end other than being stopped.
fn supervise(app: impl FnOnce() -> Ended, queue: &Receiver<Command>, intents: &Intents) {
    // A panic anywhere in Bevy or the app's systems ends here, not in the host: unwinding
    // out of this thread would be silent, and out of the interface it would kill FEMME.
    let reason = match catch_unwind(AssertUnwindSafe(app)) {
        Ok(Ended::Stopped) => return,
        Ok(Ended::Closed(reason)) => reason,
        Err(panic) => format!("the app crashed: {}", panic_words(panic.as_ref())),
    };
    intents.close(&reason);
    // The surface is no longer in use (the app was dropped on the way here), but the host
    // still holds the handle: stay until it stops us, so `stop` always has a thread to join.
    while !matches!(queue.recv(), Ok(Command::Stop) | Err(_)) {}
}

fn panic_words(panic: &(dyn Any + Send)) -> &str {
    panic
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("no message")
}

fn drive(
    build: Build,
    surface: ForeignSurface,
    size: FemmeSize,
    first_feed: Option<String>,
    library: Option<PathBuf>,
    queue: &Receiver<Command>,
    intents: &Intents,
) -> Ended {
    let mut app = App::new();
    // The window first: the render plugin looks for it while it is being added.
    let window = match surface::spawn_window(app.world_mut(), surface, size) {
        Ok(window) => window,
        Err(e) => return Ended::Closed(format!("the surface cannot be drawn on: {e}")),
    };
    app.add_plugins(plugins(library));
    app.add_plugins(BedPlugin {
        window,
        intents: intents.clone(),
    });
    surface::announce(app.world_mut(), window);
    // Before the app's own setup, so its startup systems already see the apps.
    if let Some(json) = first_feed {
        feed::apply(app.world_mut(), &json);
    }
    build(&mut app);

    // What `App::run` does before its loop; the loop itself is ours.
    while app.plugins_state() == PluginsState::Adding {
        bevy::tasks::tick_global_task_pools_on_main_thread();
    }
    app.finish();
    // The device exists from here on, and the render world is still on this thread.
    gpu::keep(&app);
    app.cleanup();

    let mut stats = Stats::from_env();
    loop {
        let began = Instant::now();
        loop {
            match queue.try_recv() {
                Ok(Command::Resize(size)) => surface::resize(app.world_mut(), window, size),
                Ok(Command::Input(event)) => {
                    stats.inputs = stats.inputs.wrapping_add(1);
                    input::apply(app.world_mut(), window, &event);
                }
                Ok(Command::Feed(json)) => feed::apply(app.world_mut(), &json),
                // Dropping `app` on return ends the renderer and frees the swapchain: after
                // that nothing here touches the host's surface.
                Ok(Command::Stop) | Err(TryRecvError::Disconnected) => return Ended::Stopped,
                Err(TryRecvError::Empty) => break,
            }
        }
        app.update();
        if let Some(exit) = app.should_exit() {
            return Ended::Closed(match exit {
                AppExit::Success => "the app ended".into(),
                AppExit::Error(code) => format!("the app ended with error {code}"),
            });
        }
        stats.frame(app.world(), window);
        if let Some(early) = SHORTEST_FRAME.checked_sub(began.elapsed()) {
            std::thread::sleep(early);
        }
    }
}

/// Bevy's default plugins, minus what an app inside another program must not do.
fn plugins(library: Option<PathBuf>) -> PluginGroupBuilder {
    let mut group = DefaultPlugins
        .build()
        // No window of Bevy's own: the one on the host's surface is already spawned. And
        // Bevy must not decide the app is over because "all windows closed".
        .set(WindowPlugin {
            primary_window: None,
            primary_cursor_options: None,
            exit_condition: ExitCondition::DontExit,
            close_when_requested: false,
        })
        // Ctrl-C belongs to the host's process, not to a screen inside it.
        .disable::<TerminalCtrlCHandlerPlugin>();
    // Every run after the first draws with the first run's GPU device: see `gpu`.
    if let Some(render) = gpu::render_plugin() {
        group = group.set(render);
    }
    if let Some(assets) = asset_folder(library) {
        group = group.set(AssetPlugin {
            file_path: assets,
            ..default()
        });
    }
    if LOGGER_INSTALLED.swap(true, Ordering::SeqCst) {
        group = group.disable::<LogPlugin>();
    }
    group
}

/// Where the app's asset files are: `FEMME_APP_ASSETS` if set (handy while developing), else
/// the `assets` folder next to the library. Bevy's own default is next to the executable,
/// which here is FEMME, not the app.
fn asset_folder(library: Option<PathBuf>) -> Option<String> {
    let folder = match std::env::var_os("FEMME_APP_ASSETS") {
        Some(folder) => PathBuf::from(folder),
        None => library?.parent()?.join("assets"),
    };
    Some(folder.to_string_lossy().into_owned())
}

/// The bed's own plugin: the three things every app needs and none should write twice.
/// The surface as Bevy's window ([`FemmeWindow`]), the host's input as Bevy's input (with
/// [`Modifiers`]), and the feed ([`Feed`], [`FeedChanged`]) with a way to ask FEMME for
/// something ([`Intents`]). The bed adds it before the author's function runs.
pub struct BedPlugin {
    window: Entity,
    intents: Intents,
}

impl Plugin for BedPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(FemmeWindow(self.window))
            .insert_resource(self.intents.clone())
            .init_resource::<Feed>()
            .init_resource::<Modifiers>()
            .init_resource::<HeldKeys>()
            .add_message::<FeedChanged>();
        // `FEMME_APP_NO_VSYNC=1`: present as fast as frames are ready instead of at the
        // display's rate. Only for measuring how much room an app has; it tears and burns power.
        if std::env::var_os("FEMME_APP_NO_VSYNC").is_some() {
            if let Some(mut window) = app.world_mut().get_mut::<Window>(self.window) {
                window.present_mode = bevy::window::PresentMode::AutoNoVsync;
            }
        }
        if let Some(path) = std::env::var_os("FEMME_APP_SCREENSHOT") {
            app.insert_resource(ScreenshotOnce(Some(path.into())))
                .add_systems(Last, screenshot_once);
        }
    }
}

// How many frames to let pass before the picture: shaders compile and the scene settles.
const SCREENSHOT_AFTER_FRAMES: u32 = 120;

#[derive(Resource)]
struct ScreenshotOnce(Option<PathBuf>);

/// `FEMME_APP_SCREENSHOT=<file.png>`: writes one picture of the app's own frame to that file,
/// a couple of seconds after it started. For checking a build with no one at the screen.
fn screenshot_once(
    mut commands: Commands,
    mut once: ResMut<ScreenshotOnce>,
    frames: Res<bevy::diagnostic::FrameCount>,
) {
    use bevy::render::view::screenshot::{save_to_disk, Screenshot};
    if frames.0 < SCREENSHOT_AFTER_FRAMES {
        return;
    }
    if let Some(path) = once.0.take() {
        info!("writing a screenshot to {}", path.display());
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(path));
    }
}

/// `FEMME_APP_STATS=1`: one log line a second with the frame rate, the size being drawn and
/// how many input events arrived. How the bed itself is measured.
struct Stats {
    on: bool,
    since: Instant,
    frames: u32,
    inputs: u32,
}

impl Stats {
    fn from_env() -> Self {
        Self {
            on: std::env::var_os("FEMME_APP_STATS").is_some(),
            since: Instant::now(),
            frames: 0,
            inputs: 0,
        }
    }

    fn frame(&mut self, world: &World, window: Entity) {
        if !self.on {
            return;
        }
        self.frames += 1;
        let elapsed = self.since.elapsed();
        if elapsed < Duration::from_secs(1) {
            return;
        }
        let fps = self.frames as f32 / elapsed.as_secs_f32();
        if let Some(win) = world.get::<Window>(window) {
            info!(
                "stats: {fps:.1} fps, {}x{} px at scale {}, {} input events",
                win.physical_width(),
                win.physical_height(),
                win.resolution.scale_factor(),
                self.inputs
            );
        }
        self.since = Instant::now();
        self.frames = 0;
        self.inputs = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // What the host would read from `femme_app_intent`.
    fn asked(intents: &Intents) -> Option<serde_json::Value> {
        let text = intents.take(femme_app_abi::intent::MAX_LEN).1?;
        Some(serde_json::from_str(&text).unwrap())
    }

    #[test]
    fn a_stopped_app_asks_for_nothing() {
        let (_host, queue) = mpsc::channel();
        let intents = Intents::default();
        supervise(|| Ended::Stopped, &queue, &intents);
        assert_eq!(asked(&intents), None);
    }

    #[test]
    fn a_panic_becomes_a_close_intent_and_the_thread_waits_to_be_stopped() {
        let (host, queue) = mpsc::channel();
        let intents = Intents::default();
        let seen = intents.clone();
        let thread = std::thread::spawn(move || {
            supervise(|| panic!("no town today"), &queue, &intents);
        });
        // The host learns of it by asking, as it does every frame.
        let close = loop {
            match asked(&seen) {
                Some(close) => break close,
                None => std::thread::sleep(Duration::from_millis(2)),
            }
        };
        assert_eq!(close["kind"], "close");
        assert_eq!(close["reason"], "the app crashed: no town today");

        // Calls made before the stop are swallowed; the stop ends the thread cleanly.
        assert!(!thread.is_finished());
        host.send(Command::Feed("{}".into())).unwrap();
        host.send(Command::Stop).unwrap();
        thread
            .join()
            .expect("the panic did not leave the app's thread");
    }

    #[test]
    fn an_app_that_ends_itself_says_why_and_a_gone_host_ends_the_wait() {
        let (host, queue) = mpsc::channel();
        let intents = Intents::default();
        // The host's handle is gone without a stop (it cannot happen through the
        // interface, but the thread must still end).
        drop(host);
        supervise(|| Ended::Closed("the app ended".into()), &queue, &intents);
        assert_eq!(asked(&intents).unwrap()["reason"], "the app ended");
    }

    #[test]
    fn the_words_of_a_panic() {
        let text = catch_unwind(|| panic!("plain")).unwrap_err();
        assert_eq!(panic_words(text.as_ref()), "plain");
        let formatted = catch_unwind(|| panic!("with {}", 7)).unwrap_err();
        assert_eq!(panic_words(formatted.as_ref()), "with 7");
        let odd = catch_unwind(|| std::panic::panic_any(7_u8)).unwrap_err();
        assert_eq!(panic_words(odd.as_ref()), "no message");
    }
}
