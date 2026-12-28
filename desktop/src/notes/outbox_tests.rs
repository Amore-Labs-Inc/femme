use serde_json::Value;

use super::super::model::Head;
use super::*;

/// A daemon with one note, as docs/notes.md has it. Where it would merge it counts, and keeps both.
#[derive(Default)]
struct Fake {
    note: Option<(String, u64)>,
    rev: u64,
    merges: usize,
}

impl Fake {
    fn store(&mut self, text: &str) {
        self.rev += 1;
        self.note = Some((text.to_owned(), self.rev));
    }

    fn answer(&mut self, req: Req) -> Result<Note, Trouble> {
        let Req::BoardApi { method, body, .. } = req else {
            panic!("a board call")
        };
        let v: Value = serde_json::from_str(&body).unwrap_or_default();
        let body = v["body"].as_str().unwrap_or_default().to_owned();
        match (&*method, self.note.clone()) {
            ("POST", None) => self.store(&body),
            ("POST", Some(_)) => {}
            ("PATCH", Some((now, rev))) => {
                if now == body {
                } else if v["base_rev"] == rev {
                    self.store(&body);
                } else {
                    self.merges += 1;
                    self.store(&format!("{now}\n{body}"));
                }
            }
            (_, None) => return Err(Trouble::No(404, "no such note".into())),
            _ => {}
        }
        let (body, rev) = self.note.clone().unwrap();
        Ok(Note {
            head: Head {
                id: "n".into(),
                rev,
                ..Head::default()
            },
            body,
        })
    }
}

fn to() -> To {
    To::Scope("org:femme".into())
}

fn lost() -> Trouble {
    Trouble::Lost("timeout".into())
}

#[test]
fn a_new_note_is_made_once_and_saved_after() {
    let (mut out, mut box_) = (Outbox::default(), Fake::default());
    out.write("n", &to(), false, None, "  ");
    assert!(out.get("n").is_none(), "nobody wrote anything");
    out.write("n", &to(), false, None, "T");
    let sent = out.next("n").unwrap();
    assert!(out.next("n").is_none(), "one at a time");
    out.write("n", &to(), false, None, "Title");
    let answer = box_.answer(sent);
    assert_eq!(out.answered("n", answer), Came::More);
    let sent = out.next("n").unwrap();
    let Came::Saved(note) = out.answered("n", box_.answer(sent)) else {
        panic!("saved")
    };
    assert_eq!((note.body.as_str(), note.head.rev), ("Title", 2));
    assert!(out.get("n").is_none() && box_.merges == 0);
}

#[test]
fn going_back_to_the_saved_text_leaves_nothing_to_send() {
    let mut out = Outbox::default();
    let base = Base {
        text: "a".into(),
        rev: 1,
    };
    out.write("n", &to(), false, Some(&base), "ab");
    out.write("n", &to(), false, Some(&base), "a");
    assert!(out.ids().is_empty());
}

#[test]
fn words_merged_in_at_the_daemon_come_back_and_are_not_undone() {
    let (mut out, mut box_) = (Outbox::default(), Fake::default());
    box_.store("a");
    let base = Base {
        text: "a".into(),
        rev: 1,
    };
    box_.store("a phone");
    out.write("n", &to(), false, Some(&base), "a desk");
    let sent = out.next("n").unwrap();
    let Came::Saved(note) = out.answered("n", box_.answer(sent)) else {
        panic!("saved")
    };
    assert_eq!(note.body, "a phone\na desk");

    // typed on while the merge was on its way: the next save is merged as well
    out.write("n", &to(), false, Some(&base), "a desk");
    let sent = out.next("n").unwrap();
    out.write("n", &to(), false, Some(&base), "a desk!");
    assert_eq!(out.answered("n", box_.answer(sent)), Came::More);
    let base = out.get("n").unwrap().base.clone().unwrap();
    assert_eq!((base.text.as_str(), base.rev), ("a desk", 1));
}

#[test]
fn a_refused_text_waits_for_the_next_change() {
    let mut out = Outbox::default();
    out.write("n", &to(), false, None, "long");
    out.next("n").unwrap();
    let no = Err(Trouble::No(413, "too long".into()));
    assert_eq!(out.answered("n", no), Came::Not("too long".into(), false));
    assert!(out.next("n").is_none());
    out.write("n", &to(), false, None, "short");
    assert!(out.next("n").is_some());
}

