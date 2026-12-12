//! The camera indicator: a small pixel eye at the right end of the top bar, drawn exactly while a
//! watch is alive and has said its frames are arriving. It is the honest "your camera is on" mark,
//! so it follows the camera and nothing else. Grey while no face is in view; shut for a moment on
//! every blink, so the person sees that their blinks are seen; its white turns pink while the eyes
//! have run dry and not blinked since (still, no motion: the quiet first word, before any heart).

use gpui::{canvas, div, point, px, InteractiveElement as _, ParentElement as _};
use gpui::{Stateful, StatefulInteractiveElement as _, Styled as _};
use gpui_component::tooltip::Tooltip;

use super::sprite;
use crate::theme::{hover, ink, muted, paper};

/// The eye, open: `#` outline and pupil, `o` the white, `w` the catch-light.
pub const OPEN: [&str; 7] = [
    "....###....",
    "..##ooo##..",
    ".#oo###oo#.",
    "#oo##w##oo#",
    ".#oo###oo#.",
    "..##ooo##..",
    "....###....",
];

/// The eye, shut: the lid and its lashes.
pub const CLOSED: [&str; 7] = [
    "...........",
    "...........",
    "...........",
    "#.........#",
    ".##.....##.",
    "..#######..",
    "..#.#.#.#..",
];

/// Size of a cell, px.
const CELL: f32 = 2.;

/// What the tooltip says.
pub const TIP: &str = "camera on: watching blinks and time at the screen, no picture kept or sent \
    (femme menu, Eye care)";

/// The indicator; `face` false draws it grey, `closed` shut, `dry` with a pink white.
pub fn indicator(face: bool, closed: bool, dry: bool) -> Stateful<gpui::Div> {
    let rows: &'static [&'static str] = if closed { &CLOSED } else { &OPEN };
    let (w, h) = sprite::dims(rows);
    let line = if face { ink() } else { muted() };
    let white = if dry { hover() } else { paper() };
    div()
        .id("camera-eye")
        .flex_none()
        .flex()
        .items_center()
        .tooltip(|window, cx| Tooltip::new(TIP).build(window, cx))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    let o = point(f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                    sprite::paint(
                        rows,
                        o,
                        CELL,
                        1.,
                        |c| match c {
                            b'#' => Some(line),
                            b'o' => Some(white),
                            b'w' => Some(paper()),
                            _ => None,
                        },
                        window,
                    );
                },
            )
            .w(px(w as f32 * CELL))
            .h(px(h as f32 * CELL)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_frames_have_one_size() {
        let (w, h) = sprite::dims(&OPEN);
        assert!(OPEN.iter().all(|r| r.len() == w));
        assert_eq!(sprite::dims(&CLOSED), (w, h));
        assert!(CLOSED.iter().all(|r| r.len() == w));
    }
}
