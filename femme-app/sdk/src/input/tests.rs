//! Input arrives as Bevy input: checked on a headless app (no GPU, no surface), the same
//! world an app's systems see.

use super::*;
use crate::surface;
use bevy::input::keyboard::KeyCode;
use bevy::input::mouse::AccumulatedMouseScroll;
use bevy::input::InputPlugin;
use bevy::window::{ExitCondition, PrimaryWindow, WindowEvent};
use femme_app_abi::key as hid;

// A 1000 x 500 pixel surface at scale 2: 500 x 250 logical.
fn app() -> (App, Entity) {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        InputPlugin,
        WindowPlugin {
            primary_window: None,
            exit_condition: ExitCondition::DontExit,
            close_when_requested: false,
            ..default()
        },
    ));
    app.init_resource::<Modifiers>().init_resource::<HeldKeys>();
    let size = FemmeSize {
        width: 1000,
        height: 500,
        scale: 2.0,
    };
    let window = app
        .world_mut()
        .spawn((surface::window(size), PrimaryWindow))
        .id();
    (app, window)
}

fn feed(app: &mut App, window: Entity, event: FemmeInput) {
    // SAFETY: the events built in these tests carry no text pointer, or one into a literal.
    let owned = unsafe { OwnedInput::copy(&event) };
    apply(app.world_mut(), window, &owned);
}

fn key(kind: u32, usage: u32, text: &'static str) -> FemmeInput {
    let mut e = FemmeInput::new(kind);
    e.key = usage;
    if !text.is_empty() {
        e.text = text.as_ptr();
        e.text_len = text.len();
    }
    e
}

fn window_events(app: &App) -> Vec<WindowEvent> {
    let messages = app.world().resource::<Messages<WindowEvent>>();
    messages.get_cursor().read(messages).cloned().collect()
}

#[test]
fn the_host_s_text_pointer_is_not_kept() {
    let typed = String::from("w");
    let mut e = FemmeInput::new(FEMME_INPUT_KEY_DOWN);
    e.text = typed.as_ptr();
    e.text_len = typed.len();
    // SAFETY: `typed` is alive here.
    let owned = unsafe { OwnedInput::copy(&e) };
    drop(typed);
    assert!(owned.event.text.is_null() && owned.event.text_len == 0);
    assert_eq!(owned.text.as_deref(), Some("w"));
}

#[test]
fn a_key_goes_down_and_comes_up_by_place_and_by_meaning() {
    let (mut app, window) = app();
    feed(&mut app, window, key(FEMME_INPUT_KEY_DOWN, hid::W, "w"));
    app.update();
    let places = app.world().resource::<ButtonInput<KeyCode>>();
    assert!(places.pressed(KeyCode::KeyW) && places.just_pressed(KeyCode::KeyW));
    let meanings = app.world().resource::<ButtonInput<Key>>();
    assert!(meanings.pressed(Key::Character("w".into())));

    // the key up has no text, as hosts send it: the meaning must still be released
    feed(&mut app, window, key(FEMME_INPUT_KEY_UP, hid::W, ""));
    app.update();
    assert!(!app
        .world()
        .resource::<ButtonInput<KeyCode>>()
        .pressed(KeyCode::KeyW));
    let meanings = app.world().resource::<ButtonInput<Key>>();
    assert!(!meanings.pressed(Key::Character("w".into())));
    assert_eq!(meanings.get_pressed().count(), 0);
}

#[test]
fn a_key_the_host_could_not_place_still_types_and_is_released() {
    let (mut app, window) = app();
    feed(
        &mut app,
        window,
        key(FEMME_INPUT_KEY_DOWN, hid::UNKNOWN, "ş"),
    );
    app.update();
    let typed: Vec<_> = {
        let messages = app.world().resource::<Messages<KeyboardInput>>();
        messages.get_cursor().read(messages).cloned().collect()
    };
    assert_eq!(typed.len(), 1);
    assert_eq!(typed[0].text.as_deref(), Some("ş"));
    assert!(matches!(typed[0].key_code, KeyCode::Unidentified(_)));

    feed(&mut app, window, key(FEMME_INPUT_KEY_UP, hid::UNKNOWN, ""));
    app.update();
    assert_eq!(
        app.world()
            .resource::<ButtonInput<Key>>()
            .get_pressed()
            .count(),
        0
    );
}

#[test]
fn a_repeat_is_marked_and_named_keys_have_names() {
    let (mut app, window) = app();
    let mut again = key(FEMME_INPUT_KEY_DOWN, hid::ARROW_LEFT, "");
    feed(&mut app, window, again);
    again.repeat = 1;
    feed(&mut app, window, again);
    let messages = app.world().resource::<Messages<KeyboardInput>>();
    let sent: Vec<_> = messages.get_cursor().read(messages).cloned().collect();
    assert_eq!(
        sent.iter().map(|k| k.repeat).collect::<Vec<_>>(),
        [false, true]
    );
    assert!(sent
        .iter()
        .all(|k| k.logical_key == Key::ArrowLeft && k.text.is_none()));
    assert_eq!(app.world().resource::<HeldKeys>().0.len(), 1);
}

