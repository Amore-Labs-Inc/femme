//! Key numbers of the interface (USB HID usages) as Bevy's two kinds of key.
//!
//! Bevy has a `KeyCode` for the key's place on the keyboard and a `Key` for what it means
//! under the layout. The place comes from the usage; the meaning is a name for the keys that
//! have one (Enter, an arrow) and otherwise the text the key typed.

use bevy::input::keyboard::{Key, KeyCode, NativeKey, NativeKeyCode};
use femme_app_abi::key as hid;

/// The key's place. A usage this table does not have is `Unidentified`, never a wrong key.
pub(crate) fn code(usage: u32) -> KeyCode {
    use KeyCode::*;
    const LETTERS: [KeyCode; 26] = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO,
        KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    ];
    const DIGITS: [KeyCode; 10] = [
        Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9, Digit0,
    ];
    const F: [KeyCode; 12] = [F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12];
    const NUMPAD: [KeyCode; 10] = [
        Numpad1, Numpad2, Numpad3, Numpad4, Numpad5, Numpad6, Numpad7, Numpad8, Numpad9, Numpad0,
    ];
    match usage {
        hid::A..=hid::Z => LETTERS[(usage - hid::A) as usize],
        hid::DIGIT1..=hid::DIGIT0 => DIGITS[(usage - hid::DIGIT1) as usize],
        hid::F1..=hid::F12 => F[(usage - hid::F1) as usize],
        hid::NUMPAD1..=hid::NUMPAD0 => NUMPAD[(usage - hid::NUMPAD1) as usize],
        hid::ENTER => Enter,
        hid::ESCAPE => Escape,
        hid::BACKSPACE => Backspace,
        hid::TAB => Tab,
        hid::SPACE => Space,
        hid::MINUS => Minus,
        hid::EQUAL => Equal,
        hid::BRACKET_LEFT => BracketLeft,
        hid::BRACKET_RIGHT => BracketRight,
        hid::BACKSLASH => Backslash,
        hid::SEMICOLON => Semicolon,
        hid::QUOTE => Quote,
        hid::BACKQUOTE => Backquote,
        hid::COMMA => Comma,
        hid::PERIOD => Period,
        hid::SLASH => Slash,
        hid::CAPS_LOCK => CapsLock,
        hid::PRINT_SCREEN => PrintScreen,
        hid::SCROLL_LOCK => ScrollLock,
        hid::PAUSE => Pause,
        hid::INSERT => Insert,
        hid::HOME => Home,
        hid::PAGE_UP => PageUp,
        hid::DELETE => Delete,
        hid::END => End,
        hid::PAGE_DOWN => PageDown,
        hid::ARROW_RIGHT => ArrowRight,
        hid::ARROW_LEFT => ArrowLeft,
        hid::ARROW_DOWN => ArrowDown,
        hid::ARROW_UP => ArrowUp,
        hid::NUM_LOCK => NumLock,
        hid::NUMPAD_DIVIDE => NumpadDivide,
        hid::NUMPAD_MULTIPLY => NumpadMultiply,
        hid::NUMPAD_SUBTRACT => NumpadSubtract,
        hid::NUMPAD_ADD => NumpadAdd,
        hid::NUMPAD_ENTER => NumpadEnter,
        hid::NUMPAD_DECIMAL => NumpadDecimal,
        hid::INTL_BACKSLASH => IntlBackslash,
        hid::CONTEXT_MENU => ContextMenu,
        hid::CONTROL_LEFT => ControlLeft,
        hid::SHIFT_LEFT => ShiftLeft,
        hid::ALT_LEFT => AltLeft,
        hid::SUPER_LEFT => SuperLeft,
        hid::CONTROL_RIGHT => ControlRight,
        hid::SHIFT_RIGHT => ShiftRight,
        hid::ALT_RIGHT => AltRight,
        hid::SUPER_RIGHT => SuperRight,
        _ => Unidentified(NativeKeyCode::Unidentified),
    }
}

