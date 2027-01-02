//! An SVG without the files it names. usvg reads the file an `<image href="…">` names, whatever it is,
//! from the machine the app runs on: `/dev/zero` would fill the memory until the app dies, and a
//! picture out of a chat or a document has no business in other files at all. gpui gives its options
//! away to nobody, so the names are taken out before it sees the text. Pictures that an SVG carries in
//! itself (`data:`) stay. Nothing is unpacked: an SVG that is packed (svgz), or has a packed one in it, is
//! not drawn, as usvg would unpack it without a limit and read what nobody has looked at.

use std::borrow::Cow;
use std::ops::Range;

use data_url::DataUrl;
use usvg::roxmltree::{Document, ParsingOptions};

/// What an address of a file is replaced with: a picture of nothing, which is left out.
const NOTHING: &str = "data:,";

/// How packed data (gzip) begins, and what is said of an SVG that is, or has such data in it.
pub(super) const PACKED: [u8; 2] = [0x1f, 0x8b];
pub(super) const PACKED_SAYS: &str = "a packed SVG is not shown";

/// How many SVGs may be in one another.
const DEEP: u8 = 4;

/// The text of the SVG `data` without the files it names, or why it is not drawn. What comes out is text
/// that was read here to its end, so nothing packed can reach usvg.
pub(super) fn alone(data: &[u8]) -> Result<Cow<'_, str>, String> {
    if data.starts_with(&PACKED) {
        return Err(PACKED_SAYS.to_owned());
    }
    let text = std::str::from_utf8(data).map_err(|_| cannot("it is not text"))?;
    let names = files(&read(text).map_err(cannot)?, DEEP)?;
    if names.is_empty() {
        return Ok(Cow::Borrowed(text));
    }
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
    match files(&read(&out).map_err(cannot)?, DEEP)?.is_empty() {
        true => Ok(Cow::Owned(out)),
        false => Err(cannot("it names files of this machine")),
    }
}

fn cannot(why: impl std::fmt::Display) -> String {
    format!("could not read the SVG: {why}")
}

/// Reads `text` as usvg does.
fn read(text: &str) -> Result<Document<'_>, usvg::roxmltree::Error> {
    let options = ParsingOptions {
        allow_dtd: true,
        ..ParsingOptions::default()
    };
    Document::parse_with_options(text, options)
}

/// Where in `doc` the names of files are, in order; an error when there is something packed in it. The
/// SVGs in it are read too, `deep` of them in one another.
fn files(doc: &Document, deep: u8) -> Result<Vec<Range<usize>>, String> {
    let reads = |n: &usvg::roxmltree::Node| matches!(n.tag_name().name(), "image" | "feImage");
    let mut all = Vec::new();
    for node in doc.descendants().filter(reads) {
        for a in node.attributes().filter(|a| a.name() == "href") {
            if !is_own(a.value(), deep)? {
                all.push(a.range_value());
            }
        }
    }
    all.sort_by_key(|r| r.start);
    all.dedup();
    Ok(all)
}

/// Whether an address stays in the SVG: data, or a part of it by its id. An error when it is packed.
fn is_own(address: &str, deep: u8) -> Result<bool, String> {
    // usvg asks the same reader, and takes for a path what is no data to it.
    let Ok(url) = DataUrl::process(address) else {
        return Ok(address.starts_with('#') && !address.contains('/'));
    };
    let Ok((data, _)) = url.decode_to_vec() else {
        return Ok(true);
    };
    if data.starts_with(&PACKED) {
        return Err(PACKED_SAYS.to_owned());
    }
    // An SVG in it is read by usvg as this one is.
    match std::str::from_utf8(&data).map(read) {
        Ok(Ok(doc)) => Ok(deep > 0 && files(&doc, deep - 1)?.is_empty()),
        _ => Ok(true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: &str =
        r#"xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink""#;

    fn cleaned(body: &str) -> Result<String, String> {
        let svg = format!("<svg {NS}>{body}</svg>");
        let out = alone(svg.as_bytes())?;
        Ok(out.into_owned())
    }

    fn names(svg: &str) -> Vec<Range<usize>> {
        files(&read(svg).unwrap(), DEEP).unwrap()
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
            assert!(!names(&svg).is_empty(), "{svg}");
            // Cut out or refused: never handed on.
            if let Ok(out) = alone(svg.as_bytes()) {
                assert!(names(&out).is_empty(), "{svg} -> {out}");
            }
        }
    }

    #[test]
    fn svgs_are_not_in_one_another_without_an_end() {
        let escaped = |data: &str| {
            data.bytes()
                .map(|b| format!("%{b:02x}"))
                .collect::<String>()
        };
        let holds = |svg: &str| {
            let address = format!("data:image/svg+xml,{}", escaped(svg));
            format!("<svg {NS}><image href='{address}'/></svg>")
        };
        let plain = format!("<svg {NS}/>");
        let once = holds(&plain);
        assert_eq!(alone(once.as_bytes()).unwrap(), once, "a plain one stays");
        let mut deep = plain;
        for _ in 0..DEEP + 2 {
            deep = holds(&deep);
        }
        let empty = format!("<svg {NS}><image href='{NOTHING}'/></svg>");
        assert_eq!(alone(deep.as_bytes()).unwrap(), empty);
    }

    #[test]
    fn only_what_was_read_comes_out() {
        for data in [&b"<svg"[..], b"\xff\xfe", b"\x1f\x8b nothing", b""] {
            assert!(alone(data).is_err(), "{data:?}");
        }
    }
}
