//! Watches the webcam (or what `FEMME_BLINK_SOURCE` names) and prints what the watcher says as it
//! says it, until Ctrl-C: `cargo run --release -p femme-blink --example watch`.
//! The quickest way to see whether it sees your blinks. `Dry` is every ten seconds without one:
//! the app sends a heart at the first of a stare, and the next `Blink` pops it.
//! `FEMME_BLINK_SECONDS=4` makes them come sooner.

use std::time::Instant;

use femme_blink::{Event, Options, Watch};

fn main() {
    let started = Instant::now();
    let (tx, rx) = std::sync::mpsc::channel();
    let _watch = Watch::start(Options::from_env(), move |event| {
        let _ = tx.send(event);
    });
    for event in rx {
        println!("{:7.1} {event:?}", started.elapsed().as_secs_f64());
        if matches!(event, Event::Stopped(_)) {
            break;
        }
    }
}
