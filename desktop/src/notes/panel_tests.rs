//! The panel in a window, over a daemon made of a map.

use std::cell::RefCell;
use std::collections::BTreeMap;

use gpui::{point, size, Modifiers, TestAppContext, VisualTestContext};
use serde_json::{json, Value};

use super::*;

/// The daemon: its notes by id (scope, text, rev, deleted), and the calls it had.
#[derive(Default)]
struct Box_ {
    notes: BTreeMap<String, (String, String, u64, bool)>,
    rev: u64,
    calls: Vec<String>,
    /// Nothing gets through.
    away: bool,
    /// A note's text is asked for and does not come.
    slow: bool,
    manager: Option<&'static str>,
    /// Every chat is this manager's own: its notes are the manager's.
    seat: Option<&'static str>,
    /// The longest text it takes.
    most: Option<usize>,
    /// It does not know yet that a note can be made as a deleted one.
    old: bool,
    /// No delete gets through.
    deaf: bool,
}

impl Box_ {
    fn put(&mut self, id: &str, scope: &str, text: &str) {
        self.rev += 1;
        let note = (scope.to_owned(), text.to_owned(), self.rev, false);
        self.notes.insert(id.to_owned(), note);
    }

    fn scope_of(&self, sid: &str) -> String {
        self.seat.map_or(format!("chat:{sid}"), str::to_owned)
    }

    fn note(&self, id: &str) -> Value {
        let (scope, text, rev, deleted) = &self.notes[id];
        let mut lines = text.lines();
        json!({"id": id, "scope": scope, "title": lines.next().unwrap_or(""), "snippet": lines.next().unwrap_or(""), "rev": rev,
            "body": text, "deleted": deleted.then_some(1)})
    }

    fn shelf(&self, of: impl Fn(&str) -> bool) -> Vec<Value> {
        let mut all: Vec<_> = self
            .notes
            .iter()
            .filter(|(_, n)| of(&n.0) && !n.3)
            .collect();
        all.sort_by_key(|(_, n)| std::cmp::Reverse(n.2));
        all.iter().map(|(id, _)| self.note(id)).collect()
    }

    fn answer(&mut self, req: Req) -> Option<Result<Resp, String>> {
        let Req::BoardApi { method, path, body } = req else {
            panic!("a board call")
        };
        self.calls.push(format!("{method} {path}"));
        if self.away || (self.deaf && method == "DELETE") {
            return Some(Err("away".into()));
        }
        let v: Value = serde_json::from_str(&body).unwrap_or_default();
        let (at, query) = path.split_once('?').unwrap_or((&path, ""));
        let q = |name: &str| {
            let mut parts = query.split('&');
            parts.find_map(|p| p.strip_prefix(name)?.strip_prefix('='))
        };
        let id = at.strip_prefix("/api/notes/").unwrap_or_default();
        let id = id.trim_end_matches("/restore").to_owned();
        let long = v["body"].as_str().map_or(0, str::len);
        if self.most.is_some_and(|most| long > most) {
            return Some(Ok(Resp::BoardApi {
                status: 413,
                body: json!({"error": "too long"}).to_string(),
            }));
        }
        let said = match &*method {
            "GET" if id.is_empty() => {
                if q("since") == Some(&*self.rev.to_string()) {
                    return None; // held
                }
                if q("deleted").is_some() {
                    let gone = self.notes.iter().filter(|(_, n)| n.3);
                    let gone: Vec<_> = gone.map(|(id, _)| self.note(id)).collect();
                    json!({"rev": self.rev, "notes": gone})
                } else if q("all").is_some() {
                    json!({"rev": self.rev, "notes": self.shelf(|_| true)})
                } else {
                    let scope = match q("chat") {
                        Some(sid) => self.scope_of(sid),
                        None => q("scope").unwrap().replace("%3A", ":"),
                    };
                    let theirs = self.manager.filter(|m| *m != scope);
                    json!({"rev": self.rev, "scope": scope, "notes": self.shelf(|s| s == scope),
                        "manager": theirs.map(|m| json!({"scope": m, "notes": self.shelf(|s| s == m)}))})
                }
            }
            "GET" if self.slow => return None,
            "GET" => json!({ "note": self.note(&id) }),
            "POST" if at.ends_with("/restore") => {
                self.notes.get_mut(&id).unwrap().3 = false;
                self.rev += 1;
                json!({ "note": self.note(&id) })
            }
            "POST" => {
                let id = v["id"].as_str().unwrap();
                let scope = match v["chat"].as_str() {
                    Some(sid) => self.scope_of(sid),
                    None => v["scope"].as_str().unwrap().to_owned(),
                };
                if !self.notes.contains_key(id) {
                    self.put(id, &scope, v["body"].as_str().unwrap());
                    self.notes.get_mut(id).unwrap().3 = v["deleted"] == true && !self.old;
                }
                json!({ "note": self.note(id) })
            }
            "PATCH" => {
                let (scope, now, rev, _) = self.notes[&id].clone();
                let body = v["body"].as_str().unwrap();
                match v["base_rev"] == rev {
                    true => self.put(&id, &scope, body),
                    false => self.put(&id, &scope, &format!("{now}\n{body}")),
                }
                json!({ "note": self.note(&id) })
            }
            "DELETE" => {
                self.rev += 1;
                self.notes.get_mut(&id).unwrap().3 = true;
                json!({ "note": self.note(&id) })
            }
            _ => panic!("{method} {path}"),
        };
        Some(Ok(Resp::BoardApi {
            status: 200,
            body: said.to_string(),
        }))
    }

