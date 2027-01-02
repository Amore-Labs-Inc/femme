//! Places in a document: the block a heading or a line is in, and where a page that was read again
//! goes on.

use super::address::Place;
use crate::transcript::markdown::{parse_page, Block, Doc};

/// The name GitHub gives a heading in an address: small letters, blanks as `-`, no other signs.
fn slug(words: &str) -> String {
    let mut out = String::with_capacity(words.len());
    for c in words.trim().to_lowercase().chars() {
        match c {
            ' ' => out.push('-'),
            '-' | '_' => out.push(c),
            // A mark that stands on its letter goes with it.
            c if c.is_alphanumeric() || ('\u{300}'..'\u{370}').contains(&c) => out.push(c),
            _ => {}
        }
    }
    out
}

/// The headings of `doc`, each with the block it is in.
fn headings(doc: &Doc) -> Vec<(String, usize)> {
    fn of(block: &Block, at: usize, out: &mut Vec<(String, usize)>) {
        match block {
            Block::Heading { text, .. } => out.push((slug(&text.words()), at)),
            Block::Quote(inner) => inner.iter().for_each(|b| of(b, at, out)),
            Block::List { items, .. } => {
                let inner = items.iter().flat_map(|i| &i.blocks);
                inner.for_each(|b| of(b, at, out));
            }
            _ => {}
        }
    }
    let mut all = Vec::new();
    for (at, block) in doc.blocks.iter().enumerate() {
        of(block, at, &mut all);
    }
    // The second of a name is `-1`, the third `-2`.
    let mut seen = std::collections::HashMap::new();
    for (name, _) in &mut all {
        let n = seen.entry(name.clone()).or_insert(0_u32);
        if *n > 0 {
            *name = format!("{name}-{n}");
        }
        *n += 1;
    }
    all
}

/// The block of `doc`, read from `text`, that `place` is in; `None` is the top.
pub(super) fn block_at(place: &Place, text: &str, doc: &Doc) -> Option<usize> {
    match place {
        Place::Top => None,
        Place::Heading(name) => {
            let name = slug(name);
            let all = headings(doc);
            all.iter().find(|(h, _)| *h == name).map(|(_, at)| *at)
        }
        Place::Line(line) => {
            let lines = text.split_inclusive('\n').take(*line as usize);
            let end = lines.map(str::len).sum();
            let above = parse_page(&text[..end]).blocks.len();
            above.checked_sub(1).filter(|_| !doc.blocks.is_empty())
        }
    }
}

/// Where the block `at` of `old` is in `new`: the nearest one that reads the same, else the one in its
/// place.
pub(super) fn moved(old: &Doc, at: usize, new: &Doc) -> Option<usize> {
    let last = new.blocks.len().checked_sub(1)?;
    let was = old.blocks.get(at);
    let same = (0..=last).filter(|i| was == Some(&new.blocks[*i]));
    Some(same.min_by_key(|i| i.abs_diff(at)).unwrap_or(at.min(last)))
}

/// The addresses of the pictures in `doc`, each once, in order.
pub(super) fn pictures(doc: &Doc) -> Vec<String> {
    fn of(blocks: &[Block], out: &mut Vec<String>) {
        for block in blocks {
            match block {
                Block::Image { src, .. } if !out.contains(src) => out.push(src.clone()),
                Block::Quote(inner) => of(inner, out),
                Block::List { items, .. } => items.iter().for_each(|i| of(&i.blocks, out)),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    of(&doc.blocks, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "# Report\n\nIntro.\n\n## What we saw\n\n- one\n- two\n\n## What we saw\n\n\
        > ### Nested: a `quote`\n\n## [Görsel](x.md) & Özet_2\n\nEnd\nof it.\n";

    fn at(place: Place) -> Option<usize> {
        block_at(&place, TEXT, &parse_page(TEXT))
    }

    #[test]
    fn a_heading_is_found_by_the_name_github_gives_it() {
        let heading = |h: &str| at(Place::Heading(h.to_owned()));
        assert_eq!(heading("report"), Some(0));
        assert_eq!(heading("what-we-saw"), Some(2));
        assert_eq!(heading("What-We-Saw"), Some(2));
        assert_eq!(heading("what-we-saw-1"), Some(4), "the second of its name");
        assert_eq!(heading("nested-a-quote"), Some(5), "its quote");
        assert_eq!(heading("görsel--özet_2"), Some(6));
        assert_eq!(heading("nowhere"), None, "the top");
    }

    #[test]
    fn a_line_is_in_the_block_it_was_written_in() {
        let line = |n| at(Place::Line(n));
        assert_eq!(line(1), Some(0));
        assert_eq!(line(3), Some(1));
        assert_eq!(line(8), Some(3), "its list");
        assert_eq!(line(17), Some(7));
        assert_eq!(line(900), Some(7), "the last");
        assert_eq!(line(0), None);
        assert_eq!(block_at(&Place::Line(4), "", &parse_page("")), None);
    }

    #[test]
    fn a_page_that_changed_goes_on_at_the_block_that_was_read() {
        let old = parse_page("a\n\nb\n\nc\n\nd");
        let longer = parse_page("new\n\nnewer\n\na\n\nb\n\nc\n\nd");
        assert_eq!(moved(&old, 2, &longer), Some(4));
        let rewritten = parse_page("x\n\ny\n\nz");
        assert_eq!(moved(&old, 1, &rewritten), Some(1));
        assert_eq!(moved(&old, 3, &rewritten), Some(2), "it is shorter");
        assert_eq!(moved(&old, 3, &parse_page("")), None);
    }

    #[test]
    fn its_pictures_are_named_once() {
        let doc = parse_page(
            "![](a.png)\n\n- ![](b.png)\n\n> ![](a.png)\n\n![](https://x.example/c.png)",
        );
        assert_eq!(pictures(&doc), ["a.png", "b.png"]);
    }
}
