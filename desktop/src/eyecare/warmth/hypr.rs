//! The screen's colour temperature through Hyprland's `hyprsunset`, driven with
//! `hyprctl hyprsunset temperature <K>` and `hyprctl hyprsunset identity` (no tint at all).
//!
//! hyprsunset is often installed but not running; hyprctl then prints `Couldn't connect to
//! …/.hyprsunset.sock`. On the first such failure the daemon is started the way Omarchy starts it
//! (`uwsm-app -- hyprsunset`, else plain `hyprsunset`), detached so it outlives FEMME, and the call
//! is tried again every [`RETRY_EVERY`] for up to [`RETRY_FOR`].
//!
//! The commands go through [`Shell`], the smallest seam that lets the tests check the sequence of
//! calls without a real hyprctl.
// ponytail: Hyprland only (hyprsunset); add wlr-gamma-control or GNOME when FEMME runs elsewhere

use std::process::{Command, Stdio};
use std::time::Duration;

use super::DAY_K;

/// How often a call is tried again after the daemon was started.
pub const RETRY_EVERY: Duration = Duration::from_millis(200);
/// How long the daemon gets to come up.
pub const RETRY_FOR: Duration = Duration::from_secs(3);

/// What the person is told when there is no way to tint the screen.
pub const NEEDS: &str = "needs hyprsunset (Hyprland)";

/// How a hyprctl call went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    /// The daemon took it.
    Done,
    /// hyprctl ran but nobody listened (no hyprsunset, no Hyprland), or it failed.
    Refused,
    /// There is no hyprctl to run.
    Missing,
}

/// The outside world, as the warmth backend sees it.
pub trait Shell {
    /// Runs `hyprctl <args>`.
    fn hyprctl(&mut self, args: &[&str]) -> Reply;
    /// Starts the hyprsunset daemon, detached; whether it worked is seen in the next call.
    fn start_daemon(&mut self);
    /// Waits `d` (a test's shell only counts).
    fn pause(&mut self, d: Duration);
}

/// The hyprctl arguments that set `kelvin`: identity at or above [`DAY_K`], so a white screen is
/// really untouched.
pub fn args(kelvin: u32) -> Vec<String> {
    if kelvin >= DAY_K {
        vec!["hyprsunset".into(), "identity".into()]
    } else {
        vec![
            "hyprsunset".into(),
            "temperature".into(),
            kelvin.to_string(),
        ]
    }
}

/// Sets the screen to `kelvin`. `started` says the daemon was already started once by this switch:
/// a second refusal after that is a failure, not a reason to start it again.
pub fn set(sh: &mut dyn Shell, kelvin: u32, started: &mut bool) -> Result<(), String> {
    let args = args(kelvin);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match sh.hyprctl(&args) {
        Reply::Done => return Ok(()),
        Reply::Missing => return Err(format!("{NEEDS}: no hyprctl")),
        Reply::Refused if *started => return Err(NEEDS.into()),
        Reply::Refused => {}
    }
    *started = true;
    sh.start_daemon();
    let tries = (RETRY_FOR.as_millis() / RETRY_EVERY.as_millis()) as u32;
    for _ in 0..tries {
        sh.pause(RETRY_EVERY);
        if sh.hyprctl(&args) == Reply::Done {
            return Ok(());
        }
    }
    Err(NEEDS.into())
}

/// Whether hyprctl's words say nobody took the call, whatever its exit status.
fn refused(output: &str) -> bool {
    output.contains("Couldn't connect") || output.contains("not set")
}

/// Whether `name` is an executable file in a directory of `PATH`.
fn on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
}

/// The real thing: processes, and sleeps on the calling (background) thread.
pub struct System;

impl Shell for System {
    fn hyprctl(&mut self, args: &[&str]) -> Reply {
        let out = Command::new("hyprctl")
            .args(args)
            .stdin(Stdio::null())
            .output();
        match out {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Reply::Missing,
            Err(_) => Reply::Refused,
            Ok(out) => {
                let text = format!(
                    "{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                if out.status.success() && !refused(&text) {
                    Reply::Done
                } else {
                    Reply::Refused
                }
            }
        }
    }

