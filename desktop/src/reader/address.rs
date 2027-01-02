//! Which file a link names, and the place in it: `file:///w/a%20report.md#results`, `docs/a.md:24`,
//! `~/notes.txt`, `../b.md#L7`. Only the text is judged here; whether there is such a file is the
//! daemon's to say when it is opened. The phone reads links by the same rules.

use crate::transcript::attach::{image_format_of_name, is_markdown};
use crate::video::is_video;

/// The scheme of a link that opens a file; what follows is the address as it was written.
const SCHEME: &str = "femme-file:";

/// Where in a file a link goes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Place {
    #[default]
    Top,
    /// A heading, by the name GitHub gives it.
    Heading(String),
    /// A line, from 1.
    Line(u32),
}

/// A file, as a link names it. An empty path is the document the link stands in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Address {
    pub path: String,
    pub place: Place,
}

/// What opens a file, by its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Markdown,
    Picture,
    Video,
    /// A PDF or a plain text: the viewer.
    Viewer,
    /// Source and everything else: the code panel where a repository has it, else the viewer.
    Code,
}

impl Kind {
    pub(crate) fn of(path: &str) -> Kind {
        let name = name_of(path);
        let ending = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
        if is_markdown(name) {
            Kind::Markdown
        } else if image_format_of_name(name).is_some() {
            Kind::Picture
        } else if is_video(name) {
            Kind::Video
        } else if matches!(ending.as_deref(), Some("pdf" | "txt" | "log")) {
            Kind::Viewer
        } else {
            Kind::Code
        }
    }
}

/// The link of an address in a message, when it names a file.
pub(crate) fn link_of(address: &str) -> Option<String> {
    let names_one = Address::read(address).is_some_and(|a| !a.path.is_empty());
    names_one.then(|| format!("{SCHEME}{address}"))
}

/// The same in a document, where `#results` alone is a place in it.
pub(crate) fn link_in_page(address: &str) -> Option<String> {
    Address::read(address).map(|_| format!("{SCHEME}{address}"))
}

/// The address of a link of the two above; `None` for any other.
pub(crate) fn wanted(link: &str) -> Option<&str> {
    link.strip_prefix(SCHEME)
}

impl Address {
    /// Reads the address of a link; `None` when it is no file's.
    pub(crate) fn read(address: &str) -> Option<Address> {
        let address = address.trim();
        let rest = match local(address) {
            Some(rest) => rest?,
            None if has_scheme(address) || address.starts_with("//") => return None,
            None => address,
        };
        let (path, fragment) = rest.split_once('#').unwrap_or((rest, ""));
        let (path, line) = without_line(path);
        let place = match (line_of_fragment(fragment), line) {
            (Some(n), _) | (None, Some(n)) => Place::Line(n),
            _ if fragment.is_empty() => Place::Top,
            _ => Place::Heading(decoded(fragment)),
        };
        if path.is_empty() && place == Place::Top {
            return None;
        }
        Some(Address {
            path: decoded(path),
            place,
        })
    }

    /// The same with its path absolute: a relative one is in `folder`.
    pub(crate) fn from(mut self, folder: &str) -> Address {
        if !self.path.is_empty() {
            self.path = absolute(&self.path, folder);
        }
        self
    }
}

/// What follows `file://` and this machine's name; the inner `None` is another machine's file.
fn local(address: &str) -> Option<Option<&str>> {
    let scheme = address.get(..5)?;
    if !scheme.eq_ignore_ascii_case("file:") {
        return None;
    }
    let rest = &address[5..];
    let Some(rest) = rest.strip_prefix("//") else {
        return Some(rest.starts_with('/').then_some(rest));
    };
    let at = rest.find('/');
    Some(at.and_then(|at| {
        let (host, path) = rest.split_at(at);
        (host.is_empty() || host.eq_ignore_ascii_case("localhost")).then_some(path)
    }))
}

/// Whether an address starts with a scheme (`https:`, `javascript:`). A dot or a slash before the
/// colon, or a line's number after it (`Makefile:12`, but not `tel:112`), makes it a path.
fn has_scheme(address: &str) -> bool {
    let Some((head, tail)) = address.split_once(':') else {
        return false;
    };
    let word = head.starts_with(|c: char| c.is_ascii_alphabetic())
        && head
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'-');
    let calls = ["tel", "sms"].iter().any(|s| head.eq_ignore_ascii_case(s));
    let tail = tail.split('#').next().unwrap_or_default();
    word && (calls || !is_line(tail))
}

