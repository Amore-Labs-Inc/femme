//! What a note's text says (docs/notes.md, "The text"): its lines with their marks, and the runs of a
//! line with their style. Pure; [`super::doc`] changes the text and [`super::editor`] draws it.
//!
//! The marks are Markdown and stay in the text. A list's mark is never shown as typed (the editor draws
//! a tick, a dot or a number in its place); the marks around bold, italic, code and links are shown only
//! while the caret is among them.

use std::ops::Range;

/// The deepest a list is drawn in.
const DEEPEST: usize = 8;

/// What a line is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The first line with something in it.
    Title,
    /// `# ` to `### `.
    Heading(u8),
    /// `- [ ] ` or `- [x] `.
    Check(bool),
    /// `- ` or `* `.
    Bullet,
    /// `1. `
    Number(u32),
    Plain,
}

impl Kind {
    pub fn is_list(self) -> bool {
        matches!(self, Kind::Check(_) | Kind::Bullet | Kind::Number(_))
    }
}

/// One line of the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// Where it is in the text, without its newline.
    pub range: Range<usize>,
    pub kind: Kind,
    /// How many steps in a list line is.
    pub depth: usize,
    /// Where its words start: after the spaces and the mark.
    pub words: usize,
}

/// The mark at the start of `line`: what it makes of it, the steps in, and the bytes it takes.
fn mark(line: &str) -> (Kind, usize, usize) {
    let body = line.trim_start_matches([' ', '\t']);
    let lead = &line[..line.len() - body.len()];
    let columns: usize = lead.chars().map(|c| if c == '\t' { 2 } else { 1 }).sum();
    let depth = (columns / 2).min(DEEPEST);
    let after = |mark: usize, kind: Kind| (kind, depth, lead.len() + mark);
    if let Some(rest) = body.strip_prefix(['-', '*', '•']) {
        let dot = body.len() - rest.len();
        for (tick, done) in [(" [ ]", false), (" [x]", true), (" [X]", true)] {
            match rest.strip_prefix(tick) {
                // an editor that strips the ends of lines took the space
                Some("") => return after(dot + tick.len(), Kind::Check(done)),
                Some(words) if words.starts_with(' ') => {
                    return after(dot + tick.len() + 1, Kind::Check(done))
                }
                _ => {}
            }
        }
        if rest.starts_with(' ') {
            return after(dot + 1, Kind::Bullet);
        }
    }
    let digits = body.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=4).contains(&digits) && body[digits..].starts_with(". ") {
        let n = body[..digits].parse().unwrap_or(1);
        return after(digits + 2, Kind::Number(n));
    }
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    if (1..=3).contains(&hashes) && line[hashes..].starts_with(' ') {
        return (Kind::Heading(hashes as u8), 0, hashes + 1);
    }
    (Kind::Plain, 0, 0)
}

/// The lines of `text`: at least one.
pub fn lines(text: &str) -> Vec<Line> {
    let mut at = 0;
    let mut titled = false;
    text.split('\n')
        .map(|line| {
            let (mut kind, depth, mark) = mark(line);
            if !titled && !line.trim().is_empty() {
                titled = true;
                // A list may start a note: it stays one.
                if !kind.is_list() {
                    kind = Kind::Title;
                }
            }
            let range = at..at + line.len();
            at = range.end + 1;
            Line {
                words: range.start + mark,
                range,
                kind,
                depth,
            }
        })
        .collect()
}

/// The words of the first line with something in it.
pub fn title(text: &str) -> String {
    written(text, 0)
}

/// The words of the next one.
pub fn snippet(text: &str) -> String {
    written(text, 1)
}

/// The words of line `n` of those with something in them.
fn written(text: &str, n: usize) -> String {
    let line = lines(text)
        .into_iter()
        .filter(|l| !text[l.words..l.range.end].trim().is_empty())
        .nth(n);
    line.map_or(String::new(), |l| {
        let words = l.words..l.range.end;
        let (runs, _) = runs(text, words.clone());
        Shown::new(text, words, &runs, None).text.trim().to_owned()
    })
}

/// The index of the line `at` is in.
pub fn line_at(lines: &[Line], at: usize) -> usize {
    lines
        .partition_point(|l| l.range.start <= at)
        .saturating_sub(1)
}

/// How a stretch of words is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub link: bool,
}

/// A stretch of a line's words in one style.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub range: Range<usize>,
    pub style: Style,
    /// A mark, with all it belongs to: it is shown only while the caret is in there.
    pub mark: Option<Range<usize>>,
}

