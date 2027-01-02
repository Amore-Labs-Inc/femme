//! FEMME desktop client: a gpui app that shows a daemon's sessions (transcript and composer, or a
//! terminal, with files and terminals in a right-hand panel and a drawing board that sends a diagram
//! to Claude), plus a frame-time benchmark on synthetic panes. See `desktop/README.md` and
//! `docs/desktop-ui.md`.

#![warn(missing_docs)]

pub mod accounts;
pub mod app;
pub mod appscreen;
pub mod bench;
pub mod board;
pub(crate) mod code;
pub mod composer;
pub mod connect;
pub mod display;
pub mod dictation;
pub mod eyecare;
pub mod files;
pub mod frame;
pub mod google;
pub mod lightbox;
pub mod local_models;
pub mod meeting;
pub mod menu;
pub mod motion;
pub mod net;
pub mod notes;
pub mod org;
pub mod picture;
pub mod power;
pub mod projects;
pub mod prs;
pub(crate) mod reader;
pub mod rng;
pub mod session;
pub mod sidebar;
pub mod subs;
pub mod throughput;
pub mod terminal;
pub mod theme;
pub mod usage;
pub mod transcript;
pub mod ui;
pub mod video;
pub mod viewer;
pub mod zoom;

use anyhow::Context as _;

/// Starts the app (or the benchmark when `cfg.bench` is set, in a `bench` build) and blocks until the
/// window closes.
///
/// A two-worker tokio runtime runs the benchmark's synthetic terminals, and the daemon's client when
/// `cfg.connect` names one, off the UI thread. Without a daemon the window shows its frame with
/// "no daemon configured" and nothing in it.
pub fn run(cfg: app::Config) -> anyhow::Result<()> {
    anyhow::ensure!(
        cfg.bench.is_none() || cfg!(feature = "bench"),
        "--bench needs a build with the `bench` feature: cargo build --release --features bench"
    );
    anyhow::ensure!(
        cfg.bench.is_none() || cfg.connect.is_none(),
        "--bench measures the synthetic panes: leave --daemon and --ssh out"
    );
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("femme-side")
        // The client needs sockets (QUIC) and child processes (ssh) as well as timers.
        .enable_all()
        .build()
        .context("start the side tokio runtime")?;
    let handle = rt.handle().clone();
    // The client dials from here on, while the window opens.
    let mut started = cfg
        .connect
        .as_ref()
        .map(|c| {
            let _in_rt = handle.enter();
            net::start(c)
        })
        .transpose()?;
    // `femmed local`, if this app started it: stopped when the app quits (on macOS quitting ends
    // the process, so not after `run` returns).
    let mut local_daemon = started.as_mut().and_then(|s| s.daemon.take());
    gpui_platform::application().run(move |cx| {
        gpui_component::init(cx);
        theme::apply(cx);
        app::bind_keys(cx);
        cx.on_app_quit(move |_| {
            drop(local_daemon.take());
            async {}
        })
        .detach();
        #[cfg(unix)]
        quit_on_signals(&handle, cx);
        app::open(cfg, handle, started, cx);
    });
    drop(rt);
    Ok(())
}

/// A polite kill (SIGTERM, Ctrl-C in the terminal it was started from, that terminal closing)
/// quits the app as the menu's Quit does, so what is undone at the end is undone then too: the
/// screen's tint (`eyecare::warmth`), the local daemon. A second signal ends the process at once,
/// in case the quit hangs.
#[cfg(unix)]
fn quit_on_signals(handle: &tokio::runtime::Handle, cx: &mut gpui::App) {
    use tokio::signal::unix::{signal, SignalKind};
    let (tx, rx) = tokio::sync::oneshot::channel();
    handle.spawn(async move {
        let kinds = [
            SignalKind::terminate(),
            SignalKind::interrupt(),
            SignalKind::hangup(),
        ];
        let (told, mut any) = tokio::sync::mpsc::channel(2);
        for kind in kinds {
            let Ok(mut stream) = signal(kind) else { return };
            let told = told.clone();
            tokio::spawn(async move {
                while stream.recv().await.is_some() && told.send(()).await.is_ok() {}
            });
        }
        drop(told);
        if any.recv().await.is_some() {
            let _ = tx.send(());
        }
        if any.recv().await.is_some() {
            std::process::exit(1);
        }
    });
    cx.spawn(async move |cx| {
        if rx.await.is_ok() {
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}
