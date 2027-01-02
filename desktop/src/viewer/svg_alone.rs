//! An SVG without the files it names. usvg reads the file an `<image href="…">` names, whatever it is,
//! from the machine the app runs on: `/dev/zero` would fill the memory until the app dies, and a
//! picture out of a chat or a document has no business in other files at all. gpui gives its options
//! away to nobody, so the names are taken out before it sees the text. Pictures that an SVG carries in
//! itself (`data:`) stay; usvg itself keeps an SVG inside an SVG from naming files.

use std::borrow::Cow;
use std::ops::Range;

use usvg::roxmltree::{Document, ParsingOptions};

/// What an address of a file is replaced with: a picture of nothing, which is left out.
const NOTHING: &str = "data:,";

/// `data` without the files it names, unpacked when it was packed. What is no SVG comes back as it is:
/// who reads it says what is wrong with it.
pub(super) fn alone(data: &[u8]) -> Result<Cow<'_, [u8]>, String> {
    let data = match data.starts_with(&[0x1f, 0x8b]) {
        true => match usvg::decompress_svgz(data) {
            Ok(text) => Cow::Owned(text),
            Err(_) => return Ok(Cow::Borrowed(data)),
        },
        false => Cow::Borrowed(data),
    };
    let Ok(text) = std::str::from_utf8(&data) else {
        return Ok(data);
    };
    let names = match files(text) {
        Some(names) if !names.is_empty() => names,
        _ => return Ok(data),
    };
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for name in names {
        let Some(part) = text.get(from..name.start) else {
            break;
        };
        out.push_str(part);
        out.push_str(NOTHING);
        from = name.end;
    }
    out.push_str(text.get(from..).unwrap_or_default());
    // A name may come from an entity, which is not where it says: only what reads clean is drawn.
    match files(&out) {
        Some(left) if left.is_empty() => Ok(Cow::Owned(out.into_bytes())),
        _ => Err("it names files of this machine".to_owned()),
    }
}

/// Where in `text` the names of files are, in order; `None` when it is no XML. It is read as usvg does.
fn files(text: &str) -> Option<Vec<Range<usize>>> {
    let options = ParsingOptions {
        allow_dtd: true,
        ..ParsingOptions::default()
    };
    let doc = Document::parse_with_options(text, options).ok()?;
    let reads = |n: &usvg::roxmltree::Node| matches!(n.tag_name().name(), "image" | "feImage");
    let mut all: Vec<_> = doc
        .descendants()
        .filter(reads)
        .flat_map(|n| n.attributes())
        .filter(|a| a.name() == "href" && !is_own(a.value()))
        .map(|a| a.range_value())
        .collect();
    all.sort_by_key(|r| r.start);
    all.dedup();
    Some(all)
}

/// Whether an address stays in the SVG: data, or a part of it by its id.
fn is_own(address: &str) -> bool {
    // What the reader of data takes for blanks, and no more.
    let address = address.trim_start_matches(|c| c <= ' ');
    // Without a comma, or with a `#` before it, it is no data, and usvg takes it for a path.
    let (head, data) = match address.split_once(',') {
        Some((head, _)) => (head, !head.contains('#')),
        None => (address, false),
    };
    let named = head
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("data:"));
    named && data || address.starts_with('#') && !address.contains('/')
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: &str =
        r#"xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink""#;

    fn cleaned(body: &str) -> Result<String, String> {
        let svg = format!("<svg {NS}>{body}</svg>");
        let out = alone(svg.as_bytes())?;
        Ok(String::from_utf8(out.into_owned()).unwrap())
    }

    #[test]
    fn the_names_of_files_are_taken_out_and_nothing_else() {
        let own = r##"<image href="data:image/png;base64,AA=="/><image href=" DATA:,x"/><use href="#a"/>
            <filter id="f"><feImage href="#a"/></filter><a href="/w/b.html"><text>/w/é.png</text></a>"##;
        assert_eq!(cleaned(own).unwrap(), format!("<svg {NS}>{own}</svg>"));

        // The last one begins with a hard blank, which is part of a name.
        let named = r#"<image x="1" href="/dev/zero"/><text>é</text><image xlink:href='é.png' y="2"/>
            <filter id="f"><feImage href="../a.png"/></filter><image href="data:x/../a.png"/>
            <image href=""/><image href="https://example.org/a.png"/>
            <image href="data:#,/../a.png"/><image href=" data:,a.png"/>"#;
        let out = cleaned(named).unwrap();
        for gone in ["zero", "é.png", "a.png", "example"] {
            assert!(!out.contains(gone), "{gone}: {out}");
        }
        assert_eq!(out.matches(NOTHING).count(), 8, "{out}");
        assert!(out.contains(r#"<image x="1" href="data:,"/><text>é</text>"#));
        assert!(out.contains(r#"<image xlink:href='data:,' y="2"/>"#));
    }

    #[test]
    fn a_name_from_an_entity_is_found_too() {
        let svg = |entity: &str, body: &str| {
            format!("<!DOCTYPE svg [<!ENTITY e \"{entity}\">]><svg {NS}>{body}</svg>")
        };
        let all = [
            svg("/dev/zero", "<image href='&e;'/>"),
            svg("<image href='/dev/zero'/>", "&e;"),
            svg("<image href='/dev/zero'/>", "&e;<rect/>&e;"),
        ];
        for svg in all {
            assert_eq!(files(&svg).map(|f| f.is_empty()), Some(false), "{svg}");
            // Cut out or refused: never handed on.
            if let Ok(out) = alone(svg.as_bytes()) {
                let out = String::from_utf8(out.into_owned()).unwrap();
                assert_eq!(files(&out), Some(Vec::new()), "{svg} -> {out}");
            }
        }
    }

    #[test]
    fn what_is_no_svg_is_left_to_who_reads_it() {
        for data in [&b"<svg"[..], b"\xff\xfe", b"\x1f\x8b nothing", b""] {
            assert_eq!(alone(data).unwrap(), data);
        }
    }
}
