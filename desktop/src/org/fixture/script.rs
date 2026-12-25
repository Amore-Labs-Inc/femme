//! What the fake org's people say: invented, about an invented wish.

use super::Side;

/// The wishes of the scenes' rounds.
pub const SAID: [&str; 2] = [
    "I lose my place when I close the app. It should come back exactly where I was.",
    "Reading long answers is tiring. What if the app **read them to me** while I do something else?",
];

fn side(roast: &[&str], pitch: &[&str], shot: &[&str]) -> Side {
    let own = |lines: &[&str]| lines.iter().map(|l| (*l).to_owned()).collect();
    Side {
        roast: own(roast),
        pitch: own(pitch),
        shot: own(shot),
        ..Side::default()
    }
}

/// Both answers to the `n`th message: in turn an idea that holds, one with counterpoints from both,
/// and one where only one side has any.
pub fn answers(n: usize) -> [(String, Side); 2] {
    let (opus, astra) = match n % 3 {
        0 => (
            side(
                &[],
                &[
                    "Save the open chat, its scroll place and the draft on every change, not at quit: a crash then costs nothing.",
                    "Bring back the split view too, but only the chats that are still live.",
                ],
                &["Nothing to add: the other pitch and mine are one plan."],
            ),
            side(
                &[],
                &[
                    "Keep it per window, in one small file, written at most once a second.",
                    "Say nothing about it. If it comes back right, nobody needs a message.",
                ],
                &["The other one is right that a crash is the case that matters. Mine should not wait for quit."],
            ),
        ),
        1 => (
            side(
                &[
                    "Tables and code read aloud are noise. Half of a long answer is one of the two.",
                    "You would have to look anyway to answer a question it asks.",
                ],
                &[
                    "Read a **short spoken version**, two or three sentences, and leave the full text on screen.",
                    "One key starts and stops it: `F9`, next to dictation on `F8`.",
                    "Stop by itself the moment you type or speak.",
                ],
                &["The other one is right about headphones: it should stay silent unless a headset is connected."],
            ),
            side(
                &[
                    "Reading code or a table aloud makes no sense, and most long answers have one.",
                    "In a room with other people this is a feature you switch off on the first day.",
                ],
                &[
                    "Only read when a headset is connected.",
                    "Start with the answers that end a task: what was done, what is left, what it needs from you.",
                ],
                &[
                    "A spoken version costs a model call per answer. Make it on demand, not for every message.",
                    "Stopping when you type is the best line here. Keep that one whatever else goes.",
                ],
            ),
        ),
        _ => (
            side(
                &[],
                &[
                    "Do it as asked. It is one switch in the menu and a line in the docs.",
                    "Ship it off by default for a week and watch how often it is used.",
                ],
                &["Fair: a switch nobody finds is not a feature. Put it where the thing is."],
            ),
            side(
                &["There are already nine switches in that menu, and nobody has opened it since the third."],
                &["Put the control on the thing it changes, and skip the menu."],
                &["The other one is right that it is small. It should take an hour, not a week."],
            ),
        ),
    };
    [("opus".into(), opus), ("astra".into(), astra)]
}

/// The pairs of lines that say the same, for a message.
pub fn same(text: &str) -> Vec<Vec<String>> {
    if text == SAID[1] {
        vec![vec!["opus:roast:0".into(), "astra:roast:0".into()]]
    } else {
        Vec::new()
    }
}

/// The winner's report.
pub const REPORT: &str =
    "Briefed a worker with your words and the three kept lines. It is done:\n\n\
    - `F9` reads a two-sentence version of the answer on show\n\
    - it stops when you type or speak\n\
    - with no headset it says so once and stays silent";

/// What the user says to one lead alone, in the scenes.
pub const ALONE: [&str; 3] = [
    "does it also read the questions it asks me?",
    "good. and if two answers come in at the same time?",
    "make the voice a bit slower please",
];

/// The two parts of what a lead answers alone.
pub fn told(n: usize) -> (&'static str, &'static str) {
    match n % 2 {
        1 => (
            "It did in the first version. The check found that, and I sent it back.",
            "Now a question is only announced: **\"Opus asks you something\"**. The words stay on \
             the screen, because you have to look to answer anyway.",
        ),
        _ => (
            "They wait for each other. The one you are looking at goes first.",
            "- `F9` skips to the next one\n- after a minute the rest is dropped: old news read \
             aloud is worse than none",
        ),
    }
}

/// Why a lead cannot answer.
pub const LIMIT: &str = "You've hit your 5-hour limit · resets 6:50pm (UTC)";

/// Names of branch chats.
pub const BRANCHES: [&str; 11] = [
    "Sidebar rows jump when a chat ends",
    "Phone: pictures open sideways",
    "Speak the answers aloud",
    "Faster start on the laptop",
    "Dark mode in the file viewer",
    "Queue the second message",
    "Why does the build take six minutes",
    "Rename a chat from the keyboard",
    "Price table for the new model",
    "Slides for Thursday's lesson",
    "Poster, third draft",
];
