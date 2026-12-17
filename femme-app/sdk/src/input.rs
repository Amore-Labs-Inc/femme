//! The host's input events as Bevy's.
//!
//! The host calls `femme_app_input` on its thread; the event is copied, queued, and applied
//! here on the app's thread just before a frame. "Applied" means what winit's backend would
//! have done: update the window (cursor position, focus) and write the same messages, so
//! `ButtonInput<KeyCode>`, `ButtonInput<MouseButton>`, the wheel totals and picking all work
//! as in any Bevy app.

use crate::keys;
use crate::surface::send;
use bevy::input::gestures::PinchGesture;
use bevy::input::keyboard::{Key, KeyboardFocusLost, KeyboardInput};
use bevy::input::mouse::{MouseButtonInput, MouseMotion, MouseScrollUnit, MouseWheel};
use bevy::input::touch::TouchPhase;
use bevy::input::ButtonState;
use bevy::math::DVec2;
use bevy::prelude::*;
use bevy::window::{CursorEntered, CursorLeft, CursorMoved, WindowFocused};
use femme_app_abi::*;

/// The modifier keys held at the last input event, as the host reported them.
///
/// The host says which modifiers are held with every event, also when it does not forward
/// the modifier keys themselves; `ButtonInput<KeyCode>` only knows keys it was sent.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    /// Shift.
    pub shift: bool,
    /// Control.
    pub ctrl: bool,
    /// Alt (Option).
    pub alt: bool,
    /// Super (the logo key, Command).
    pub logo: bool,
}

impl Modifiers {
    fn from_bits(bits: u32) -> Self {
        Self {
            shift: bits & FEMME_MOD_SHIFT != 0,
            ctrl: bits & FEMME_MOD_CTRL != 0,
            alt: bits & FEMME_MOD_ALT != 0,
            logo: bits & FEMME_MOD_SUPER != 0,
        }
    }
}

/// The keys that are down, each with the meaning it had when it went down.
///
/// Bevy tracks a key twice, by place and by meaning, and releases the meaning it is told at
/// key up. A key up carries no text, so its meaning is looked up here: otherwise "a" would
/// go down and something unnamed would come up, and "a" would stay held for ever.
#[derive(Resource, Debug, Default)]
pub(crate) struct HeldKeys(Vec<(u32, Key)>);

impl HeldKeys {
    fn press(&mut self, usage: u32, meaning: Key) -> Key {
        // A repeat of a held key replaces its entry rather than adding one.
        self.0
            .retain(|(u, m)| !(*u == usage && (usage != 0 || *m == meaning)));
        self.0.push((usage, meaning.clone()));
        meaning
    }

    fn release(&mut self, usage: u32, text: Option<&str>) -> Key {
        let typed = keys::logical(usage, text);
        let at = if usage != 0 {
            self.0.iter().rposition(|(u, _)| *u == usage)
        } else {
            // The host could not place the key. Its text, if it sent one, says which; else
            // it is most likely the unplaced key that went down last.
            let by_text = self.0.iter().rposition(|(u, m)| *u == 0 && *m == typed);
            by_text.or_else(|| self.0.iter().rposition(|(u, _)| *u == 0))
        };
        at.map_or(typed, |at| self.0.remove(at).1)
    }
}

/// An input event that outlives the host's call: the text is copied.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OwnedInput {
    event: FemmeInput,
    text: Option<String>,
}

impl OwnedInput {
    /// Copies the host's event.
    ///
    /// # Safety
    /// `event.text` is null or points to `event.text_len` readable bytes.
    pub(crate) unsafe fn copy(event: &FemmeInput) -> Self {
        // SAFETY: the caller's promise.
        let text = unsafe { event.text() }.map(str::to_owned);
        let mut event = *event;
        // The pointer is the host's and dies with the call: never keep it.
        event.text = std::ptr::null();
        event.text_len = 0;
        Self { event, text }
    }
}

// SAFETY: the only pointer in it was set to null in `copy`.
unsafe impl Send for OwnedInput {}

