//! The reader over a stand-in for the box: what its files are, and what it says of them.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use femme_proto::Id;
use gpui::{
    div, px, size, Context, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext,
    VisualTestContext, Window,
};

use super::load::sentence;
use super::*;

const CHAT: Sid = Id(7);

/// The files of a box. A name that ends in `!` is what it says instead of the file before it.
#[derive(Default)]
struct Disk {
    files: BTreeMap<String, String>,
    /// How often a file was written, for its stamp.
    writes: u32,
    asked: Vec<String>,
    /// A box whose FEMME has no stamps.
    old: bool,
}

struct Stage<'a> {
    cx: &'a mut VisualTestContext,
    disk: Rc<RefCell<Disk>>,
    page: Entity<Reader>,
    opened: Rc<RefCell<Vec<String>>>,
}

/// Draws the page as its hosts do.
struct Host(Entity<Reader>);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

fn answer(disk: &Rc<RefCell<Disk>>, path: &str) -> (u16, String) {
    let mut d = disk.borrow_mut();
    d.asked.push(path.to_owned());
    let missing = || (404, r#"{"error":"no such file or folder"}"#.to_owned());
    if let Some(path) = path.strip_prefix("read:") {
        return match d.files.get(path) {
            Some(text) => match text.strip_suffix('!') {
                Some(why) => (400, why.to_owned()),
                None => (200, text.clone()),
            },
            None => (404, "no such file or folder".to_owned()),
        };
    }
    let value = path
        .rsplit('=')
        .next()
        .unwrap_or_default()
        .replace("%20", " ");
    if path.starts_with("/api/code/find") {
        let root = "/w/repo";
        return match d.files.contains_key(&format!("{root}/{value}")) {
            true => (
                200,
                format!(r#"{{"kind":"file","root":"{root}","path":"{value}"}}"#),
            ),
            false => missing(),
        };
    }
    match d.files.get(&value) {
        _ if d.old => (404, r#"{"error":"not a code route"}"#.to_owned()),
        Some(text) => (200, format!(r#"{{"stamp":"{}-{}"}}"#, d.writes, text.len())),
        None => missing(),
    }
}

fn read(address: &str) -> Address {
    Address::read(address).unwrap().from("/w")
}

fn stage<'a>(
    cx: &'a mut TestAppContext,
    files: &[(&str, &str)],
    address: &str,
    word: Option<Word>,
) -> Stage<'a> {
    cx.update(gpui_component::init);
    let files = files.iter().map(|(p, t)| (p.to_string(), t.to_string()));
    let disk = Rc::new(RefCell::new(Disk {
        files: files.collect(),
        ..Disk::default()
    }));
    let box_ = disk.clone();
    let wire = Wire::Fake(Rc::new(move |path, _| answer(&box_, path)));
    cx.update(|cx| install(wire, cx));
    let page = cx.update(|cx| Reader::open(CHAT, read(address), word, cx));
    let opened = Rc::new(RefCell::new(Vec::new()));
    let opens = opened.clone();
    cx.update(|cx| {
        cx.subscribe(&page, move |_, ev: &Opens, _| {
            opens.borrow_mut().push(match ev {
                Opens::Picture { path, back, .. } => format!("picture {path} {back}"),
                Opens::Video { name, back, .. } => format!("video {name} {back}"),
            })
        })
        .detach();
    });
    let host = page.clone();
    let (_, cx) = cx.add_window_view(|_, cx| {
        cx.observe(&host, |_, _, cx| cx.notify()).detach();
        Host(host)
    });
    cx.simulate_resize(size(px(600.), px(400.)));
    let mut stage = Stage {
        cx,
        disk,
        page,
        opened,
    };
    stage.update(|p, cx| p.set_on(true, cx));
    stage
}

impl Stage<'_> {
    fn update<T>(&mut self, f: impl FnOnce(&mut Reader, &mut Context<Reader>) -> T) -> T {
        let out = self.page.update(self.cx, f);
        self.settle();
        out
    }

    /// Lets the answers come and the page be drawn, twice: it scrolls once it was laid out.
    fn settle(&mut self) {
        for _ in 0..3 {
            self.cx.run_until_parked();
            self.cx.update(|window, _| window.refresh());
        }
        self.cx.run_until_parked();
    }

    fn write(&mut self, path: &str, text: &str) {
        let mut d = self.disk.borrow_mut();
        d.files.insert(path.to_owned(), text.to_owned());
        d.writes += 1;
    }

    fn wait(&mut self) {
        self.cx.executor().advance_clock(Duration::from_secs(4));
        self.settle();
    }

    fn says(&self) -> String {
        self.page.read_with(&*self.cx, |p, _| p.says())
    }

    fn path(&self) -> String {
        self.page.read_with(&*self.cx, |p, _| p.path().to_owned())
    }

    /// The first words of the block at the top of the view.
    fn top(&self) -> String {
        self.page.read_with(&*self.cx, |p, _| p.top())
    }

    fn reads(&self, path: &str) -> usize {
        let read = format!("read:{path}");
        let d = self.disk.borrow();
        d.asked.iter().filter(|a| **a == read).count()
    }
}

/// A document of `n` sections of a few lines each.
fn long(n: usize) -> String {
    (0..n)
        .map(|i| format!("## Part {i}\n\nThe words of part {i}.\n\n"))
        .collect()
}

#[gpui::test]
fn a_link_in_a_page_opens_there_and_back_is_where_it_was(cx: &mut TestAppContext) {
    let report = long(40);
    let files = [
        ("/w/docs/a b.md", report.as_str()),
        ("/w/other.md", "# Other"),
    ];
    let mut s = stage(cx, &files, "file:///w/docs/a%20b.md#part-20", None);
    assert_eq!(s.says(), "doc 80");
    assert!(s.top().contains("20"), "{}", s.top());
    s.update(|p, cx| p.follow("../other.md", cx));
    assert_eq!(
        (s.path().as_str(), s.says().as_str()),
        ("/w/other.md", "doc 1")
    );
    assert!(s.update(|p, cx| p.back(cx)));
    assert_eq!(s.path(), "/w/docs/a b.md");
    assert!(s.top().contains("20"), "where it was left: {}", s.top());
    assert!(!s.update(|p, cx| p.back(cx)), "the first page");

    // A place in the document itself, and one that it does not have.
    s.update(|p, cx| p.follow("#part-3", cx));
    assert!(s.top().contains("3"), "{}", s.top());
    assert!(!s.page.read_with(&*s.cx, |p, _| p.can_go_back()));
    s.update(|p, cx| p.follow("#nowhere", cx));
    assert!(s.top().contains("0"), "the top: {}", s.top());
}

#[gpui::test]
fn what_cannot_be_read_is_said(cx: &mut TestAppContext) {
    let files = [
        ("/w/reports", "a folder, not a file!"),
        ("/etc/a.md", "that path is outside the home folder!"),
        (
            "/w/huge.md",
            "files over 9 bytes are not sent (this one is bigger)!",
        ),
        ("/w/mine.md", "permission denied!"),
        ("/w/far.md", "not connected to the box!"),
        ("/w/late.md", "no such session!"),
    ];
    let mut s = stage(cx, &files, "gone.md", None);
    let gone = "gone.md is not there. It may have been moved or deleted.";
    assert_eq!(s.says(), gone);
    for (link, said) in [
        ("reports", "reports is a folder, not a file."),
        (
            "/etc/a.md",
            "a.md lies outside the home folder, where FEMME reads nothing.",
        ),
        ("/w/huge.md", "huge.md is too big to open here."),
        (
            "/w/late.md",
            "late.md cannot be read from here: this chat is closed.",
        ),
        ("/w/mine.md", "mine.md cannot be read: permission denied."),
        (
            "/w/far.md",
            "far.md could not be read: not connected to the box.",
        ),
    ] {
        s.update(|p, cx| p.follow(link, cx));
        assert_eq!(s.says(), said);
        assert!(!s.page.read_with(&*s.cx, |p, _| p.can_go_back()));
    }
    assert!(
        sentence("a", "not connected to the box").1,
        "may be tried again"
    );
    assert!(!sentence("a", "permission denied").1);
    let climbs = sentence("a.md", "`..` is not allowed in a path").0;
    assert!(climbs.contains("outside the home folder"), "{climbs}");
}

#[gpui::test]
fn a_path_from_the_top_of_a_repository_is_found(cx: &mut TestAppContext) {
    let word = |first| {
        Some(Word {
            text: "docs/a.md".to_owned(),
            first,
        })
    };
    let files = [
        ("/w/repo/docs/a.md", "# A\n\n[b](b.md)"),
        ("/w/repo/docs/b.md", "# B"),
    ];
    let mut s = stage(cx, &files, "docs/a.md", word(false));
    assert_eq!(
        (s.path().as_str(), s.says().as_str()),
        ("/w/repo/docs/a.md", "doc 2")
    );
    s.update(|p, cx| p.follow("b.md", cx));
    assert_eq!(s.path(), "/w/repo/docs/b.md", "from where it was found");
    assert_eq!(s.reads("/w/docs/a.md"), 1);

    // A word of a message names a file of a repository first.
    s.write("/w/docs/a.md", "another");
    let other =
        s.cx.update(|_, cx| Reader::open(CHAT, read("docs/a.md"), word(true), cx));
    s.cx.run_until_parked();
    let path = other.read_with(&*s.cx, |p, _| p.path().to_owned());
    assert_eq!(path, "/w/repo/docs/a.md");
}

#[gpui::test]
fn a_page_follows_its_file_and_keeps_its_place(cx: &mut TestAppContext) {
    let mut s = stage(cx, &[], "report.md", None);
    assert!(s.says().contains("not there"));
    // It is written: the page shows it by itself.
    s.write("/w/report.md", &long(40));
    s.wait();
    assert_eq!(s.says(), "doc 80");
    s.update(|p, cx| p.follow("#part-30", cx));
    let (top, reads) = (s.top(), s.reads("/w/report.md"));
    s.wait();
    assert_eq!(s.reads("/w/report.md"), reads, "nothing was written");

    s.write("/w/report.md", &format!("# New\n\nAbove.\n\n{}", long(40)));
    s.wait();
    assert_eq!(s.says(), "doc 82");
    assert_eq!(s.top(), top, "the place is the same");

    s.disk.borrow_mut().files.clear();
    s.wait();
    assert_eq!(s.says(), "doc 82", "what was read stays");
    let word = s.page.read_with(&*s.cx, |p, _| p.word());
    assert_eq!(word.as_deref(), Some("no longer there"));
    s.write("/w/report.md", "# Short");
    s.wait();
    assert_eq!(s.says(), "doc 1");
    assert_eq!(s.page.read_with(&*s.cx, |p, _| p.word()), None);

    // Off the screen it asks nothing.
    s.update(|p, cx| p.set_on(false, cx));
    let asked = s.disk.borrow().asked.len();
    s.wait();
    assert_eq!(s.disk.borrow().asked.len(), asked);
    s.write("/w/report.md", "# One\n\nmore");
    s.update(|p, cx| p.set_on(true, cx));
    assert_eq!(s.says(), "doc 2", "back on it: at once");
}

#[gpui::test]
fn a_box_without_stamps_is_asked_once(cx: &mut TestAppContext) {
    let mut s = stage(cx, &[("/w/a.md", "# A")], "a.md", None);
    assert_eq!(s.says(), "doc 1");
    s.disk.borrow_mut().old = true;
    s.wait();
    let asked = s.disk.borrow().asked.len();
    s.wait();
    s.wait();
    assert_eq!(s.disk.borrow().asked.len(), asked);
    // Opened again it is read again, as far as it can be.
    s.update(|p, cx| p.go(read("a.md"), cx));
    assert!(s.disk.borrow().asked.len() > asked);
}

#[gpui::test]
fn a_text_opens_at_its_line(cx: &mut TestAppContext) {
    let text: String = (1..=300).map(|n| format!("line {n}\n")).collect();
    let mut s = stage(cx, &[("/w/run.log", &text)], "run.log:200", None);
    assert_eq!(s.says(), "file");
    let y = s.page.read_with(&*s.cx, |p, _| p.offset());
    // the line is a little under the top
    assert_eq!(y, px(-196. * crate::viewer::text::LINE_HEIGHT));
    s.update(|p, cx| p.scroll_by_key("home", cx));
    assert_eq!(s.page.read_with(&*s.cx, |p, _| p.offset()), px(0.));
    s.update(|p, cx| p.scroll_by_key("end", cx));
    let end = s.page.read_with(&*s.cx, |p, _| p.offset());
    assert!(end < px(-4500.), "{end:?}");
    assert!(!s.update(|p, cx| p.scroll_by_key("a", cx)));
}

fn lines(n: usize) -> String {
    (1..=n).map(|n| format!("line {n}\n")).collect()
}

#[gpui::test]
fn a_log_that_grows_stays_where_it_is_read(cx: &mut TestAppContext) {
    let mut s = stage(cx, &[("/w/run.log", &lines(300))], "run.log:200", None);
    let offset = |s: &Stage| s.page.read_with(&*s.cx, |p, _| p.offset());
    let size = |s: &Stage| s.page.read_with(&*s.cx, |p, _| p.data().unwrap().len());
    let at = offset(&s);
    assert!(at < px(-3000.), "{at:?}");
    // Every frame on the way, not only the last one.
    let seen = Rc::new(RefCell::new(Vec::new()));
    let (page, all) = (s.page.clone(), seen.clone());
    s.cx.update(|_, cx| {
        cx.observe(&page, move |p, cx| {
            all.borrow_mut().push(p.read(cx).offset())
        })
        .detach()
    });
    for n in 301..306 {
        s.write("/w/run.log", &lines(n));
        s.wait();
        assert_eq!(size(&s), lines(n).len(), "the new one is on the page");
        assert_eq!(offset(&s), at);
    }
    assert!(seen.borrow().iter().all(|y| *y == at), "{seen:?}");
    // One that is shorter now ends where it ends.
    s.write("/w/run.log", &lines(3));
    s.wait();
    assert_eq!(offset(&s), px(0.));
}

#[gpui::test]
fn a_line_of_a_text_that_fits_the_view_is_not_gone_to_later(cx: &mut TestAppContext) {
    let mut s = stage(cx, &[("/w/run.log", &lines(9))], "run.log:8", None);
    s.write("/w/run.log", &lines(300));
    s.wait();
    assert_eq!(s.page.read_with(&*s.cx, |p, _| p.offset()), px(0.));
}

#[gpui::test]
fn a_big_file_is_read_again_only_now_and_then(cx: &mut TestAppContext) {
    let big = |n: usize| "\0".repeat(1_500_000 + n);
    let mut s = stage(cx, &[("/w/data.bin", &big(0))], "data.bin", None);
    let behind = |s: &Stage| s.page.read_with(&*s.cx, |p, _| p.is_behind());
    let reads = |s: &Stage| s.reads("/w/data.bin");
    // 1.5 MB: five times, in 15 s, it is only said that there is something newer.
    for n in 1..4 {
        s.write("/w/data.bin", &big(n));
        s.wait();
        assert_eq!((reads(&s), behind(&s)), (1, true), "{n}");
    }
    s.wait();
    assert_eq!((reads(&s), behind(&s)), (2, false));
    // At once for who asks.
    s.write("/w/data.bin", &big(5));
    s.wait();
    assert_eq!((reads(&s), behind(&s)), (2, true));
    s.update(|p, cx| p.read_again(cx));
    assert_eq!((reads(&s), behind(&s)), (3, false));
}

#[gpui::test]
fn a_picture_is_read_again_when_it_was_written(cx: &mut TestAppContext) {
    let svg =
        |w: u32| format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="20"/>"#);
    let files = [("/w/a.md", "![c](c.svg)"), ("/w/c.svg", &svg(40))];
    let mut s = stage(cx, &files, "a.md", None);
    assert_eq!(s.reads("/w/c.svg"), 1);
    // The stand-in gives every file a new stamp with each write: this one keeps the picture's.
    s.disk
        .borrow_mut()
        .files
        .insert("/w/a.md".into(), "![c](c.svg)\n\nmore".into());
    s.wait();
    assert_eq!((s.reads("/w/a.md"), s.reads("/w/c.svg")), (2, 1));
    s.write("/w/c.svg", &svg(400));
    s.write("/w/a.md", "![c](c.svg)\n\nmore of it");
    s.wait();
    assert_eq!(s.reads("/w/c.svg"), 2);
}

#[gpui::test]
fn a_picture_opens_in_the_hosts_own_way(cx: &mut TestAppContext) {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"/>"#;
    let files = [
        ("/w/docs/a.md", "# A\n\n![c](../img/c.svg)\n\n![x](x.svg)"),
        ("/w/img/c.svg", svg),
    ];
    let mut s = stage(cx, &files, "docs/a.md", None);
    assert_eq!(s.says(), "doc 3");
    assert_eq!((s.reads("/w/img/c.svg"), s.reads("/w/docs/x.svg")), (1, 1));
    s.update(|p, cx| p.follow("../img/c.svg", cx));
    assert_eq!(*s.opened.borrow(), ["picture /w/img/c.svg true"]);
    assert_eq!(s.path(), "/w/docs/a.md", "the page is behind it");

    // One that a chat links to has no page behind it.
    let alone =
        s.cx.update(|_, cx| Reader::open(CHAT, read("img/c.svg"), None, cx));
    let opens = s.opened.clone();
    s.cx.update(|_, cx| {
        cx.subscribe(&alone, move |_, ev: &Opens, _| {
            if let Opens::Picture { back, .. } = ev {
                opens.borrow_mut().push(format!("alone {back}"));
            }
        })
        .detach()
    });
    s.cx.run_until_parked();
    assert_eq!(s.opened.borrow()[1], "alone false");
}

#[gpui::test]
fn a_file_that_was_read_already_is_not_read_again(cx: &mut TestAppContext) {
    let mut s = stage(cx, &[("/w/a.md", "# A")], "a.md", None);
    let reads = s.reads("/w/a.md");
    let data = b"# A\n\nb".to_vec();
    let given =
        s.cx.update(|_, cx| Reader::given(Some(CHAT), "/w/a.md", data, cx));
    assert_eq!(given.read_with(&*s.cx, |p, _| p.says()), "doc 2");
    given.update(s.cx, |p, cx| p.set_on(true, cx));
    s.wait();
    assert_eq!(s.reads("/w/a.md"), reads);
    let data = given.read_with(&*s.cx, |p, _| p.data().map(<[u8]>::to_vec));
    assert_eq!(data.as_deref(), Some(&b"# A\n\nb"[..]), "to save it");
}

#[gpui::test]
fn only_what_is_near_the_view_is_built(cx: &mut TestAppContext) {
    use gpui::{point, Modifiers, MouseButton};
    let mut s = stage(cx, &[("/w/a.md", &long(300))], "a.md#part-150", None);
    let builds = |s: &Stage| s.page.read_with(&*s.cx, |p, _| p.builds());
    let offset = |s: &Stage| s.page.read_with(&*s.cx, |p, _| p.offset());
    assert!(builds(&s) < 80, "{} of 600", builds(&s));
    assert!(s.top().contains("150"), "{}", s.top());

    // The end is the end, whatever was thought of the blocks on the way.
    s.update(|p, cx| p.scroll_by_key("end", cx));
    let end = offset(&s);
    assert!(s.top().contains("29"), "{}", s.top());
    s.update(|p, cx| p.scroll_by_key("down", cx));
    assert_eq!(offset(&s), end);

    // What was in view since the mouse was pressed stays built while it is selected.
    s.update(|p, cx| p.follow("#part-150", cx));
    let at = point(px(40.), px(200.));
    let (left, none) = (MouseButton::Left, Modifiers::default());
    s.cx.simulate_mouse_down(at, left, none);
    s.cx.simulate_mouse_move(point(px(90.), px(300.)), left, none);
    s.settle();
    let before = builds(&s);
    for _ in 0..12 {
        s.update(|p, cx| p.scroll_by_key("pagedown", cx));
    }
    assert!(builds(&s) > before + 60, "{} and {before}", builds(&s));
    s.cx.simulate_mouse_up(point(px(90.), px(300.)), left, none);
    s.cx.simulate_click(at, none);
    s.settle();
    assert!(builds(&s) < 80, "{}", builds(&s));

    // Another width: the place is kept.
    s.update(|p, cx| p.follow("#part-150", cx));
    let top = s.top();
    s.cx.simulate_resize(size(px(330.), px(400.)));
    s.settle();
    assert_eq!(s.top(), top);
}

#[gpui::test]
fn what_is_read_stays_while_what_is_above_it_is_put_right(cx: &mut TestAppContext) {
    // Blocks whose height is guessed wrong: letters are not as wide as thought.
    let text: String = (0..200)
        .map(|i| format!("Part {i} {}\n\n", "wide WORDS ".repeat(i % 17 * 5)))
        .collect();
    let mut s = stage(cx, &[("/w/a.md", &text)], "a.md:301", None);
    assert!(s.top().contains("Part 150 "), "{}", s.top());
    // Upwards, through blocks that were never drawn, line by line: nothing is skipped.
    let number = |s: &Stage| {
        let top = s.top();
        let from = top.find("Part ").unwrap() + 5;
        let digits: String = top[from..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        digits.parse::<i32>().unwrap()
    };
    let mut last = number(&s);
    for _ in 0..400 {
        s.update(|p, cx| p.scroll_by_key("up", cx));
        let now = number(&s);
        assert!((0..=4).contains(&(last - now)), "{last}, then {now}");
        last = now;
    }
    assert!(last < 100, "{last}");
}

/// A made-up report of about `kb` KB with `tables` tables in it.
fn report(kb: usize, tables: usize) -> String {
    let words =
        "Some **bold** and *italic* text with `code` and a [link](other.md) in a paragraph \
                 that runs on for a while, over more than one line of the page it is on. ";
    let table = format!("| a | b | c | d |\n|---|--:|---|---|\n{}", {
        "| a cell with words | 12.5 | and `more` of them | yes |\n".repeat(20)
    });
    let code = format!(
        "```rust\n{}```\n\n",
        "    println!(\"{i}: {value}\");\n".repeat(12)
    );
    let part = kb * 1024 / tables;
    let section = |n: usize| {
        let mut out = format!("## Part {n}\n\n{table}\n{code}- one\n- two\n- three\n\n");
        while out.len() < part {
            out += &words.repeat(2);
            out += "\n\n";
        }
        out
    };
    (0..tables).map(section).collect()
}

/// How long a long report takes: until it stands, a frame while it scrolls, while its edge is dragged and
/// while text is selected. Run with
/// `cargo test --profile quick --lib -- --ignored --nocapture draw_time`.
#[gpui::test]
#[ignore]
fn draw_time(cx: &mut TestAppContext) {
    use gpui::{point, Modifiers, MouseButton};
    let files: Vec<(String, String)> = [(6, 2), (50, 10), (200, 30)]
        .iter()
        .map(|(kb, tables)| (format!("/w/{kb}.md"), report(*kb, *tables)))
        .collect();
    let all: Vec<_> = files
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let s = stage(cx, &all, "6.md", None);
    for (path, text) in &files {
        let from = std::time::Instant::now();
        let doc = crate::transcript::markdown::parse_page(text);
        let parse = from.elapsed();
        drop(doc);
        let from = std::time::Instant::now();
        s.page.update(s.cx, |p, cx| p.follow(path, cx));
        s.cx.run_until_parked();
        let open = from.elapsed();
        let mut worst = Duration::ZERO;
        let from = std::time::Instant::now();
        for i in 0..60 {
            let key = if i % 3 == 0 { "pagedown" } else { "down" };
            let one = std::time::Instant::now();
            s.page.update(s.cx, |p, cx| p.scroll_by_key(key, cx));
            s.cx.run_until_parked();
            worst = worst.max(one.elapsed());
        }
        let scroll = from.elapsed() / 60;
        let from = std::time::Instant::now();
        for i in 0..10 {
            s.cx.simulate_resize(size(px(590. - i as f32), px(400.)));
        }
        let drag = from.elapsed() / 10;
        s.cx.simulate_mouse_down(
            point(px(40.), px(200.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        let from = std::time::Instant::now();
        for i in 0..10 {
            let to = point(px(90. + 20. * i as f32), px(300.));
            s.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
            s.cx.run_until_parked();
        }
        let select = from.elapsed() / 10;
        let end = point(px(99.), px(300.));
        s.cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        s.cx.simulate_click(point(px(40.), px(200.)), Modifiers::default());
        println!(
            "{} KB, {}: parsed {parse:?}, opens {open:?}, scrolls {scroll:?} (worst {worst:?}), \
             edge dragged {drag:?}, selecting {select:?} a frame",
            text.len() / 1024,
            s.says(),
        );
    }
}
