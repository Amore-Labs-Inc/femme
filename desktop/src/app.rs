//! The desktop shell: the frame that mounts every module and owns the keyboard.
//!
//! ```text
//! ┌─────────────────────────────────────────────────────────────────────────────────┐
//! │ [femme ▾]  quic 23 ms                                                           │  top bar
//! ├────────────┬─────────────────────────────────────────────────────┬──────────────┤
//! │ sessions ‹ │ transcript (agent)  OR  terminal (shell)            │ terminal     │
//! │            │                                                     │ files        │
//! │            ├─────────────────────────────────────────────────────┤ (hover strip │
//! │            │ composer                                            │  opens panel)│
//! └────────────┴─────────────────────────────────────────────────────┴──────────────┘
//! ```
//!
//! The pure rules (which view the centre shows, what the right-hand panel does with the pointer, the
//! focus cycle) live in [`crate::frame`]; this file wires them to the daemon's state and draws.
//!
//! The shell draws the outer paper surface and ink rule of the transcript, the terminal and the
//! right-hand panel; the module inside fills its box and draws no outer border. The sidebar and the
//! composer are the exceptions: they draw their own boxes on the desk (the sidebar sizes itself, and
//! collapses to a strip of dots; the shell follows its width).
//!
//! Frame cost: the sidebar, transcript, terminal panel and files panel are mounted with
//! `.cached(..)`, so a frame in which only a terminal pane changed replays their recorded paint.
//! Only the shell itself (a few dozen divs) and the pane views re-render.

use std::time::Duration;

use femme_client::Event;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, relative, size, AnyElement, App, AppContext as _, Context, Entity, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, StyleRefinement, Styled as _, Subscription,
    Task, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use gpui_component::input::{Copy as CopyAction, Escape};
use gpui_component::tooltip::Tooltip;
use gpui_component::Root;

use crate::accounts::AccountsOverlay;
use crate::appscreen::{AppScreen, ScreenEvent};
#[cfg(feature = "bench")]
use crate::bench::{Bench, BenchConfig, PaneStats};
use crate::board::{Board, BoardEvent};
use crate::composer::watches::OpenWatched;
use crate::composer::Composer;
use crate::connect::Connect;
use crate::eyecare::EyeCare;
use crate::files::FilesPanel;
use crate::frame::{
    next_stop, short_error, with_note, Centre, Right, Shown, Stop, DIAGRAM_NEEDS_AGENT,
};
use crate::menu::{FemmeMenu, MenuEvent};
use crate::motion;
use crate::net::{BoxId, ClientEvent, Net, Started};
use crate::notes::model::Place;
use crate::notes::{Closed as NotesClosed, OpenChat, Wire};
use crate::projects::{self, Picker};
use crate::prs::{self, PrsOverlay};
use crate::session;
use crate::sidebar::{AddProject, CollapsedChanged, OpenSession, Sidebar};
use crate::terminal::panel::TerminalPanel;
use crate::terminal::{SourceKind, TerminalPane};
use crate::theme::{ink, muted, neon, surface, BODY_SIZE, FONT_PIXEL, FONT_UI, GUTTER, TOP_BAR_H};
use crate::transcript::{select, Transcript};
use crate::ui::{self, ruled, DotGrid};

mod apps;
pub(crate) mod btw;
mod calendar;
pub(crate) mod code_dock;
mod diffs;
pub(crate) mod dock;
mod gpanel;
mod mail;
mod org;
mod pushes;
mod right;
mod screen;
mod split;
mod tasks;

use right::CLOSE_AFTER;

#[allow(missing_docs)]
mod actions_def {
    gpui::actions!(
        femme,
        [
            ToggleSidebar,
            ToggleTerminal,
            CloseRight,
            FocusNext,
            FocusPrev,
            ToggleBoard,
            ToggleCode,
            ToggleOrg,
            TalkLeft,
            TalkBoth,
            TalkRight,
            BackgroundAll
        ]
    );
}
pub use actions_def::*;

/// `cmd-<key>` on macOS, `ctrl-<key>` elsewhere (gpui keystroke strings have no `secondary` alias;
/// `Modifiers::secondary()` exists only at match time). A macro so the result stays a `&'static str`.
#[cfg(target_os = "macos")]
macro_rules! modkey {
    ($k:literal) => {
        concat!("cmd-", $k)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! modkey {
    ($k:literal) => {
        concat!("ctrl-", $k)
    };
}

/// Binds the shell's keys: mod+b moves the shown chat's foreground tasks to the background (as
/// in Claude Code), mod+shift+b the sidebar, mod+j the terminal tab, mod+k closes the right-hand panel, F6 and shift+F6
/// walk the focus, mod+shift+d the
/// drawing board, mod+shift+o the org chart, mod+shift+g the code beside the chat. In a pair's view mod+1, 2 and 3 move the switch over
/// the message box (left lead, both, right lead). (The accounts card and the
/// board hear escape themselves.) The board has the keyboard while it is open, so the "Femme"
/// context, which holds all of these but the last, is off then; the board's key has no context, so it
/// closes the board too.
pub fn bind_keys(cx: &mut App) {
    // The terminal panel's own chords (ctrl-tab, ctrl-shift-tab), in the keymap before the panel exists.
    crate::terminal::panel::bind_keys(cx);
    crate::org::view::scene::bind_keys(cx);
    crate::notes::editor::bind_keys(cx);
    cx.bind_keys([
        KeyBinding::new(modkey!("b"), BackgroundAll, Some("Femme")),
        KeyBinding::new(modkey!("shift-b"), ToggleSidebar, Some("Femme")),
        KeyBinding::new(modkey!("j"), ToggleTerminal, Some("Femme")),
        KeyBinding::new(modkey!("k"), CloseRight, Some("Femme")),
        KeyBinding::new("f6", FocusNext, Some("Femme")),
        KeyBinding::new("shift-f6", FocusPrev, Some("Femme")),
        KeyBinding::new(modkey!("shift-d"), ToggleBoard, None),
        KeyBinding::new(modkey!("shift-o"), ToggleOrg, Some("Femme")),
        KeyBinding::new(modkey!("shift-g"), ToggleCode, Some("Femme")),
        KeyBinding::new(modkey!("1"), TalkLeft, Some("Femme")),
        KeyBinding::new(modkey!("2"), TalkBoth, Some("Femme")),
        KeyBinding::new(modkey!("3"), TalkRight, Some("Femme")),
    ]);
}

/// Everything the command line configures. `bench`, `panes`, `hz`, `modes`, `full_height`,
/// `target_ms` and `seed` only drive the benchmark (synthetic terminals, no daemon).
#[derive(Clone, Debug)]
pub struct Config {
    /// Run the benchmark for this many seconds, then print the report and exit.
    pub bench: Option<u64>,
    /// Synthetic terminal panes of the benchmark.
    pub panes: usize,
    /// Synthetic terminal frame rate.
    pub hz: u32,
    /// What the panes show, not empty: pane `i` takes `modes[i % modes.len()]`.
    pub modes: Vec<SourceKind>,
    /// The benchmark's panes take the whole window (no frame around them), so they are as tall as
    /// the window allows.
    pub full_height: bool,
    /// Frame-time target in milliseconds for the benchmark verdict; `None` follows the display.
    pub target_ms: Option<f64>,
    /// Seed of every synthetic source.
    pub seed: u64,
    /// The benchmark toggles the sidebar and the terminal panel every tick, measuring the motion.
    pub motion: bool,
    /// Requested window size in logical pixels (a compositor may override it).
    pub window: (f32, f32),
    /// The daemon to show; `None` shows the frame with "no daemon configured".
    pub connect: Option<Connect>,
    /// Fewer and cheaper frames ([`crate::power`]): no motion, a flat desk, bursts of events
    /// drawn at 20 fps, an unfocused window at 10.
    pub low_power: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bench: None,
            panes: 4,
            hz: 60,
            modes: vec![SourceKind::Fire],
            full_height: false,
            target_ms: None,
            seed: 1,
            motion: false,
            window: (1440., 900.),
            connect: None,
            low_power: false,
        }
    }
}

