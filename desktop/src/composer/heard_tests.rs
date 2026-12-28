//! Where dictated words go when they are ready.

use gpui::TestAppContext;

use super::again_tests::Rig;
use super::*;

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