    /// The texts there are.
    fn texts(&self) -> Vec<&str> {
        let live = self.notes.values().filter(|n| !n.3);
        live.map(|n| n.1.as_str()).collect()
    }
}

struct Stage<'a> {
    notes: Entity<Notes>,
    box_: Rc<RefCell<Box_>>,
    sid: Sid,
    cx: &'a mut VisualTestContext,
}

/// The panel's place in the window: at its right edge, as the strip has it.
struct Shell(Entity<Notes>);

impl gpui::Render for Shell {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        gpui::div()
            .size_full()
            .flex()
            .justify_end()
            .child(self.0.clone())
    }
}

impl<'a> Stage<'a> {
    fn new(cx: &'a mut TestAppContext, box_: Box_, sid: Sid) -> Self {
        Self::over(cx, box_, sid, None)
    }

    /// With what waits kept in `file`.
    fn over(
        cx: &'a mut TestAppContext,
        box_: Box_,
        sid: Sid,
        file: Option<std::path::PathBuf>,
    ) -> Self {
        let box_ = Rc::new(RefCell::new(box_));
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::theme::apply(cx);
            super::super::editor::bind_keys(cx);
        });
        let answers = box_.clone();
        let fake: Rc<dyn Fn(Req) -> Option<Result<Resp, String>>> =
            Rc::new(move |req| answers.borrow_mut().answer(req));
        let (shell, cx) = cx.add_window_view(|window, cx| {
            Shell(cx.new(|cx| Notes::over(Wire::Fake(fake), file, window, cx)))
        });
        cx.simulate_resize(size(px(1000.), px(700.)));
        let notes = shell.read_with(cx, |s, _| s.0.clone());
        let mut stage = Stage {
            notes,
            box_,
            sid,
            cx,
        };
        stage.go(Some(Place::Chat(sid)));
        stage
    }

    fn go(&mut self, here: Option<Place>) {
        self.notes
            .update_in(self.cx, |n, window, cx| n.on_show(here, window, cx));
        self.settle();
    }

    fn settle(&mut self) {
        self.cx.run_until_parked();
    }

    fn wait(&mut self, ms: u64) {
        self.cx.executor().advance_clock(Duration::from_millis(ms));
        self.settle();
    }

    fn click(&mut self, what: &'static str) {
        // the panel slides in
        self.wait(300);
        let b = self.cx.debug_bounds(what);
        let at = b.unwrap_or_else(|| panic!("{what} is on show")).center();
        self.cx.simulate_click(at, Modifiers::default());
        self.settle();
    }

    fn open(&mut self) {
        self.click("notes-button");
        self.wait(300);
    }

    fn keys(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.settle();
    }

    fn text(&mut self) -> Option<String> {
        self.notes.read_with(self.cx, |n, cx| {
            n.note.as_ref()?;
            Some(n.editor.as_ref()?.read(cx).text().to_owned())
        })
    }

    fn wrongs(&mut self) -> Vec<String> {
        self.notes.read_with(self.cx, |n, _| n.wrongs())
    }

    /// What an input method does: `mark` is what it has so far, else it is done with `text`.
    fn compose(&mut self, text: &str, mark: bool) {
        use gpui::EntityInputHandler as _;
        let editor = self.notes.read_with(self.cx, |n, _| n.editor.clone());
        editor
            .unwrap()
            .update_in(self.cx, |e, window, cx| match mark {
                true => e.replace_and_mark_text_in_range(None, text, None, window, cx),
                false => e.replace_text_in_range(None, text, window, cx),
            });
        self.settle();
    }

    fn look(&mut self) {
        self.notes
            .update_in(self.cx, |n, window, cx| n.watch(window, cx));
        self.settle();
    }

    fn texts(&self) -> Vec<String> {
        let box_ = self.box_.borrow();
        box_.texts().into_iter().map(str::to_owned).collect()
    }
}

fn chat(sid: Sid) -> String {
    format!("chat:{sid}")
}

#[gpui::test]
fn a_chat_without_notes_opens_on_one_that_is_made_with_its_first_letter(cx: &mut TestAppContext) {
    let mut s = Stage::new(cx, Box_::default(), Sid::new());
    s.open();
    assert_eq!(s.text().as_deref(), Some(""));
    s.wait(5000);
    assert!(s.texts().is_empty(), "looking makes no note");
    s.keys("L a u n c h enter [ ] space m i l k enter e g g s");
    assert!(s.texts().is_empty(), "not a call for each letter");
    s.wait(450);
    assert_eq!(s.texts(), ["Launch\n- [ ] milk\n- [ ] eggs"]);
    s.keys("!");
    s.wait(450);
    assert_eq!(s.texts(), ["Launch\n- [ ] milk\n- [ ] eggs!"]);
    let made = s
        .box_
        .borrow()
        .calls
        .iter()
        .filter(|c| c.starts_with("POST"))
        .count();
    assert_eq!(made, 1);
    // Back to the list, which has it; once there is one, opening shows the list.
    s.click("note-back");
    assert_eq!(s.text(), None);
    assert_eq!(
        s.notes
            .read_with(s.cx, |n, _| n.list.clone().unwrap().notes.len()),
        1
    );
    s.click("notes-button");
    s.open();
    assert_eq!(s.text(), None);
}