/// `12`, `12:5` or `12-20`.
fn is_line(s: &str) -> bool {
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    match s.split_once([':', '-']) {
        Some((a, b)) => number(a) && number(b),
        None => number(s),
    }
}

/// `path` without the line at its end, and the line.
fn without_line(path: &str) -> (&str, Option<u32>) {
    // The colon of the line is the last one, or the one before it (`:12:5`).
    let last = path.rfind(':');
    let before = last.and_then(|at| path[..at].rfind(':'));
    for at in [before, last].into_iter().flatten() {
        let (head, tail) = (&path[..at], &path[at + 1..]);
        if !head.is_empty() && is_line(tail) {
            let digits = tail.split([':', '-']).next().unwrap_or_default();
            return (head, digits.parse().ok());
        }
    }
    (path, None)
}

/// The line of `#L24`, `#L24-L31` or `#L24-31`.
fn line_of_fragment(fragment: &str) -> Option<u32> {
    let rest = fragment.strip_prefix('L')?;
    let (from, to) = rest.split_once('-').unwrap_or((rest, "1"));
    let to = to.strip_prefix('L').unwrap_or(to);
    let number = |s: &str| s.parse::<u32>().ok();
    number(from).filter(|_| number(to).is_some())
}

/// Percent-decoded. A `%` that is none stays, and so does all of it when it would not be text.
fn decoded(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.as_bytes();
    while let [b, rest @ ..] = bytes {
        let hex = |b: &u8| char::from(*b).to_digit(16);
        let code = match rest {
            [a, c, ..] if *b == b'%' => hex(a).zip(hex(c)).map(|(a, c)| (a * 16 + c) as u8),
            _ => None,
        };
        bytes = if code.is_some() { &rest[2..] } else { rest };
        out.push(code.unwrap_or(*b));
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

/// The name of the file at `path`.
pub(crate) fn name_of(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    path.rsplit('/').next().unwrap_or(path)
}

/// The folder the file at `path` is in.
pub(crate) fn folder_of(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some(("", _)) => "/",
        Some((folder, _)) => folder,
        None => "",
    }
}

/// `path` from the top, with `.` and `..` worked out by name: the daemon refuses a `..`. One that
/// climbs out of `~` stays, and is refused. With no `folder` known a relative path stays relative.
fn absolute(path: &str, folder: &str) -> String {
    let whole =
        if path.starts_with('/') || path == "~" || path.starts_with("~/") || folder.is_empty() {
            path.to_owned()
        } else {
            format!("{folder}/{path}")
        };
    let (top, rest) = match whole.as_bytes() {
        [b'/', ..] => ("/", &whole[1..]),
        [b'~'] => ("~/", ""),
        [b'~', b'/', ..] => ("~/", &whole[2..]),
        _ => ("", whole.as_str()),
    };
    let mut kept: Vec<&str> = Vec::new();
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." if kept.last().is_some_and(|k| *k != "..") => {
                kept.pop();
            }
            // Above the root is the root.
            ".." if top == "/" => {}
            _ => kept.push(part),
        }
    }
    format!("{top}{}", kept.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(path: &str, place: Place) -> Option<Address> {
        Some(Address {
            path: path.to_owned(),
            place,
        })
    }

    fn heading(h: &str) -> Place {
        Place::Heading(h.to_owned())
    }

    #[test]
    fn every_way_to_write_a_file_is_read() {
        use Place::*;
        for (address, path, place) in [
            ("file:///home/me/REPORT.md", "/home/me/REPORT.md", Top),
            ("FILE://localhost/w/a.md", "/w/a.md", Top),
            ("file:/w/a.md", "/w/a.md", Top),
            ("file:///w/a%20report%20%C3%BC.md", "/w/a report ü.md", Top),
            ("/w/a.md", "/w/a.md", Top),
            ("~/notes.md", "~/notes.md", Top),
            ("docs/a.md", "docs/a.md", Top),
            ("./a.md", "./a.md", Top),
            ("../a.md", "../a.md", Top),
            ("a.md#what-we-saw", "a.md", heading("what-we-saw")),
            ("a.md#g%C3%B6rsel", "a.md", heading("görsel")),
            ("a.md#", "a.md", Top),
            ("a.md:24", "a.md", Line(24)),
            ("a.md:24:7", "a.md", Line(24)),
            ("a.md:24-31", "a.md", Line(24)),
            ("a.md#L24", "a.md", Line(24)),
            ("a.md#L24-L31", "a.md", Line(24)),
            ("a.md#L24-31", "a.md", Line(24)),
            ("a.md#Lessons", "a.md", heading("Lessons")),
            ("file:///w/a.md:9", "/w/a.md", Line(9)),
            ("Makefile:12", "Makefile", Line(12)),
            ("LICENSE", "LICENSE", Top),
            ("C%23.md", "C#.md", Top),
            ("100%%20sure.md", "100% sure.md", Top),
            ("a%2.md", "a%2.md", Top),
            ("a%FF.md", "a%FF.md", Top),
            ("12:30 notes.md", "12:30 notes.md", Top),
            ("#results", "", heading("results")),
        ] {
            assert_eq!(Address::read(address), at(path, place), "{address}");
        }
    }

    #[test]
    fn what_is_no_file_is_left_to_the_browser() {
        for address in [
            "https://example.org/a.md",
            "HTTP://example.org/a.md",
            "mailto:me@example.org",
            "tel:112",
            "SMS:12345",
            "javascript:alert(1)",
            "data:text/plain,a",
            "vscode://file/w/a.md:3",
            "//example.org/a.md",
            "file://other-machine/w/a.md",
            "file://",
            "file:a.md",
            "",
            "  ",
            "#",
        ] {
            assert_eq!(Address::read(address), None, "{address}");
            assert_eq!(link_in_page(address), None, "{address}");
        }
    }

    #[test]
    fn a_place_alone_is_a_link_in_a_document_only() {
        assert_eq!(link_of("#results"), None);
        let link = link_in_page("#results").unwrap();
        assert_eq!(wanted(&link), Some("#results"));
        let link = link_of("docs/a%20b.md:3").unwrap();
        assert_eq!(wanted(&link), Some("docs/a%20b.md:3"));
        assert_eq!(wanted("https://example.org"), None);
    }

    #[test]
    fn a_relative_path_is_worked_out_from_its_folder() {
        for (path, folder, whole) in [
            ("a.md", "/w/docs", "/w/docs/a.md"),
            ("./a.md", "/w/docs", "/w/docs/a.md"),
            ("../a.md", "/w/docs", "/w/a.md"),
            ("../../../../a.md", "/w/docs", "/a.md"),
            ("x/../y/./a.md", "/w", "/w/y/a.md"),
            ("/b/../a.md", "/w", "/a.md"),
            ("~/a.md", "/w", "~/a.md"),
            ("~", "/w", "~/"),
            ("../a.md", "~/docs", "~/a.md"),
            ("../../a.md", "~/docs", "~/../a.md"),
            ("a.md", "/", "/a.md"),
            ("docs/a.md", "", "docs/a.md"),
        ] {
            let address = Address::read(path).unwrap().from(folder);
            assert_eq!(address.path, whole, "{path} in {folder}");
        }
        let here = Address::read("#results").unwrap().from("/w");
        assert_eq!(here.path, "", "the document itself");
    }

    #[test]
    fn a_path_has_a_name_and_a_folder() {
        assert_eq!((name_of("/w/a.md"), folder_of("/w/a.md")), ("a.md", "/w"));
        assert_eq!((name_of("/a.md"), folder_of("/a.md")), ("a.md", "/"));
        assert_eq!((name_of("~/a.md"), folder_of("~/a.md")), ("a.md", "~"));
        assert_eq!((name_of("a.md"), folder_of("a.md")), ("a.md", ""));
        assert_eq!(name_of("/w/docs/"), "docs");
    }

    #[test]
    fn the_ending_says_what_opens_it() {
        for (path, kind) in [
            ("/w/a.md", Kind::Markdown),
            ("/w/A.MARKDOWN", Kind::Markdown),
            ("/w/chart.png", Kind::Picture),
            ("/w/clip.mp4", Kind::Video),
            ("/w/paper.pdf", Kind::Viewer),
            ("/w/run.log", Kind::Viewer),
            ("/w/main.rs", Kind::Code),
            ("/w/Makefile", Kind::Code),
            ("/w.md/reports", Kind::Code),
        ] {
            assert_eq!(Kind::of(path), kind, "{path}");
        }
    }
}