/// What the key means: its name when it has one, else the text it typed, else unknown.
pub(crate) fn logical(usage: u32, text: Option<&str>) -> Key {
    match usage {
        hid::ENTER | hid::NUMPAD_ENTER => Key::Enter,
        hid::ESCAPE => Key::Escape,
        hid::BACKSPACE => Key::Backspace,
        hid::TAB => Key::Tab,
        hid::SPACE => Key::Space,
        hid::CAPS_LOCK => Key::CapsLock,
        hid::PRINT_SCREEN => Key::PrintScreen,
        hid::SCROLL_LOCK => Key::ScrollLock,
        hid::PAUSE => Key::Pause,
        hid::INSERT => Key::Insert,
        hid::HOME => Key::Home,
        hid::PAGE_UP => Key::PageUp,
        hid::DELETE => Key::Delete,
        hid::END => Key::End,
        hid::PAGE_DOWN => Key::PageDown,
        hid::ARROW_RIGHT => Key::ArrowRight,
        hid::ARROW_LEFT => Key::ArrowLeft,
        hid::ARROW_DOWN => Key::ArrowDown,
        hid::ARROW_UP => Key::ArrowUp,
        hid::NUM_LOCK => Key::NumLock,
        hid::CONTEXT_MENU => Key::ContextMenu,
        hid::CONTROL_LEFT | hid::CONTROL_RIGHT => Key::Control,
        hid::SHIFT_LEFT | hid::SHIFT_RIGHT => Key::Shift,
        hid::ALT_LEFT | hid::ALT_RIGHT => Key::Alt,
        hid::SUPER_LEFT | hid::SUPER_RIGHT => Key::Super,
        hid::F1 => Key::F1,
        hid::F2 => Key::F2,
        hid::F3 => Key::F3,
        hid::F4 => Key::F4,
        hid::F5 => Key::F5,
        hid::F6 => Key::F6,
        hid::F7 => Key::F7,
        hid::F8 => Key::F8,
        hid::F9 => Key::F9,
        hid::F10 => Key::F10,
        hid::F11 => Key::F11,
        hid::F12 => Key::F12,
        _ => match text {
            Some(text) if !text.is_empty() => Key::Character(text.into()),
            _ => Key::Unidentified(NativeKey::Unidentified),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_of_the_interface_has_a_place_in_bevy() {
        for (name, usage) in hid::ALL {
            let known = !matches!(code(*usage), KeyCode::Unidentified(_));
            assert_eq!(known, *usage != hid::UNKNOWN, "{name}");
        }
        // and no two usages land on the same Bevy key
        let mut seen = std::collections::HashSet::new();
        for (name, usage) in hid::ALL.iter().filter(|(_, u)| *u != hid::UNKNOWN) {
            assert!(seen.insert(code(*usage)), "{name} repeats a KeyCode");
        }
    }

    #[test]
    fn places() {
        assert_eq!(code(hid::W), KeyCode::KeyW);
        assert_eq!(code(hid::A), KeyCode::KeyA);
        assert_eq!(code(hid::Z), KeyCode::KeyZ);
        assert_eq!(code(hid::DIGIT1), KeyCode::Digit1);
        assert_eq!(code(hid::DIGIT0), KeyCode::Digit0);
        assert_eq!(code(hid::NUMPAD0), KeyCode::Numpad0);
        assert_eq!(code(hid::F12), KeyCode::F12);
        assert_eq!(code(hid::ARROW_UP), KeyCode::ArrowUp);
        assert_eq!(code(hid::SUPER_RIGHT), KeyCode::SuperRight);
        assert!(matches!(code(0x99), KeyCode::Unidentified(_)));
    }

    #[test]
    fn meanings() {
        assert_eq!(logical(hid::ENTER, Some("\r")), Key::Enter);
        assert_eq!(logical(hid::ARROW_LEFT, None), Key::ArrowLeft);
        assert_eq!(logical(hid::SHIFT_RIGHT, None), Key::Shift);
        // the place says Q, the layout typed something else: the meaning follows the layout
        assert_eq!(logical(hid::Q, Some("a")), Key::Character("a".into()));
        // a key the host could not place still types
        assert_eq!(logical(hid::UNKNOWN, Some("ş")), Key::Character("ş".into()));
        assert!(matches!(logical(hid::UNKNOWN, None), Key::Unidentified(_)));
        assert!(matches!(logical(hid::A, Some("")), Key::Unidentified(_)));
    }
}