#[gpui::test]
fn a_press_on_the_tick_changes_it_and_nothing_else(cx: &mut TestAppContext) {
    let sid = Sid::new();
    let mut box_ = Box_::default();
    box_.put("n1", &chat(sid), "T\n- [ ] milk\n- [ ] eggs");
    let mut s = Stage::new(cx, box_, sid);
    s.open();
    s.click("note-n1");
    let page = s.cx.debug_bounds("note-editor").unwrap();
    // The second line: under the title's 30 px, over its own 22.
    let tick = page.origin + point(px(16. + 8.), px(12. + 30. + 2. + 11.));
    s.cx.simulate_click(tick, Modifiers::default());
    s.wait(450);
    assert_eq!(s.texts(), ["T\n- [x] milk\n- [ ] eggs"]);
    s.cx.simulate_click(tick, Modifiers::default());
    s.wait(450);
    assert_eq!(s.texts(), ["T\n- [ ] milk\n- [ ] eggs"]);
}

#[gpui::test]
fn what_another_device_writes_comes_in_under_the_hands(cx: &mut TestAppContext) {
    let sid = Sid::new();
    let mut box_ = Box_::default();
    box_.put("n1", &chat(sid), "T\nmilk");
    let mut s = Stage::new(cx, box_, sid);
    s.open();
    s.click("note-n1");
    s.box_.borrow_mut().put("n1", &chat(sid), "T\nbread\nmilk");
    // The fake does not wake a held call: another list is asked for.
    s.notes.update_in(s.cx, |n, window, cx| n.watch(window, cx));
    s.settle();
    assert_eq!(s.text().as_deref(), Some("T\nbread\nmilk"));
    s.keys("!");
    s.wait(450);
    assert_eq!(s.texts(), ["T\nbread\nmilk!"]);

    // Both at once: the daemon's merge comes back into the note.
    s.box_.borrow_mut().put("n1", &chat(sid), "phone");
    s.keys("?");
    s.wait(450);
    assert_eq!(s.text().as_deref(), Some("phone\nT\nbread\nmilk!?"));

    // Deleted over there: it goes here too, and can come back.
    s.box_.borrow_mut().notes.get_mut("n1").unwrap().3 = true;
    s.box_.borrow_mut().rev += 1;
    s.notes.update_in(s.cx, |n, window, cx| n.watch(window, cx));
    s.settle();
    assert_eq!(s.text(), None);
    s.click("notes-undo");
    assert_eq!(s.text().as_deref(), Some("phone\nT\nbread\nmilk!?"));

    // Deleted there and brought back there: the list has it, and does not say that it is gone.
    for (deleted, told) in [(true, true), (false, false)] {
        s.box_.borrow_mut().notes.get_mut("n1").unwrap().3 = deleted;
        s.box_.borrow_mut().rev += 1;
        s.look();
        let gone = s.notes.read_with(s.cx, |n, _| n.gone.is_some());
        assert_eq!(gone, told);
    }
}

#[gpui::test]
fn a_box_that_is_away_gets_it_when_it_is_back(cx: &mut TestAppContext) {
    let mut s = Stage::new(cx, Box_::default(), Sid::new());
    s.open();
    s.box_.borrow_mut().away = true;
    s.keys("a b");
    s.wait(450);
    s.keys("c");
    s.wait(9000);
    assert!(!s.wrongs().is_empty());
    // The panel may close, and another chat be on show.
    s.click("notes-button");
    s.go(Some(Place::Chat(Sid::new())));
    s.box_.borrow_mut().away = false;
    s.wait(8100);
    assert_eq!(s.texts(), ["abc"]);
    assert!(s.wrongs().is_empty());
    let id = chat(s.sid);
    assert!(
        s.box_.borrow().notes.values().all(|n| n.0 == id),
        "on its own chat"
    );
}

#[gpui::test]
fn a_worker_shows_its_own_notes_and_its_managers_apart(cx: &mut TestAppContext) {
    let sid = Sid::new();
    let mut box_ = Box_ {
        manager: Some("org:femme"),
        ..Box_::default()
    };
    box_.put("m1", "org:femme", "Plan\nship it");
    let mut s = Stage::new(cx, box_, sid);
    s.open();
    // It has none of its own: a new one, with the manager's a press away.
    assert_eq!(s.text().as_deref(), Some(""));
    s.click("note-manager");
    assert!(s.cx.debug_bounds("manager-notes").is_some());
    s.click("note-m1");
    assert_eq!(s.text().as_deref(), Some("Plan\nship it"));
    s.keys("!");
    s.wait(450);
    let scopes = |s: &Stage| -> Vec<String> {
        s.box_
            .borrow()
            .notes
            .values()
            .map(|n| n.0.clone())
            .collect()
    };
    assert_eq!(scopes(&s), ["org:femme"], "it stays the manager's");
    s.click("note-back");
    s.click("notes-new");
    s.keys("o w n");
    s.wait(450);
    let mut all = scopes(&s);
    all.sort();
    assert_eq!(all, [chat(sid), "org:femme".into()]);

    // The manager's own page has only the manager's.
    s.go(Some(Place::Scope("org:femme".into())));
    let list = s.notes.read_with(s.cx, |n, _| n.list.clone().unwrap());
    assert_eq!((list.notes.len(), list.manager), (1, None));
}

#[gpui::test]
fn a_deleted_note_goes_with_its_last_letters_and_comes_back(cx: &mut TestAppContext) {
    let mut s = Stage::new(cx, Box_::default(), Sid::new());
    s.open();
    s.keys("a b c");
    s.click("note-delete");
    s.wait(450);
    assert!(s.texts().is_empty());
    assert_eq!(
        s.box_.borrow().notes.len(),
        1,
        "it was there, to be brought back"
    );
    s.click("notes-undo");
    assert_eq!(
        (s.texts(), s.text().as_deref()),
        (vec!["abc".into()], Some("abc"))
    );
    // Emptied and left, it goes by itself.
    s.keys("ctrl-a backspace");
    s.wait(5000);
    assert_eq!(s.texts(), ["abc"], "while it is open its words are kept");
    s.keys("ctrl-z");
    assert_eq!(s.text().as_deref(), Some("abc"));
    s.keys("ctrl-a backspace");
    s.click("note-back");
    s.wait(450);
    assert!(s.texts().is_empty());
    // It says so, and the last words are there to come back, from the line as from the list.
    s.click("notes-undo");
    assert_eq!(s.text().as_deref(), Some("abc"));
    s.keys("ctrl-a backspace");
    s.click("note-back");
    s.wait(450);
    s.click("notes-tab-true");
    s.click("notes-old");
    let id = s.box_.borrow().notes.keys().next().unwrap().clone();
    s.click(Box::leak(format!("restore-{id}").into_boxed_str()));
    assert_eq!(s.text().as_deref(), Some("abc"));
    assert_eq!(s.texts(), ["abc"]);
}