/// Applies one event to the world, as the window `window`.
pub(crate) fn apply(world: &mut World, window: Entity, input: &OwnedInput) {
    let e = &input.event;
    if let Some(mut held) = world.get_resource_mut::<Modifiers>() {
        held.set_if_neq(Modifiers::from_bits(e.modifiers));
    }
    match e.kind {
        FEMME_INPUT_POINTER_MOVE => pointer_at(world, window, e.x, e.y),
        FEMME_INPUT_POINTER_DOWN | FEMME_INPUT_POINTER_UP => {
            // A press carries its position: a host may send no move first (a touch, a click
            // right after the pointer entered).
            pointer_at(world, window, e.x, e.y);
            let Some(button) = button(e.button) else {
                return;
            };
            let state = if e.kind == FEMME_INPUT_POINTER_DOWN {
                ButtonState::Pressed
            } else {
                ButtonState::Released
            };
            send(
                world,
                MouseButtonInput {
                    button,
                    state,
                    window,
                },
            );
        }
        FEMME_INPUT_POINTER_LEAVE => {
            let Some(mut win) = world.get_mut::<Window>(window) else {
                return;
            };
            if win.physical_cursor_position().is_some() {
                win.set_physical_cursor_position(None);
                send(world, CursorLeft { window });
            }
        }
        FEMME_INPUT_WHEEL => {
            pointer_at(world, window, e.x, e.y);
            let unit = if e.wheel_unit == FEMME_WHEEL_LINES {
                MouseScrollUnit::Line
            } else {
                MouseScrollUnit::Pixel
            };
            let wheel = MouseWheel {
                unit,
                x: e.dx,
                y: e.dy,
                window,
                phase: TouchPhase::Moved,
            };
            send(world, wheel);
        }
        FEMME_INPUT_PINCH => send(world, PinchGesture(e.dx)),
        FEMME_INPUT_KEY_DOWN | FEMME_INPUT_KEY_UP => {
            let down = e.kind == FEMME_INPUT_KEY_DOWN;
            let text = input.text.as_deref();
            let mut held = world.resource_mut::<HeldKeys>();
            let logical_key = if down {
                held.press(e.key, keys::logical(e.key, text))
            } else {
                held.release(e.key, text)
            };
            let key = KeyboardInput {
                key_code: keys::code(e.key),
                logical_key,
                state: if down {
                    ButtonState::Pressed
                } else {
                    ButtonState::Released
                },
                text: text.filter(|_| down).map(Into::into),
                repeat: down && e.repeat != 0,
                window,
            };
            send(world, key);
        }
        FEMME_INPUT_FOCUS_IN | FEMME_INPUT_FOCUS_OUT => {
            let focused = e.kind == FEMME_INPUT_FOCUS_IN;
            let Some(mut win) = world.get_mut::<Window>(window) else {
                return;
            };
            if win.focused == focused {
                return;
            }
            win.focused = focused;
            send(world, WindowFocused { window, focused });
            if !focused {
                // The host will not report keys that come up while the screen is not
                // focused, so every held key comes up now. Bevy's own message releases the
                // places; the meanings need a key up each (winit's backend does the same).
                let held = std::mem::take(&mut world.resource_mut::<HeldKeys>().0);
                for (usage, logical_key) in held {
                    let up = KeyboardInput {
                        key_code: keys::code(usage),
                        logical_key,
                        state: ButtonState::Released,
                        text: None,
                        repeat: false,
                        window,
                    };
                    send(world, up);
                }
                send(world, KeyboardFocusLost);
            }
        }
        // A kind from a later version of the interface: not for this build.
        _ => {}
    }
}

fn button(button: u32) -> Option<MouseButton> {
    Some(match button {
        FEMME_BUTTON_LEFT => MouseButton::Left,
        FEMME_BUTTON_RIGHT => MouseButton::Right,
        FEMME_BUTTON_MIDDLE => MouseButton::Middle,
        FEMME_BUTTON_BACK => MouseButton::Back,
        FEMME_BUTTON_FORWARD => MouseButton::Forward,
        _ => return None,
    })
}

/// The pointer is at this physical position: move Bevy's cursor there if it is not already.
fn pointer_at(world: &mut World, window: Entity, x: f32, y: f32) {
    if !(x.is_finite() && y.is_finite()) {
        return;
    }
    let Some(mut win) = world.get_mut::<Window>(window) else {
        return;
    };
    let now = Vec2::new(x, y);
    let before = win.physical_cursor_position();
    if before == Some(now) {
        return;
    }
    let scale = win.resolution.scale_factor();
    win.set_physical_cursor_position(Some(DVec2::new(f64::from(x), f64::from(y))));

    if before.is_none() {
        send(world, CursorEntered { window });
    }
    let moved = CursorMoved {
        window,
        position: now / scale,
        delta: before.map(|before| (now - before) / scale),
    };
    send(world, moved);
    if let Some(before) = before {
        // What a camera drag reads. A real mouse reports this unscaled; the pixel distance
        // is the closest a host that only sees the pointer can give.
        send(
            world,
            MouseMotion {
                delta: now - before,
            },
        );
    }
}

#[cfg(test)]
mod tests;
