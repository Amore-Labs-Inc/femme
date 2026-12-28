//! What the mouse does on the lines: the text is there to be selected and copied, a comment begins
//! at the line numbers and nowhere else.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    point, px, size, AppContext as _, Entity, Modifiers, MouseButton, MouseDownEvent, Pixels,
    Point, TestAppContext, VisualTestContext,
};
use gpui_component::Root;

use super::super::diff::Which;
use super::super::panel::Panel;
use super::super::wire::Wire;
use super::{text, Disk, HEAD, SID};

struct Window<'a> {
    disk: Rc<RefCell<Disk>>,
    panel: Entity<Panel>,
    cx: &'a mut VisualTestContext,
}

/// The panel in the app's own root, which selects text; `a.rs` was `old` and is `new`.
fn window<'a>(cx: &'a mut TestAppContext, old: &[&str], new: &[&str]) -> Window<'a> {
    cx.update(gpui_component::init);
    let own = |t: &[&str]| text(&t.iter().map(|l| (*l).to_owned()).collect::<Vec<_>>());
    let mut disk = Disk::default();
    disk.put(HEAD, "a.rs", &own(old));
    disk.put("work", "a.rs", &own(new));
    let disk = Rc::new(RefCell::new(disk));
    let said = disk.clone();
    let wire = Wire::Fake(Rc::new(move |path, body| {
        said.borrow_mut().answer(path, body)
    }));
    let made = Rc::new(RefCell::new(None));
    let keep = made.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let panel = cx.new(|cx| Panel::new(wire, SID, None, cx));
        *keep.borrow_mut() = Some(panel.clone());
        Root::new(panel, window, cx)
    });
    cx.simulate_resize(size(px(900.), px(900.)));
    let panel = made.borrow_mut().take().unwrap();
    panel.update(cx, |p, cx| p.set_on(true, cx));
    cx.run_until_parked();
    Window { disk, panel, cx }
}

impl Window<'_> {
    /// A place on line `line` (from 0) of `which`: `part` is `text` or `gutter`.
    fn at(&mut self, part: &str, which: Which, line: usize, x: f32) -> Point<Pixels> {
        let key = line * 2 + usize::from(which == Which::New);
        let name: &'static str = format!("{part}-{key}").leak();
        let b = self.cx.debug_bounds(name).expect(name);
        let x = if x < 0. {
            b.right() + px(x)
        } else {
            b.left() + px(x)
        };
        point(x, b.top() + px(9.))
    }

    fn drag(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        let (left, none) = (MouseButton::Left, Modifiers::default());
        self.cx.simulate_mouse_move(from, None, none);
        self.cx.simulate_mouse_down(from, left, none);
        let half = point((from.x + to.x) / 2., (from.y + to.y) / 2.);
        for at in [half, to] {
            self.cx.simulate_mouse_move(at, left, none);
        }
        self.cx.simulate_mouse_up(to, left, none);
        self.cx.run_until_parked();
    }

    fn copied(&mut self) -> Option<String> {
        self.cx.simulate_keystrokes("ctrl-c");
        self.cx.read_from_clipboard().and_then(|c| c.text())
    }

    fn picked(&mut self) -> Option<(usize, usize)> {
        self.panel.read_with(self.cx, |p, _| {
            let d = p.draft.as_ref()?;
            Some((d.about().from, d.about().to))
        })
    }
}

const OLD: &[&str] = &["fn one() {", "\told();", "}", "", "fn two() {}"];
const NEW: &[&str] = &["fn one() {", "\tfresh();", "}", "", "fn two() {}"];

#[gpui::test]
fn text_is_selected_and_copied_as_it_is_in_the_file(cx: &mut TestAppContext) {
    let mut w = window(cx, OLD, NEW);
    let (from, to) = (
        w.at("text", Which::New, 1, 0.),
        w.at("text", Which::New, 4, -4.),
    );
    w.drag(from, to);
    // no number, no sign, the tab a tab, and the blank line is there
    assert_eq!(w.copied().as_deref(), Some("\tfresh();\n}\n\nfn two() {}"));
    assert_eq!(w.picked(), None, "a press on text begins no comment");
    assert!(w.panel.read_with(w.cx, |p, _| p.pick.is_none()));
    // Esc lets the text go and leaves the panel open
    w.cx.simulate_keystrokes("escape");
    let left = w.cx.update(crate::transcript::select::clear);
    assert!(!left);
}

#[gpui::test]
fn side_by_side_only_the_column_of_the_press_is_selected(cx: &mut TestAppContext) {
    let mut w = window(cx, OLD, NEW);
    w.panel.update(w.cx, |p, cx| p.set_split(true, cx));
    w.cx.run_until_parked();
    let ends = |w: &mut Window, which| (w.at("text", which, 0, 0.), w.at("text", which, 2, -4.));
    let (from, to) = ends(&mut w, Which::New);
    w.drag(from, to);
    assert_eq!(w.copied().as_deref(), Some("fn one() {\n\tfresh();\n}"));
    let (from, to) = ends(&mut w, Which::Old);
    w.drag(from, to);
    assert_eq!(w.copied().as_deref(), Some("fn one() {\n\told();\n}"));
}

