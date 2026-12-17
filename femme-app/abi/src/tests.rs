//! The layout is the interface: a size or an offset that moves breaks every built app, so
//! each one is pinned here. The header is checked against the same numbers.

use super::*;
use core::mem::{align_of, offset_of, size_of};

const HEADER: &str = include_str!("../femme_app.h");

/// The value of `#define NAME value` in the header.
fn define(name: &str) -> Option<u64> {
    HEADER.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some("#define") && words.next() == Some(name)).then_some(())?;
        let value = words.next()?;
        match value.strip_prefix("0x") {
            Some(hex) => u64::from_str_radix(hex, 16).ok(),
            None => value.parse().ok(),
        }
    })
}

#[test]
fn only_the_exact_version_is_accepted() {
    assert_eq!(check_abi(FEMME_APP_ABI), Ok(()));
    for other in [0, FEMME_APP_ABI + 1, u32::MAX] {
        let refused = check_abi(other).unwrap_err();
        assert_eq!((refused.library, refused.host), (other, FEMME_APP_ABI));
    }
    let words = check_abi(7).unwrap_err().to_string();
    assert!(
        words.contains("version 7") && words.contains("version 1"),
        "{words}"
    );
}

#[cfg(target_pointer_width = "64")]
#[test]
fn layout_on_64_bit() {
    assert_eq!(
        (size_of::<FemmeWayland>(), align_of::<FemmeWayland>()),
        (16, 8)
    );
    assert_eq!((size_of::<FemmeXlib>(), align_of::<FemmeXlib>()), (32, 8));
    assert_eq!((size_of::<FemmeXcb>(), align_of::<FemmeXcb>()), (24, 8));
    assert_eq!(size_of::<FemmeSurfaceHandles>(), 48);
    assert_eq!(
        (size_of::<FemmeSurface>(), align_of::<FemmeSurface>()),
        (56, 8)
    );
    assert_eq!(offset_of!(FemmeSurface, handles), 8);
    assert_eq!(offset_of!(FemmeXlib, window), 8);
    assert_eq!(offset_of!(FemmeXlib, visual_id), 16);
    assert_eq!(offset_of!(FemmeXlib, screen), 24);
    assert_eq!(offset_of!(FemmeXcb, window), 8);
    assert_eq!(offset_of!(FemmeXcb, visual_id), 12);
    assert_eq!(offset_of!(FemmeXcb, screen), 16);

    assert_eq!((size_of::<FemmeInput>(), align_of::<FemmeInput>()), (56, 8));
    assert_eq!(offset_of!(FemmeInput, text), 40);
    assert_eq!(offset_of!(FemmeInput, text_len), 48);
}

#[test]
fn layout_on_every_target() {
    assert_eq!((size_of::<FemmeSize>(), align_of::<FemmeSize>()), (12, 4));
    assert_eq!(offset_of!(FemmeSize, scale), 8);
    // the fields of an event before its pointer are ten 4-byte numbers, in this order
    assert_eq!(offset_of!(FemmeInput, kind), 0);
    assert_eq!(offset_of!(FemmeInput, modifiers), 4);
    assert_eq!(offset_of!(FemmeInput, x), 8);
    assert_eq!(offset_of!(FemmeInput, y), 12);
    assert_eq!(offset_of!(FemmeInput, dx), 16);
    assert_eq!(offset_of!(FemmeInput, dy), 20);
    assert_eq!(offset_of!(FemmeInput, button), 24);
    assert_eq!(offset_of!(FemmeInput, wheel_unit), 28);
    assert_eq!(offset_of!(FemmeInput, key), 32);
    assert_eq!(offset_of!(FemmeInput, repeat), 36);
    // every handle set fits the union's fixed size, with room to spare for a later kind
    assert!(size_of::<FemmeXlib>() <= size_of::<[u64; 6]>());
    assert_eq!(size_of::<FemmeApp>(), 0);
}

#[test]
fn a_surface_gives_back_only_its_own_kind() {
    let mut a = 1u8;
    let p = (&mut a as *mut u8).cast::<c_void>();

    let w = FemmeSurface::wayland(p, p);
    assert_eq!(
        w.as_wayland(),
        Some(FemmeWayland {
            display: p,
            surface: p
        })
    );
    assert!(w.as_xlib().is_none() && w.as_xcb().is_none());

    let x = FemmeSurface::xlib(p, 77, 33, 2);
    assert_eq!(
        x.as_xlib().map(|x| (x.window, x.visual_id, x.screen)),
        Some((77, 33, 2))
    );
    assert!(x.as_wayland().is_none() && x.as_xcb().is_none());

    let c = FemmeSurface::xcb(p, 78, 0, 0);
    assert_eq!(c.as_xcb().map(|c| c.window), Some(78));
    assert!(c.as_wayland().is_none() && c.as_xlib().is_none());
}