/// A link and where it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub range: Range<usize>,
    pub url: String,
}

/// The runs of `text[range]` (one line's words, no newline), without a gap, and the links in it.
pub fn runs(text: &str, range: Range<usize>) -> (Vec<Run>, Vec<Link>) {
    let mut out = Out::default();
    walk(text, range, Style::default(), &mut out);
    (out.runs, out.links)
}

#[derive(Default)]
struct Out {
    runs: Vec<Run>,
    links: Vec<Link>,
}

impl Out {
    fn put(&mut self, range: Range<usize>, style: Style, mark: Option<Range<usize>>) {
        if range.is_empty() {
            return;
        }
        match self.runs.last_mut() {
            Some(last) if last.style == style && last.mark.is_none() && mark.is_none() => {
                last.range.end = range.end
            }
            _ => self.runs.push(Run { range, style, mark }),
        }
    }
}

fn walk(text: &str, range: Range<usize>, style: Style, out: &mut Out) {
    let mut at = range.start;
    let mut plain = at;
    while at < range.end {
        let rest = &text[at..range.end];
        let before = text[range.start..at].chars().next_back();
        let Some(found) = construct(rest, before, style) else {
            at += rest.chars().next().map_or(1, char::len_utf8);
            continue;
        };
        out.put(plain..at, style, None);
        let whole = at..at + found.len;
        let inner = at + found.inner.start..at + found.inner.end;
        let mark = (inner != whole).then(|| whole.clone());
        out.put(whole.start..inner.start, style, mark.clone());
        if let Some(url) = found.url {
            out.links.push(Link {
                range: inner.clone(),
                url,
            });
        }
        if found.style.code || (found.style.link && mark.is_none()) {
            out.put(inner.clone(), found.style, None);
        } else {
            walk(text, inner.clone(), found.style, out);
        }
        out.put(inner.end..whole.end, style, mark);
        at = whole.end;
        plain = at;
    }
    out.put(plain..range.end, style, None);
}

/// Something with a style at the start of a text.
struct Found {
    len: usize,
    /// What it holds between its marks.
    inner: Range<usize>,
    style: Style,
    url: Option<String>,
}

fn construct(rest: &str, before: Option<char>, style: Style) -> Option<Found> {
    let paired = |mark: &str, style: Style| {
        let inside = rest.strip_prefix(mark)?;
        let end = closing(inside, mark)?;
        Some(Found {
            len: end + 2 * mark.len(),
            inner: mark.len()..mark.len() + end,
            style,
            url: None,
        })
    };
    let word = before.is_some_and(char::is_alphanumeric);
    match rest.as_bytes()[0] {
        b'`' => paired(
            "`",
            Style {
                code: true,
                ..style
            },
        ),
        b'*' if rest.starts_with("**") && !style.bold => paired(
            "**",
            Style {
                bold: true,
                ..style
            },
        ),
        b'*' if !rest.starts_with("**") && !style.italic => paired(
            "*",
            Style {
                italic: true,
                ..style
            },
        ),
        b'_' if !word && !style.italic => paired(
            "_",
            Style {
                italic: true,
                ..style
            },
        )
        .filter(|f| !rest[f.len..].starts_with(char::is_alphanumeric)),
        b'[' if !style.link => named_link(rest, style),
        b'h' if !word && !style.link => bare_link(rest, style),
        _ => None,
    }
}

/// Where `mark` closes in `inside`: what is between is not empty and does not touch the marks with a space.
fn closing(inside: &str, mark: &str) -> Option<usize> {
    if mark != "`" && inside.starts_with(char::is_whitespace) {
        return None;
    }
    let mut from = 0;
    while let Some(i) = inside[from..].find(mark) {
        let end = from + i;
        let double = mark == "*" && inside[end..].starts_with("**");
        let spaced = mark != "`" && inside[..end].ends_with(char::is_whitespace);
        if end > 0 && !double && !spaced {
            // `***both***`: the outer pair closes last
            let extra = mark == "**" && inside[end..].starts_with("***");
            return Some(end + usize::from(extra));
        }
        from = end + if double { 2 } else { mark.len() };
    }
    None
}

/// Whether `url` is one the app opens.
pub fn opens(url: &str) -> bool {
    let after = ["https://", "http://", "mailto:"]
        .iter()
        .find_map(|s| url.strip_prefix(s));
    after.is_some_and(|rest| !rest.is_empty()) && !url.contains(char::is_whitespace)
}

