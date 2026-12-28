//! Says why the daemon stood still. When its tasks do not run for 20 s, a thread of its own writes one
//! report into the journal, before systemd's watchdog ends the daemon at 60 s and leaves nothing to
//! ask: what each thread waits for in the kernel, and how short memory, disk and processor are.
//!
//! How to read it: threads in state `D`, or with many major faults (`majflt`), and high pressure: the
//! box is starved. All in `S` at `futex` with low pressure: a lock of ours. One in `R` with much
//! `cpu`: a loop. A late look of the thread itself says starved too, whatever else stands there.
//!
//! What the thread does during a stall must not stall: it takes no lock (its own copy of stderr, not
//! `tracing`), allocates nothing (buffers and the list of threads are from before), and never stops
//! anything. No name of a chat and nothing out of memory goes in: only numbers and kernel names.

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How the thread looks; tests shorten it.
#[derive(Clone, Copy)]
struct Pace {
    beat: Duration,
    look: Duration,
    /// So long without a beat is a stall.
    still: Duration,
}

const PACE: Pace = Pace {
    beat: Duration::from_secs(2),
    look: Duration::from_secs(5),
    still: Duration::from_secs(20),
};

/// Threads reported, the oldest first: the daemon has about ten, one more for each core, and
/// blocking calls add some. How many more there are is said.
const THREADS: usize = 64;

/// Starts the beat on the current runtime, and the thread that listens to it.
pub(crate) fn watch() {
    let out = std::io::stderr().as_fd().try_clone_to_owned();
    match out {
        Ok(out) => start(File::from(out), PACE),
        Err(e) => tracing::warn!(%e, "a stall of the daemon will not be explained"),
    }
}

fn start(out: File, pace: Pace) {
    let began = Instant::now();
    let beat = Arc::new(AtomicU64::new(0));
    let heard = Arc::downgrade(&beat);
    tokio::spawn(async move {
        loop {
            beat.store(millis(began), Ordering::Relaxed);
            tokio::time::sleep(pace.beat).await;
        }
    });
    let thread = std::thread::Builder::new().name("femmed-stall".into());
    let listen = move || {
        let mut w = Watch::new(out);
        let mut said = false;
        let mut last = Instant::now();
        // the daemon ends: so does the beat, and this
        while let Some(beat) = heard.upgrade().map(|b| b.load(Ordering::Relaxed)) {
            std::thread::sleep(pace.look);
            let late = last.elapsed().saturating_sub(pace.look);
            last = Instant::now();
            let now = heard.upgrade().map(|b| b.load(Ordering::Relaxed));
            let Some(now) = now else { return };
            let still = Duration::from_millis(millis(began).saturating_sub(now));
            if still < pace.still {
                if said {
                    w.over(still);
                }
                said = false;
                // only when all is well: it allocates
                if now != beat {
                    w.know();
                }
            } else if !std::mem::replace(&mut said, true) {
                w.report(still, late);
            }
        }
    };
    if let Err(e) = thread.spawn(listen) {
        tracing::warn!(%e, "a stall of the daemon will not be explained");
    }
}

fn millis(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// What `/proc/self/task/<tid>/stat` says of a thread.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Stat {
    state: char,
    majflt: u64,
    /// In clock ticks, a hundredth of a second each.
    cpu: u64,
}

fn stat(text: &str) -> Option<Stat> {
    // the name stands in brackets and may have anything in it
    let mut f = text.get(text.rfind(')')? + 1..)?.split_ascii_whitespace();
    let state = f.next()?.chars().next()?;
    let mut n = |skip: usize| f.nth(skip)?.parse::<u64>().ok();
    Some(Stat {
        state,
        majflt: n(8)?,
        cpu: n(1)? + n(0)?,
    })
}

struct Watch {
    out: File,
    /// The threads at the last look that found all well.
    known: Vec<(u32, Stat)>,
    /// How many there were beyond [`THREADS`].
    more: usize,
    line: Vec<u8>,
    read: Box<[u8; 1024]>,
}

impl Watch {
    fn new(out: File) -> Watch {
        let mut w = Watch {
            out,
            known: Vec::with_capacity(THREADS),
            more: 0,
            line: Vec::with_capacity(512),
            read: Box::new([0; 1024]),
        };
        w.know();
        w
    }

    /// Which threads there are, and where each stands now.
    fn know(&mut self) {
        self.known.clear();
        let Ok(all) = std::fs::read_dir("/proc/self/task") else {
            return;
        };
        let mut tids = all
            .flatten()
            .filter_map(|t| t.file_name().to_str()?.parse().ok());
        for tid in tids.by_ref().take(THREADS) {
            let mut path = Path::new();
            let at = file(path.of(tid, "stat"), &mut self.read[..]).and_then(stat);
            self.known.push((tid, at.unwrap_or_default()));
        }
        self.more = tids.count();
    }

