//! `--script`: a fixed set of input events, sent through the interface on a timer.
//!
//! It stands in for a person at the mouse when a build is checked on a machine nobody is
//! sitting at. The events go the same way real ones do from here on (`femme_app_input`), so
//! it proves the interface and the app's side of it; it does not prove that winit's real
//! events are translated right, which takes a hand on the mouse.

use std::time::Duration;

/// One thing the script does. Positions are fractions of the window, (0, 0) top-left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    Focus,
    Move(f32, f32),
    /// Wheel lines; positive is "away from the user", which zooms in most apps.
    Wheel(f32),
    /// Key down then up: a key number of the interface, and the text it types.
    Key(u32, &'static str),
    /// The left button goes down where the pointer is.
    Down,
    /// The left button comes up.
    Up,
    /// Ask the window system for this inner size, in logical pixels.
    Resize(u32, u32),
}

/// The steps with the time each is due, counted from the app's start.
pub fn steps() -> Vec<(Duration, Step)> {
    use femme_app_abi::key;
    let at = |ms: u64, step| (Duration::from_millis(ms), step);
    let mut steps = vec![
        at(1000, Step::Focus),
        at(1100, Step::Move(0.25, 0.25)),
        at(1200, Step::Move(0.5, 0.5)),
        at(1400, Step::Wheel(2.0)),
        at(1600, Step::Wheel(-1.0)),
        at(1800, Step::Key(key::W, "w")),
        at(1900, Step::Key(key::ARROW_LEFT, "")),
    ];
    // A grid of clicks over the lower middle of the window: wherever the app has put
    // something clickable, some of these land on it. Move, press and release are apart in
    // time as a hand's are: an engine works out what is under the pointer once a frame, so a
    // click squeezed into one frame is a click on wherever the pointer was before.
    let mut ms = 2200;
    for row in 0..3 {
        for column in 0..8 {
            let x = 0.15 + 0.1 * column as f32;
            let y = 0.45 + 0.15 * row as f32;
            steps.push(at(ms, Step::Move(x, y)));
            steps.push(at(ms + 80, Step::Down));
            steps.push(at(ms + 160, Step::Up));
            ms += 240;
        }
    }
    steps.push(at(ms + 300, Step::Resize(900, 600)));
    steps
}

/// The steps of one run of the app, handed out as they come due.
pub struct Script {
    steps: Vec<(Duration, Step)>,
    next: usize,
}

impl Script {
    pub fn new() -> Self {
        Self {
            steps: steps(),
            next: 0,
        }
    }

    /// The steps due by `elapsed` that were not handed out yet, in order.
    pub fn due(&mut self, elapsed: Duration) -> Vec<Step> {
        let from = self.next;
        while self
            .steps
            .get(self.next)
            .is_some_and(|(at, _)| *at <= elapsed)
        {
            self.next += 1;
        }
        self.steps[from..self.next]
            .iter()
            .map(|(_, step)| *step)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_come_due_once_and_in_order() {
        let all = steps();
        assert!(
            all.windows(2).all(|pair| pair[0].0 <= pair[1].0),
            "sorted by time"
        );

        let mut script = Script::new();
        assert!(script.due(Duration::from_millis(999)).is_empty());
        assert_eq!(
            script.due(Duration::from_millis(1100)),
            [Step::Focus, Step::Move(0.25, 0.25)]
        );
        assert!(script.due(Duration::from_millis(1100)).is_empty());
        let rest = script.due(Duration::from_secs(60));
        assert_eq!(rest.len(), all.len() - 2);
        assert!(matches!(rest.last(), Some(Step::Resize(900, 600))));
        assert!(script.due(Duration::from_secs(120)).is_empty());
    }

    #[test]
    fn the_pointer_stays_inside_the_window() {
        for (_, step) in steps() {
            if let Step::Move(x, y) = step {
                assert!(
                    (0.0..1.0).contains(&x) && (0.0..1.0).contains(&y),
                    "{step:?}"
                );
            }
        }
    }
}
