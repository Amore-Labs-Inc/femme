//! Comments that are not sent outlive the panel: the chat is closed, the app ends or falls over, and
//! they are there again. Every panel here is a new one over the same folder, and none is told that it
//! ends.

use std::path::Path;

use gpui::{Focusable as _, TestAppContext};

use super::super::diff::Which;
use super::super::panel::{Row, ToApp};
use super::super::saved::{marks, tests::Scratch, Store};
use super::{changed, lines, stage_with, text, Stage, SID};

/// What is kept in `dir`: the words, the first line, and whether it is half-written.
fn kept(dir: &Path) -> Vec<(String, usize, bool)> {
    let store = Store::open(dir, SID);
    let all = store.all().iter();
    all.map(|s| (s.comment.text.clone(), s.comment.from, s.unfinished))
        .collect()
}

/// All that is written under `dir`.
fn everything(dir: &Path) -> String {
    let mut all = String::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        match e.path().is_dir() {
            true => all += &everything(&e.path()),
            false => all += &std::fs::read_to_string(e.path()).unwrap(),
        }
    }
    all
}

impl Stage<'_> {
    /// Opens the box under `line` and types `words` into it, key by key.
    fn write(&mut self, line: usize, words: &str) {
        let panel = self.panel.clone();
        self.cx.update(|window, cx| {
            panel.update(cx, |p, cx| {
                p.press_line(Which::New, line, false, cx);
                p.drop_line(window, cx);
            });
        });
        self.cx.run_until_parked();
        self.cx.simulate_input(words);
    }

    fn open_box(&mut self) -> Option<(String, usize)> {
        self.panel.read_with(self.cx, |p, cx| {
            let d = p.draft.as_ref()?;
            let drawn = p.rows.contains(&Row::Editor);
            drawn.then(|| (d.text(cx), d.about().from))
        })
    }

    fn comments(&mut self) -> Vec<(u64, String, usize)> {
        let all = self.see(|p| p.comments());
        all.into_iter().map(|c| (c.id, c.text, c.from)).collect()
    }
}

#[gpui::test]
fn they_come_back_with_their_lines_and_the_box_with_its_words(cx: &mut TestAppContext) {
    let dir = Scratch::new();
    let mut work = changed(80, 40);
    work[50] = "TOKEN = hunter2".into();
    let mut s = stage_with(cx, &text(&work), Some(dir.path()));
    s.on(true);
    s.comment(40, "why this?");
    s.write(60, "half a though");
    s.cx.simulate_input("t");
    let is = |s: &str, at, begun| (s.to_owned(), at, begun);
    let all = [is("why this?", 40, false), is("half a thought", 60, true)];
    assert_eq!(kept(dir.path()), all, "the last letter is there");
    // of the file only the lines that he commented on are
    let there = everything(dir.path());
    assert!(there.contains("\"changed\"") && there.contains("\"line 61\""));
    assert!(
        !there.contains("hunter2") && !there.contains("line 60"),
        "{there}"
    );

    // while the app was away an agent put two lines on top
    let mut next = work.clone();
    next.splice(0..0, ["new".to_owned(), "newer".to_owned()]);
    let mut s = stage_with(cx, &text(&next), Some(dir.path()));
    s.on(true);
    assert_eq!(s.comments(), [(0, "why this?".into(), 42)]);
    assert_eq!(s.open_box(), Some(("half a thought".into(), 62)));
    let panel = s.panel.clone();
    let typing = s.cx.update(|window, cx| {
        let editor = panel.read(cx).draft.as_ref().unwrap().editor.clone();
        editor.focus_handle(cx).is_focused(window)
    });
    assert!(!typing, "it takes no keyboard");
    // it goes on where it was, and its number is nobody else's
    s.cx.update(|window, cx| panel.update(cx, |p, cx| p.add_comment(window, cx)));
    s.cx.run_until_parked();
    let now = [
        (0, "why this?".to_owned(), 42),
        (1, "half a thought".to_owned(), 62),
    ];
    assert_eq!(s.comments(), now);
    assert_eq!(
        kept(dir.path()),
        [is("why this?", 42, false), is("half a thought", 62, false)]
    );
}

#[gpui::test]
fn one_whose_lines_went_while_the_app_was_away_says_so(cx: &mut TestAppContext) {
    let dir = Scratch::new();
    let work = changed(80, 40);
    let mut s = stage_with(cx, &text(&work), Some(dir.path()));
    s.on(true);
    s.comment(40, "why this?");
    let mut next = work.clone();
    next.remove(40);
    for round in 0..2 {
        // the second time it is a comment that was gone when the app ended
        let mut s = stage_with(cx, &text(&next), Some(dir.path()));
        s.on(true);
        let c = s.see(|p| p.comments().remove(0));
        assert!(c.gone && c.quote == ["changed"], "{round}: {c:?}");
        assert_eq!(
            s.see(|p| p.comments_here().count()),
            1,
            "{round}: it is drawn"
        );
    }
    let mut s = stage_with(cx, &text(&work), Some(dir.path()));
    s.on(true);
    let c = s.see(|p| p.comments().remove(0));
    assert!(!c.gone && c.from == 40, "the lines are back: {c:?}");
}