fn named_link(rest: &str, style: Style) -> Option<Found> {
    let close = rest.find("](")?;
    let words = &rest[1..close];
    if words.is_empty() || words.contains('[') {
        return None;
    }
    let to = close + 2;
    // an address may hold a pair of brackets of its own
    let mut open = 0;
    let len = rest[to..].char_indices().find_map(|(i, c)| match c {
        '(' => {
            open += 1;
            None
        }
        ')' if open == 0 => Some(i),
        ')' => {
            open -= 1;
            None
        }
        _ => None,
    })?;
    let url = &rest[to..to + len];
    opens(url).then(|| Found {
        len: to + len + 1,
        inner: 1..close,
        style: Style {
            link: true,
            ..style
        },
        url: Some(url.to_owned()),
    })
}

fn bare_link(rest: &str, style: Style) -> Option<Found> {
    if !rest.starts_with("http://") && !rest.starts_with("https://") {
        return None;
    }
    let end = rest
        .find(|c: char| c.is_whitespace() || "<>\"`".contains(c))
        .unwrap_or(rest.len());
    let mut url = &rest[..end];
    // the sentence's, not the address's
    while let Some(c) = url.chars().next_back() {
        let closes = c == ')' && url.matches('(').count() < url.matches(')').count();
        if !".,;:!?'*_".contains(c) && !closes {
            break;
        }
        url = &url[..url.len() - c.len_utf8()];
    }
    opens(url).then(|| Found {
        len: url.len(),
        inner: 0..url.len(),
        style: Style {
            link: true,
            ..style
        },
        url: Some(url.to_owned()),
    })
}

/// A line's words as drawn, and which byte of them is which of the text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    pub text: String,
    /// Its styles, by the bytes of `text` they cover.
    pub styles: Vec<(usize, Style, bool)>,
    /// (where in `text`, where in the note, how long), in order.
    map: Vec<(usize, usize, usize)>,
    start: usize,
}

impl Shown {
    /// The words `range` of `text` with `caret` somewhere (`None`: not in this line).
    pub fn new(
        text: &str,
        range: Range<usize>,
        runs: &[Run],
        caret: Option<&Range<usize>>,
    ) -> Self {
        let mut out = Shown {
            start: range.start,
            ..Shown::default()
        };
        for run in runs {
            if let Some(whole) = &run.mark {
                let near = caret.is_some_and(|c| c.start <= whole.end && c.end >= whole.start);
                if !near {
                    continue;
                }
            }
            let len = run.range.len();
            out.map.push((out.text.len(), run.range.start, len));
            out.styles.push((len, run.style, run.mark.is_some()));
            out.text.push_str(&text[run.range.clone()]);
        }
        out
    }

    /// Where `at` of the note is in the words as drawn. In a mark that is not shown: where that was.
    pub fn drawn(&self, at: usize) -> usize {
        for (shown, note, len) in &self.map {
            if at < *note {
                return *shown;
            }
            if at <= note + len {
                return shown + (at - note);
            }
        }
        self.text.len()
    }

