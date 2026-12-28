//! Where dictated words go when they are ready.

use std::path::{Path, PathBuf};

use gpui::{AppContext as _, Modifiers, TestAppContext};

use super::again_tests::Rig;
use super::*;
use crate::dictation::{Dictation, State};

/// Shows `sid`, as a click in the sidebar and the drawing after it do.
fn show(rig: &mut Rig, sid: Sid) {
    let composer = rig.composer.clone();
    rig.cx.update(|window, cx| {
        composer.update(cx, |c, cx| {
            c.set_session(Some(sid), cx);
            let input = c.ensure_input(window, cx);
            c.sync_input(&input, window, cx);
        })
    });
}

fn heard(rig: &mut Rig, sid: Sid, text: &str) {
    let composer = rig.composer.clone();
    rig.cx.update(|window, cx| {
        composer.update(cx, |c, cx| c.heard(sid, Ok(text.into()), window, cx))
    });
}

fn shown(rig: &mut Rig) -> String {
    let composer = rig.composer.clone();
    rig.cx.update(|_, cx| {
        let c = composer.read(cx);
        c.input.as_ref().unwrap().read(cx).value().to_string()
    })
}

#[gpui::test]
fn words_go_to_the_chat_they_were_said_in(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let composer = rig.composer.clone();
    let spoken_in = rig.cx.update(|_, cx| composer.read(cx).session).unwrap();
    let other = Sid::new();
    heard(&mut rig, spoken_in, "bir");
    assert_eq!(shown(&mut rig), "bir ");

    // he goes to another chat while the next words are being written
    show(&mut rig, other);
    heard(&mut rig, spoken_in, "iki");
    assert_eq!(shown(&mut rig), "", "not into the chat on show");
    show(&mut rig, spoken_in);
    assert_eq!(shown(&mut rig), "bir iki ");
}

#[gpui::test]
fn words_that_come_before_the_box_has_switched_go_to_their_own_chat(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let composer = rig.composer.clone();
    let spoken_in = rig.cx.update(|_, cx| composer.read(cx).session).unwrap();
    let other = Sid::new();
    show(&mut rig, other);
    heard(&mut rig, other, "other");
    // back on show, but the box still holds the other chat's text until the next drawing
    rig.cx
        .update(|_, cx| composer.update(cx, |c, cx| c.set_session(Some(spoken_in), cx)));
    heard(&mut rig, spoken_in, "mine");
    show(&mut rig, spoken_in);
    assert_eq!(shown(&mut rig), "mine ");
    show(&mut rig, other);
    assert_eq!(shown(&mut rig), "other ");
}

fn ctrl_alt(down: bool) -> Modifiers {
    Modifiers {
        control: down,
        alt: down,
        ..Modifiers::default()
    }
}

/// The message box hears that Ctrl+Alt went down, or up. Nothing that waits runs yet: words are
/// only there after `run_until_parked`.
fn keys(rig: &mut Rig, down: bool) {
    let ev = ModifiersChangedEvent {
        modifiers: ctrl_alt(down),
        capslock: Default::default(),
    };
    let composer = rig.composer.clone();
    rig.cx.update(|window, cx| {
        composer.update(cx, |c, cx| c.on_modifiers(&ev, window, cx));
    });
}

/// Holds Ctrl+Alt long enough to be meant: the file that is recorded into.
fn speak(rig: &mut Rig, d: &Entity<Dictation>) -> PathBuf {
    keys(rig, true);
    let wav = rig
        .cx
        .update(|_, cx| d.read(cx).take())
        .expect("it records");
    std::thread::sleep(TAP);
    wav
}

/// The words a take is heard as.
fn words(wav: &Path) -> String {
    wav.file_stem().unwrap().to_str().unwrap().to_owned()
}

