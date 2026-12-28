//! The panel against a box made of a map: what it asks and when, that an edit that lands moves
//! nothing but shows itself, that comments follow their lines, and that nothing is put back unasked.

mod keeping;
mod mouse;
mod outlive;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use femme_proto::{Id, Sid};
use gpui::{Entity, ListOffset, TestAppContext, VisualTestContext};
use serde_json::{json, Value};

use super::diff::Which;
use super::model::Range;
use super::panel::{Panel, Row, ToApp};
use super::versions::Version;
use super::wire::Wire;

const SID: Sid = Id(7);
const HEAD: &str = "1bbd415000000000000000000000000000000000";

/// A box with one repository, `/w/shop`, and `a.rs` in it.
#[derive(Default)]
struct Disk {
    /// By revision (`work` too) and path.
    files: HashMap<(String, String), String>,
    /// Every call made, `watch` left out, and the bodies of the restores.
    asked: Vec<String>,
    watches: usize,
    restores: Vec<Value>,
    refuse: Option<(u16, &'static str)>,
    /// The box does not answer: every call but `watch` and `restore` fails.
    down: bool,
    /// What `find` finds instead of `a.rs`.
    finds: Option<Value>,
}

impl Disk {
    fn put(&mut self, at: &str, path: &str, text: &str) {
        self.files.insert((at.into(), path.into()), text.into());
    }

    fn answer(&mut self, path: &str, body: &str) -> (u16, String) {
        let (call, query) = path.split_once('?').unwrap_or((path, ""));
        let call = call.trim_start_matches("/api/code/");
        let q: HashMap<&str, &str> = query.split('&').filter_map(|p| p.split_once('=')).collect();
        if call == "watch" {
            self.watches += 1;
            // with a stamp it is held for good
            let first = json!({ "stamp": "s", "changed": false }).to_string();
            return if q.contains_key("stamp") {
                (0, String::new())
            } else {
                (200, first)
            };
        }
        self.asked.push(call.to_owned());
        if self.down && call != "restore" {
            return (500, json!({ "error": "git took too long" }).to_string());
        }
        let side = |at: &str| match self.files.get(&(at.to_owned(), q["path"].to_owned())) {
            Some(t) => json!({ "text": t, "len": t.len(), "why": null }),
            None => Value::Null,
        };
        let commit =
            json!({ "hash": HEAD, "subject": "first", "author": "Ada", "at": 1, "path": "a.rs" });
        let v = match call {
            "repos" => json!({ "repos": [{
                "root": "/w/shop", "name": "shop", "branch": "fix", "head": HEAD, "base": "main",
                "dirty": 1, "sid": "x", "chat": "builder", "own": false, "at": 5,
            }] }),
            "changes" => {
                let work = q["range"] == "uncommitted";
                let same = self.files.get(&("work".into(), "a.rs".into()))
                    == self.files.get(&(HEAD.into(), "a.rs".into()));
                let file = json!({
                    "path": "a.rs", "old": null, "status": "M", "add": 1, "del": 1, "bin": false,
                });
                json!({
                    "range": q["range"], "from": work.then_some(HEAD),
                    "to": if work { "work" } else { HEAD },
                    "files": if work && same { json!([]) } else { json!([file]) },
                    "commit": (!work).then_some(commit), "more": 0,
                })
            }
            "file" => json!({ "old": side(q["from"]), "new": side(q["to"]) }),
            "log" => json!({ "commits": [commit] }),
            "find" if self.finds.is_some() => self.finds.clone().unwrap(),
            "find" => json!({ "kind": "file", "root": "/w/shop", "path": "a.rs", "line": 30 }),
            "restore" => {
                if let Some((status, why)) = self.refuse {
                    return (status, json!({ "error": why }).to_string());
                }
                let v: Value = serde_json::from_str(body).unwrap();
                self.put("work", "a.rs", v["text"].as_str().unwrap());
                self.restores.push(v);
                json!({ "was": null })
            }
            other => panic!("{other}"),
        };
        (200, v.to_string())
    }
}

struct Stage<'a> {
    disk: Rc<RefCell<Disk>>,
    panel: Entity<Panel>,
    told: Rc<RefCell<Vec<ToApp>>>,
    cx: &'a mut VisualTestContext,
}

