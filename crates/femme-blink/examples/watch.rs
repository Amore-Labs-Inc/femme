//! Watches the webcam (or what `FEMME_BLINK_SOURCE` names) and prints what the watcher says as it
//! says it, until Ctrl-C: `cargo run --release -p femme-blink --example watch`.
//! The quickest way to see whether it sees your blinks. `Dry` is every ten seconds without one;
//! the ones marked `heart` are those the app would send a heart for (the third within two
//! minutes). `FEMME_BLINK_SECONDS=4` makes them come sooner.

use std::time::Instant;

use femme_blink::{Dose, Event, Options, Watch};

fn main() {
    let started = Instant::now();
    let (tx, rx) = std::sync::mpsc::channel();
    let _watch = Watch::start(Options::from_env(), move |event| {
        let _ = tx.send(event);
    });
    let mut dose = Dose::new();
    for event in rx {
        let heart = event == Event::Dry && dose.dry(Instant::now());
        let note = if heart { "  <- heart" } else { "" };
        println!("{:7.1} {event:?}{note}", started.elapsed().as_secs_f64());
        if matches!(event, Event::Stopped(_)) {
            break;
        }
    }
}