impl Config {
    /// What pane `i` shows.
    pub fn mode(&self, i: usize) -> SourceKind {
        self.modes[i % self.modes.len()]
    }

    /// What every pane shows, comma separated (`fire,fire,cat`).
    pub fn mode_label(&self) -> String {
        (0..self.panes)
            .map(|i| self.mode(i).name())
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// Opens the main window and installs the shell in it. Call from inside `Application::run`.
///
/// The display comes from [`crate::display::place`] (`FEMME_DISPLAY`, built-in by default). A benchmark
/// window is not focused and the app is not activated, so it never takes the keyboard from whoever
/// is working. `started` is the client of the daemon when `cfg.connect` asked for one.
pub fn open(cfg: Config, rt: tokio::runtime::Handle, started: Option<Started>, cx: &mut App) {
    let bench = cfg.bench.is_some();
    crate::power::set(cfg.low_power);
    if cfg.low_power {
        cx.set_reduce_motion(true);
    }
    let place = crate::display::place(cx, size(px(cfg.window.0), px(cfg.window.1)));
    let opts = WindowOptions {
        display_id: place.display_id,
        window_bounds: Some(WindowBounds::Windowed(place.bounds)),
        focus: !bench,
        titlebar: Some(TitlebarOptions {
            title: Some("femme".into()),
            ..Default::default()
        }),
        app_id: Some("femme-desktop".into()),
        // A benchmark must not be throttled to 30 fps just because the compositor did not focus it.
        inactive_frame_interval: if bench {
            None
        } else if cfg.low_power {
            Some(Duration::from_millis(100))
        } else {
            WindowOptions::default().inactive_frame_interval
        },
        ..Default::default()
    };
    cx.open_window(opts, |window, cx| {
        let app = cx.new(|cx| FemmeApp::new(cfg, rt, started, window, cx));
        window.focus(&app.read(cx).focus.clone(), cx);
        cx.new(|cx| Root::new(app, window, cx))
    })
    .expect("open the main window");
    if !bench {
        cx.activate(true);
    }
}

/// Waits out the warm-up, measures for `secs` seconds, prints the report and quits.
#[cfg(feature = "bench")]
fn bench_task(
    secs: u64,
    cfg: &Config,
    panes: &[Entity<TerminalPane>],
    window: &Window,
    cx: &mut Context<FemmeApp>,
) -> Task<()> {
    let handle = window.window_handle();
    let panes: Vec<_> = panes.iter().map(Entity::downgrade).collect();
    let mut bc = BenchConfig {
        seconds: secs,
        panes: cfg.panes,
        hz: cfg.hz,
        mode: cfg.mode_label(),
        full_height: cfg.full_height,
        target_ms: cfg.target_ms,
        motion: cfg.motion,
        window: None,
    };
    let motion = cfg.motion;
    cx.spawn(async move |this, cx| {
        let stats = |cx: &gpui::AsyncApp| -> Vec<PaneStats> {
            panes
                .iter()
                .filter_map(|p| p.read_with(cx, |p, _| p.stats()).ok())
                .collect()
        };
        cx.background_executor().timer(crate::bench::WARMUP).await;
        bc.window = cx.update(|cx| {
            handle
                .update(cx, |_, window, _| {
                    let s = window.viewport_size();
                    (
                        f32::from(s.width).round() as u32,
                        f32::from(s.height).round() as u32,
                        window.scale_factor(),
                    )
                })
                .ok()
        });
        let before = stats(cx);
        let mut b = Bench::start(bc);
        while b.elapsed() < Duration::from_secs(secs) {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            // Each tick reverses both transitions (180 ms), so the run is motion nearly throughout.
            if motion {
                let _ = cx.update(|cx| {
                    handle.update(cx, |_, window, cx| {
                        this.update(cx, |app, cx| {
                            app.toggle_sidebar(cx);
                            app.toggle_terminal(window, cx);
                        })
                    })
                });
            }
            b.poll();
        }
        // Frames applied count from the start of measuring; resyncs are those of the whole run.
        let panes = stats(cx)
            .into_iter()
            .zip(before)
            .map(|(after, before)| PaneStats {
                applied: after.applied - before.applied,
                ..after
            })
            .collect();
        let report = b.finish(panes);
        println!("{report}");
        if report.frames == 0 {
            println!(
                "warning: no frames were presented; is the window visible and on a live display?"
            );
        }
        cx.update(|cx| cx.quit());
    })
}

/// How long a note of the shell's own stays in the top bar.
const NOTE_FOR: Duration = Duration::from_secs(6);

/// What the app says about having no session: what it is starting, or why that failed.
fn note_of(net: &Net) -> Option<&str> {
    net.starting().or(net.error.as_deref())
}

/// The top bar's line and the whole text behind it: the link's status as [`Net::status_line`] says it,
/// with the failed request it ends in cut to its first clause (the tooltip has it whole).
fn status_of(net: &Net) -> (String, String) {
    let whole = net.status_line();
    let cut = net.error.as_deref().and_then(|error| {
        let head = whole.strip_suffix(&format!(" | {error}"))?;
        Some(format!("{head} | {}", short_error(error)))
    });
    (cut.unwrap_or_else(|| whole.clone()), whole)
}

/// The shell view.
pub struct FemmeApp {
    cfg: Config,
    dots: DotGrid,
    net: Option<Entity<Net>>,
    menu: Entity<FemmeMenu>,
    sidebar: Entity<Sidebar>,
    transcript: Entity<Transcript>,
    composer: Entity<Composer>,
    terminal: Entity<TerminalPanel>,
    files: Entity<FilesPanel>,
    /// The right-hand panel's subscriptions tab.
    subs: Entity<crate::subs::SubsPanel>,
    speed: Entity<crate::throughput::ThroughputPanel>,
    accounts: Entity<AccountsOverlay>,
    /// The pull requests card (femme ▸ Pull requests).
    prs: Entity<PrsOverlay>,
    /// The add project palette (the sidebar's `+`).
    picker: Entity<Picker>,
    /// The btw button and its card, under the board's button in the right strip.
    btw: Entity<btw::Btw>,
    /// The diffs button and its card, under btw's: the session's latest file changes.
    diffs: Entity<diffs::Diffs>,
    /// The notes button and its panel, under diffs': the user's own notes on the chat on show.
    notes: Entity<crate::notes::Notes>,
    /// The team board button and its panel, under the notes': the team's tasks.
    tasks: Entity<tasks::Tasks>,
    /// The mail button and its panel, under the team board's: the user's Gmail inboxes.
    mail: Entity<mail::Mail>,
    /// The calendar button and its panel, under mail's: the week ahead of every account.
    calendar: Entity<calendar::Calendar>,
    /// The apps button and its panel, under the calendar's: the apps FEMME knows and the key vault.
    apps: Entity<apps::Apps>,
    /// An app's own screen: while one is open it has the centre ([`Centre::App`]).
    screen: Entity<AppScreen>,
    /// The org chart: the people the daemon knows, and their screens, which take the centre
    /// ([`Centre::Org`], `app/org.rs`).
    org: Entity<crate::org::Org>,
    org_view: Entity<crate::org::view::OrgView>,
    /// How the org sits in this window: the corner's beat and the slide to another person.
    org_ui: org::OrgUi,
    /// The drawing board: a layer over the whole window, empty while it is closed.
    board: Entity<Board>,
    /// A picture opened over the whole window (a click on a transcript thumbnail).
    lightbox: Entity<crate::lightbox::Lightbox>,
    /// The picture beside the chat, a tile of the centre's right half (`dock.rs`).
    dock: Entity<dock::Dock>,
    /// The code beside the chat, in the same place (`code_dock.rs`).
    code: Entity<code_dock::CodeDock>,
    /// A link to a file whose place is being looked for.
    following: Option<Task<()>>,
    /// What the code's wide layout did to the sidebar.
    code_fold: Option<code_dock::Fold>,
    /// The blink reminder (its heart is a layer over everything) and the screen warmth.
    eyecare: EyeCare,
    /// The dictation switch of the menu, and the speech model it loads.
    dictation: Entity<crate::dictation::Dictation>,
    /// The meeting recorder, in the top bar.
    meeting: Entity<crate::meeting::Meeting>,
    /// Says in the top bar that the phone's notifications are used up.
    pushes: Entity<pushes::Pushes>,
    /// The local models switch of the menu, and the llama.cpp server it runs.
    local_models: Entity<crate::local_models::LocalModels>,
    /// The chats open beside the selected one (`app/split.rs`).
    splits: Vec<split::Split>,
    /// The benchmark's synthetic terminals; empty otherwise.
    panes: Vec<Entity<TerminalPane>>,
    /// The window's own stop: the key context of the shell is always in the dispatch path.
    focus: FocusHandle,
    centre_focus: FocusHandle,
    right_focus: FocusHandle,
    /// What the centre shows, and what the modules were last told.
    shown: Shown,
    right: Right,
    /// The accounts overlay was open at the last look.
    modal_open: bool,
    /// The centre should take the keyboard as soon as there is something to take it.
    want_focus: bool,
    /// A module's handle took the keyboard: `verify_focus` looks once the frame that carries it is drawn.
    check_focus: bool,
    /// The pending open/close decision of the right-hand panel.
    settle: Option<Task<()>>,
    /// A line of the shell's own after the link's status in the top bar, and the timer that takes it away.
    note: Option<SharedString>,
    note_timer: Option<Task<()>>,
    _subs: Vec<Subscription>,
    _bench: Option<Task<()>>,
}

impl FemmeApp {
    fn new(
        cfg: Config,
        rt: tokio::runtime::Handle,
        started: Option<Started>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let net = started.map(|s| {
            cx.new(|cx| {
                let mut net = Net::new(s.client, s.local, rt.clone(), s.enroll, cx);
                net.ssh = s.ssh;
                net
            })
        });
        let menu = cx.new(|cx| FemmeMenu::new(net.clone(), cx));
        let sidebar = cx.new(|cx| Sidebar::new(net.clone(), cx));
        // Before the first transcript: it watches the tile.
        let dock = dock::install(cx);
        let code = code_dock::install(
            net.clone()
                .map_or(crate::code::Wire::Nobody, crate::code::Wire::Net),
            cx,
        );
        let transcript = cx.new(|cx| Transcript::new(net.clone(), cx));
        let composer = cx.new(|cx| Composer::new(net.clone(), cx));
        let terminal = cx.new(|cx| TerminalPanel::new(net.clone(), cx));
        let files = cx.new(|cx| FilesPanel::new(net.clone(), cx));
        let subs_panel = cx.new(|cx| crate::subs::SubsPanel::new(net.clone(), cx));
        let speed = cx.new(|cx| crate::throughput::ThroughputPanel::new(net.clone(), cx));
        let accounts = cx.new(|cx| AccountsOverlay::new(net.clone(), cx));
        let prs = cx.new(|cx| PrsOverlay::new(net.clone(), cx));
        let picker = cx.new(|cx| Picker::new(net.clone(), cx));
        let btw = cx.new(|cx| btw::Btw::new(net.clone(), transcript.clone(), cx));
        composer.update(cx, |c, cx| c.set_btw(btw.clone(), cx));
        let diffs = cx.new(|cx| diffs::Diffs::new(transcript.clone(), cx));
        let wire = net.clone().map_or(Wire::Nobody, Wire::Net);
        let notes = cx.new(|cx| crate::notes::Notes::new(wire, window, cx));
        let tasks = cx.new(|cx| tasks::Tasks::new(net.clone(), cx));
        let google = crate::google::Source::pick(net.clone());
        let mail = cx.new(|cx| mail::Mail::new(google.clone(), cx));
        let calendar = cx.new(|cx| calendar::Calendar::new(google, cx));
        let apps = cx.new(|cx| apps::Apps::new(net.clone(), cx));
        // An app's own screen in the centre, and the hole the desk leaves for it.
        let hole = crate::ui::Hole::default();
        let screen = cx.new(|cx| AppScreen::new(net.clone(), hole.clone(), window, cx));
        composer.update(cx, |c, _| c.set_transcript(transcript.clone()));
        let (org, org_view) = org::install(net.clone(), &sidebar, &composer, cx);
        let board = cx.new(Board::new);
        let lightbox = crate::lightbox::Lightbox::install(cx);
        // Synthetic terminals exist for the benchmark only; the app itself has no mock.
        let panes: Vec<Entity<TerminalPane>> = (0..cfg.panes)
            .filter(|_| cfg.bench.is_some())
            .map(|i| {
                // Stagger the sources: independent terminals do not tick in the same instant, and
                // aligned ones would hide half the frames a real session draws.
                let phase = i as f32 / cfg.panes.max(1) as f32;
                cx.new(|cx| {
                    TerminalPane::new(i, cfg.mode(i), cfg.hz, cfg.seed + i as u64, phase, &rt, cx)
                })
            })
            .collect();
        #[cfg(feature = "bench")]
        let bench = cfg
            .bench
            .map(|secs| bench_task(secs, &cfg, &panes, window, cx));
        #[cfg(not(feature = "bench"))]
        let bench = None;

        let right_focus = cx.focus_handle();
        let mut subs = vec![
            cx.subscribe_in(&menu, window, |t, _, ev: &MenuEvent, window, cx| {
                t.on_menu(*ev, window, cx)
            }),
            cx.subscribe_in(&sidebar, window, |t, _, ev: &OpenSession, window, cx| {
                // Picking a session, even the one under it, leaves an app's screen.
                t.screen.update(cx, |s, cx| s.close(window, cx));
                t.org_view.update(cx, |v, cx| v.close(cx));
                t.open_session(ev.0, cx)
            }),
            // The column's width is the sidebar's to say: collapsing it resizes the frame.
            cx.subscribe(&sidebar, |_, _, _: &CollapsedChanged, cx| cx.notify()),
            cx.subscribe(&sidebar, |t, _, _: &AddProject, cx| {
                crate::usage::used("project picker", cx);
                t.picker.update(cx, |p, cx| p.open(cx));
                cx.notify();
            }),
            cx.subscribe_in(&picker, window, |t, _, _: &projects::Closed, window, cx| {
                t.land_focus(window, cx);
                cx.notify();
            }),
            cx.observe_in(&accounts, window, |t, _, window, cx| {
                t.accounts_changed(window, cx)
            }),
            // The card gives the keyboard back itself; when nobody had it, the centre takes it.
            cx.subscribe_in(&prs, window, |t, card, _: &prs::Closed, window, cx| {
                let card = card.focus_handle(cx);
                if window.focused(cx).is_none_or(|h| card.contains(&h, window)) {
                    t.land_focus(window, cx);
                }
                cx.notify();
            }),
            cx.subscribe_in(&board, window, |t, _, ev: &BoardEvent, window, cx| {
                t.on_board(ev, window, cx)
            }),
            cx.subscribe_in(&notes, window, |t, _, ev: &OpenChat, window, cx| {
                t.screen.update(cx, |s, cx| s.close(window, cx));
                t.org_view.update(cx, |v, cx| v.close(cx));
                t.open_session(ev.0, cx)
            }),
            cx.subscribe(&composer, |t, _, ev: &OpenWatched, cx| {
                t.open_session(ev.0, cx)
            }),
            cx.subscribe_in(&notes, window, |t, _, _: &NotesClosed, window, cx| {
                t.land_focus(window, cx)
            }),
            cx.subscribe_in(&apps, window, |t, _, ev: &apps::OpenScreen, window, cx| {
                t.open_screen(ev.0.clone(), window, cx)
            }),
            cx.subscribe_in(&screen, window, |t, _, ev: &ScreenEvent, window, cx| {
                t.on_screen(ev, window, cx)
            }),
            cx.observe(&screen, |_, _, cx| cx.notify()),
            cx.observe(&dock, |_, _, cx| cx.notify()),
            cx.observe(&code, |_, _, cx| cx.notify()),
            cx.subscribe_in(&code, window, |t, _, ev: &code_dock::Asks, window, cx| {
                t.on_code(ev, window, cx)
            }),
            cx.subscribe_in(&diffs, window, |t, _, _: &diffs::Pressed, window, cx| {
                t.toggle_code(window, cx)
            }),
            cx.observe_in(&terminal, window, |t, _, window, cx| {
                t.terminal_changed(window, cx)
            }),
            // Clicking away from the panel, or F6, leaves it open until the pointer is gone too.
            cx.on_focus_out(&right_focus, window, |t, _, window, cx| {
                t.poke(CLOSE_AFTER, window, cx)
            }),
            // The transcript's box shows when it has the keyboard.
            cx.on_focus_in(&transcript.focus_handle(cx), window, |_, _, cx| cx.notify()),
            cx.on_focus_out(&transcript.focus_handle(cx), window, |_, _, _, cx| {
                cx.notify()
            }),
        ];
        if let Some(net) = &net {
            crate::usage::install(net, cx);
            subs.push(cx.observe_in(net, window, |t, _, window, cx| t.sync(window, cx)));
            subs.push(cx.subscribe(net, |t, net, ev: &ClientEvent, cx| {
                t.on_client_event(&net, ev, cx)
            }));
            // A window nobody looks at needs the daemon's attention less often.
            subs.push(cx.observe_window_activation(window, |t, window, cx| {
                if let Some(net) = &t.net {
                    net.read(cx).set_background(!window.is_window_active());
                }
            }));
        }
        subs.extend(org::subscribe(&org, &org_view, &sidebar, window, cx));
        let (eyecare, eye_subs) = EyeCare::new(&menu, window, cx);
        subs.extend(eye_subs);
        let dictation = cx.new(crate::dictation::Dictation::new);
        composer.update(cx, |c, _| c.set_dictation(dictation.clone()));
        org_view.update(cx, |v, _| v.set_dictation(dictation.clone()));
        let dictation_row = {
            let menu = menu.clone();
            move |d: &Entity<crate::dictation::Dictation>, cx: &mut App| {
                let row = crate::menu::Toggle {
                    on: d.read(cx).is_on(),
                    trouble: d.read(cx).trouble().map(str::to_owned),
                };
                let now = d.read(cx).now().map(str::to_owned);
                menu.update(cx, |m, cx| m.set_dictation(row, now, cx));
            }
        };
        dictation_row(&dictation, cx);
        subs.push(cx.observe(&dictation, move |_, d, cx| dictation_row(&d, cx)));
        let meeting = cx.new(|cx| crate::meeting::Meeting::new(net.clone(), cx));
        let pushes = cx.new(|cx| pushes::Pushes::new(net.clone(), window, cx));
        let meetings_row = {
            let menu = menu.clone();
            move |m: &Entity<crate::meeting::Meeting>, cx: &mut App| {
                let row = crate::menu::Toggle {
                    on: m.read(cx).always(),
                    trouble: None,
                };
                menu.update(cx, |m, cx| m.set_meetings(row, cx));
            }
        };
        meetings_row(&meeting, cx);
        subs.push(cx.observe(&meeting, move |_, m, cx| meetings_row(&m, cx)));
        subs.push(cx.subscribe_in(
            &meeting,
            window,
            |t, _, ev: &crate::meeting::Opened, window, cx| {
                t.screen.update(cx, |s, cx| s.close(window, cx));
                t.org_view.update(cx, |v, cx| v.close(cx));
                t.open_session(ev.0, cx)
            },
        ));
        let local_models = cx.new(crate::local_models::LocalModels::new);
        let local_models_row = {
            let menu = menu.clone();
            move |m: &Entity<crate::local_models::LocalModels>, cx: &mut App| {
                let row = crate::menu::Toggle {
                    on: m.read(cx).is_on(),
                    trouble: m.read(cx).trouble().map(str::to_owned),
                };
                menu.update(cx, |menu, cx| menu.set_local_models(row, cx));
            }
        };
        local_models_row(&local_models, cx);
        subs.push(cx.observe(&local_models, move |_, m, cx| local_models_row(&m, cx)));
        let shown = net.as_ref().map_or_else(Shown::no_daemon, |n| {
            let net = n.read(cx);
            Shown::of(&net.model, note_of(net))
        });
        Self {
            dots: DotGrid::new(window.scale_factor(), hole, cx),
            focus: cx.focus_handle(),
            centre_focus: cx.focus_handle(),
            right_focus,
            cfg,
            net,
            menu,
            sidebar,
            transcript,
            composer,
            terminal,
            files,
            subs: subs_panel,
            speed,
            accounts,
            prs,
            picker,
            btw,
            diffs,
            notes,
            tasks,
            mail,
            calendar,
            apps,
            screen,
            org,
            org_view,
            org_ui: org::OrgUi::default(),
            board,
            lightbox,
            dock,
            code,
            following: None,
            code_fold: None,
            eyecare,
            dictation,
            meeting,
            pushes,
            local_models,
            splits: Vec::new(),
            panes,
            shown,
            right: Right::new(),
            modal_open: false,
            want_focus: false,
            check_focus: false,
            settle: None,
            note: None,
            note_timer: None,
            _subs: subs,
            _bench: bench,
        }
    }

    /// A connection is up, the first or a later one: `open_at_start` picks or creates the session to
    /// show. It decides once, and does nothing more unless a try that found nothing to show or to
    /// start is asked again. The menu also checks the box's commit: a deploy restarts femmed, so the
    /// reconnect after a merge is when a new commit is there, and the updater starts at once.
    fn on_client_event(&mut self, net: &Entity<Net>, ev: &ClientEvent, cx: &mut Context<Self>) {
        if matches!(ev.0, Event::Connected { .. }) {
            crate::code::names::connected(ev.1, cx);
        }
        if matches!((&ev.0, ev.1), (Event::Connected { .. }, BoxId::Remote)) {
            session::open_at_start(net, cx);
            self.menu.update(cx, |m, cx| m.check_updates(cx));
            self.pushes.update(cx, |p, cx| p.connected(cx));
            cx.notify();
        }
    }

    /// Brings the modules in line with the session the daemon's state says is current, and tells
    /// the keyboard where to go when it changed.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = match &self.net {
            Some(net) => {
                let net = net.read(cx);
                self.shown.after(&net.model, note_of(net))
            }
            None => Shown::no_daemon(),
        };
        let mut new_session = false;
        if shown != self.shown {
            let old = std::mem::replace(&mut self.shown, shown);
            let (sid, cwd, transcript) = (
                self.shown.sid,
                self.shown.cwd.clone(),
                self.shown.transcript(),
            );
            // The same session changed its centre (a chat handed to its terminal, or back): the
            // keyboard follows it to the new one as soon as that has somewhere to type.
            if old.sid == sid
                && std::mem::discriminant(&old.centre) != std::mem::discriminant(&self.shown.centre)
            {
                self.want_focus = true;
            }
            if old.sid != sid {
                // Another session was asked for: an app's screen gives the centre back to it.
                self.screen.update(cx, |s, cx| s.close(window, cx));
                self.leave_org_for(sid, cx);
                self.sidebar.update(cx, |s, cx| s.set_selected(sid, cx));
                self.terminal.update(cx, |t, cx| t.set_session(sid, cx));
                new_session = sid.is_some();
            }
            if old.transcript() != transcript {
                self.transcript
                    .update(cx, |t, cx| t.set_session(transcript, cx));
                self.composer
                    .update(cx, |c, cx| c.set_session(transcript, cx));
            }
            if old.sid != sid || old.cwd != cwd {
                self.files.update(cx, |f, cx| f.set_session(sid, &cwd, cx));
            }
        }
        self.prune_splits(cx);
        // The agent on show is in a turn: the person waits, a calm moment for eye care.
        let working = self.net.as_ref().is_some_and(|n| {
            n.read(cx)
                .model
                .current_session()
                .is_some_and(|s| s.status == femme_proto::state::SessionStatus::Working)
        });
        self.eyecare.set_waiting(working, cx);
        if new_session {
            self.land_focus(window, cx);
        } else if self.want_focus {
            self.focus_centre(window, cx);
        }
        cx.notify();
    }