fn lines(n: usize) -> Vec<String> {
    (1..=n).map(|i| format!("line {i}")).collect()
}

fn text(lines: &[String]) -> String {
    lines.join("\n") + "\n"
}

/// The panel in a window, off the screen yet; `a.rs` has `work` on the disk and 80 plain lines in
/// the commit.
fn stage<'a>(cx: &'a mut TestAppContext, work: &str) -> Stage<'a> {
    stage_with(cx, work, None)
}

/// The same with the folder its comments are kept in.
fn stage_with<'a>(cx: &'a mut TestAppContext, work: &str, drafts: Option<&Path>) -> Stage<'a> {
    cx.update(gpui_component::init);
    let disk = Rc::new(RefCell::new(Disk::default()));
    disk.borrow_mut().put(HEAD, "a.rs", &text(&lines(80)));
    disk.borrow_mut().put("work", "a.rs", work);
    let said = disk.clone();
    let wire = Wire::Fake(Rc::new(move |path, body| {
        said.borrow_mut().answer(path, body)
    }));
    let (panel, cx) = cx.add_window_view(|_, cx| Panel::new(wire, SID, drafts, cx));
    let told = Rc::new(RefCell::new(Vec::new()));
    let tells = told.clone();
    cx.update(|_, cx| {
        cx.subscribe(&panel, move |p, ev: &ToApp, _| {
            let _ = p;
            tells.borrow_mut().push(match ev {
                ToApp::Message(sid, text) => ToApp::Message(*sid, text.clone()),
                ToApp::Close => ToApp::Close,
                ToApp::Wide => ToApp::Wide,
                ToApp::Edits => ToApp::Edits,
            });
        })
        .detach();
    });
    Stage {
        disk,
        panel,
        told,
        cx,
    }
}

impl Stage<'_> {
    fn on(&mut self, on: bool) {
        self.panel.update(self.cx, |p, cx| p.set_on(on, cx));
        self.cx.run_until_parked();
    }

    /// An agent writes the file, and the box says so.
    fn edit(&mut self, text: &str) {
        self.disk.borrow_mut().put("work", "a.rs", text);
        self.panel.update(self.cx, |p, cx| p.changed(cx));
        self.cx.run_until_parked();
    }

    fn see<T>(&mut self, f: impl FnOnce(&Panel) -> T) -> T {
        self.panel.read_with(self.cx, |p, _| f(p))
    }

    /// The new version's line at the top of the list.
    fn top(&mut self) -> String {
        self.see(|p| {
            let ix = p.list.logical_scroll_top().item_ix;
            let line = p.rows[ix..].iter().find_map(|r| match r {
                Row::Code(k) => super::panel::line_of(k, Which::New),
                _ => None,
            });
            p.side(Which::New).unwrap().line(line.unwrap()).to_owned()
        })
    }

    fn comment(&mut self, line: usize, words: &str) {
        let panel = self.panel.clone();
        self.cx.update(|window, cx| {
            panel.update(cx, |p, cx| {
                p.press_line(Which::New, line, false, cx);
                p.drop_line(window, cx);
                let draft = p.draft.as_ref().expect("the box opens under the line");
                let editor = draft.editor.clone();
                editor.update(cx, |e, cx| e.set_value(words.to_owned(), window, cx));
                p.add_comment(window, cx);
            });
        });
        self.cx.run_until_parked();
    }
}

fn changed(n: usize, at: usize) -> Vec<String> {
    let mut all = lines(n);
    all[at] = "changed".into();
    all
}

