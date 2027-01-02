//! Files that a chat links to, read where a picture of it opens: a markdown file rendered, with its
//! pictures and its own links, and a PDF, a text or source in the files panel's viewer. One
//! [`Reader`] is one such page and the way back from it; the tile beside the chat (`app/dock.rs`) and
//! the lightbox both draw it, under a title bar of their own.
//!
//! | file | holds |
//! |---|---|
//! | `address.rs` | which file a link names, and the place in it |
//! | `load.rs` | the file read from the chat's machine, and what is said when it cannot be |
//! | `place.rs` | the headings and lines of a document, and where it stays when it changes |
//! | `page.rs` | the page: its history, its pictures, its drawing |

pub(crate) mod address;
mod load;
pub(crate) use load::Word;
mod page;
mod place;

pub(crate) use page::{Opens, Reader};

use gpui::{App, Global};

use self::address::{Address, Kind};
use crate::code::Wire;

struct Installed(Wire);

impl Global for Installed {}

/// Tells the readers how files are read.
pub(crate) fn install(wire: Wire, cx: &mut App) {
    cx.set_global(Installed(wire));
}

fn wire(cx: &App) -> Wire {
    let installed = cx.try_global::<Installed>();
    installed.map_or(Wire::Nobody, |i| i.0.clone())
}

/// A file to open for a chat: where it is, and what to look for in the chat's repositories when it is
/// not there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Wanted {
    pub address: Address,
    pub word: Option<Word>,
}

/// The file that the address `written` of a link names, in a message of a chat that works in `folder`.
pub(crate) fn linked(written: &str, folder: &str) -> Option<Wanted> {
    let address = Address::read(written).filter(|a| !a.path.is_empty())?;
    let relative = !address.path.starts_with(['/', '~']);
    let word = relative.then(|| Word {
        text: address.path.clone(),
        first: false,
    });
    Some(Wanted {
        address: address.from(folder),
        word,
    })
}

/// The file that a word in code (`` `docs/plan.md` ``) names, when it is read as a page; `None` for source
/// and commits, which are the code panel's.
pub(crate) fn named(word: &str) -> Option<Wanted> {
    let address = Address::read(word).filter(|a| Kind::of(&a.path) != Kind::Code)?;
    let text = address.path.clone();
    Some(Wanted {
        address,
        word: Some(Word { text, first: true }),
    })
}

#[cfg(test)]
mod wanted {
    use super::address::Place;
    use super::*;

    fn of(written: &str) -> Option<(String, Place, Option<String>)> {
        let w = linked(written, "/w/org/desk")?;
        assert!(w.word.as_ref().is_none_or(|w| !w.first));
        Some((w.address.path, w.address.place, w.word.map(|w| w.text)))
    }

    #[test]
    fn a_link_names_a_file_wherever_the_chat_works() {
        let found = |path: &str, place, word: Option<&str>| {
            Some((path.to_owned(), place, word.map(str::to_owned)))
        };
        assert_eq!(
            of("file:///w/out/A%20REPORT.md"),
            found("/w/out/A REPORT.md", Place::Top, None)
        );
        assert_eq!(
            of("../notes.md#the-end"),
            found(
                "/w/org/notes.md",
                Place::Heading("the-end".into()),
                Some("../notes.md")
            )
        );
        assert_eq!(
            of("docs/a.md:12"),
            found("/w/org/desk/docs/a.md", Place::Line(12), Some("docs/a.md"))
        );
        assert_eq!(of("~/a.md"), found("~/a.md", Place::Top, None));
        assert_eq!(of("https://example.org/a.md"), None);
        assert_eq!(of("#top"), None, "a place in no document");
    }

    #[test]
    fn a_word_in_code_is_a_page_unless_it_is_source() {
        for word in ["docs/plan.md", "plan.md:4", "img/a.png", "a.pdf"] {
            let wanted = named(word).unwrap();
            assert!(wanted.word.unwrap().first, "{word}: looked for first");
        }
        for word in ["src/a.rs:12", "Makefile", "1bbd415", "a.csv"] {
            assert_eq!(named(word), None, "{word}");
        }
    }
}