/// Everything selected and deleted with the box away, in a note it never had.
#[gpui::test]
fn a_note_emptied_with_the_box_away_is_not_lost(cx: &mut TestAppContext) {
    let mut s = Stage::new(cx, Box_::default(), Sid::new());
    s.open();
    s.box_.borrow_mut().away = true;
    s.keys("p a g e");
    s.wait(450);
    s.keys("ctrl-a backspace");
    s.click("notes-button");
    s.box_.borrow_mut().away = false;
    s.wait(8100);
    assert!(s.texts().is_empty());
    let box_ = s.box_.borrow();
    let all: Vec<_> = box_.notes.values().map(|n| (n.1.as_str(), n.3)).collect();
    assert_eq!(all, [("page", true)]);
}

#[gpui::test]
fn all_notes_has_every_chats_and_stays_while_one_goes_to_a_chat(cx: &mut TestAppContext) {
    let sid = Sid::new();
    let mut box_ = Box_::default();
    box_.put("a", &chat(sid), "here");
    box_.put("b", &chat(Sid::new()), "there");
    let mut s = Stage::new(cx, box_, sid);
    s.open();
    let count = |s: &mut Stage| {
        s.notes
            .read_with(s.cx, |n, _| n.list.clone().unwrap().notes.len())
    };
    assert_eq!(count(&mut s), 1);
    s.click("notes-tab-true");
    assert_eq!(count(&mut s), 2);
    s.keys("s ü t");
    s.wait(200);
    let last = s
        .box_
        .borrow()
        .calls
        .iter()
        .rfind(|c| c.contains("all=1"))
        .cloned();
    assert!(last.unwrap().contains("&q=s%C3%BCt"));
    s.click("note-b");
    s.go(Some(Place::Chat(Sid::new())));
    assert_eq!(s.text().as_deref(), Some("there"));
    s.keys("escape");
    assert_eq!(s.text(), None);
    s.keys("escape");
    assert!(!s.notes.read_with(s.cx, |n, _| n.is_shown()));
}

#[gpui::test]
fn another_chat_on_show_brings_its_notes_and_keeps_what_was_typed(cx: &mut TestAppContext) {
    let (one, two) = (Sid::new(), Sid::new());
    let mut box_ = Box_::default();
    box_.put("b", &chat(two), "two");
    let mut s = Stage::new(cx, box_, one);
    s.open();
    s.keys("o n e");
    s.go(Some(Place::Chat(two)));
    assert_eq!(s.text(), None);
    let mut texts = s.texts();
    texts.sort();
    assert_eq!(texts, ["one", "two"], "sent as it is left");
    s.go(None);
    let list = s.notes.read_with(s.cx, |n, _| n.list.clone().unwrap());
    assert_eq!(list.notes.len(), 2, "with no chat on show: all of them");
}

