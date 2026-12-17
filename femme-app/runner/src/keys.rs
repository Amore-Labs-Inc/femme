//! winit's key places as the interface's key numbers (USB HID usages).

use femme_app_abi::key as hid;
use winit::keyboard::{KeyCode, PhysicalKey};

/// The usage for a key winit reports, or 0 when the interface has no number for it.
pub fn usage(key: PhysicalKey) -> u32 {
    let PhysicalKey::Code(code) = key else {
        return hid::UNKNOWN;
    };
    use KeyCode::*;
    match code {
        KeyA => hid::A,
        KeyB => hid::B,
        KeyC => hid::C,
        KeyD => hid::D,
        KeyE => hid::E,
        KeyF => hid::F,
        KeyG => hid::G,
        KeyH => hid::H,
        KeyI => hid::I,
        KeyJ => hid::J,
        KeyK => hid::K,
        KeyL => hid::L,
        KeyM => hid::M,
        KeyN => hid::N,
        KeyO => hid::O,
        KeyP => hid::P,
        KeyQ => hid::Q,
        KeyR => hid::R,
        KeyS => hid::S,
        KeyT => hid::T,
        KeyU => hid::U,
        KeyV => hid::V,
        KeyW => hid::W,
        KeyX => hid::X,
        KeyY => hid::Y,
        KeyZ => hid::Z,
        Digit1 => hid::DIGIT1,
        Digit2 => hid::DIGIT2,
        Digit3 => hid::DIGIT3,
        Digit4 => hid::DIGIT4,
        Digit5 => hid::DIGIT5,
        Digit6 => hid::DIGIT6,
        Digit7 => hid::DIGIT7,
        Digit8 => hid::DIGIT8,
        Digit9 => hid::DIGIT9,
        Digit0 => hid::DIGIT0,
        Enter => hid::ENTER,
        Escape => hid::ESCAPE,
        Backspace => hid::BACKSPACE,
        Tab => hid::TAB,
        Space => hid::SPACE,
        Minus => hid::MINUS,
        Equal => hid::EQUAL,
        BracketLeft => hid::BRACKET_LEFT,
        BracketRight => hid::BRACKET_RIGHT,
        Backslash => hid::BACKSLASH,
        Semicolon => hid::SEMICOLON,
        Quote => hid::QUOTE,
        Backquote => hid::BACKQUOTE,
        Comma => hid::COMMA,
        Period => hid::PERIOD,
        Slash => hid::SLASH,
        CapsLock => hid::CAPS_LOCK,
        F1 => hid::F1,
        F2 => hid::F2,
        F3 => hid::F3,
        F4 => hid::F4,
        F5 => hid::F5,
        F6 => hid::F6,
        F7 => hid::F7,
        F8 => hid::F8,
        F9 => hid::F9,
        F10 => hid::F10,
        F11 => hid::F11,
        F12 => hid::F12,
        PrintScreen => hid::PRINT_SCREEN,
        ScrollLock => hid::SCROLL_LOCK,
        Pause => hid::PAUSE,
        Insert => hid::INSERT,
        Home => hid::HOME,
        PageUp => hid::PAGE_UP,
        Delete => hid::DELETE,
        End => hid::END,
        PageDown => hid::PAGE_DOWN,
        ArrowRight => hid::ARROW_RIGHT,
        ArrowLeft => hid::ARROW_LEFT,
        ArrowDown => hid::ARROW_DOWN,
        ArrowUp => hid::ARROW_UP,
        NumLock => hid::NUM_LOCK,
        NumpadDivide => hid::NUMPAD_DIVIDE,
        NumpadMultiply => hid::NUMPAD_MULTIPLY,
        NumpadSubtract => hid::NUMPAD_SUBTRACT,
        NumpadAdd => hid::NUMPAD_ADD,
        NumpadEnter => hid::NUMPAD_ENTER,
        Numpad1 => hid::NUMPAD1,
        Numpad2 => hid::NUMPAD2,
        Numpad3 => hid::NUMPAD3,
        Numpad4 => hid::NUMPAD4,
        Numpad5 => hid::NUMPAD5,
        Numpad6 => hid::NUMPAD6,
        Numpad7 => hid::NUMPAD7,
        Numpad8 => hid::NUMPAD8,
        Numpad9 => hid::NUMPAD9,
        Numpad0 => hid::NUMPAD0,
        NumpadDecimal => hid::NUMPAD_DECIMAL,
        IntlBackslash => hid::INTL_BACKSLASH,
        ContextMenu => hid::CONTEXT_MENU,
        ControlLeft => hid::CONTROL_LEFT,
        ShiftLeft => hid::SHIFT_LEFT,
        AltLeft => hid::ALT_LEFT,
        SuperLeft => hid::SUPER_LEFT,
        ControlRight => hid::CONTROL_RIGHT,
        ShiftRight => hid::SHIFT_RIGHT,
        AltRight => hid::ALT_RIGHT,
        SuperRight => hid::SUPER_RIGHT,
        _ => hid::UNKNOWN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_keep_their_place() {
        assert_eq!(usage(PhysicalKey::Code(KeyCode::KeyW)), hid::W);
        assert_eq!(usage(PhysicalKey::Code(KeyCode::Digit0)), hid::DIGIT0);
        assert_eq!(usage(PhysicalKey::Code(KeyCode::ArrowUp)), hid::ARROW_UP);
        assert_eq!(
            usage(PhysicalKey::Code(KeyCode::SuperRight)),
            hid::SUPER_RIGHT
        );
        // a key the interface has no number for
        assert_eq!(
            usage(PhysicalKey::Code(KeyCode::MediaPlayPause)),
            hid::UNKNOWN
        );
    }
}
