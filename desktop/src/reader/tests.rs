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
    assert_eq!(word, Some("no longer there"));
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
    assert!(!s.update(|p, cx| p.scroll_by_key("a", cx)));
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
fn only_what_is_near_the_view_is_built_until_text_is_selected(cx: &mut TestAppContext) {
    use gpui::{point, Modifiers, MouseButton};
    let mut s = stage(cx, &[("/w/a.md", &long(300))], "a.md#part-150", None);
    let builds = |s: &Stage| s.page.read_with(&*s.cx, |p, _| p.builds());
    assert!(builds(&s) < 80, "{} of 600", builds(&s));
    let (top, end) = (s.top(), |s: &mut Stage| {
        s.update(|p, cx| p.scroll_by_key("end", cx));
        s.page.read_with(&*s.cx, |p, _| p.offset())
    });
    assert!(top.contains("150"), "{top}");
    // It is as long as it is when all of it is built.
    let culled = end(&mut s);
    assert!(s.top().contains("29"), "{}", s.top());
    let at = point(px(40.), px(200.));
    s.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    s.cx.simulate_mouse_move(
        point(px(90.), px(300.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    s.settle();
    assert_eq!(builds(&s), 600);
    assert_eq!(end(&mut s), culled);
    s.cx.simulate_mouse_up(
        point(px(90.), px(300.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    s.settle();
    // A click elsewhere: nothing is selected any more.
    s.cx.simulate_click(at, Modifiers::default());
    s.settle();
    assert!(builds(&s) < 80, "{}", builds(&s));

    // Another width: the place is kept, and the page is measured anew.
    s.update(|p, cx| p.follow("#part-150", cx));
    let top = s.top();
    s.cx.simulate_resize(size(px(330.), px(400.)));
    s.settle();
    assert_eq!(s.top(), top);
    assert!(builds(&s) < 80);
}

/// How long a frame of a long document takes. Run with
/// `cargo test --profile quick --lib -- --ignored --nocapture draw_time`.
#[gpui::test]
#[ignore]
fn draw_time(cx: &mut TestAppContext) {
    let unit = "## A heading\n\nSome **bold** and *italic* text with `code` and a \
                [link](other.md) in a paragraph that runs on for a while, over more than one line of \
                the page it is on.\n\n- one item\n- two item with `x`\n- three\n\n\
                ```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n\n\
                | a | b | c |\n|---|---|---|\n| 1 | 2 | 3 |\n| 4 | 5 | 6 |\n\n";
    let sizes = [20, 100, 400];
    let files: Vec<(String, String)> = sizes
        .iter()
        .map(|n| (format!("/w/{n}.md"), unit.repeat(*n)))
        .collect();
    let all: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let mut s = stage(cx, &all, "20.md", None);
    for (path, text) in &files {
        s.update(|p, cx| p.follow(path, cx));
        let from = std::time::Instant::now();
        for _ in 0..20 {
            s.page.update(s.cx, |p, cx| p.scroll_by_key("down", cx));
            s.cx.run_until_parked();
        }
        let (lines, kb) = (text.lines().count(), text.len() / 1024);
        let each = from.elapsed() / 20;
        println!("{} {lines} lines, {kb} KB: {each:?} a frame", s.says());
    }
}