/// These two lines have the same mark. One that took the place of the other is another line all the same.
#[gpui::test]
fn a_line_that_only_has_the_same_mark_is_not_its_line(cx: &mut TestAppContext) {
    let (mine, other) = ("line 30433", "line 66415");
    assert_eq!(marks(mine), marks(other));
    let dir = Scratch::new();
    let mut work = lines(80);
    work[40] = mine.into();
    let mut s = stage_with(cx, &text(&work), Some(dir.path()));
    s.on(true);
    s.comment(40, "why this?");
    work[40] = other.into();
    // after a new start first: here nothing was written since
    let mut late = stage_with(cx, &text(&work), Some(dir.path()));
    late.on(true);
    let c = late.see(|p| p.comments().remove(0));
    assert!(c.gone && c.quote == [mine], "{c:?}");
    let dir = Scratch::new();
    let mut s = stage_with(cx, &text(&changed(80, 40)), Some(dir.path()));
    s.on(true);
    work[40] = mine.into();
    s.edit(&text(&work));
    s.comment(40, "why this?");
    work[40] = other.into();
    s.edit(&text(&work));
    let c = s.see(|p| p.comments().remove(0));
    assert!(c.gone && c.quote == [mine], "{c:?}");
}

/// The version before does not change on the disk: its comments stand where they were, or not at all.
#[gpui::test]
fn one_on_the_version_before_is_drawn_again(cx: &mut TestAppContext) {
    let dir = Scratch::new();
    let work = text(&changed(80, 40));
    let mut s = stage_with(cx, &work, Some(dir.path()));
    s.on(true);
    let panel = s.panel.clone();
    s.cx.update(|window, cx| {
        panel.update(cx, |p, cx| {
            p.press_line(Which::Old, 40, false, cx);
            p.drop_line(window, cx);
        });
    });
    s.cx.run_until_parked();
    s.cx.simulate_input("it was better");
    s.cx.update(|window, cx| panel.update(cx, |p, cx| p.add_comment(window, cx)));
    s.cx.run_until_parked();
    let mut s = stage_with(cx, &work, Some(dir.path()));
    s.on(true);
    let drawn = s.see(|p| {
        p.comments_here()
            .map(|(c, at)| (c.which, c.text.clone(), at))
            .collect::<Vec<_>>()
    });
    assert_eq!(drawn, [(Which::Old, "it was better".into(), 40)]);
}

#[gpui::test]
fn they_go_when_they_are_sent_removed_or_thrown_away(cx: &mut TestAppContext) {
    let dir = Scratch::new();
    let mut s = stage_with(cx, &text(&changed(80, 40)), Some(dir.path()));
    s.on(true);
    let left = |dir: &Scratch| std::fs::read_dir(dir.path()).unwrap().count();
    let panel = s.panel.clone();

    s.comment(40, "one");
    panel.update(s.cx, |p, cx| p.remove_comment(0, cx));
    s.cx.run_until_parked();
    assert_eq!(left(&dir), 0, "removed");

    s.write(40, "two");
    assert_eq!(left(&dir), 1);
    s.cx.update(|window, cx| panel.update(cx, |p, cx| p.cancel(window, cx)));
    s.cx.run_until_parked();
    assert_eq!(left(&dir), 0, "thrown away");

    s.comment(40, "three");
    // when the message box is given them they are still on the disk: it writes them there itself
    let (at, seen) = (dir.path().to_owned(), s.told.clone());
    let then = std::rc::Rc::new(std::cell::Cell::new(None));
    let told = then.clone();
    s.cx.update(|_, cx| {
        cx.subscribe(&panel, move |_, ev: &ToApp, _| {
            if matches!(ev, ToApp::Message(..)) {
                told.set(Some(kept(&at).len()));
            }
        })
        .detach();
    });
    panel.update(s.cx, |p, cx| p.hand_over(cx));
    s.cx.run_until_parked();
    assert_eq!(then.get(), Some(1));
    assert_eq!(seen.borrow().len(), 1);
    assert_eq!(left(&dir), 0, "sent");
}

/// A change of a comment that is half done is kept beside the comment as it was, however often the
/// app starts; one that was only opened is none.
#[gpui::test]
fn a_change_that_is_half_done_comes_back_every_time(cx: &mut TestAppContext) {
    let dir = Scratch::new();
    let work = text(&changed(80, 40));
    let mut s = stage_with(cx, &work, Some(dir.path()));
    s.on(true);
    s.comment(40, "why?");
    let panel = s.panel.clone();
    s.cx.update(|window, cx| panel.update(cx, |p, cx| p.edit_comment(0, window, cx)));
    s.cx.run_until_parked();
    assert_eq!(kept(dir.path()).len(), 1, "nothing is changed yet");
    s.cx.simulate_input(" and how");
    let words = s.open_box().unwrap().0;
    assert!(words != "why?" && words.contains("and how"), "{words}");
    for _ in 0..3 {
        let mut s = stage_with(cx, &work, Some(dir.path()));
        s.on(true);
        assert_eq!(s.comments(), [(0, "why?".into(), 40)]);
        assert_eq!(s.open_box(), Some((words.clone(), 40)));
    }
    let mut s = stage_with(cx, &work, Some(dir.path()));
    s.on(true);
    let panel = s.panel.clone();
    s.cx.update(|window, cx| panel.update(cx, |p, cx| p.add_comment(window, cx)));
    s.cx.run_until_parked();
    assert_eq!(
        s.comments(),
        [(0, words, 40)],
        "it takes the old one's place"
    );
}
