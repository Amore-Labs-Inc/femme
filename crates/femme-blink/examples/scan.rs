//! Prints what the watcher says about a video file, one event a line with its time in seconds:
//! `cargo run --release -p femme-blink --example scan -- face.mp4 [seconds] [frames]`.
//! With `frames`, every frame gets a line too: its time and how open the eyes read (`-`: no face).

use std::time::Duration;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next() else {
        eprintln!("usage: scan <video> [seconds without a blink] [frames]");
        std::process::exit(2);
    };
    let limit = args.next().and_then(|s| s.parse().ok()).unwrap_or(10.);
    let frames = args.next().is_some();
    femme_blink::scan(
        path.as_ref(),
        Duration::from_secs_f64(limit),
        |t, openness, said| {
            if frames {
                match openness {
                    Some(o) => println!("{t:.3} {o}"),
                    None => println!("{t:.3} -"),
                }
            }
            for event in said {
                println!("{t:.3} {event:?}");
            }
        },
    );
}
