//! FEMME's pointer and keyboard events, forwarded to the app on show.

use femme_app_abi::{
    FemmeInput, FEMME_INPUT_KEY_DOWN, FEMME_INPUT_KEY_UP, FEMME_INPUT_PINCH,
    FEMME_INPUT_POINTER_DOWN, FEMME_INPUT_POINTER_MOVE, FEMME_INPUT_POINTER_UP, FEMME_INPUT_WHEEL,
    FEMME_WHEEL_LINES, FEMME_WHEEL_PIXELS,
};
use gpui::{
    Context, KeyDownEvent, KeyUpEvent, Modifiers, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PinchEvent, Pixels, Point, ScrollDelta, ScrollEvent, Window,
};

use super::{input, AppScreen, LINES_A_NOTCH, OVERLAP};

impl AppScreen {
    /// An event at `position` of the window, as the app counts positions: physical pixels
    /// from its own corner.
    fn at(
        &self,
        kind: u32,
        position: Point<Pixels>,
        held: &Modifiers,
        window: &Window,
    ) -> FemmeInput {
        let origin = self.bounds.map(|b| b.origin).unwrap_or_default();
        let scale = window.scale_factor();
        let mut event = FemmeInput::new(kind).at(
            (f32::from(position.x - origin.x) + OVERLAP) * scale,
            (f32::from(position.y - origin.y) + OVERLAP) * scale,
        );
        event.modifiers = input::modifiers(held);
        event
    }

    pub(super) fn mouse_move(
        &mut self,
        e: &MouseMoveEvent,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        self.send(self.at(FEMME_INPUT_POINTER_MOVE, e.position, &e.modifiers, window));
    }

    pub(super) fn mouse_down(
        &mut self,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A click in the app gives it the keyboard, as in any other part of FEMME.
        window.focus(&self.focus, cx);
        let mut event = self.at(FEMME_INPUT_POINTER_DOWN, e.position, &e.modifiers, window);
        event.button = input::button(e.button);
        self.send(event);
    }

    pub(super) fn mouse_up(
        &mut self,
        e: &MouseUpEvent,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        let mut event = self.at(FEMME_INPUT_POINTER_UP, e.position, &e.modifiers, window);
        event.button = input::button(e.button);
        self.send(event);
    }

    pub(super) fn wheel(&mut self, e: &ScrollEvent, window: &mut Window, _: &mut Context<Self>) {
        let mut event = self.at(FEMME_INPUT_WHEEL, e.position, &e.modifiers, window);
        match e.delta {
            ScrollDelta::Lines(by) => {
                event.dx = by.x / LINES_A_NOTCH;
                event.dy = by.y / LINES_A_NOTCH;
                event.wheel_unit = FEMME_WHEEL_LINES;
            }
            ScrollDelta::Pixels(by) => {
                event.dx = f32::from(by.x);
                event.dy = f32::from(by.y);
                event.wheel_unit = FEMME_WHEEL_PIXELS;
            }
        }
        self.send(event);
    }

    pub(super) fn pinch(&mut self, e: &PinchEvent, window: &mut Window, _: &mut Context<Self>) {
        let mut event = self.at(FEMME_INPUT_PINCH, e.position, &e.modifiers, window);
        event.dx = e.delta;
        self.send(event);
    }

    pub(super) fn key_down(&mut self, e: &KeyDownEvent, _: &mut Window, _: &mut Context<Self>) {
        let mut event = FemmeInput::new(FEMME_INPUT_KEY_DOWN);
        event.modifiers = input::modifiers(&e.keystroke.modifiers);
        event.key = input::usage(&e.keystroke.key);
        event.repeat = u32::from(e.is_held);
        // `e` outlives the call below, and so does the text it holds.
        if let Some(text) = &e.keystroke.key_char {
            event.text = text.as_ptr();
            event.text_len = text.len();
        }
        self.send(event);
    }

    pub(super) fn key_up(&mut self, e: &KeyUpEvent, _: &mut Window, _: &mut Context<Self>) {
        let mut event = FemmeInput::new(FEMME_INPUT_KEY_UP);
        event.modifiers = input::modifiers(&e.keystroke.modifiers);
        event.key = input::usage(&e.keystroke.key);
        self.send(event);
    }
}