    /// The terminal panel attached or dropped a pane: the centre may have its pane now.
    fn terminal_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.want_focus {
            self.focus_centre(window, cx);
        }
        cx.notify();
    }

    /// The keyboard goes to the composer, or to the terminal that fills the centre. False when the
    /// centre has nothing to type into yet (a card, a terminal that is not attached): `want_focus`
    /// stays set, and the panel's next change retries.
    fn focus_centre(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let handle = match self.centre_now(cx) {
            Centre::App(_) => Some(self.screen.focus_handle(cx)),
            Centre::Org => Some(self.org_view.focus_handle(cx)),
            Centre::Transcript(_) => Some(self.composer.focus_handle(cx)),
            Centre::Terminal(sid) => self
                .terminal
                .read(cx)
                .main_pane(sid)
                .map(|pane| pane.focus_handle(cx)),
            Centre::Card(_) => None,
        };
        let Some(handle) = handle else {
            return false;
        };
        window.focus(&handle, cx);
        self.want_focus = false;
        self.check_focus = true;
        true
    }

    /// Called from `render`. A handle that no element carries leaves the keyboard on nothing, and then
    /// every key of the shell (ctrl-shift-b, F6, ...) is dead until a click. So when a module's
    /// handle has just taken the keyboard, look once the frame that should carry it is out: if the
    /// shell does not contain the focus, the centre's own stop takes it back.
    fn verify_focus(&mut self, window: &mut Window) {
        if !std::mem::take(&mut self.check_focus) {
            return;
        }
        let (root, centre) = (self.focus.clone(), self.centre_focus.clone());
        window.on_next_frame(move |window, cx| {
            if !root.contains_focused(window, cx) {
                window.focus(&centre, cx);
            }
        });
    }

    /// The keyboard lost its owner (a panel closed, a session changed): the centre takes it. A centre
    /// with nothing to type into gets its region handle, because a focused handle that is not drawn
    /// leaves every key of the shell (ctrl-shift-b, F6, ...) without its context.
    fn land_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.want_focus = true;
        if !self.focus_centre(window, cx) {
            window.focus(&self.centre_focus, cx);
        }
    }

    /// A click that nothing inside claimed: gpui would hand the keyboard to this root, which types
    /// nowhere (the composer's caret would vanish when the user clicks the menu). The keyboard stays
    /// where it was; when it was nowhere, the centre takes it.
    fn chrome_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.prevent_default();
        if !self.focus.contains_focused(window, cx) {
            self.land_focus(window, cx);
        }
    }

    /// The notes panel shows the notes of what the centre does: a chat, or a pair as a whole.
    fn notes_follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = match self.org_view.read(cx).pair() {
            Some(person) => Some(Place::Scope(format!("org:{person}"))),
            None => self.shown.sid.map(Place::Chat),
        };
        self.notes.update(cx, |n, cx| n.on_show(here, window, cx));
    }

    /// The sidebar's click: show that session.
    fn open_session(&mut self, sid: femme_proto::Sid, cx: &mut Context<Self>) {
        if let Some(net) = &self.net {
            net.update(cx, |n, cx| n.set_current(Some(sid), cx));
        }
    }

    fn on_menu(&mut self, ev: MenuEvent, _: &mut Window, cx: &mut Context<Self>) {
        match ev {
            MenuEvent::PullRequests => {
                self.prs.update(cx, |p, cx| p.open(cx));
                crate::usage::used("pull requests card", cx);
                cx.notify();
            }
            MenuEvent::Accounts => {
                self.accounts.update(cx, |a, cx| a.open(cx));
                crate::usage::used("accounts card", cx);
                cx.notify();
            }
            MenuEvent::Reconnect => {
                if let Some(net) = &self.net {
                    net.read(cx).reconnect();
                }
                crate::usage::used("reconnect", cx);
            }
            MenuEvent::ToggleBlink => {
                self.eyecare.toggle_blink(cx);
                let on = self.eyecare.blink.read(cx).is_on();
                crate::usage::switched(on, "eye care: on", "eye care: off", cx);
            }
            MenuEvent::ToggleWarmth => {
                self.eyecare.toggle_warmth(cx);
                let on = self.eyecare.warmth.read(cx).is_on();
                crate::usage::switched(on, "screen warmth: on", "screen warmth: off", cx);
            }
            MenuEvent::ToggleDictation => {
                let on = !self.dictation.read(cx).is_on();
                self.dictation.update(cx, |d, cx| d.set_on(on, cx));
                crate::usage::switched(on, "dictation: on", "dictation: off", cx);
            }
            MenuEvent::ToggleMeetings => {
                let on = !self.meeting.read(cx).always();
                self.meeting.update(cx, |m, cx| m.set_always(on, cx));
            }
            MenuEvent::ToggleLocalModels => {
                let on = !self.local_models.read(cx).is_on();
                self.local_models.update(cx, |m, cx| m.set_on(on, cx));
                crate::usage::switched(on, "local models: on", "local models: off", cx);
            }
            MenuEvent::Quit => cx.quit(),
            // The menu says what the timer will do by itself.
            MenuEvent::CheckUpdates => crate::usage::used("check for updates", cx),
        }
    }

    /// The accounts card opened or closed. It takes the keyboard when it opens (and remembers who had
    /// it) and gives it back when the user dismisses it; when nobody had it, the centre takes it.
    fn accounts_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let alert = self.accounts.read(cx).sign_in_bad();
        self.menu
            .update(cx, |m, cx| m.set_accounts_alert(alert, cx));
        let open = self.accounts.read(cx).is_open();
        if open != self.modal_open {
            self.modal_open = open;
            let card = self.accounts.focus_handle(cx);
            if !open && window.focused(cx).is_none_or(|h| card.contains(&h, window)) {
                self.land_focus(window, cx);
            }
            cx.notify();
        }
    }

    /// mod+shift+d and the strip's button: the board opens (it takes the keyboard), or closes the way
    /// escape does when it is showing (the keyboard goes back to whoever had it).
    fn toggle_board(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let opening = !self.board.read(cx).is_open();
        self.board.update(cx, |board, cx| {
            if opening {
                board.open(cx)
            } else {
                board.dismiss(window, cx)
            }
        });
        if opening {
            crate::usage::used("drawing board", cx);
        }
        cx.notify();
    }

    /// The board's say. A picture goes to the composer of the session on show; with no composer to take
    /// it (a shell, no session) the board opens again, drawing and all, and the top bar says why.
    fn on_board(&mut self, ev: &BoardEvent, window: &mut Window, cx: &mut Context<Self>) {
        let pair = self.org_view.read(cx).message_box().cloned();
        match ev {
            BoardEvent::Send { name, png } if pair.is_some() => {
                let (name, png) = (name.clone(), png.clone());
                if let Some(composer) = pair {
                    composer.update(cx, |c, cx| c.add_attachment(name, png, cx));
                }
            }
            // The `Closed` that follows brings the keyboard to the composer, to type the message.
            BoardEvent::Send { name, png } if self.shown.takes_diagram() => {
                let (name, png) = (name.clone(), png.clone());
                self.composer
                    .update(cx, |c, cx| c.add_attachment(name, png, cx));
            }
            BoardEvent::Send { .. } => {
                self.board.update(cx, |board, cx| board.open(cx));
                self.say(DIAGRAM_NEEDS_AGENT, cx);
            }
            BoardEvent::Closed => self.board_closed(window, cx),
        }
    }

    /// The board closed. When it was dismissed (escape, `‹`, a click outside, the chord) it gave the
    /// keyboard back to whoever had it (make sure that one is still drawn); a send leaves it on the
    /// board, and then the centre takes it.
    fn board_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Opened again by a send that had nowhere to go: this `Closed` is already stale.
        if self.board.read(cx).is_open() {
            return;
        }
        let board = self.board.focus_handle(cx);
        if window
            .focused(cx)
            .is_none_or(|h| board.contains(&h, window))
        {
            self.land_focus(window, cx);
        } else {
            self.check_focus = true;
        }
        cx.notify();
    }

    /// Says `note` in the top bar for a few seconds.
    fn say(&mut self, note: &str, cx: &mut Context<Self>) {
        self.note = Some(note.to_owned().into());
        self.note_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTE_FOR).await;
            this.update(cx, |t, cx| {
                t.note = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// mod+shift+b: the sessions column collapses to its strip of dots, or expands again.
    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        crate::usage::used("sidebar: fold or unfold", cx);
        self.sidebar.update(cx, |s, cx| {
            let collapsed = s.collapsed();
            s.set_collapsed(!collapsed, cx)
        });
    }

    /// F6 and shift+F6: sidebar, the transcript (when the centre has one), the composer or terminal,
    /// the right-hand panel (which the cycle opens).
    fn focus_cycle(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let transcript = matches!(self.centre_now(cx), Centre::Transcript(_));
        let at = if self.sidebar.focus_handle(cx).contains_focused(window, cx) {
            Some(Stop::Sidebar)
        } else if self.right.open().is_some() && self.right_focus.contains_focused(window, cx) {
            Some(Stop::Right)
        } else if transcript
            && self
                .transcript
                .focus_handle(cx)
                .contains_focused(window, cx)
        {
            Some(Stop::Transcript)
        } else if self.centre_focus.contains_focused(window, cx) {
            Some(Stop::Centre)
        } else {
            None
        };
        self.want_focus = false;
        match next_stop(at, back, transcript) {
            Stop::Sidebar => window.focus(&self.sidebar.focus_handle(cx), cx),
            Stop::Transcript => window.focus(&self.transcript.focus_handle(cx), cx),
            Stop::Centre => {
                if !self.focus_centre(window, cx) {
                    window.focus(&self.centre_focus, cx);
                }
            }
            Stop::Right => {
                let tab = self.right.open().unwrap_or(self.right.last());
                self.open_right(tab, true, window, cx);
            }
        }
        cx.notify();
    }

    /// The top bar: the `femme` menu, the link's status, and the camera's eye while it is on.
    fn top_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (status, tip): (String, String) = match &self.net {
            Some(net) => status_of(net.read(cx)),
            None => ("no daemon configured".into(), "no daemon configured".into()),
        };
        let note = self.note.as_deref();
        let (status, tip): (SharedString, SharedString) = (
            with_note(&status, note).into(),
            with_note(&tip, note).into(),
        );
        ruled(
            div()
                .flex_none()
                .h(TOP_BAR_H)
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(8.))
                .bg(surface()),
        )
        .child(
            div()
                .flex_none()
                .h_full()
                .flex()
                .items_center()
                .child(self.menu.clone()),
        )
        .child(
            ui::meta(status)
                .id("status")
                .flex_1()
                .min_w_0()
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
        )
        .child(div().flex_none().child(self.pushes.clone()))
        .child(self.meeting.clone())
        .children(self.eyecare.indicator(cx))
    }

    /// A paper card in the middle of the centre: why there is no session to show.
    fn card_view(title: &str, detail: &str) -> AnyElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(16.))
            .child(
                ui::card()
                    .max_w(px(560.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .font_family(FONT_PIXEL)
                            .text_size(px(26.))
                            .line_height(relative(1.))
                            .child(title.to_owned()),
                    )
                    .when(!detail.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(14.))
                                .text_color(muted())
                                .child(detail.to_owned()),
                        )
                    }),
            )
            .into_any_element()
    }

    /// The centre: a transcript over its composer, a terminal, or a card.
    fn centre(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        // The benchmark's synthetic terminals, side by side.
        if !self.panes.is_empty() {
            return div()
                .size_full()
                .flex()
                .gap(GUTTER)
                .children(self.panes.iter().map(|p| {
                    ruled(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .bg(surface())
                            .pl(px(8.))
                            .pr(px(4.))
                            .py(px(6.)),
                    )
                    .child(p.clone())
                }))
                .into_any_element();
        }
        let first = self.centre_body(window, cx);
        let first = self.shifted(first, window);
        // The org has the whole centre, and takes a dropped chat itself.
        if self.centre_now(cx) == Centre::Org {
            return first;
        }
        let grid = self.tiled(first, cx);
        self.beside(grid, cx)
    }

    /// The centre: a transcript over its composer, a terminal, or a card.
    fn centre_body(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let full = StyleRefinement::default().size_full();
        match &self.centre_now(cx) {
            // No fill of its own: the screen leaves its rectangle unpainted for the app.
            Centre::App(_) => ruled(div().size_full().overflow_hidden())
                .child(self.screen.clone())
                .into_any_element(),
            // No box of its own: the people stand on the desk.
            Centre::Org => self.org_view.clone().into_any_element(),
            Centre::Transcript(sid) => {
                let (strip, corner) = match self.org_corner(*sid, window, cx) {
                    Some(org::Corner::Above(strip)) => (Some(strip), None),
                    Some(org::Corner::Over(head)) => (None, Some(head)),
                    None => (None, None),
                };
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .gap(GUTTER)
                    // Esc from the composer: the selected text of the transcript goes first, then back
                    // from a subagent's thread; only on the main thread with nothing selected does it
                    // go on to the composer, which interrupts the session.
                    .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                        if select::clear(window, cx)
                            || this.transcript.update(cx, |t, cx| t.back(cx))
                        {
                            cx.stop_propagation();
                        }
                    }))
                    // ctrl-c from the composer: the composer's own selection is its to copy; without
                    // one it would take the key and copy nothing, so the transcript's text is copied here.
                    .capture_action(cx.listener(|_, _: &CopyAction, window, cx| {
                        if select::on_copy(window, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .children(strip)
                    .child(
                        // The box says when the transcript has the keyboard (F6): it takes PageUp and co.
                        ruled(
                            div()
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .bg(surface())
                                .overflow_hidden(),
                        )
                        .when(
                            self.transcript
                                .focus_handle(cx)
                                .contains_focused(window, cx),
                            |d| d.border_color(neon()),
                        )
                        .child(self.transcript.clone().cached(full))
                        .children(corner),
                    )
                    .children(self.org_offer(*sid, cx))
                    // The composer sizes itself and draws its own box.
                    .child(div().flex_none().child(self.composer.clone()))
                    .into_any_element()
            }
            Centre::Terminal(sid) => ruled(div().size_full().bg(surface()).overflow_hidden())
                .child(match self.terminal.read(cx).main_pane(*sid) {
                    Some(pane) => div()
                        .size_full()
                        .pl(px(8.))
                        .pr(px(4.))
                        .py(px(6.))
                        .child(pane)
                        .into_any_element(),
                    None => Self::card_view("starting…", "attaching to the session's terminal"),
                })
                .into_any_element(),
            Centre::Card(card) => ruled(div().size_full().bg(surface()))
                .child(Self::card_view(card.title(), &card.detail()))
                .into_any_element(),
        }
    }
}