fn with_dictation(rig: &mut Rig) -> Entity<Dictation> {
    let composer = rig.composer.clone();
    rig.cx.update(|_, cx| {
        let d = cx.new(|_| Dictation::rehearsal());
        composer.update(cx, |c, _| c.set_dictation(d.clone()));
        d
    })
}

fn state(rig: &mut Rig, d: &Entity<Dictation>) -> State {
    rig.cx.update(|_, cx| d.read(cx).state())
}

#[gpui::test(iterations = 10)]
fn two_takes_in_a_row_are_both_written_in_order(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let d = with_dictation(&mut rig);
    let one = speak(&mut rig, &d);
    keys(&mut rig, false);
    // the next sentence, before the words of the first are there
    assert_eq!(shown(&mut rig), "");
    let two = speak(&mut rig, &d);
    assert_ne!(one, two);
    rig.cx.run_until_parked();
    assert_eq!(shown(&mut rig), format!("{} ", words(&one)));
    assert!(!one.exists());
    assert!(two.exists(), "still recorded into");
    assert_eq!(state(&mut rig, &d), State::Recording);
    keys(&mut rig, false);
    assert_eq!(state(&mut rig, &d), State::Ready, "the microphone is off");
    // and a third, before the second is written: whichever is read first, the order stays
    let three = speak(&mut rig, &d);
    assert_eq!(shown(&mut rig), format!("{} ", words(&one)));
    keys(&mut rig, false);
    rig.cx.run_until_parked();
    let all = format!("{} {} {} ", words(&one), words(&two), words(&three));
    assert_eq!(shown(&mut rig), all);
    assert_eq!(state(&mut rig, &d), State::Ready);
    let composer = rig.composer.clone();
    assert!(rig.cx.update(|_, cx| composer.read(cx).dictating.is_none()));
}

#[gpui::test(iterations = 5)]
fn two_takes_reach_their_chat_when_another_is_on_show(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let d = with_dictation(&mut rig);
    let composer = rig.composer.clone();
    let spoken_in = rig.cx.update(|_, cx| composer.read(cx).session).unwrap();
    let other = Sid::new();
    let one = speak(&mut rig, &d);
    keys(&mut rig, false);
    assert_eq!(shown(&mut rig), "");
    let two = speak(&mut rig, &d);
    rig.cx.run_until_parked();
    assert_eq!(shown(&mut rig), format!("{} ", words(&one)));
    show(&mut rig, other);
    keys(&mut rig, false);
    assert_eq!(state(&mut rig, &d), State::Ready, "the microphone is off");
    rig.cx.run_until_parked();
    assert_eq!(shown(&mut rig), "");
    show(&mut rig, spoken_in);
    assert_eq!(shown(&mut rig), format!("{} {} ", words(&one), words(&two)));
}

#[gpui::test]
fn letting_go_unheard_still_ends_the_recording(cx: &mut TestAppContext) {
    let mut rig = Rig::new(cx);
    let d = with_dictation(&mut rig);
    let composer = rig.composer.clone();
    let one = speak(&mut rig, &d);
    // held: it goes on
    rig.cx.simulate_modifiers_change(ctrl_alt(true));
    rig.cx.executor().advance_clock(Duration::from_secs(5));
    rig.cx.run_until_parked();
    assert_eq!(state(&mut rig, &d), State::Recording);
    // the focus is elsewhere: the message box is not told
    rig.cx.simulate_modifiers_change(ctrl_alt(false));
    rig.cx.executor().advance_clock(Duration::from_secs(1));
    rig.cx.run_until_parked();
    assert_eq!(state(&mut rig, &d), State::Ready);
    assert_eq!(shown(&mut rig), format!("{} ", words(&one)));

    // the chat closes under the recording, and then he lets go
    speak(&mut rig, &d);
    rig.cx
        .update(|_, cx| composer.update(cx, |c, cx| c.set_session(None, cx)));
    keys(&mut rig, false);
    assert_eq!(state(&mut rig, &d), State::Ready);
}