    /// Where `at` of the words as drawn is in the note.
    pub fn noted(&self, at: usize) -> usize {
        for (shown, note, len) in &self.map {
            if at < shown + len {
                return note + at.saturating_sub(*shown);
            }
        }
        self.map
            .last()
            .map_or(self.start, |(_, note, len)| note + len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<(Kind, usize, &str)> {
        lines(text)
            .into_iter()
            .map(|l| (l.kind, l.depth, &text[l.words..l.range.end]))
            .collect()
    }

    #[test]
    fn a_line_is_what_its_mark_says() {
        let text = "\nLaunch\n## Before\n- [ ] ask Dora\n  - [x] price\n* a dot\n12. twelfth\nplain\n- [ ]\n-not\n#not\n1.not";
        assert_eq!(
            kinds(text),
            [
                (Kind::Plain, 0, ""),
                (Kind::Title, 0, "Launch"),
                (Kind::Heading(2), 0, "Before"),
                (Kind::Check(false), 0, "ask Dora"),
                (Kind::Check(true), 1, "price"),
                (Kind::Bullet, 0, "a dot"),
                (Kind::Number(12), 0, "twelfth"),
                (Kind::Plain, 0, "plain"),
                (Kind::Check(false), 0, ""),
                (Kind::Plain, 0, "-not"),
                (Kind::Plain, 0, "#not"),
                (Kind::Plain, 0, "1.not"),
            ]
        );
    }

    #[test]
    fn the_title_hides_its_hashes_and_a_list_may_come_first() {
        assert_eq!(kinds("# Launch"), [(Kind::Title, 0, "Launch")]);
        assert_eq!(kinds("- [ ] milk")[0].0, Kind::Check(false));
        assert_eq!(lines("").len(), 1);
    }

    #[test]
    fn a_place_is_in_its_line() {
        let l = lines("ab\n\ncd");
        let at = |i| line_at(&l, i);
        assert_eq!([at(0), at(2), at(3), at(4), at(6)], [0, 0, 1, 2, 2]);
    }

    /// The runs as `words` with `b`, `i`, `c`, `l` for the styles, marks in brackets.
    fn told(text: &str) -> String {
        let (runs, _) = runs(text, 0..text.len());
        let mut at = 0;
        let mut out = String::new();
        for r in runs {
            assert_eq!(r.range.start, at, "no gap in {text}");
            at = r.range.end;
            let words = &text[r.range.clone()];
            if r.mark.is_some() {
                out.push_str(&format!("({words})"));
                continue;
            }
            let s = r.style;
            let marks = [(s.bold, 'b'), (s.italic, 'i'), (s.code, 'c'), (s.link, 'l')];
            let style: String = marks.iter().filter(|m| m.0).map(|m| m.1).collect();
            out.push_str(&format!("{words}/{style} "));
        }
        assert_eq!(at, text.len(), "all of {text}");
        out.trim_end().to_owned()
    }

    #[test]
    fn styles_are_read_and_nest() {
        assert_eq!(told("a **b** c"), "a / (**)b/b (**) c/");
        assert_eq!(told("*i* _j_"), "(*)i/i (*) / (_)j/i (_)");
        assert_eq!(told("**a *b* c**"), "(**)a /b (*)b/bi (*) c/b (**)");
        assert_eq!(told("***both***"), "(**)(*)both/bi (*)(**)");
        assert_eq!(told("`**x**`"), "(`)**x**/c (`)");
        assert_eq!(told("değişti **ğ**"), "değişti / (**)ğ/b (**)");
    }

    #[test]
    fn what_is_no_style_stays_as_written() {
        for text in [
            "2 * 3 * 4",
            "snake_case_name",
            "a ** b **",
            "**",
            "****",
            "`",
            "[a](b)",
            "[x] y",
            "http://",
            "*open",
        ] {
            assert_eq!(told(text), format!("{text}/"));
        }
    }

    #[test]
    fn links_open_what_they_say() {
        let of = |text: &str| -> Vec<(String, String)> {
            let (_, links) = runs(text, 0..text.len());
            links
                .into_iter()
                .map(|l| (text[l.range].to_owned(), l.url))
                .collect()
        };
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(
            of("see [the page](https://a.example/x_(y)) and https://b.example/q?a=1."),
            [
                pair("the page", "https://a.example/x_(y)"),
                pair("https://b.example/q?a=1", "https://b.example/q?a=1"),
            ]
        );
        assert_eq!(of("(https://a.example)")[0].1, "https://a.example");
        assert!(of("[x](javascript:alert)").is_empty() && of("[x](file:///etc)").is_empty());
    }

    #[test]
    fn marks_show_only_around_the_caret_and_places_translate() {
        let text = "a **b** c";
        let (runs, _) = runs(text, 0..text.len());
        let away = Shown::new(text, 0..text.len(), &runs, None);
        assert_eq!(away.text, "a b c");
        assert_eq!(away.drawn(4), 2); // before b
        assert_eq!(away.drawn(5), 3); // after b
        assert_eq!(away.drawn(9), 5);
        assert_eq!(away.noted(2), 4);
        assert_eq!(away.noted(5), 9);
        let near = Shown::new(text, 0..text.len(), &runs, Some(&(4..4)));
        assert_eq!(near.text, text);
        for i in 0..=text.len() {
            assert_eq!((near.drawn(i), near.noted(i)), (i, i));
        }
        // the caret at the other end of the line shows nothing
        assert_eq!(Shown::new(text, 0..text.len(), &runs, Some(&(9..9))), away);
        let empty = Shown::new("x\n", 2..2, &[], None);
        assert_eq!((empty.noted(0), empty.drawn(2)), (2, 0));
    }
}