#[gpui::test]
fn nothing_is_asked_while_it_is_not_on_the_screen(cx: &mut TestAppContext) {
    let mut s = stage(cx, &text(&changed(80, 40)));
    s.cx.run_until_parked();
    assert!(s.disk.borrow().asked.is_empty() && s.disk.borrow().watches == 0);
    s.on(true);
    assert_eq!(s.see(|p| p.path.clone()).as_deref(), Some("a.rs"));
    assert!(s.see(|p| p.shown.is_some() && !p.rows.is_empty()));
    let (asked, watches) = (s.disk.borrow().asked.len(), s.disk.borrow().watches);
    assert!(asked < 8, "{:?}", s.disk.borrow().asked);
    // one that is held, after the first that gave the stamp
    assert_eq!(watches, 2);
    s.cx.executor()
        .advance_clock(std::time::Duration::from_secs(120));
    s.cx.run_until_parked();
    assert_eq!(
        s.disk.borrow().asked.len(),
        asked,
        "a panel that waits asks nothing"
    );
    s.on(false);
    s.cx.executor()
        .advance_clock(std::time::Duration::from_secs(120));
    s.cx.run_until_parked();
    assert_eq!(
        (s.disk.borrow().asked.len(), s.disk.borrow().watches),
        (asked, watches)
    );
}

#[gpui::test]
fn with_nothing_uncommitted_the_last_commit_shows(cx: &mut TestAppContext) {
    let mut s = stage(cx, &text(&lines(80)));
    s.on(true);
    assert_eq!(s.see(|p| p.range.clone()), Range::Last);
    // the user's own choice stays, empty or not
    s.panel
        .update(s.cx, |p, cx| p.set_range(Range::Uncommitted, cx));
    s.cx.run_until_parked();
    assert_eq!(
        s.see(|p| (p.range.clone(), p.path.clone())),
        (Range::Uncommitted, None)
    );
}

#[gpui::test]
fn an_edit_that_lands_shows_itself_and_moves_nothing(cx: &mut TestAppContext) {
    let mut s = stage(cx, &text(&changed(300, 60)));
    s.on(true);
    s.panel.update(s.cx, |p, cx| p.set_whole(true, cx));
    s.panel.update(s.cx, |p, _| {
        p.list.scroll_to(ListOffset {
            item_ix: 30,
            offset_in_item: gpui::px(0.),
        });
    });
    s.cx.run_until_parked();
    let top = s.top();
    assert!(s.see(|p| p.landed.is_none()), "opening a file is no edit");
    // three lines go in far above what is on the screen
    let mut next = changed(300, 60);
    next.splice(5..5, ["one".into(), "two".into(), "three".into()]);
    s.edit(&text(&next));
    assert_eq!(s.top(), top);
    let landed = s.see(|p| {
        p.landed
            .as_ref()
            .map(|l| (l.lines[0].clone(), l.lines.len(), l.add, l.del, l.here))
    });
    assert_eq!(landed, Some((5..8, 1, 3, 0, true)));
    // and what was there before is a version to go back to
    let before = s.see(|p| p.versions[1].clone());
    let Version::Before(before) = before else {
        panic!("{before:?}")
    };
    assert_eq!(*before.text, text(&changed(300, 60)));
}

#[gpui::test]
fn edits_that_follow_each_other_are_one(cx: &mut TestAppContext) {
    let mut s = stage(cx, &text(&changed(80, 60)));
    s.on(true);
    let mut next = changed(80, 60);
    next.insert(50, "second place".into());
    s.edit(&text(&next));
    next.insert(5, "first place".into());
    s.edit(&text(&next));
    let landed = s.see(|p| {
        let l = p.landed.as_ref().unwrap();
        (l.lines[0].clone(), l.before[0].clone(), l.add, l.del)
    });
    // the earlier one is still marked, a line further down now
    assert_eq!(landed, (5..6, 51..52, 2, 0));
}

