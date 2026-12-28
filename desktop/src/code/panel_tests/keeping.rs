//! What the user wrote and what is on show stay: through an edit that takes the lines out, a box
//! that does not answer, another file, and a look away.

use std::time::Duration;

use gpui::TestAppContext;
use serde_json::json;

use super::super::diff::Which;
use super::super::model::Range;
use super::super::panel::Row;
use super::{changed, lines, stage, text, Stage};

impl Stage<'_> {
    /// Begins a comment on `line` and leaves it unfinished.
    fn begin(&mut self, line: usize, words: &str) {
        let panel = self.panel.clone();
        self.cx.update(|window, cx| {
            panel.update(cx, |p, cx| {
                p.press_line(Which::New, line, false, cx);
                p.drop_line(window, cx);
                let editor = p.draft.as_ref().unwrap().editor.clone();
                editor.update(cx, |e, cx| e.set_value(words.to_owned(), window, cx));
            });
        });
        self.cx.run_until_parked();
    }

    /// What is in the open box, and the line it is about.
    fn box_open(&mut self) -> Option<(String, usize)> {
        self.panel.read_with(self.cx, |p, cx| {
            let d = p.draft.as_ref()?;
            let drawn = p.rows.contains(&Row::Editor);
            drawn.then(|| (d.text(cx), d.about().from))
        })
    }

    fn wait(&mut self, secs: u64) {
        self.cx.executor().advance_clock(Duration::from_secs(secs));
        self.cx.run_until_parked();
    }
}

#[gpui::test]
fn a_comment_whose_lines_are_gone_does_not_take_its_neighbours(cx: &mut TestAppContext) {
    let mut s = stage(cx, &text(&changed(80, 40)));
    s.on(true);
    s.comment(40, "why this?");
    s.begin(40, "half a thought");
    let mut next = changed(80, 40);
    next.remove(40);
    s.edit(&text(&next));
    let of = |s: &mut Stage| {
        s.see(|p| {
            let c = p.comments().remove(0);
            (c.gone, c.from, c.quote)
        })
    };
    assert_eq!(of(&mut s), (true, 40, vec!["changed".to_owned()]));
    // it is still to be seen, where the line was, and nothing there is marked as its own
    let shown = s.see(|p| {
        p.comments_here()
            .map(|(c, at)| (c.id, at))
            .collect::<Vec<_>>()
    });
    assert_eq!(shown, [(0, 40)]);
    // the box that is open is about the old line too
    assert_eq!(s.box_open(), Some(("half a thought".into(), 40)));
    let panel = s.panel.clone();
    s.cx.update(|window, cx| panel.update(cx, |p, cx| p.add_comment(window, cx)));
    let all = s.see(|p| p.comments());
    assert!(all[1].gone && all[1].quote == ["changed"], "{:?}", all[1]);
    // the edit is taken back, a line further down: so are they
    let mut back = changed(80, 40);
    back.insert(0, "first".into());
    s.edit(&text(&back));
    assert_eq!(of(&mut s), (false, 41, vec!["changed".to_owned()]));
}

#[gpui::test]
fn a_box_that_does_not_answer_takes_nothing_away(cx: &mut TestAppContext) {
    let mut s = stage(cx, &text(&changed(80, 40)));
    s.on(true);
    s.begin(40, "half a thought");
    let rows = s.see(|p| p.rows.len());
    s.disk.borrow_mut().down = true;
    s.edit(&text(&changed(80, 40)));
    assert!(s.see(|p| p.error.is_some() && p.shown.is_some() && p.changes.is_some()));
    assert_eq!(s.see(|p| p.rows.len()), rows);
    assert_eq!(s.box_open(), Some(("half a thought".into(), 40)));
    // it asks again by itself, each time later
    let asked = |s: &Stage| s.disk.borrow().asked.len();
    let before = asked(&s);
    s.wait(6);
    assert_eq!(asked(&s), before + 1);
    s.wait(6);
    assert_eq!(asked(&s), before + 1);
    s.wait(5);
    assert_eq!(asked(&s), before + 2);
    // off the screen it does not
    s.on(false);
    s.wait(600);
    assert_eq!(asked(&s), before + 2);
    s.on(true);
    s.disk.borrow_mut().down = false;
    s.wait(6);
    assert!(s.see(|p| p.error.is_none()));
    assert_eq!(s.box_open(), Some(("half a thought".into(), 40)));
}

#[gpui::test]
fn what_is_half_written_waits_with_its_file(cx: &mut TestAppContext) {
    let mut s = stage(cx, &text(&changed(80, 40)));
    s.disk.borrow_mut().put("work", "b.rs", &text(&lines(5)));
    s.on(true);
    s.begin(40, "half a thought");
    let there = Some(("half a thought".to_owned(), 40));
    // another file and back
    s.panel.update(s.cx, |p, cx| p.set_path("b.rs", cx));
    s.cx.run_until_parked();
    assert_eq!(s.box_open(), None);
    assert_eq!(s.see(|p| p.unfinished().count()), 1);
    s.panel.update(s.cx, |p, cx| p.set_path("a.rs", cx));
    s.cx.run_until_parked();
    assert_eq!(s.box_open(), there);
    // a version back and to now
    for at in [1, 0] {
        s.panel.update(s.cx, |p, cx| p.set_version(at, cx));
        s.cx.run_until_parked();
    }
    assert_eq!(s.box_open(), there);
    // another range: the last commit has not that line
    s.panel.update(s.cx, |p, cx| p.set_range(Range::Last, cx));
    s.cx.run_until_parked();
    assert_eq!(s.box_open(), None);
    // another repository, by a link of a message
    s.disk.borrow_mut().finds =
        Some(json!({ "kind": "file", "root": "/w/other", "path": "b.rs", "line": null }));
    s.panel.update(s.cx, |p, cx| p.find("b.rs", cx));
    s.cx.run_until_parked();
    assert_eq!(s.see(|p| p.unfinished().count()), 1);
    s.disk.borrow_mut().finds = None;
    s.panel.update(s.cx, |p, cx| p.find("a.rs:30", cx));
    s.cx.run_until_parked();
    assert_eq!(s.box_open(), there);
    // left for good, it can still become a comment
    s.panel.update(s.cx, |p, cx| p.set_path("b.rs", cx));
    s.panel.update(s.cx, |p, cx| p.finish_kept(cx));
    let all = s.see(|p| p.comments());
    assert_eq!(all.len(), 1);
    assert_eq!(
        (all[0].path.as_str(), all[0].text.as_str()),
        ("a.rs", "half a thought")
    );
}

#[gpui::test]
fn a_version_that_does_not_read_is_not_called_the_one_on_show(cx: &mut TestAppContext) {
    let mut s = stage(cx, &text(&changed(80, 40)));
    s.on(true);
    s.begin(40, "half a thought");
    s.disk.borrow_mut().down = true;
    s.panel.update(s.cx, |p, cx| p.set_version(1, cx));
    s.cx.run_until_parked();
    assert_eq!(s.see(|p| (p.at, p.error.is_some())), (0, true));
    assert_eq!(s.box_open(), Some(("half a thought".into(), 40)));
}