#[test]
fn a_surface_with_a_null_handle_or_an_unknown_kind_is_nothing() {
    let null = core::ptr::null_mut();
    let mut a = 1u8;
    let p = (&mut a as *mut u8).cast::<c_void>();
    assert!(FemmeSurface::wayland(null, p).as_wayland().is_none());
    assert!(FemmeSurface::wayland(p, null).as_wayland().is_none());
    assert!(FemmeSurface::xlib(p, 0, 0, 0).as_xlib().is_none());
    assert!(FemmeSurface::xcb(null, 5, 0, 0).as_xcb().is_none());

    let mut later = FemmeSurface::wayland(p, p);
    later.kind = 4;
    assert!(later.as_wayland().is_none() && later.as_xlib().is_none() && later.as_xcb().is_none());
}

#[test]
fn the_text_of_a_key_event() {
    let typed = "ş";
    let mut down = FemmeInput::new(FEMME_INPUT_KEY_DOWN);
    // SAFETY: null text.
    assert_eq!(unsafe { down.text() }, None);
    down.text = typed.as_ptr();
    down.text_len = typed.len();
    // SAFETY: `typed` outlives the event.
    assert_eq!(unsafe { down.text() }, Some("ş"));
    // half of a two-byte letter is not text
    down.text_len = 1;
    // SAFETY: still inside `typed`.
    assert_eq!(unsafe { down.text() }, None);
}

#[test]
fn keys_are_hid_usages() {
    assert_eq!((key::A, key::Z, key::W), (0x04, 0x1D, 0x1A));
    assert_eq!((key::DIGIT1, key::DIGIT0), (0x1E, 0x27));
    assert_eq!((key::ARROW_RIGHT, key::ARROW_UP), (0x4F, 0x52));
    assert_eq!(key::from_us_char('w'), key::W);
    assert_eq!(key::from_us_char('W'), key::W);
    assert_eq!(key::from_us_char('7'), key::DIGIT7);
    assert_eq!(key::from_us_char('0'), key::DIGIT0);
    assert_eq!(key::from_us_char(' '), key::SPACE);
    assert_eq!(key::from_us_char('ş'), key::UNKNOWN);

    let mut seen = std::collections::HashSet::new();
    for (name, usage) in key::ALL {
        assert!(seen.insert(usage), "{name} repeats usage {usage:#x}");
    }
}

#[test]
fn the_header_has_the_same_numbers() {
    let same = [
        ("FEMME_APP_ABI", FEMME_APP_ABI),
        ("FEMME_SURFACE_WAYLAND", FEMME_SURFACE_WAYLAND),
        ("FEMME_SURFACE_XLIB", FEMME_SURFACE_XLIB),
        ("FEMME_SURFACE_XCB", FEMME_SURFACE_XCB),
        ("FEMME_INPUT_POINTER_MOVE", FEMME_INPUT_POINTER_MOVE),
        ("FEMME_INPUT_POINTER_DOWN", FEMME_INPUT_POINTER_DOWN),
        ("FEMME_INPUT_POINTER_UP", FEMME_INPUT_POINTER_UP),
        ("FEMME_INPUT_POINTER_LEAVE", FEMME_INPUT_POINTER_LEAVE),
        ("FEMME_INPUT_WHEEL", FEMME_INPUT_WHEEL),
        ("FEMME_INPUT_PINCH", FEMME_INPUT_PINCH),
        ("FEMME_INPUT_KEY_DOWN", FEMME_INPUT_KEY_DOWN),
        ("FEMME_INPUT_KEY_UP", FEMME_INPUT_KEY_UP),
        ("FEMME_INPUT_FOCUS_IN", FEMME_INPUT_FOCUS_IN),
        ("FEMME_INPUT_FOCUS_OUT", FEMME_INPUT_FOCUS_OUT),
        ("FEMME_BUTTON_LEFT", FEMME_BUTTON_LEFT),
        ("FEMME_BUTTON_RIGHT", FEMME_BUTTON_RIGHT),
        ("FEMME_BUTTON_MIDDLE", FEMME_BUTTON_MIDDLE),
        ("FEMME_BUTTON_BACK", FEMME_BUTTON_BACK),
        ("FEMME_BUTTON_FORWARD", FEMME_BUTTON_FORWARD),
        ("FEMME_WHEEL_PIXELS", FEMME_WHEEL_PIXELS),
        ("FEMME_WHEEL_LINES", FEMME_WHEEL_LINES),
        ("FEMME_MOD_SHIFT", FEMME_MOD_SHIFT),
        ("FEMME_MOD_CTRL", FEMME_MOD_CTRL),
        ("FEMME_MOD_ALT", FEMME_MOD_ALT),
        ("FEMME_MOD_SUPER", FEMME_MOD_SUPER),
        ("FEMME_INTENT_MAX_LEN", intent::MAX_LEN as u32),
    ];
    for (name, value) in same {
        assert_eq!(define(name), Some(value as u64), "{name}");
    }
    for (name, usage) in key::ALL {
        let name = format!("FEMME_KEY_{name}");
        assert_eq!(define(&name), Some(*usage as u64), "{name}");
    }
    // and no key in the header that the crate does not have
    let in_header = HEADER
        .lines()
        .filter(|l| l.starts_with("#define FEMME_KEY_"))
        .count();
    assert_eq!(in_header, key::ALL.len());
}

#[test]
fn the_header_declares_the_seven_functions() {
    for symbol in SYMBOLS {
        assert!(HEADER.contains(&format!("{symbol}(")), "{symbol}");
    }
}
