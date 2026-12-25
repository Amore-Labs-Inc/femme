use femme_proto::state::{Item as Entry_, ItemKind, ItemStatus, Row};
use femme_proto::Id;
use gpui::{size, RenderImage, TestAppContext, VisualTestContext};

use super::*;
use crate::picture::tests::{pass, png, textures, trace, RED};

fn picture(format: ImageFormat) -> Image {
    Image::from_bytes(format, Vec::new())
}

#[test]
fn a_picture_is_copied_or_opened() {
    for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Webp] {
        assert_eq!(entries(&picture(format)), [Entry::Copy, Entry::Open]);
    }
}

#[test]
fn a_vector_picture_is_only_opened() {
    assert_eq!(entries(&picture(ImageFormat::Svg)), [Entry::Open]);
}

#[test]
fn the_rows_are_worded_for_the_user() {
    assert_eq!(Entry::Copy.label(), "copy image");
    assert_eq!(Entry::Open.label(), "open");
}

/// A chat in which the agent showed `n` pictures, one a message, in a window.
fn chat(n: u64, cx: &mut TestAppContext) -> (Entity<Transcript>, &mut VisualTestContext) {
    cx.update(gpui_component::init);
    let (chat, cx) = cx.add_window_view(|_, cx| Transcript::new(None, cx));
    cx.simulate_resize(size(px(900.), px(700.)));
    chat.update(cx, |t, cx| {
        t.set_session(Some(Id(1)), cx);
        let rows: Vec<_> = (1..=n).map(|seq| Row::Item(shows(seq))).collect();
        t.items.apply_rows(&rows);
        t.refresh(cx);
    });
    cx.run_until_parked();
    (chat, cx)
}

fn path(seq: u64) -> String {
    format!("/box/{seq}.png")
}

fn shows(seq: u64) -> Entry_ {
    let text = format!("Attached: {}", path(seq));
    Entry_ {
        sid: Id(1),
        item_id: format!("m{seq}"),
        seq,
        rev: 1,
        kind: ItemKind::AssistantMessage,
        status: ItemStatus::Completed,
        preview: text.clone(),
        body: Some(serde_json::json!({ "text": text }).to_string()),
        blob_hash: None,
        ts: 1_000 * seq as i64,
        parent: None,
    }
}

/// The box answers for every picture asked for so far.
fn arrive(chat: &Entity<Transcript>, cx: &mut VisualTestContext) {
    chat.update(cx, |t, cx| {
        let asked = t.thumbs.iter().filter(|(_, t)| matches!(t, Thumb::Loading));
        let asked: Vec<_> = asked.map(|(path, _)| path.clone()).collect();
        for (i, path) in asked.into_iter().enumerate() {
            let bytes = png(400 + i as u32, 300, RED).bytes().to_vec();
            t.thumb_from(path, "a.png".into(), bytes, SHOWN, cx);
        }
    });
    cx.run_until_parked();
}

fn made(chat: &Entity<Transcript>, cx: &mut VisualTestContext) -> Vec<RenderImage> {
    chat.read_with(cx, |t, _| {
        let ready = t.thumbs.values().filter_map(|t| match t {
            Thumb::Ready { copies, .. } => Some(copies.clone()),
            _ => None,
        });
        ready
            .flat_map(|c| c.images().map(|i| trace(&i)).collect::<Vec<_>>())
            .collect()
    })
}

#[gpui::test]
fn the_pictures_of_a_chat_that_is_left_are_freed(cx: &mut TestAppContext) {
    let (chat, cx) = chat(3, cx);
    arrive(&chat, cx);
    let copies = made(&chat, cx);
    assert!(!copies.is_empty());
    assert!(textures(&copies, cx) > 0, "they are drawn");
    pass(3000, cx);
    assert!(
        textures(&copies, cx) > 0,
        "they stay while the chat is open"
    );
    chat.update(cx, |t, cx| t.set_session(Some(Id(2)), cx));
    cx.run_until_parked();
    pass(3000, cx);
    assert_eq!(textures(&copies, cx), 0);
}

#[gpui::test]
fn a_previews_copy_is_made_when_it_opens_and_goes_with_it(cx: &mut TestAppContext) {
    let (chat, cx) = chat(1, cx);
    arrive(&chat, cx);
    let preview = chat.update(cx, |t, cx| match t.thumbs.values().next() {
        Some(Thumb::Ready { image, copies, .. }) => Preview::open("a.png", image, copies, cx),
        _ => panic!("no picture"),
    });
    assert!(preview.read_with(cx, |p, cx| {
        p.stand_in.is_some() && p.sharp.read(cx).in_box(preview_box()).is_none()
    }));
    cx.run_until_parked();
    let sharp = preview.read_with(cx, |p, cx| {
        p.sharp.read(cx).in_box(preview_box()).expect("it is made")
    });
    let image = Arc::downgrade(&sharp.image);
    drop((sharp, preview));
    cx.update(|_, _| {});
    pass(1000, cx);
    assert_eq!(image.strong_count(), 0);
}

#[gpui::test]
fn a_picture_that_is_ready_after_its_chat_was_left_is_not_kept(cx: &mut TestAppContext) {
    let (chat, cx) = chat(1, cx);
    chat.update(cx, |t, cx| {
        let bytes = png(400, 300, RED).bytes().to_vec();
        t.thumb_from(path(1), "a.png".into(), bytes, SHOWN, cx);
        t.set_session(Some(Id(2)), cx);
    });
    cx.run_until_parked();
    chat.read_with(cx, |t, _| assert!(t.thumbs.is_empty()));
}

#[gpui::test]
fn another_screen_gets_copies_of_its_own_and_the_old_ones_go(cx: &mut TestAppContext) {
    let (chat, cx) = chat(1, cx);
    arrive(&chat, cx);
    let old = made(&chat, cx);
    let window = cx.update(|window, _| window.window_handle());
    cx.simulate_window_scale_factor_change(window, 1.5);
    cx.run_until_parked();
    chat.read_with(cx, |t, _| match t.thumbs.values().next() {
        Some(Thumb::Ready { copies, .. }) => assert_eq!(copies.sf, 1.5),
        _ => panic!("the picture was lost"),
    });
    pass(3000, cx);
    assert_eq!(textures(&old, cx), 0);
}

#[test]
fn a_thumbnail_and_its_preview_fit_inside_their_rules() {
    for side in [(THUMB, THUMB), SHOWN] {
        let (Fit::Whole(w, h), Fit::Whole(pw, ph)) = (thumb_box(side), preview_box()) else {
            panic!("two whole boxes");
        };
        assert!(w < side.0 && h < side.1);
        assert!(pw < PREVIEW.0 && ph < PREVIEW.1 - PREVIEW_TITLE);
    }
}