#[test]
fn the_pointer_is_in_physical_pixels_and_bevy_gets_logical_ones() {
    let (mut app, window) = app();
    feed(
        &mut app,
        window,
        FemmeInput::new(FEMME_INPUT_POINTER_MOVE).at(200.0, 100.0),
    );
    let win = app.world().get::<Window>(window).unwrap();
    assert_eq!(
        win.physical_cursor_position(),
        Some(Vec2::new(200.0, 100.0))
    );
    assert_eq!(win.cursor_position(), Some(Vec2::new(100.0, 50.0)));

    feed(
        &mut app,
        window,
        FemmeInput::new(FEMME_INPUT_POINTER_MOVE).at(210.0, 100.0),
    );
    let events = window_events(&app);
    // entered, moved (no distance yet), moved by 10 px = 5 logical, and the raw motion
    assert!(matches!(events[0], WindowEvent::CursorEntered(_)));
    assert!(matches!(&events[1], WindowEvent::CursorMoved(m) if m.delta.is_none()));
    assert!(matches!(&events[2], WindowEvent::CursorMoved(m)
            if m.position == Vec2::new(105.0, 50.0) && m.delta == Some(Vec2::new(5.0, 0.0))));
    assert!(matches!(&events[3], WindowEvent::MouseMotion(m) if m.delta == Vec2::new(10.0, 0.0)));
    assert_eq!(events.len(), 4);

    feed(&mut app, window, FemmeInput::new(FEMME_INPUT_POINTER_LEAVE));
    assert_eq!(
        app.world().get::<Window>(window).unwrap().cursor_position(),
        None
    );
    assert!(matches!(
        window_events(&app).last(),
        Some(WindowEvent::CursorLeft(_))
    ));
}

#[test]
fn a_click_moves_the_cursor_there_first() {
    let (mut app, window) = app();
    let mut down = FemmeInput::new(FEMME_INPUT_POINTER_DOWN).at(40.0, 60.0);
    down.button = FEMME_BUTTON_LEFT;
    feed(&mut app, window, down);
    app.update();
    assert!(app
        .world()
        .resource::<ButtonInput<MouseButton>>()
        .just_pressed(MouseButton::Left));
    let win = app.world().get::<Window>(window).unwrap();
    assert_eq!(win.cursor_position(), Some(Vec2::new(20.0, 30.0)));

    let mut up = down;
    up.kind = FEMME_INPUT_POINTER_UP;
    feed(&mut app, window, up);
    app.update();
    let buttons = app.world().resource::<ButtonInput<MouseButton>>();
    assert!(buttons.just_released(MouseButton::Left) && !buttons.pressed(MouseButton::Left));
}

#[test]
fn the_wheel_adds_up_in_its_unit() {
    let (mut app, window) = app();
    let mut wheel = FemmeInput::new(FEMME_INPUT_WHEEL).at(10.0, 10.0);
    wheel.dy = 1.0;
    wheel.wheel_unit = FEMME_WHEEL_LINES;
    feed(&mut app, window, wheel);
    feed(&mut app, window, wheel);
    app.update();
    let total = app.world().resource::<AccumulatedMouseScroll>();
    assert_eq!(
        (total.unit, total.delta),
        (MouseScrollUnit::Line, Vec2::new(0.0, 2.0))
    );
}

#[test]
fn losing_the_focus_releases_the_keys() {
    let (mut app, window) = app();
    feed(&mut app, window, FemmeInput::new(FEMME_INPUT_FOCUS_IN));
    assert!(app.world().get::<Window>(window).unwrap().focused);
    feed(
        &mut app,
        window,
        key(FEMME_INPUT_KEY_DOWN, hid::SHIFT_LEFT, ""),
    );
    app.update();
    assert!(app
        .world()
        .resource::<ButtonInput<KeyCode>>()
        .pressed(KeyCode::ShiftLeft));

    feed(&mut app, window, FemmeInput::new(FEMME_INPUT_FOCUS_OUT));
    app.update();
    assert!(!app.world().get::<Window>(window).unwrap().focused);
    assert_eq!(
        app.world()
            .resource::<ButtonInput<KeyCode>>()
            .get_pressed()
            .count(),
        0
    );
    assert_eq!(
        app.world()
            .resource::<ButtonInput<Key>>()
            .get_pressed()
            .count(),
        0
    );
    assert!(app.world().resource::<HeldKeys>().0.is_empty());
}

#[test]
fn the_held_modifiers_follow_every_event() {
    let (mut app, window) = app();
    let mut moved = FemmeInput::new(FEMME_INPUT_POINTER_MOVE).at(1.0, 1.0);
    moved.modifiers = FEMME_MOD_SHIFT | FEMME_MOD_SUPER;
    feed(&mut app, window, moved);
    let held = *app.world().resource::<Modifiers>();
    assert!(held.shift && held.logo && !held.ctrl && !held.alt);
    feed(&mut app, window, FemmeInput::new(FEMME_INPUT_POINTER_LEAVE));
    assert_eq!(*app.world().resource::<Modifiers>(), Modifiers::default());
}

#[test]
fn what_this_build_does_not_know_is_ignored() {
    let (mut app, window) = app();
    feed(&mut app, window, FemmeInput::new(999));
    let mut odd_button = FemmeInput::new(FEMME_INPUT_POINTER_DOWN).at(f32::NAN, 5.0);
    odd_button.button = 77;
    feed(&mut app, window, odd_button);
    assert!(window_events(&app).is_empty());
    assert_eq!(
        app.world().get::<Window>(window).unwrap().cursor_position(),
        None
    );
}
