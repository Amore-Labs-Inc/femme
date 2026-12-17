//! Key numbers: USB HID keyboard usages (usage page 0x07).
//!
//! A key is named by its place on the keyboard, not by the letter the layout prints on it:
//! [`W`] is the key above [`S`] on every layout, which is what a game's movement keys want.
//! The letter the key types is the event's `text`. HID usages are a public, fixed table
//! (USB HID Usage Tables, chapter 10), so a host or an app in any language can use them; the
//! names here follow the W3C `KeyboardEvent.code` names, upper-cased.
//!
//! A host that only knows the letter (FEMME's desktop today) sends the usage that letter has
//! on a US keyboard, and 0 for a letter that has none.

// Declares each constant and lists them all, so the tests and the header check can walk them.
macro_rules! keys {
    ($($(#[$doc:meta])* $name:ident = $usage:literal,)*) => {
        $($(#[$doc])* pub const $name: u32 = $usage;)*
        /// Every key above, as (name, usage).
        pub const ALL: &[(&str, u32)] = &[$((stringify!($name), $usage),)*];
    };
}

keys! {
    /// No key, or one the host could not name.
    UNKNOWN = 0x00,
    #[allow(missing_docs)] A = 0x04,
    #[allow(missing_docs)] B = 0x05,
    #[allow(missing_docs)] C = 0x06,
    #[allow(missing_docs)] D = 0x07,
    #[allow(missing_docs)] E = 0x08,
    #[allow(missing_docs)] F = 0x09,
    #[allow(missing_docs)] G = 0x0A,
    #[allow(missing_docs)] H = 0x0B,
    #[allow(missing_docs)] I = 0x0C,
    #[allow(missing_docs)] J = 0x0D,
    #[allow(missing_docs)] K = 0x0E,
    #[allow(missing_docs)] L = 0x0F,
    #[allow(missing_docs)] M = 0x10,
    #[allow(missing_docs)] N = 0x11,
    #[allow(missing_docs)] O = 0x12,
    #[allow(missing_docs)] P = 0x13,
    #[allow(missing_docs)] Q = 0x14,
    #[allow(missing_docs)] R = 0x15,
    #[allow(missing_docs)] S = 0x16,
    #[allow(missing_docs)] T = 0x17,
    #[allow(missing_docs)] U = 0x18,
    #[allow(missing_docs)] V = 0x19,
    #[allow(missing_docs)] W = 0x1A,
    #[allow(missing_docs)] X = 0x1B,
    #[allow(missing_docs)] Y = 0x1C,
    #[allow(missing_docs)] Z = 0x1D,
    /// The digit row, not the numpad.
    DIGIT1 = 0x1E,
    #[allow(missing_docs)] DIGIT2 = 0x1F,
    #[allow(missing_docs)] DIGIT3 = 0x20,
    #[allow(missing_docs)] DIGIT4 = 0x21,
    #[allow(missing_docs)] DIGIT5 = 0x22,
    #[allow(missing_docs)] DIGIT6 = 0x23,
    #[allow(missing_docs)] DIGIT7 = 0x24,
    #[allow(missing_docs)] DIGIT8 = 0x25,
    #[allow(missing_docs)] DIGIT9 = 0x26,
    #[allow(missing_docs)] DIGIT0 = 0x27,
    #[allow(missing_docs)] ENTER = 0x28,
    #[allow(missing_docs)] ESCAPE = 0x29,
    #[allow(missing_docs)] BACKSPACE = 0x2A,
    #[allow(missing_docs)] TAB = 0x2B,
    #[allow(missing_docs)] SPACE = 0x2C,
    #[allow(missing_docs)] MINUS = 0x2D,
    #[allow(missing_docs)] EQUAL = 0x2E,
    #[allow(missing_docs)] BRACKET_LEFT = 0x2F,
    #[allow(missing_docs)] BRACKET_RIGHT = 0x30,
    #[allow(missing_docs)] BACKSLASH = 0x31,
    #[allow(missing_docs)] SEMICOLON = 0x33,
    #[allow(missing_docs)] QUOTE = 0x34,
    #[allow(missing_docs)] BACKQUOTE = 0x35,
    #[allow(missing_docs)] COMMA = 0x36,
    #[allow(missing_docs)] PERIOD = 0x37,
    #[allow(missing_docs)] SLASH = 0x38,
    #[allow(missing_docs)] CAPS_LOCK = 0x39,
    #[allow(missing_docs)] F1 = 0x3A,
    #[allow(missing_docs)] F2 = 0x3B,
    #[allow(missing_docs)] F3 = 0x3C,
    #[allow(missing_docs)] F4 = 0x3D,
    #[allow(missing_docs)] F5 = 0x3E,
    #[allow(missing_docs)] F6 = 0x3F,
    #[allow(missing_docs)] F7 = 0x40,
    #[allow(missing_docs)] F8 = 0x41,
    #[allow(missing_docs)] F9 = 0x42,
    #[allow(missing_docs)] F10 = 0x43,
    #[allow(missing_docs)] F11 = 0x44,
    #[allow(missing_docs)] F12 = 0x45,
    #[allow(missing_docs)] PRINT_SCREEN = 0x46,
    #[allow(missing_docs)] SCROLL_LOCK = 0x47,
    #[allow(missing_docs)] PAUSE = 0x48,
    #[allow(missing_docs)] INSERT = 0x49,
    #[allow(missing_docs)] HOME = 0x4A,
    #[allow(missing_docs)] PAGE_UP = 0x4B,
    #[allow(missing_docs)] DELETE = 0x4C,
    #[allow(missing_docs)] END = 0x4D,
    #[allow(missing_docs)] PAGE_DOWN = 0x4E,
    #[allow(missing_docs)] ARROW_RIGHT = 0x4F,
    #[allow(missing_docs)] ARROW_LEFT = 0x50,
    #[allow(missing_docs)] ARROW_DOWN = 0x51,
    #[allow(missing_docs)] ARROW_UP = 0x52,
    #[allow(missing_docs)] NUM_LOCK = 0x53,
    #[allow(missing_docs)] NUMPAD_DIVIDE = 0x54,
    #[allow(missing_docs)] NUMPAD_MULTIPLY = 0x55,
    #[allow(missing_docs)] NUMPAD_SUBTRACT = 0x56,
    #[allow(missing_docs)] NUMPAD_ADD = 0x57,
    #[allow(missing_docs)] NUMPAD_ENTER = 0x58,
    #[allow(missing_docs)] NUMPAD1 = 0x59,
    #[allow(missing_docs)] NUMPAD2 = 0x5A,
    #[allow(missing_docs)] NUMPAD3 = 0x5B,
    #[allow(missing_docs)] NUMPAD4 = 0x5C,
    #[allow(missing_docs)] NUMPAD5 = 0x5D,
    #[allow(missing_docs)] NUMPAD6 = 0x5E,
    #[allow(missing_docs)] NUMPAD7 = 0x5F,
    #[allow(missing_docs)] NUMPAD8 = 0x60,
    #[allow(missing_docs)] NUMPAD9 = 0x61,
    #[allow(missing_docs)] NUMPAD0 = 0x62,
    #[allow(missing_docs)] NUMPAD_DECIMAL = 0x63,
    /// The extra key next to the left Shift on ISO keyboards.
    INTL_BACKSLASH = 0x64,
    #[allow(missing_docs)] CONTEXT_MENU = 0x65,
    #[allow(missing_docs)] CONTROL_LEFT = 0xE0,
    #[allow(missing_docs)] SHIFT_LEFT = 0xE1,
    #[allow(missing_docs)] ALT_LEFT = 0xE2,
    /// The logo key (Command on a Mac).
    SUPER_LEFT = 0xE3,
    #[allow(missing_docs)] CONTROL_RIGHT = 0xE4,
    #[allow(missing_docs)] SHIFT_RIGHT = 0xE5,
    #[allow(missing_docs)] ALT_RIGHT = 0xE6,
    #[allow(missing_docs)] SUPER_RIGHT = 0xE7,
}

/// The usage of the key that types `c` on a US keyboard, for a host that only knows the
/// character. Letters in either case, digits, space and the plain punctuation keys; 0 for
/// anything else.
pub fn from_us_char(c: char) -> u32 {
    match c.to_ascii_lowercase() {
        l @ 'a'..='z' => A + (l as u32 - 'a' as u32),
        d @ '1'..='9' => DIGIT1 + (d as u32 - '1' as u32),
        '0' => DIGIT0,
        ' ' => SPACE,
        '-' => MINUS,
        '=' => EQUAL,
        '[' => BRACKET_LEFT,
        ']' => BRACKET_RIGHT,
        '\\' => BACKSLASH,
        ';' => SEMICOLON,
        '\'' => QUOTE,
        '`' => BACKQUOTE,
        ',' => COMMA,
        '.' => PERIOD,
        '/' => SLASH,
        _ => UNKNOWN,
    }
}
