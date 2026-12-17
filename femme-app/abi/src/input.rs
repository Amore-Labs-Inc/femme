//! One input event, as the host forwards it.
//!
//! The host keeps the mouse and keyboard: it decides which events belong to the app's screen
//! (the pointer is over it, the screen has the focus) and passes those on. The app never sees
//! an event FEMME used itself, a shortcut for instance.

/// [`FemmeInput::kind`]: the pointer moved to `x`, `y`.
pub const FEMME_INPUT_POINTER_MOVE: u32 = 1;
/// [`FemmeInput::kind`]: `button` went down at `x`, `y`.
pub const FEMME_INPUT_POINTER_DOWN: u32 = 2;
/// [`FemmeInput::kind`]: `button` came up at `x`, `y`.
pub const FEMME_INPUT_POINTER_UP: u32 = 3;
/// [`FemmeInput::kind`]: the pointer left the surface. No position.
pub const FEMME_INPUT_POINTER_LEAVE: u32 = 4;
/// [`FemmeInput::kind`]: the wheel or a two-finger scroll moved by `dx`, `dy`, in
/// `wheel_unit`, with the pointer at `x`, `y`.
pub const FEMME_INPUT_WHEEL: u32 = 5;
/// [`FemmeInput::kind`]: a pinch on a touchpad. `dx` is the change in scale since the last
/// pinch event: positive spreads (zoom in), negative closes (zoom out).
pub const FEMME_INPUT_PINCH: u32 = 6;
/// [`FemmeInput::kind`]: `key` went down, producing `text` (which may be empty).
pub const FEMME_INPUT_KEY_DOWN: u32 = 7;
/// [`FemmeInput::kind`]: `key` came up.
pub const FEMME_INPUT_KEY_UP: u32 = 8;
/// [`FemmeInput::kind`]: the screen got the keyboard focus.
pub const FEMME_INPUT_FOCUS_IN: u32 = 9;
/// [`FemmeInput::kind`]: the screen lost the keyboard focus. The app treats every key as
/// released: it will not be told about keys that come up while it is not focused.
pub const FEMME_INPUT_FOCUS_OUT: u32 = 10;

/// [`FemmeInput::button`]: the main button.
pub const FEMME_BUTTON_LEFT: u32 = 1;
/// [`FemmeInput::button`]: the secondary button.
pub const FEMME_BUTTON_RIGHT: u32 = 2;
/// [`FemmeInput::button`]: the wheel button.
pub const FEMME_BUTTON_MIDDLE: u32 = 3;
/// [`FemmeInput::button`]: "back" on the side of the mouse.
pub const FEMME_BUTTON_BACK: u32 = 4;
/// [`FemmeInput::button`]: "forward" on the side of the mouse.
pub const FEMME_BUTTON_FORWARD: u32 = 5;

/// [`FemmeInput::wheel_unit`]: `dx`, `dy` are physical pixels (a touchpad).
pub const FEMME_WHEEL_PIXELS: u32 = 0;
/// [`FemmeInput::wheel_unit`]: `dx`, `dy` are lines (the notches of a wheel).
pub const FEMME_WHEEL_LINES: u32 = 1;

/// [`FemmeInput::modifiers`] bit: Shift is held.
pub const FEMME_MOD_SHIFT: u32 = 1 << 0;
/// [`FemmeInput::modifiers`] bit: Control is held.
pub const FEMME_MOD_CTRL: u32 = 1 << 1;
/// [`FemmeInput::modifiers`] bit: Alt (Option) is held.
pub const FEMME_MOD_ALT: u32 = 1 << 2;
/// [`FemmeInput::modifiers`] bit: Super (the logo key, Command) is held.
pub const FEMME_MOD_SUPER: u32 = 1 << 3;

/// One input event. Every kind uses the same struct; a field a kind does not use is zero.
///
/// Positions are physical pixels from the surface's top-left corner, x to the right and y
/// down, the same pixels as [`FemmeSize`](crate::FemmeSize).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FemmeInput {
    /// One of the `FEMME_INPUT_*` numbers.
    pub kind: u32,
    /// The `FEMME_MOD_*` bits held when the event happened. Every kind.
    pub modifiers: u32,
    /// Pointer position. Pointer move, down, up, wheel, pinch.
    pub x: f32,
    /// Pointer position. Pointer move, down, up, wheel, pinch.
    pub y: f32,
    /// Wheel: how far, to the right positive. Pinch: the change in scale.
    pub dx: f32,
    /// Wheel: how far, positive when the content should move down (the wheel turned away
    /// from the user), which is what winit and browsers report.
    pub dy: f32,
    /// One of the `FEMME_BUTTON_*` numbers. Pointer down and up.
    pub button: u32,
    /// [`FEMME_WHEEL_PIXELS`] or [`FEMME_WHEEL_LINES`]. Wheel.
    pub wheel_unit: u32,
    /// Which key, by its place on the keyboard: a USB HID keyboard usage ([`crate::key`]),
    /// or 0 when the host cannot tell. Key down and up.
    pub key: u32,
    /// 1 when a key down is the keyboard repeating a held key, else 0.
    pub repeat: u32,
    /// The text the key produced under the current layout and modifiers, UTF-8, `text_len`
    /// bytes, not NUL-terminated; null when it produced none (an arrow). Borrowed for the
    /// call. Key down; a host that still knows it at key up may send it there too.
    pub text: *const u8,
    /// Bytes at `text`.
    pub text_len: usize,
}

impl FemmeInput {
    /// An event of `kind` with every other field zero.
    pub const fn new(kind: u32) -> Self {
        Self {
            kind,
            modifiers: 0,
            x: 0.0,
            y: 0.0,
            dx: 0.0,
            dy: 0.0,
            button: 0,
            wheel_unit: 0,
            key: 0,
            repeat: 0,
            text: core::ptr::null(),
            text_len: 0,
        }
    }

    /// The same event with the pointer at `x`, `y`.
    pub const fn at(mut self, x: f32, y: f32) -> Self {
        self.x = x;
        self.y = y;
        self
    }

    /// The text of a key event, when there is some and it is UTF-8.
    ///
    /// # Safety
    /// `text` must point to `text_len` readable bytes, or be null: true for an event the
    /// host built by this interface's rules, for as long as the call it arrived in lasts.
    pub unsafe fn text(&self) -> Option<&str> {
        if self.text.is_null() || self.text_len == 0 {
            return None;
        }
        // SAFETY: the caller's promise above.
        let bytes = unsafe { core::slice::from_raw_parts(self.text, self.text_len) };
        core::str::from_utf8(bytes).ok()
    }
}