impl Render for FemmeApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::bench::probe::frame();
        self.verify_focus(window);
        self.org_tick(cx);
        self.org_away(window, cx);
        self.say_what_shows(cx);
        self.notes_follow(window, cx);
        let viewport = f32::from(window.viewport_size().width);
        self.right.fit(viewport);
        self.lay_out_dock(viewport, window, cx);
        let right = motion::appear("right-panel", self.right.open().is_some(), window, cx);
        // The benchmark's `--full-height`: the synthetic terminals alone, no frame.
        if self.cfg.full_height && !self.panes.is_empty() {
            return div()
                .id("femme")
                .size_full()
                .p(GUTTER)
                .bg(surface())
                .text_color(ink())
                .child(self.centre(window, cx))
                .into_any_element();
        }
        // The sidebar draws its own box and says how wide it is; a cached view lays out as the style
        // it is given alone.
        let column = StyleRefinement::default()
            .h_full()
            // Collapsing and expanding slide the column over 160 ms; the frame follows it each frame.
            .w(motion::slide(
                "sidebar-w",
                self.sidebar.read(cx).width(),
                window,
                cx,
            ));
        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .gap(GUTTER)
            .child(self.sidebar.clone().cached(column))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .track_focus(&self.centre_focus)
                    .child(self.centre(window, cx))
                    // Each card is its own layer (scrim, focus, escape): it only needs a positioned
                    // parent. Always mounted: closed, it draws nothing, and it fades itself out.
                    .child(self.accounts.clone())
                    .child(self.prs.clone())
                    .child(self.picker.clone()),
            )
            .child(div().flex_none().h_full().child(self.strip(cx)));
        // The board has the keyboard while it is open: the shell's own chords are off then.
        let context = if self.board.read(cx).is_open() {
            "FemmeBoard"
        } else {
            "Femme"
        };
        div()
            .id("femme")
            .key_context(context)
            .track_focus(&self.focus)
            // Signs of the person, for eye care: it lets the camera go when nobody is in view.
            .on_mouse_move(cx.listener(|t, _, _, cx| t.eyecare.stir(cx)))
            .capture_key_down(cx.listener(|t, _, _, cx| t.eyecare.stir(cx)))
            .capture_key_down({
                let pushes = self.pushes.clone();
                move |_, _, cx| pushes.update(cx, |p, cx| p.touched(cx))
            })
            .child(pushes::pointer(&self.pushes))
            .on_any_mouse_down(cx.listener(|t, _, window, cx| t.chrome_click(window, cx)))
            .on_action(cx.listener(|t, _: &ToggleSidebar, _, cx| t.toggle_sidebar(cx)))
            .on_action(cx.listener(|t, _: &ToggleCode, window, cx| t.toggle_code(window, cx)))
            // Ctrl+B of Claude's TUI: every task the turn waits for goes to the background
            .on_action(cx.listener(|t, _: &BackgroundAll, _, cx| {
                t.transcript.update(cx, |tr, cx| tr.background(None, cx));
            }))
            .on_action(
                cx.listener(|t, _: &ToggleTerminal, window, cx| t.toggle_terminal(window, cx)),
            )
            .on_action(cx.listener(|t, _: &CloseRight, window, cx| t.close_right(window, cx)))
            .on_action(cx.listener(|t, _: &FocusNext, window, cx| t.focus_cycle(false, window, cx)))
            .on_action(cx.listener(|t, _: &FocusPrev, window, cx| t.focus_cycle(true, window, cx)))
            .on_action(cx.listener(|t, _: &ToggleBoard, window, cx| t.toggle_board(window, cx)))
            .on_action(cx.listener(|t, _: &ToggleOrg, window, cx| t.toggle_org(window, cx)))
            .on_action(cx.listener(|t, _: &TalkLeft, _, cx| t.turn_switch(0, cx)))
            .on_action(cx.listener(|t, _: &TalkBoth, _, cx| t.turn_switch(1, cx)))
            .on_action(cx.listener(|t, _: &TalkRight, _, cx| t.turn_switch(2, cx)))
            .on_key_down(cx.listener(Self::org_key))
            .size_full()
            .relative()
            .font_family(FONT_UI)
            .text_size(BODY_SIZE)
            .line_height(relative(1.4))
            .text_color(ink())
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .child(self.dots.clone()),
            )
            // Reversed, so the top bar is the last child: it paints over the body, and what the
            // menu opens below it stays on top.
            .child(
                div()
                    .size_full()
                    .flex()
                    .flex_col_reverse()
                    .gap(GUTTER)
                    .p(GUTTER)
                    .child(body)
                    .child(self.top_bar(cx)),
            )
            // Drawn while it leaves too: the last tab fades out on its way back to the edge.
            .when_some(right, |d, a| {
                let tab = self.right.open().unwrap_or(self.right.last());
                d.child(self.right_panel(tab, a, cx))
            })
            // Last, so that it paints over everything: the board's layer is as big as the window (and
            // empty while the board is closed).
            .child(self.board.clone())
            .child(self.lightbox.clone())
            // Eye care's heart flies over everything; only its card's buttons take input.
            .child(self.eyecare.heart.clone())
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_repeat_over_the_panes() {
        let cfg = Config {
            panes: 5,
            modes: vec![SourceKind::Fire, SourceKind::Cat],
            ..Config::default()
        };
        assert_eq!(cfg.mode_label(), "fire,cat,fire,cat,fire");
        assert_eq!(cfg.mode(3), SourceKind::Cat);
    }

    #[test]
    fn the_default_config_has_no_daemon_and_no_benchmark() {
        let cfg = Config::default();
        assert!(cfg.connect.is_none() && cfg.bench.is_none());
        assert!(!cfg.modes.is_empty());
    }
}