/// One user on a bad line: calls and answers get lost, and still the daemon ends with the text as typed,
/// without having merged anything.
#[test]
fn a_bad_line_neither_loses_nor_doubles_a_word() {
    let mut rng = 99u64;
    let mut roll = |n: u64| {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng % n
    };
    for round in 0..500 {
        let (mut out, mut box_) = (Outbox::default(), Fake::default());
        let mut text = String::new();
        let mut base: Option<Base> = None;
        for step in 0..60 {
            let calm = step >= 45;
            // an emptied note is not sent: that is another test's
            if step == 45 && text.is_empty() {
                text.push('z');
                out.write("n", &to(), false, base.as_ref(), &text);
            }
            if !calm && roll(2) == 0 {
                if roll(4) == 0 {
                    text.pop();
                } else {
                    text.push((b'a' + roll(26) as u8) as char);
                }
                out.write("n", &to(), false, base.as_ref(), &text);
            }
            let Some(req) = out.next("n") else { continue };
            let typed_on = !calm && roll(3) == 0;
            let answer = match roll(4) {
                0 if !calm => Err(lost()),
                1 if !calm => box_.answer(req).and(Err(lost())),
                _ => box_.answer(req),
            };
            if typed_on {
                text.push('+');
                out.write("n", &to(), false, base.as_ref(), &text);
            }
            if let Came::Saved(note) = out.answered("n", answer) {
                assert_eq!(note.body, text, "{round}");
                base = Some(Base::of(&note));
            }
        }
        assert!(out.ids().is_empty(), "{round}: {:?}", out.get("n"));
        let has = box_.note.map(|n| n.0).unwrap_or_default();
        assert_eq!((has, box_.merges), (text, 0), "{round}");
    }
}