    fn start_daemon(&mut self) {
        use std::os::unix::process::CommandExt as _;
        let mut cmd = if on_path("uwsm-app") {
            let mut c = Command::new("uwsm-app");
            c.args(["--", "hyprsunset"]);
            c
        } else {
            Command::new("hyprsunset")
        };
        // Its own process group and no pipes to FEMME: it keeps running when FEMME quits.
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        if let Ok(mut child) = cmd.spawn() {
            // Reaped when it ends, so an early exit leaves no zombie behind.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }

    fn pause(&mut self, d: Duration) {
        std::thread::sleep(d);
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A shell that refuses the first `refusals` calls (or has no hyprctl at all) and writes down
    /// everything asked of it.
    #[derive(Default)]
    pub struct Fake {
        pub refusals: usize,
        pub missing: bool,
        pub log: Vec<String>,
    }

    impl Shell for Fake {
        fn hyprctl(&mut self, args: &[&str]) -> Reply {
            self.log.push(args.join(" "));
            if self.missing {
                Reply::Missing
            } else if self.refusals > 0 {
                self.refusals -= 1;
                Reply::Refused
            } else {
                Reply::Done
            }
        }
        fn start_daemon(&mut self) {
            self.log.push("start".into());
        }
        fn pause(&mut self, d: Duration) {
            self.log.push(format!("wait {}", d.as_millis()));
        }
    }

    #[test]
    fn white_is_identity_and_anything_warmer_a_temperature() {
        assert_eq!(args(6500), ["hyprsunset", "identity"]);
        assert_eq!(args(7000), ["hyprsunset", "identity"]);
        assert_eq!(args(2700), ["hyprsunset", "temperature", "2700"]);
        assert_eq!(args(6499), ["hyprsunset", "temperature", "6499"]);
    }

    #[test]
    fn a_running_daemon_takes_one_call() {
        let mut sh = Fake::default();
        let mut started = false;
        assert_eq!(set(&mut sh, 4600, &mut started), Ok(()));
        assert_eq!(sh.log, ["hyprsunset temperature 4600"]);
        assert!(!started);
    }

    #[test]
    fn a_missing_daemon_is_started_once_then_waited_for() {
        let mut sh = Fake {
            refusals: 3,
            ..Fake::default()
        };
        let mut started = false;
        assert_eq!(set(&mut sh, 2700, &mut started), Ok(()));
        let call = "hyprsunset temperature 2700";
        assert_eq!(
            sh.log,
            [call, "start", "wait 200", call, "wait 200", call, "wait 200", call]
        );
        assert!(started);
        // Later calls go straight through.
        sh.log.clear();
        assert_eq!(set(&mut sh, 2800, &mut started), Ok(()));
        assert_eq!(sh.log, ["hyprsunset temperature 2800"]);
    }

    #[test]
    fn a_daemon_that_never_comes_gives_up_after_three_seconds() {
        let mut sh = Fake {
            refusals: usize::MAX,
            ..Fake::default()
        };
        let mut started = false;
        assert_eq!(set(&mut sh, 2700, &mut started), Err(NEEDS.into()));
        let waits = sh.log.iter().filter(|l| l.starts_with("wait")).count();
        assert_eq!(waits, 15, "200 ms apart for 3 s");
        assert_eq!(sh.log.iter().filter(|l| *l == "start").count(), 1);
        // Once started, a refusal is the end: no second daemon.
        sh.log.clear();
        assert_eq!(set(&mut sh, 2700, &mut started), Err(NEEDS.into()));
        assert_eq!(sh.log, ["hyprsunset temperature 2700"]);
    }

    #[test]
    fn no_hyprctl_is_trouble_at_once() {
        let mut sh = Fake {
            missing: true,
            ..Fake::default()
        };
        let mut started = false;
        let err = set(&mut sh, 2700, &mut started).unwrap_err();
        assert!(err.starts_with(NEEDS), "{err}");
        assert_eq!(sh.log.len(), 1);
    }

    #[test]
    fn hyprctls_complaints_are_refusals_whatever_its_exit() {
        assert!(refused(
            "Couldn't connect to /run/user/1000/hypr/abc/.hyprsunset.sock. (3)"
        ));
        assert!(refused(
            "HYPRLAND_INSTANCE_SIGNATURE not set! (is hyprland running?)"
        ));
        assert!(!refused("ok"));
    }
}