    fn report(&mut self, still: Duration, late: Duration) {
        self.say(format_args!(
            "stall: the daemon's tasks have not run for {} s; this look came {} s late",
            still.as_secs(),
            late.as_secs()
        ));
        for name in ["memory", "io", "cpu"] {
            let mut path = Path::new();
            let text = file(path.pressure(name), &mut self.read[..]).unwrap_or("not known");
            // two lines in the file, one here
            let mut lines = text.lines();
            let (some, full) = (lines.next().unwrap_or(""), lines.next().unwrap_or(""));
            say(
                &mut self.out,
                &mut self.line,
                format_args!("stall: {name}: {some}; {full}"),
            );
        }
        for i in 0..self.known.len() {
            let (tid, was) = self.known[i];
            let (mut path, mut name, mut wait) = (Path::new(), [0; 32], [0; 64]);
            // gone meanwhile
            let Some(now) = file(path.of(tid, "stat"), &mut self.read[..]).and_then(stat) else {
                continue;
            };
            let name = file(path.of(tid, "comm"), &mut name)
                .unwrap_or("?")
                .trim_end();
            let wait = file(path.of(tid, "wchan"), &mut wait).unwrap_or("?");
            self.say(format_args!(
                "stall: thread {tid} {name}: {} at {wait}, cpu {} ms, majflt {} since it was well",
                now.state,
                now.cpu.saturating_sub(was.cpu) * 10,
                now.majflt.saturating_sub(was.majflt),
            ));
        }
        let more = self.more;
        if more > 0 {
            self.say(format_args!("stall: {more} more threads"));
        }
    }

    fn over(&mut self, still: Duration) {
        self.say(format_args!(
            "stall: over, the last beat is {} s old",
            still.as_secs()
        ));
    }

    fn say(&mut self, what: std::fmt::Arguments<'_>) {
        say(&mut self.out, &mut self.line, what);
    }
}

/// One line in one write, so that nothing else comes in between.
fn say(out: &mut File, line: &mut Vec<u8>, what: std::fmt::Arguments<'_>) {
    line.clear();
    let _ = writeln!(line, "{what}");
    let _ = out.write_all(line);
}

/// A path put together without allocating.
struct Path([u8; 64], usize);

impl Path {
    fn new() -> Path {
        Path([0; 64], 0)
    }

    fn of(&mut self, tid: u32, name: &str) -> &str {
        self.put(format_args!("/proc/self/task/{tid}/{name}"))
    }

    fn pressure(&mut self, name: &str) -> &str {
        self.put(format_args!("/proc/pressure/{name}"))
    }

    fn put(&mut self, what: std::fmt::Arguments<'_>) -> &str {
        let mut rest = &mut self.0[..];
        let _ = rest.write_fmt(what);
        self.1 = 64 - rest.len();
        std::str::from_utf8(&self.0[..self.1]).unwrap_or("")
    }
}

/// The start of a small file, in `buf`.
fn file<'a>(path: &str, buf: &'a mut [u8]) -> Option<&'a str> {
    let n = File::open(path).ok()?.read(buf).ok()?;
    std::str::from_utf8(&buf[..n]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_threads_numbers_are_read_behind_its_name() {
        let text = "77 (a) b (c) D 1 2 3 4 5 6 7 8 90 10 11 12 13 14 15";
        let want = Stat {
            state: 'D',
            majflt: 90,
            cpu: 11 + 12,
        };
        assert_eq!(stat(text), Some(want));
        assert_eq!(stat("77 (short) S 1"), None);
        assert_eq!(stat(""), None);
    }

    /// The runtime's only thread is blocked: one report says so, and one line that it is over.
    #[test]
    fn a_blocked_runtime_is_reported_once_and_so_is_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out");
        let ms = Duration::from_millis;
        let pace = Pace {
            beat: ms(20),
            look: ms(50),
            still: ms(1000),
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let read = || std::fs::read_to_string(&path).unwrap();
        rt.block_on(async {
            start(File::create(&path).unwrap(), pace);
            tokio::time::sleep(ms(400)).await;
            assert_eq!(read(), "", "all is well");
            std::thread::sleep(ms(3000));
            let said = read();
            assert_eq!(said.matches("have not run for").count(), 1, "{said}");
            assert!(said.contains("stall: memory: "), "{said}");
            // the newest thread: behind the end of the list when the other tests have many
            let there = said.contains(" femmed-stall: ") || said.contains(" more threads");
            assert!(there, "{said}");
            tokio::time::sleep(ms(300)).await;
        });
        let said = read();
        assert_eq!(said.matches("stall: over").count(), 1, "{said}");
    }

    /// With more threads than the report has room for, it says how many it leaves out.
    #[test]
    fn threads_beyond_the_list_are_counted() {
        let (stop, wait) = std::sync::mpsc::channel::<()>();
        let wait = Arc::new(std::sync::Mutex::new(wait));
        let all: Vec<_> = (0..THREADS + 5)
            .map(|_| {
                let wait = wait.clone();
                std::thread::spawn(move || drop(wait.lock().map(|w| w.recv())))
            })
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out");
        let mut w = Watch::new(File::create(&path).unwrap());
        assert_eq!(w.known.len(), THREADS);
        assert!(w.more >= 5, "{}", w.more);
        w.report(Duration::from_secs(20), Duration::ZERO);
        drop(stop);
        for t in all {
            t.join().unwrap();
        }
        let said = std::fs::read_to_string(&path).unwrap();
        let line = format!("stall: {} more threads\n", w.more);
        assert!(said.ends_with(&line), "{said}");
    }
}