#[test]
fn what_waits_outlives_the_app() {
    let dir = std::env::temp_dir().join(format!("femme-notes-{}", std::process::id()));
    let file = dir.join("unsaved.json");
    let mut out = Outbox::open(Some(file.clone()));
    out.write("n", &to(), true, None, "değişiklik");
    out.next("n").unwrap();
    out.keep().unwrap();
    let mut back = Outbox::open(Some(file.clone()));
    let d = back.get("n").unwrap();
    assert_eq!((d.text.as_str(), d.local), ("değişiklik", true));
    assert!(back.next("n").is_some(), "what was on its way goes again");
    back.forget("n");
    back.keep().unwrap();
    assert!(!file.exists());
    back.keep().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A file of its own, gone with the test.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("femme-notes-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    fn file(&self) -> PathBuf {
        self.0.join("unsaved.json")
    }

    /// What was put aside.
    fn aside(&self) -> Vec<String> {
        let all = std::fs::read_dir(&self.0).unwrap();
        all.map(|f| f.unwrap().path())
            .filter(|f| *f != self.file())
            .map(|f| std::fs::read_to_string(f).unwrap())
            .collect()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

#[test]
fn what_does_not_read_is_put_aside_and_the_rest_goes_on() {
    let dir = Dir::new("bad");
    let mut out = Outbox::open(Some(dir.file()));
    out.write("good", &to(), false, None, "good");
    out.keep().unwrap();
    let one = std::fs::read_to_string(dir.file()).unwrap();
    let two = one.replacen('{', r#"{"odd":{"text":7},"#, 1);
    std::fs::write(dir.file(), &two).unwrap();
    let out = Outbox::open(Some(dir.file()));
    assert_eq!(out.ids(), ["good"]);
    assert_eq!(dir.aside(), [two]);
    assert_eq!(std::fs::read_to_string(dir.file()).unwrap(), one);

    let dir = Dir::new("torn");
    std::fs::write(dir.file(), &one[..20]).unwrap();
    assert!(Outbox::open(Some(dir.file())).ids().is_empty());
    assert_eq!(dir.aside(), [&one[..20]]);
}

/// Binned with words that were not sent yet: they are saved first, then it goes, after a restart too.
#[test]
fn a_binned_note_goes_once_its_words_are_there_and_only_if_they_are_all() {
    let dir = Dir::new("bin");
    let mut out = Outbox::open(Some(dir.file()));
    assert!(!out.bin("n"), "nothing waits");
    out.write("n", &to(), true, None, "T");
    assert!(out.bin("n"));
    out.keep().unwrap();
    let mut out = Outbox::open(Some(dir.file()));
    assert_eq!((out.binned().count(), out.unmade().count()), (1, 0));
    let mut box_ = Fake::default();
    let req = out.next("n").unwrap();
    let came = out.answered("n", box_.answer(req));
    assert!(matches!(came, Came::Bin(note, true) if note.head.rev == 1));

    // Another device wrote in it meanwhile: nobody here has seen that.
    let base = Base {
        text: "T".into(),
        rev: 1,
    };
    box_.store("T and more");
    out.write("n", &to(), true, Some(&base), "Tea");
    out.bin("n");
    let req = out.next("n").unwrap();
    let came = out.answered("n", box_.answer(req));
    assert!(matches!(came, Came::Kept(note) if note.body == "T and more\nTea"));

    // Out of the bin, by the way back or by a letter.
    for spare in [true, false] {
        out.write("n", &to(), true, None, "T");
        out.bin("n");
        match spare {
            true => out.spare("n"),
            false => out.write("n", &to(), true, None, "To"),
        }
        assert_eq!(out.binned().count(), 0);
    }
}

#[test]
fn an_emptied_note_waits_and_goes_with_its_last_words() {
    let dir = Dir::new("emptied");
    let base = |text: &str, rev| Base {
        text: text.into(),
        rev,
    };
    let mut box_ = Fake::default();
    box_.store("T\nall of it");
    let mut out = Outbox::open(Some(dir.file()));
    out.write("n", &to(), false, Some(&base("T\nall of it", 1)), " \n");
    assert_eq!(out.words("n"), Some("T\nall of it"));
    assert_eq!(out.next("n"), None, "not saved over its words");
    // Undone: nothing was.
    out.write(
        "n",
        &to(),
        false,
        Some(&base("T\nall of it", 1)),
        "T\nall of it",
    );
    assert!(out.ids().is_empty());

    // More typed, not sent yet, then emptied, and the app is gone: left is left.
    out.write(
        "n",
        &to(),
        false,
        Some(&base("T\nall of it", 1)),
        "T\nall of it and more",
    );
    out.write("n", &to(), false, Some(&base("T\nall of it", 1)), "");
    out.keep().unwrap();
    let mut out = Outbox::open(Some(dir.file()));
    assert_eq!(out.binned().count(), 1);
    let req = out.next("n").unwrap();
    let came = out.answered("n", box_.answer(req));
    assert!(matches!(came, Came::Bin(note, _) if note.body == "T\nall of it and more"));

    // One the daemon never had, written with the box away.
    out.write("m", &to(), false, None, "a whole page");
    out.write("m", &to(), false, None, "");
    assert_eq!(out.next("m"), None);
    assert!(out.bin("m"));
    assert_eq!(out.get("m").unwrap().text, "a whole page");
}

/// Sends until nothing waits, and gives what came last.
fn send_all(out: &mut Outbox, box_: &mut Fake) -> Came {
    let mut came = Came::More;
    while let Some(req) = out.next("n") {
        came = out.answered("n", box_.answer(req));
    }
    came
}

#[test]
fn a_note_emptied_while_its_words_are_on_the_way_goes_with_them() {
    let base = Base {
        text: "T".into(),
        rev: 1,
    };
    // The save arrives, or does not, or arrives and nobody hears of it.
    for (arrives, heard) in [(true, true), (false, false), (true, false)] {
        let (mut out, mut box_) = (Outbox::default(), Fake::default());
        box_.store("T");
        out.write("n", &to(), false, Some(&base), "T and more");
        let sent = out.next("n").unwrap();
        out.write("n", &to(), false, Some(&base), "");
        let answer = if arrives {
            box_.answer(sent)
        } else {
            Err(lost())
        };
        out.answered("n", if heard { answer } else { Err(lost()) });
        assert_eq!(out.next("n"), None, "it waits while it is open");
        assert_eq!(out.words("n"), Some("T and more"));
        assert!(out.bin("n"));
        let came = send_all(&mut out, &mut box_);
        assert!(matches!(came, Came::Bin(note, _) if note.body == "T and more"));
        assert_eq!(box_.merges, 0);
    }
}

#[test]
fn a_note_emptied_here_and_written_in_elsewhere_stays() {
    let (mut out, mut box_) = (Outbox::default(), Fake::default());
    box_.store("T");
    let base = Base {
        text: "T".into(),
        rev: 1,
    };
    out.write("n", &to(), false, Some(&base), "");
    box_.store("T\nfrom the phone");
    assert!(out.bin("n"));
    let came = send_all(&mut out, &mut box_);
    assert!(matches!(came, Came::Kept(note) if note.body.contains("from the phone")));
}

#[test]
fn words_typed_into_a_note_that_was_blank_are_not_lost_with_it() {
    let base = Base {
        text: String::new(),
        rev: 1,
    };
    for looks in [false, true] {
        let (mut out, mut box_) = (Outbox::default(), Fake::default());
        box_.store("");
        out.write("n", &to(), false, Some(&base), "a whole page");
        if looks {
            out.next("n").unwrap();
            out.answered("n", Err(lost()));
            let look = out.next("n").unwrap();
            out.write("n", &to(), false, Some(&base), "");
            assert_eq!(out.answered("n", box_.answer(look)), Came::More);
        } else {
            out.write("n", &to(), false, Some(&base), "");
        }
        assert_eq!(out.words("n"), Some("a whole page"));
        assert!(out.bin("n"));
        let came = send_all(&mut out, &mut box_);
        assert!(matches!(came, Came::Bin(note, _) if note.body == "a whole page"));
    }
}

/// The app ended with a save on its way, and the line was typed over since.
#[test]
fn after_a_restart_it_looks_before_it_saves() {
    let dir = Dir::new("again");
    let mut box_ = Fake::default();
    box_.store("T\nmil");
    let base = Base {
        text: "T\nmil".into(),
        rev: 1,
    };
    let mut out = Outbox::open(Some(dir.file()));
    out.write("n", &to(), false, Some(&base), "T\nmilk");
    let req = out.next("n").unwrap();
    box_.answer(req).unwrap();
    out.write("n", &to(), false, Some(&base), "T\nbread");
    out.keep().unwrap();
    let mut out = Outbox::open(Some(dir.file()));
    while let Some(req) = out.next("n") {
        let answer = box_.answer(req);
        out.answered("n", answer);
    }
    assert_eq!(
        (box_.note.unwrap().0.as_str(), box_.merges),
        ("T\nbread", 0)
    );
}

/// Backspace held down on what note `n` says: a write for each letter less.
fn erase(out: &mut Outbox, base: Option<&Base>, mut text: String) {
    while text.pop().is_some() {
        out.write("n", &to(), false, base, &text);
    }
}

#[test]
fn a_note_cleared_with_backspace_held_down_keeps_all_of_it() {
    let list = "Shopping\nmilk\nbread";
    // Saved, and nothing sent on the way down.
    let base = Base {
        text: list.into(),
        rev: 1,
    };
    let (mut out, mut box_) = (Outbox::default(), Fake::default());
    box_.store(list);
    erase(&mut out, Some(&base), list.into());
    assert_eq!(out.words("n"), Some(list));
    assert!(out.bin("n"));
    let came = send_all(&mut out, &mut box_);
    assert!(matches!(came, Came::Bin(note, _) if note.body == list));
    assert_eq!(box_.rev, 1, "the box had it");

    // Never sent; and with a save of it on its way.
    for sent in [false, true] {
        let (mut out, mut box_) = (Outbox::default(), Fake::default());
        out.write("n", &to(), false, None, list);
        let req = sent.then(|| out.next("n").unwrap());
        erase(&mut out, None, list.into());
        if let Some(req) = req {
            out.answered("n", box_.answer(req));
        }
        assert!(out.bin("n"));
        let came = send_all(&mut out, &mut box_);
        assert!(matches!(came, Came::Bin(note, _) if note.body == list));
    }

    // More typed than the box has: that is the fuller one.
    let (mut out, more) = (Outbox::default(), format!("{list}\neggs"));
    out.write("n", &to(), false, Some(&base), &more);
    erase(&mut out, Some(&base), more.clone());
    assert_eq!(out.words("n"), Some(&*more));
}

#[test]
fn a_stray_letter_in_a_new_note_goes_without_a_trace() {
    for (text, kept) in [
        ("a", false),
        ("- [ ] ab", false),
        ("şı\n", false),
        ("abc", true),
    ] {
        let mut out = Outbox::default();
        out.write("n", &to(), false, None, text);
        out.write("n", &to(), false, None, "");
        assert_eq!(out.words("n").is_some(), kept, "{text}");
        assert_eq!(out.ids().len(), usize::from(kept));
    }
    // Not when the box may have it by now, and not one it had before.
    let mut out = Outbox::default();
    out.write("n", &to(), false, None, "a");
    out.next("n").unwrap();
    out.write("n", &to(), false, None, "");
    assert_eq!(out.words("n"), Some("a"));
    let base = Base {
        text: "a".into(),
        rev: 1,
    };
    out.write("m", &to(), false, Some(&base), "");
    assert_eq!(out.words("m"), Some("a"));
}

/// Note `n`, which says `now`, is typed over whole with `new`, as the panel tells it.
fn over(out: &mut Outbox, away: &str, base: &Base, now: &str, new: &str) {
    out.write("n", &to(), false, Some(base), new);
    out.typed_over("n", away.into(), (&to(), false), now.into(), new);
}

fn put_away(out: &Outbox) -> Vec<&str> {
    let away = out.drafts.values().filter(|d| d.over.is_some());
    away.map(|d| d.text.as_str()).collect()
}

#[test]
fn a_text_typed_over_whole_is_put_away_once_the_note_is_left() {
    let base = Base {
        text: "List\nmilk\nbread".into(),
        rev: 1,
    };
    let write = |out: &mut Outbox, text: &str| out.write("n", &to(), false, Some(&base), text);
    let mut out = Outbox::default();
    over(&mut out, "a", &base, &base.text, "x");
    assert_eq!(out.next("a"), None, "not while it is open");
    // Undone and done again; then a second one, of which nothing is kept.
    write(&mut out, &base.text);
    write(&mut out, "x");
    over(&mut out, "b", &base, "something else", "y");
    assert!(out.left("n"));
    assert_eq!(put_away(&out), [&base.text]);
    let Some(Req::BoardApi { method, body, .. }) = out.next("a") else {
        panic!("sent")
    };
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!((&*method, &v["deleted"]), ("POST", &true.into()));
    // Written in again later: that is of no matter to it.
    write(&mut out, &base.text);
    assert!(!out.left("n"));
    assert_eq!(put_away(&out).len(), 1);

    // A new text under the same title: the old one is not back with that.
    for (old, new) in [
        (&*base.text, "List\neggs\nflour"),
        ("List\nmilk", "List\neggs"),
    ] {
        let mut out = Outbox::default();
        over(&mut out, "a", &base, old, new);
        assert!(out.left("n"));
        assert_eq!(put_away(&out), [old]);
    }

    // Most of it is back, under another mark; a text that says little; the note emptied.
    for (old, last) in [
        (&*base.text, "- [ ] milk\nbread\nnew"),
        ("ab", "x"),
        (&base.text, ""),
    ] {
        let mut out = Outbox::default();
        over(&mut out, "a", &base, old, "x");
        write(&mut out, last);
        out.bin("n");
        assert!(!out.left("n"), "{last}");
        assert!(put_away(&out).is_empty());
    }
}

#[test]
fn a_text_typed_over_is_put_away_though_the_window_was_closed() {
    let dir = Dir::new("over");
    let base = Base {
        text: "List\nmilk".into(),
        rev: 1,
    };
    let mut out = Outbox::open(Some(dir.file()));
    over(&mut out, "a", &base, &base.text, "x");
    out.keep().unwrap();
    let mut again = Outbox::open(Some(dir.file()));
    assert!(again.next("a").is_some());
    out.write("n", &to(), false, Some(&base), "x\nList\nmilk");
    out.keep().unwrap();
    assert!(Outbox::open(Some(dir.file())).get("a").is_none());
}

#[test]
fn an_older_box_that_makes_it_a_usual_note_is_told_until_it_is_deleted() {
    let dir = Dir::new("over-old");
    let base = Base {
        text: "List\nmilk".into(),
        rev: 1,
    };
    let (mut out, mut box_) = (Outbox::open(Some(dir.file())), Fake::default());
    over(&mut out, "a", &base, &base.text, "x");
    out.left("n");
    let req = out.next("a").unwrap();
    let came = out.answered("a", box_.answer(req));
    assert!(matches!(came, Came::Bin(note, _) if note.head.rev == 1));
    // The delete does not get through, and the app ends.
    out.keep().unwrap();
    let mut out = Outbox::open(Some(dir.file()));
    assert!(out.is_put_away("a"));
    let req = out.next("a").unwrap();
    let came = out.answered("a", box_.answer(req));
    assert!(matches!(came, Came::Bin(note, _) if note.head.rev == 1));
    assert_eq!(out.binned().collect::<Vec<_>>(), ["a"], "in no list here");
    out.forget("a");
    assert_eq!(put_away(&out).len(), 0);
}

#[test]
fn words_taken_back_do_not_stand_over_what_another_device_wrote_since() {
    let base = |text: &str, rev| Base {
        text: text.into(),
        rev,
    };
    let (old, now) = (base("T\none", 1), base("T\none\nphone", 2));
    let mut out = Outbox::default();
    out.write("n", &to(), false, Some(&old), "T\none and a lot more of it");
    out.write("n", &to(), false, Some(&old), "T\none");
    out.write("n", &to(), false, Some(&now), "");
    assert_eq!(out.words("n"), Some("T\none\nphone"));
}