#[gpui::test]
fn a_window_closed_at_the_last_letter_loses_none(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("femme-notes-closed-{}", std::process::id()));
    let file = dir.join("unsaved.json");
    let mut s = Stage::over(cx, Box_::default(), Sid::new(), Some(file.clone()));
    s.open();
    s.keys("a b c");
    // No pause, and nothing asks the panel to save.
    s.cx.update(|window, _| window.remove_window());
    s.cx.run_until_parked();
    assert!(s.texts().is_empty(), "nothing was sent");
    let back = Outbox::open(Some(file));
    let texts: Vec<_> = back.unmade().map(|(_, d)| d.text.as_str()).collect();
    assert_eq!(texts, ["abc"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_keyboard_is_given_back_only_if_the_panel_has_it(cx: &mut TestAppContext) {
    let mut s = Stage::new(cx, Box_::default(), Sid::new());
    let given = Rc::new(Cell::new(0));
    let count = given.clone();
    let _sub = s
        .cx
        .update(|_, cx| cx.subscribe(&s.notes, move |_, _: &Closed, _| count.set(count.get() + 1)));
    s.open();
    // Another chat came on show in between: who had the keyboard before does not matter.
    s.go(Some(Place::Chat(Sid::new())));
    s.keys("escape");
    assert!(!s.notes.read_with(s.cx, |n, _| n.is_shown()));
    assert_eq!(given.get(), 1);
    s.open();
    s.cx.update(|window, cx| window.blur(cx));
    s.notes.update_in(s.cx, |n, window, cx| n.close(window, cx));
    s.settle();
    assert_eq!(given.get(), 1, "somebody else has it");
}

#[gpui::test]
fn letters_typed_before_the_text_is_there_follow_it(cx: &mut TestAppContext) {
    let sid = Sid::new();
    let mut box_ = Box_ {
        slow: true,
        ..Box_::default()
    };
    box_.put("n1", &chat(sid), "T\nmilk");
    let mut s = Stage::new(cx, box_, sid);
    s.open();
    s.click("note-n1");
    s.keys("! !");
    let v = s.box_.borrow().note("n1");
    let note: Note = serde_json::from_value(v).unwrap();
    s.notes
        .update_in(s.cx, |n, window, cx| n.fetched("n1", Ok(note), window, cx));
    s.settle();
    assert_eq!(s.text().as_deref(), Some("T\nmilk!!"));
    s.wait(450);
    assert_eq!(s.texts(), ["T\nmilk!!"]);
    assert_eq!(
        s.box_.borrow().notes.len(),
        1,
        "the letters were no note of their own"
    );

    // Left before it came, or it never comes: then they are one, and nothing is gone.
    s.click("note-back");
    s.click("note-n1");
    s.keys("l e f t");
    s.wait(5000);
    assert_eq!(
        s.texts(),
        ["T\nmilk!!"],
        "not sent while the text may still come"
    );
    s.click("note-back");
    s.wait(450);
    s.click("note-n1");
    s.keys("l o s t");
    s.notes.update_in(s.cx, |n, window, cx| {
        n.fetched("n1", Err(Trouble::Lost("away".into())), window, cx)
    });
    s.wait(450);
    let mut texts = s.texts();
    texts.sort();
    assert_eq!(texts, ["T\nmilk!!", "left", "lost"]);
}

#[gpui::test]
fn a_note_the_box_does_not_have_yet_is_in_the_list(cx: &mut TestAppContext) {
    let mut s = Stage::new(cx, Box_::default(), Sid::new());
    s.open();
    s.box_.borrow_mut().away = true;
    s.keys("L i s t enter m i l k");
    s.click("note-back");
    let id = s.notes.read_with(s.cx, |n, _| n.out.ids().remove(0));
    let shelf = |s: &mut Stage| -> Vec<Head> {
        let list = s.notes.update(s.cx, |n, cx| n.shelf(cx));
        list.unwrap().notes
    };
    let heads = shelf(&mut s);
    assert_eq!(heads.len(), 1);
    let head = (&*heads[0].id, &*heads[0].title, &*heads[0].snippet);
    assert_eq!(head, (&*id, "List", "milk"));
    // Without any answer at all it is there too, on its own chat only, and opens.
    s.go(Some(Place::Chat(Sid::new())));
    assert!(shelf(&mut s).is_empty());
    s.go(Some(Place::Chat(s.sid)));
    assert!(s.notes.read_with(s.cx, |n, _| n.list.is_none()));
    s.click(Box::leak(format!("note-{id}").into_boxed_str()));
    assert_eq!(s.text().as_deref(), Some("List\nmilk"));
    s.click("note-back");
    s.box_.borrow_mut().away = false;
    s.wait(8100);
    assert_eq!(s.texts(), ["List\nmilk"]);
    assert_eq!(shelf(&mut s).len(), 1, "and once only");
}

/// Another device writes in a note that is binned here with a letter still to be sent.
#[gpui::test]
fn a_note_with_words_nobody_here_has_seen_is_not_deleted(cx: &mut TestAppContext) {
    let sid = Sid::new();
    let mut box_ = Box_::default();
    box_.put("n1", &chat(sid), "T");
    let mut s = Stage::new(cx, box_, sid);
    s.open();
    s.click("note-n1");
    s.box_.borrow_mut().put("n1", &chat(sid), "phone");
    s.keys("!");
    s.notes.update_in(s.cx, |n, window, cx| n.bin(window, cx));
    s.wait(450);
    assert_eq!(s.texts(), ["phone\nT!"]);
    s.notes.read_with(s.cx, |n, _| {
        assert_eq!(n.notice.as_deref(), Some(CHANGED));
        assert!(n.gone.is_none() && n.list.as_ref().unwrap().head("n1").is_some());
    });
}

#[gpui::test]
fn a_binned_note_that_is_opened_again_stays(cx: &mut TestAppContext) {
    let mut s = Stage::new(cx, Box_::default(), Sid::new());
    s.open();
    s.box_.borrow_mut().away = true;
    s.keys("a b c");
    s.click("note-delete");
    let left = s.notes.update(s.cx, |n, cx| n.shelf(cx)).unwrap();
    assert!(left.notes.is_empty(), "it is gone from the list at once");
    s.click("notes-undo");
    assert_eq!(s.text().as_deref(), Some("abc"));
    // Not by the way back, but from a list that still had it.
    let (id, scope) = s.notes.read_with(s.cx, |n, _| {
        let open = n.note.as_ref().unwrap();
        (open.id.clone(), open.to.key())
    });
    s.click("note-delete");
    s.notes
        .update_in(s.cx, |n, window, cx| n.show(&id, &scope, window, cx));
    s.box_.borrow_mut().away = false;
    s.wait(8100);
    assert_eq!(
        (s.texts(), s.text().as_deref()),
        (vec!["abc".into()], Some("abc"))
    );
}

#[gpui::test]
fn what_was_binned_with_the_box_away_goes_at_the_next_start(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("femme-notes-binned-{}", std::process::id()));
    let file = dir.join("unsaved.json");
    let mut s = Stage::over(cx, Box_::default(), Sid::new(), Some(file.clone()));
    s.open();
    s.box_.borrow_mut().away = true;
    s.keys("a b c");
    s.click("note-delete");
    let box_ = s.box_.clone();
    s.cx.update(|window, _| window.remove_window());
    s.cx.run_until_parked();
    box_.borrow_mut().away = false;
    let mut s = Stage::over(&mut s.cx.cx, Box_::default(), Sid::new(), Some(file));
    s.wait(4100);
    assert!(s.texts().is_empty());
    assert_eq!(
        s.box_.borrow().notes.len(),
        1,
        "with its words, to come back"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_panel_that_goes_writes_what_it_has(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("femme-notes-gone-{}", std::process::id()));
    let file = dir.join("unsaved.json");
    let s = Stage::new(cx, Box_::default(), Sid::new());
    let path = Some(file.clone());
    s.cx.update(|window, cx| {
        let n = cx.new(|cx| Notes::over(Wire::Nobody, path, window, cx));
        // As after a write that failed.
        n.update(cx, |n, _| {
            let to = To::Scope("org:femme".into());
            n.out.write("n", &to, false, None, "abc")
        });
    });
    s.cx.run_until_parked();
    assert_eq!(Outbox::open(Some(file)).ids(), ["n"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn what_fails_is_tried_ever_later_and_at_once_when_the_link_is_back(cx: &mut TestAppContext) {
    let mut s = Stage::new(cx, Box_::default(), Sid::new());
    s.open();
    s.box_.borrow_mut().away = true;
    s.keys("a");
    for _ in 0..400 {
        s.wait(1000);
    }
    let calls = |s: &Stage| {
        let box_ = s.box_.borrow();
        box_.calls.iter().filter(|c| c.starts_with("POST")).count()
    };
    let n = calls(&s);
    assert!((8..=12).contains(&n), "{n} calls in 400 s");
    s.box_.borrow_mut().away = false;
    s.notes
        .update_in(s.cx, |n, window, cx| n.linked(window, cx));
    s.settle();
    assert_eq!((calls(&s), s.texts()), (n + 1, vec!["a".into()]));
}

#[gpui::test]
fn a_note_not_sent_yet_is_in_the_list_of_a_managers_chat_too(cx: &mut TestAppContext) {
    let mut box_ = Box_ {
        seat: Some("org:femme"),
        ..Box_::default()
    };
    box_.put("m1", "org:femme", "Plan");
    let mut s = Stage::new(cx, box_, Sid::new());
    s.open();
    s.box_.borrow_mut().away = true;
    s.click("notes-new");
    s.keys("n e w");
    s.click("note-back");
    let titles = |s: &mut Stage| -> Vec<String> {
        let list = s.notes.update(s.cx, |n, cx| n.shelf(cx)).unwrap();
        list.notes.into_iter().map(|h| h.title).collect()
    };
    assert_eq!(titles(&mut s), ["new", "Plan"]);
    s.box_.borrow_mut().away = false;
    s.wait(8100);
    assert_eq!(titles(&mut s), ["new", "Plan"], "once, when it is there");
    assert!(s.box_.borrow().notes.values().all(|n| n.0 == "org:femme"));
}

#[gpui::test]
fn a_note_the_box_refuses_can_be_deleted(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("femme-notes-long-{}", std::process::id()));
    let file = dir.join("unsaved.json");
    let box_ = Box_ {
        most: Some(3),
        ..Box_::default()
    };
    let mut s = Stage::over(cx, box_, Sid::new(), Some(file.clone()));
    let waits = || Outbox::open(Some(file.clone())).ids().len();
    s.open();
    s.keys("l o n g");
    s.wait(450);
    assert_eq!(s.wrongs(), ["“long”: kept here, not sent yet: too long"]);
    s.click("note-delete");
    s.wait(450);
    let list = s.notes.update(s.cx, |n, cx| n.shelf(cx)).unwrap();
    assert!(list.notes.is_empty());
    assert_eq!((waits(), s.wrongs().len()), (0, 0), "gone for good");
    // Until then there is the way back.
    s.click("notes-undo");
    assert_eq!((s.text().as_deref(), waits()), (Some("long"), 1));

    // Binned before the box had said so.
    s.box_.borrow_mut().away = true;
    s.keys("e r");
    s.click("note-delete");
    assert_eq!(waits(), 1);
    s.box_.borrow_mut().away = false;
    s.wait(8100);
    assert_eq!((waits(), s.box_.borrow().notes.len()), (0, 0));

    // One the box has goes there as well, and comes back with the words it did not take.
    s.click("notes-new");
    s.keys("o l d");
    s.wait(450);
    s.keys("e r");
    s.wait(450);
    assert_eq!((s.texts(), waits()), (vec!["old".into()], 1));
    s.click("note-delete");
    s.wait(450);
    assert_eq!((s.texts().len(), waits()), (0, 0));
    s.click("notes-undo");
    assert_eq!(s.text().as_deref(), Some("older"));
    // Closed as it is, it is a note again, with its last words waiting here.
    s.click("note-back");
    assert_eq!((s.texts(), waits()), (vec!["old".into()], 1));
    let list = s.notes.update(s.cx, |n, cx| n.shelf(cx)).unwrap();
    assert_eq!(list.notes.len(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn what_is_composed_is_not_sent_and_nothing_comes_under_it(cx: &mut TestAppContext) {
    let sid = Sid::new();
    let mut box_ = Box_::default();
    box_.put("n1", &chat(sid), "T\ncaf");
    let mut s = Stage::new(cx, box_, sid);
    s.open();
    s.click("note-n1");
    s.compose("´", true);
    s.wait(450);
    assert_eq!(s.texts(), ["T\ncaf"], "an accent alone is not sent");
    // Another device writes meanwhile: its words wait.
    s.box_.borrow_mut().put("n1", &chat(sid), "phone\nT\ncaf");
    s.look();
    assert_eq!(s.text().as_deref(), Some("T\ncaf´"));
    s.compose("é", false);
    s.wait(450);
    // (The fake puts one text after the other; the daemon merges them by lines.)
    assert_eq!(s.texts(), ["phone\nT\ncaf\nT\ncafé"]);
    assert_eq!(s.text(), s.texts().pop());

    // Given up: then they come at once.
    s.compose("´", true);
    s.box_.borrow_mut().put("n1", &chat(sid), "new");
    s.look();
    s.compose("", true);
    assert_eq!(s.text().as_deref(), Some("new"));

    // Left in the middle of it: what is there is what was typed.
    s.compose("x", true);
    s.click("note-back");
    s.wait(450);
    assert_eq!(s.texts(), ["newx"]);
}

/// The save's answer comes while the next letter is composed, with another device's words in it.
#[gpui::test]
fn a_merged_answer_waits_for_what_is_composed(cx: &mut TestAppContext) {
    let sid = Sid::new();
    let mut box_ = Box_::default();
    box_.put("n1", &chat(sid), "T");
    let mut s = Stage::new(cx, box_, sid);
    s.open();
    s.click("note-n1");
    s.keys("a");
    s.compose("´", true);
    s.box_.borrow_mut().put("n1", &chat(sid), "phone");
    s.wait(450);
    assert_eq!(s.texts(), ["phone\nTa"]);
    assert_eq!(s.text().as_deref(), Some("Ta´"));
    s.notes.read_with(s.cx, |n, _| {
        let base = n.note.as_ref().unwrap().base.clone().unwrap();
        assert_eq!((base.text.as_str(), base.rev), ("Ta", 0), "typed over this");
    });
    s.compose("", true);
    assert_eq!(s.text().as_deref(), Some("phone\nTa"));
}

#[gpui::test]
fn going_through_chats_leaves_no_request_held(cx: &mut TestAppContext) {
    let mut s = Stage::new(cx, Box_::default(), Sid::new());
    s.open();
    let held = |s: &Stage| {
        let box_ = s.box_.borrow();
        let held = box_.calls.iter().filter(|c| c.contains("since="));
        held.count()
    };
    let before = held(&s);
    for _ in 0..100 {
        s.go(Some(Place::Chat(Sid::new())));
        s.wait(300);
    }
    assert_eq!(held(&s), before);
    s.wait(1000);
    assert_eq!(held(&s), before + 1, "the one that is stayed at");
}

#[gpui::test]
fn each_note_has_its_own_trouble(cx: &mut TestAppContext) {
    let box_ = Box_ {
        most: Some(3),
        ..Box_::default()
    };
    let mut s = Stage::new(cx, box_, Sid::new());
    s.open();
    s.keys("l o n g");
    s.wait(450);
    let id = |s: &mut Stage| {
        s.notes
            .read_with(s.cx, |n, _| n.note.as_ref().unwrap().id.clone())
    };
    let wrong = |s: &mut Stage, id: &str| s.notes.read_with(s.cx, |n, _| n.wrong(id));
    let long = id(&mut s);
    s.click("note-back");
    s.click("notes-new");
    s.keys("o k");
    s.wait(450);
    let ok = id(&mut s);
    assert_eq!(wrong(&mut s, &ok), None);
    let why = "kept here, not sent yet: too long";
    assert_eq!(wrong(&mut s, &long).as_deref(), Some(why));
    assert_eq!(s.wrongs(), [format!("“long”: {why}")]);
}

#[gpui::test]
fn a_disk_that_takes_nothing_is_told(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("femme-notes-disk-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // A file where the folder should be.
    std::fs::write(dir.join("no"), "").unwrap();
    let file = dir.join("no").join("unsaved.json");
    let mut s = Stage::over(cx, Box_::default(), Sid::new(), Some(file));
    s.open();
    s.keys("a");
    let wrongs = s.wrongs();
    assert!(
        wrongs[0].starts_with("“a”: not sent, and not on this disk: "),
        "{wrongs:?}"
    );
    s.wait(450);
    assert!(s.wrongs().is_empty(), "sent: the disk does not matter");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn what_was_deleted_lately_is_in_all_notes_and_comes_back(cx: &mut TestAppContext) {
    let sid = Sid::new();
    let mut box_ = Box_::default();
    box_.put("a", &chat(sid), "here");
    box_.put("b", &chat(sid), "gone\nfor now");
    box_.notes.get_mut("b").unwrap().3 = true;
    let mut s = Stage::new(cx, box_, sid);
    s.open();
    assert!(
        s.cx.debug_bounds("notes-old").is_none(),
        "not among a chat's own"
    );
    s.click("notes-tab-true");
    s.click("notes-old");
    let ids = |s: &mut Stage| -> Vec<String> {
        let list = s.notes.update(s.cx, |n, cx| n.shelf(cx)).unwrap();
        list.notes.into_iter().map(|h| h.id).collect()
    };
    assert_eq!(ids(&mut s), ["b"]);
    s.click("note-b");
    assert_eq!(s.text(), None, "it is not written in before it is back");
    s.keys("escape");
    assert_eq!(ids(&mut s), ["a"]);
    s.click("notes-old");
    s.click("notes-all");
    assert_eq!(ids(&mut s), ["a"]);
    s.click("notes-old");
    s.click("restore-b");
    assert_eq!(s.text().as_deref(), Some("gone\nfor now"));
    s.click("note-back");
    let mut all = ids(&mut s);
    all.sort();
    assert_eq!(all, ["a", "b"]);

    // Closed while they are on show, and opened with the box away: they are not All Notes.
    s.box_.borrow_mut().notes.get_mut("b").unwrap().3 = true;
    s.click("notes-old");
    assert_eq!(ids(&mut s), ["b"]);
    s.click("notes-button");
    s.box_.borrow_mut().away = true;
    s.open();
    assert!(ids(&mut s).is_empty());
}

#[gpui::test]
fn an_answer_that_was_overtaken_is_not_taken(cx: &mut TestAppContext) {
    let sid = Sid::new();
    let mut box_ = Box_::default();
    box_.put("n1", &chat(sid), "T");
    let mut s = Stage::new(cx, box_, sid);
    s.open();
    s.click("note-n1");
    let old: Note = serde_json::from_value(s.box_.borrow().note("n1")).unwrap();
    s.keys("!");
    s.wait(450);
    s.notes
        .update_in(s.cx, |n, window, cx| n.fetched("n1", Ok(old), window, cx));
    s.settle();
    assert_eq!(s.text().as_deref(), Some("T!"));
}

#[gpui::test]
fn a_note_typed_over_whole_leaves_its_old_text_under_the_deleted_ones(cx: &mut TestAppContext) {
    let sid = Sid::new();
    let mut box_ = Box_::default();
    box_.put("a", &chat(sid), "List\nmilk\nbread");
    let mut s = Stage::new(cx, box_, sid);
    s.open();
    s.click("note-a");
    s.keys("ctrl-a x");
    s.wait(450);
    assert_eq!(s.texts(), ["x"]);
    assert_eq!(s.box_.borrow().notes.len(), 1, "not while it is open");
    s.keys("escape");
    s.wait(50);
    let told = |s: &mut Stage| s.notes.read_with(s.cx, |n, _| n.put_away.is_some());
    assert!(told(&mut s));
    assert_eq!(s.texts(), ["x"]);
    {
        let box_ = s.box_.borrow();
        let gone: Vec<_> = box_.notes.values().filter(|n| n.3).collect();
        assert_eq!(gone.len(), 1);
        assert_eq!(
            (&*gone[0].0, &*gone[0].1),
            (&*chat(sid), "List\nmilk\nbread")
        );
        assert!(!box_.calls.iter().any(|c| c.starts_with("DELETE")));
    }
    s.wait(8100);
    assert!(!told(&mut s), "it goes by itself");

    // Undone while it is open: nothing to put away.
    s.click("note-a");
    s.keys("end n e w");
    s.wait(450);
    s.keys("ctrl-a y");
    s.wait(450);
    s.keys("ctrl-z escape");
    s.wait(450);
    assert_eq!(s.box_.borrow().notes.len(), 2);
    assert_eq!(s.texts(), ["xnew"]);
}

#[gpui::test]
fn an_older_box_ends_with_the_old_text_deleted_too(cx: &mut TestAppContext) {
    let sid = Sid::new();
    let mut box_ = Box_::default();
    box_.put("a", &chat(sid), "List\nmilk");
    (box_.old, box_.deaf) = (true, true);
    let mut s = Stage::new(cx, box_, sid);
    s.open();
    s.click("note-a");
    s.keys("ctrl-a x escape");
    s.wait(450);
    assert_eq!(s.box_.borrow().notes.len(), 2);
    let list = |s: &mut Stage| {
        s.notes
            .update(s.cx, |n, cx| n.shelf(cx).unwrap().notes.len())
    };
    assert_eq!(list(&mut s), 1, "it stands in no list here");
    assert!(s.wrongs().is_empty());
    s.box_.borrow_mut().deaf = false;
    s.wait(4100);
    assert_eq!(s.texts(), ["x"]);
    s.wait(9000);
    let calls = s.box_.borrow().calls.clone();
    assert_eq!(calls.iter().filter(|c| c.starts_with("DELETE")).count(), 2);
}

#[gpui::test]
fn a_note_cleared_and_written_anew_leaves_its_old_text_too(cx: &mut TestAppContext) {
    // Backspace held down, by words (the last one is more than a letter), and all at once.
    let held = ["backspace"; 9].join(" ");
    let ctrl = ["ctrl-backspace"; 4].join(" ");
    for clear in [&*held, &*ctrl, "ctrl-a backspace"] {
        let sid = Sid::new();
        let mut box_ = Box_::default();
        box_.put("a", &chat(sid), "List\nmilk");
        let mut s = Stage::new(cx, box_, sid);
        s.open();
        s.click("note-a");
        s.keys(clear);
        assert_eq!(s.text().as_deref(), Some(""), "{clear}");
        s.keys("n e w");
        s.wait(450);
        assert_eq!(s.box_.borrow().notes.len(), 1, "not while it is open");
        s.keys("escape");
        s.wait(50);
        assert_eq!(s.texts(), ["new"]);
        let box_ = s.box_.borrow();
        let gone: Vec<_> = box_.notes.values().filter(|n| n.3).collect();
        assert_eq!(gone.len(), 1, "{clear}");
        assert_eq!(gone[0].1, "List\nmilk");
    }
}

#[gpui::test]
fn a_few_words_tried_in_a_new_note_leave_nothing_but_a_page_does(cx: &mut TestAppContext) {
    let line = |letters: usize| vec!["x"; letters].join(" ");
    for (typed, text, kept) in [
        (&*line(40), "x".repeat(40), 0),
        (&line(41), "x".repeat(41), 1),
        ("a f e w enter m o r e", "afew\nmore".to_owned(), 1),
    ] {
        let mut s = Stage::new(cx, Box_::default(), Sid::new());
        s.open();
        s.box_.borrow_mut().away = true;
        s.keys(typed);
        s.wait(450);
        s.keys("ctrl-a backspace n e w escape");
        s.box_.borrow_mut().away = false;
        s.wait(8100);
        assert_eq!(s.texts(), ["new"]);
        let box_ = s.box_.borrow();
        let gone: Vec<_> = box_.notes.values().filter(|n| n.3).collect();
        assert_eq!(gone.len(), kept, "{typed}");
        assert!(gone.iter().all(|n| n.1 == text));
    }
}