#[gpui::test]
fn a_comment_begins_at_the_line_numbers(cx: &mut TestAppContext) {
    let mut w = window(cx, OLD, NEW);
    let at = w.at("gutter", Which::New, 1, 6.);
    w.drag(at, at);
    assert_eq!(w.picked(), Some((1, 1)));
    w.cx.simulate_keystrokes("escape");
    assert_eq!(w.picked(), None);
    let (from, to) = (
        w.at("gutter", Which::New, 1, 6.),
        w.at("gutter", Which::New, 4, 6.),
    );
    w.drag(from, to);
    assert_eq!(w.picked(), Some((1, 4)));
    assert_eq!(w.cx.read_from_clipboard().and_then(|c| c.text()), None);
}

#[gpui::test]
fn a_selection_stays_on_its_lines_and_counts_what_a_fold_hides(cx: &mut TestAppContext) {
    let old: Vec<String> = (1..=30).map(|i| format!("line {i}")).collect();
    let mut new = old.clone();
    (new[0], new[29]) = ("first word".into(), "last".into());
    let of = |t: &[String]| t.iter().map(|l| &*l.clone().leak()).collect::<Vec<_>>();
    let mut w = window(cx, &of(&old.clone()), &of(&new.clone()));
    // twice on a word is the word
    let at = w.at("text", Which::New, 0, 2.);
    let none = Modifiers::default();
    for click_count in [1, 2] {
        w.cx.simulate_event(MouseDownEvent {
            position: at,
            modifiers: none,
            button: MouseButton::Left,
            click_count,
            first_mouse: false,
        });
        w.cx.simulate_mouse_up(at, MouseButton::Left, none);
    }
    assert_eq!(w.copied().as_deref(), Some("first"));
    // over the fold: its lines are part of the file between the two ends
    let (from, to) = (
        w.at("text", Which::New, 1, 0.),
        w.at("text", Which::New, 28, -4.),
    );
    w.drag(from, to);
    assert_eq!(w.copied(), Some(old[1..29].join("\n")));
    // an edit above it moves it along
    let write = |w: &mut Window, lines: &[String]| {
        w.disk.borrow_mut().put("work", "a.rs", &text(lines));
        w.panel.update(w.cx, |p, cx| p.changed(cx));
        w.cx.run_until_parked();
    };
    new.insert(0, "put in".into());
    write(&mut w, &new);
    assert_eq!(w.copied(), Some(old[1..29].join("\n")));
    // an edit of the line it ends in lets it go
    new[29] = "other".into();
    write(&mut w, &new);
    assert!(w.panel.read_with(w.cx, |p, _| p.marked_text().is_none()));
}

/// The list also measures lines that are not on the screen yet, and never draws those. The next push
/// brings one in before anything is drawn: it has no place yet that could be asked for.
#[gpui::test]
fn a_selection_pushed_over_the_edge_survives_an_edit(cx: &mut TestAppContext) {
    let old: Vec<String> = (1..=400).map(|i| format!("line {i}")).collect();
    let of = |t: &[String]| t.iter().map(|l| &*l.clone().leak()).collect::<Vec<_>>();
    let mut new = old.clone();
    new[300] = "other".into();
    let mut w = window(cx, &of(&old), &of(&new));
    w.panel.update(w.cx, |p, cx| p.set_whole(true, cx));
    w.cx.run_until_parked();
    let (left, none) = (MouseButton::Left, Modifiers::default());
    let from = w.at("text", Which::New, 5, 4.);
    w.cx.simulate_mouse_move(from, None, none);
    w.cx.simulate_mouse_down(from, left, none);
    let ends = |w: &mut Window, y: Pixels| {
        w.cx.simulate_mouse_move(point(from.x, y), left, none);
        for step in 0..12 {
            new.insert(0, format!("put in {step}"));
            w.disk.borrow_mut().put("work", "a.rs", &text(&new));
            w.panel.update(w.cx, |p, cx| p.changed(cx));
            w.cx.run_until_parked();
            for _ in 0..3 {
                w.cx.executor().advance_clock(Duration::from_millis(34));
                w.cx.run_until_parked();
            }
        }
        let list = |p: &Panel, _: &gpui::App| p.list.logical_scroll_top().item_ix;
        (
            w.panel.read_with(w.cx, list),
            w.copied().map_or(0, |t| t.lines().count()),
        )
    };
    let mut ends = ends;
    let (down, lines) = ends(&mut w, px(1000.));
    assert!(down > 20 && lines > 60, "{down} {lines}");
    let (up, _) = ends(&mut w, px(-40.));
    assert!(up < down, "{up} {down}");
    w.cx.simulate_mouse_up(from, left, none);
}