#[gpui::test]
fn a_link_clicked_before_the_repositories_are_known_wins(cx: &mut TestAppContext) {
    let mut s = stage(cx, &text(&changed(80, 60)));
    s.panel.update(s.cx, |p, cx| {
        p.set_on(true, cx);
        p.find("a.rs:30", cx);
    });
    s.cx.run_until_parked();
    let repo = s.see(|p| p.repo.clone()).unwrap();
    assert_eq!(
        repo.branch.as_deref(),
        Some("fix"),
        "what is known of it comes after"
    );
    assert_eq!(s.see(|p| p.path.clone()).as_deref(), Some("a.rs"));
    assert!(s.see(|p| p.shown.is_some()));
    assert!(s.disk.borrow().watches >= 1);
}

#[gpui::test]
fn an_edit_is_told_of_while_a_commit_is_on_show(cx: &mut TestAppContext) {
    let mut s = stage(cx, &text(&lines(80)));
    s.on(true);
    s.edit(&text(&changed(80, 3)));
    let landed = s.see(|p| p.landed.as_ref().map(|l| (l.add, l.del, l.here)));
    assert_eq!(landed, Some((1, 1, false)));
    assert_eq!(s.see(|p| p.range.clone()), Range::Last);
}

#[gpui::test]
fn a_comment_follows_its_line_and_all_go_as_one_message(cx: &mut TestAppContext) {
    let mut s = stage(cx, &text(&changed(80, 40)));
    s.on(true);
    s.comment(40, "why this?");
    s.comment(42, "and this");
    let mut next = changed(80, 40);
    next[42] = "line 43 is new".into();
    next.insert(0, "first".into());
    s.edit(&text(&next));
    let at: Vec<_> = s.see(|p| {
        p.comments()
            .iter()
            .map(|c| (c.from, c.text.clone()))
            .collect()
    });
    assert_eq!(
        at,
        [(41, "why this?".to_owned()), (43, "and this".to_owned())]
    );
    // it stays when the panel is closed, and nothing went to the chat by itself
    s.on(false);
    s.on(true);
    assert_eq!(s.see(|p| p.comments().len()), 2);
    assert!(s.told.borrow().is_empty());
    s.panel.update(s.cx, |p, cx| p.hand_over(cx));
    s.cx.run_until_parked();
    let told = s.told.borrow();
    let [ToApp::Message(SID, said)] = &told[..] else {
        panic!()
    };
    for part in [
        "a.rs:42",
        "a.rs:44",
        "changed",
        "line 43 is new",
        "why this?",
        "and this",
        "/w/shop",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    drop(told);
    assert!(s.see(|p| p.comments().is_empty()));
}

#[gpui::test]
fn a_version_is_put_back_after_a_yes_and_that_can_be_undone(cx: &mut TestAppContext) {
    let now = text(&changed(80, 40));
    let mut s = stage(cx, &now);
    s.on(true);
    assert!(!s.see(|p| p.can_restore()), "now is what is there");
    s.panel.update(s.cx, |p, cx| p.set_version(1, cx));
    s.cx.run_until_parked();
    assert!(s.see(|p| p.can_restore()));
    assert!(
        s.disk.borrow().restores.is_empty(),
        "looking puts nothing back"
    );
    s.panel.update(s.cx, |p, cx| p.restore(cx));
    s.cx.run_until_parked();
    {
        let disk = s.disk.borrow();
        let [body] = &disk.restores[..] else { panic!() };
        assert_eq!(body["text"], text(&lines(80)));
        // the daemon is told which text the user saw there
        assert_eq!(body["expect"].as_str().unwrap().len(), 64);
        // and which commit it is from, for the line ends
        assert_eq!(
            (&body["rev"], &body["name"]),
            (&json!(HEAD), &json!("a.rs"))
        );
        assert_eq!(
            (&body["root"], &body["path"]),
            (&json!("/w/shop"), &json!("a.rs"))
        );
    }
    // the text that was there is a version now
    let all = s.see(|p| (p.at, p.versions.clone()));
    assert_eq!(all.0, 0);
    let Version::Before(was) = &all.1[1] else {
        panic!("{:?}", all.1)
    };
    assert_eq!(*was.text, now);
    s.panel.update(s.cx, |p, cx| p.set_version(1, cx));
    s.cx.run_until_parked();
    s.panel.update(s.cx, |p, cx| p.restore(cx));
    s.cx.run_until_parked();
    assert_eq!(s.disk.borrow().files[&("work".into(), "a.rs".into())], now);
}

#[gpui::test]
fn a_question_is_dropped_when_the_file_changes_and_a_refusal_is_told(cx: &mut TestAppContext) {
    let mut s = stage(cx, &text(&changed(80, 40)));
    s.on(true);
    s.panel.update(s.cx, |p, cx| p.set_version(1, cx));
    s.cx.run_until_parked();
    s.panel.update(s.cx, |p, _| p.confirm = true);
    s.edit(&text(&changed(80, 41)));
    assert!(!s.see(|p| p.confirm), "the yes would be to another text");
    s.disk.borrow_mut().refuse = Some((409, "builder is at work in this repository"));
    s.panel.update(s.cx, |p, cx| p.restore(cx));
    s.cx.run_until_parked();
    let note = s.see(|p| p.note.clone()).unwrap();
    assert!(
        note.contains("not put back") && note.contains("builder is at work"),
        "{note}"
    );
}

#[gpui::test]
fn a_restore_without_an_answer_is_not_called_undone(cx: &mut TestAppContext) {
    let mut s = stage(cx, &text(&changed(80, 40)));
    s.on(true);
    s.panel.update(s.cx, |p, cx| p.set_version(1, cx));
    s.cx.run_until_parked();
    s.disk.borrow_mut().refuse = Some((1, ""));
    // it was written, only the answer was lost
    s.disk.borrow_mut().put("work", "a.rs", &text(&lines(80)));
    s.panel.update(s.cx, |p, cx| p.restore(cx));
    s.cx.run_until_parked();
    let note = s.see(|p| p.note.clone()).unwrap();
    assert!(
        note.contains("not known") && !note.contains("not put back"),
        "{note}"
    );
    assert_eq!(
        s.see(|p| p.now_text.clone()).unwrap().as_ref(),
        text(&lines(80))
    );
}

#[gpui::test]
fn a_clicked_word_opens_its_file_at_the_line(cx: &mut TestAppContext) {
    let mut s = stage(cx, &text(&changed(80, 60)));
    s.on(true);
    s.panel.update(s.cx, |p, cx| p.find("a.rs:30", cx));
    s.cx.run_until_parked();
    assert_eq!(
        s.see(|p| (p.path.clone(), p.note.clone())),
        (Some("a.rs".into()), None)
    );
    // the line is folded away in the diff, so the whole file shows or its fold is open
    let there = s.see(|p| {
        let is =
            |r: &Row| matches!(r, Row::Code(k) if super::panel::line_of(k, Which::New) == Some(29));
        p.rows.iter().any(is)
    });
    assert!(there);
}

#[gpui::test]
fn a_repository_the_list_does_not_have_stays_on_show(cx: &mut TestAppContext) {
    let mut s = stage(cx, &text(&changed(80, 40)));
    s.on(true);
    s.disk.borrow_mut().finds =
        Some(json!({ "kind": "file", "root": "/w/other", "path": "a.rs", "line": null }));
    s.panel.update(s.cx, |p, cx| p.find("a.rs", cx));
    s.cx.run_until_parked();
    s.on(false);
    s.on(true);
    let on_show = s.see(|p| (p.repo.clone().unwrap().root, p.path.clone().unwrap()));
    assert_eq!(on_show, ("/w/other".into(), "a.rs".into()));
}
