//! FEMME's own events as the app interface's (`femme-app-abi`).
//!
//! gpui says which letter a key types, not where the key is: [`usage`] turns the name into
//! the place that letter has on a US keyboard, which is what the interface numbers keys by.

use femme_app_abi::{
    key, FEMME_BUTTON_BACK, FEMME_BUTTON_FORWARD, FEMME_BUTTON_LEFT, FEMME_BUTTON_MIDDLE,
    FEMME_BUTTON_RIGHT, FEMME_MOD_ALT, FEMME_MOD_CTRL, FEMME_MOD_SHIFT, FEMME_MOD_SUPER,
};
use gpui::{Modifiers, MouseButton, NavigationDirection};

/// The modifier keys held, as the interface's bits.
pub fn modifiers(m: &Modifiers) -> u32 {
    [
        (m.shift, FEMME_MOD_SHIFT),
        (m.control, FEMME_MOD_CTRL),
        (m.alt, FEMME_MOD_ALT),
        (m.platform, FEMME_MOD_SUPER),
    ]
    .iter()
    .filter(|(held, _)| *held)
    .fold(0, |bits, (_, bit)| bits | bit)
}

pub fn button(b: MouseButton) -> u32 {
    match b {
        MouseButton::Left => FEMME_BUTTON_LEFT,
        MouseButton::Right => FEMME_BUTTON_RIGHT,
        MouseButton::Middle => FEMME_BUTTON_MIDDLE,
        MouseButton::Navigate(NavigationDirection::Back) => FEMME_BUTTON_BACK,
        MouseButton::Navigate(NavigationDirection::Forward) => FEMME_BUTTON_FORWARD,
    }
}

/// The key number for a key as gpui names it (`"w"`, `"left"`, `"f5"`): 0 for a key that has
/// no place on a US keyboard, whose typed text still reaches the app.
pub fn usage(name: &str) -> u32 {
    let mut letters = name.chars();
    if let (Some(only), None) = (letters.next(), letters.next()) {
        return key::from_us_char(only);
    }
    match name {
        "enter" => key::ENTER,
        "escape" => key::ESCAPE,
        "backspace" => key::BACKSPACE,
        "tab" => key::TAB,
        "space" => key::SPACE,
        "left" => key::ARROW_LEFT,
        "right" => key::ARROW_RIGHT,
        "up" => key::ARROW_UP,
        "down" => key::ARROW_DOWN,
        "home" => key::HOME,
        "end" => key::END,
        "pageup" => key::PAGE_UP,
        "pagedown" => key::PAGE_DOWN,
        "delete" => key::DELETE,
        "insert" => key::INSERT,
        "menu" => key::CONTEXT_MENU,
        _ => match name.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
            Some(n @ 1..=12) => key::F1 + n - 1,
            _ => key::UNKNOWN,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_the_place_its_letter_has_on_a_us_keyboard() {
        assert_eq!(usage("w"), key::W);
        assert_eq!(usage("W"), key::W);
        assert_eq!(usage("1"), key::DIGIT1);
        assert_eq!(usage("space"), key::SPACE);
        assert_eq!(usage("left"), key::ARROW_LEFT);
        assert_eq!(usage("f1"), key::F1);
        assert_eq!(usage("f12"), key::F12);
        // No such key on a US keyboard: no place, the text alone goes through.
        assert_eq!(usage("ş"), key::UNKNOWN);
        assert_eq!(usage("f13"), key::UNKNOWN);
        assert_eq!(usage("fn"), key::UNKNOWN);
        assert_eq!(usage(""), key::UNKNOWN);
    }

    #[test]
    fn modifiers_and_buttons() {
        let held = Modifiers {
            shift: true,
            platform: true,
            ..Default::default()
        };
        assert_eq!(modifiers(&held), FEMME_MOD_SHIFT | FEMME_MOD_SUPER);
        assert_eq!(modifiers(&Modifiers::default()), 0);
        assert_eq!(button(MouseButton::Left), FEMME_BUTTON_LEFT);
        assert_eq!(
            button(MouseButton::Navigate(NavigationDirection::Back)),
            FEMME_BUTTON_BACK
        );
    }
}
