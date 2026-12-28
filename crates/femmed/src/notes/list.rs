//! A note as the lists carry it, and the search.

use std::collections::BTreeMap;

use femme_store::notes::{plain, tick, Note};
use femme_store::sessions;
use rusqlite::Connection;
use serde_json::{json, Map, Value};

use super::CHAT;

/// The longest snippet, in characters.
const SNIPPET: usize = 140;
/// How far into a snippet what was searched for may stand before the start is left out, and how
/// much stays in front of it.
const FAR: usize = 100;
const BEFORE: usize = 40;

/// The words of a search, folded.
pub(super) struct Words(Vec<String>);

impl Words {
    pub(super) fn of(query: &str) -> Words {
        Words(fold(query).split_whitespace().map(str::to_owned).collect())
    }

    /// Whether `note` has them all. The title is in the text.
    pub(super) fn are_in(&self, note: &Note) -> bool {
        self.0.is_empty() || self.all_in(&fold(&note.body))
    }

    fn all_in(&self, folded: &str) -> bool {
        self.0.iter().all(|w| folded.contains(w.as_str()))
    }

    /// Where the first of them that is there begins, in characters.
    fn first_in(&self, folded: &str) -> Option<usize> {
        let at = self
            .0
            .iter()
            .filter_map(|w| folded.find(w.as_str()))
            .min()?;
        Some(folded[..at].chars().count())
    }
}

/// `s` in small letters without dots and accents, so that `degisiklik` finds `Değişiklik` and `I`,
/// `İ` and `ı` are one letter.
fn fold(s: &str) -> String {
    // the marks of letters written as two characters
    let mark = |c: &char| ('\u{300}'..='\u{36f}').contains(c);
    let small = |c: char| c.to_lowercase().next().unwrap_or(c);
    let chars = s.chars().filter(|c| !mark(c)).map(small);
    chars.map(unaccented).collect()
}

fn unaccented(c: char) -> char {
    match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
        'ğ' | 'ģ' => 'g',
        'ì'..='ï' | 'ī' | 'į' | 'ı' => 'i',
        'ł' | 'ľ' => 'l',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ř' => 'r',
        'ś' | 'ş' | 'š' | 'ș' => 's',
        'ť' | 'ţ' | 'ț' => 't',
        'ù'..='ü' | 'ū' | 'ů' | 'ű' | 'ų' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        c => c,
    }
}

/// What a list says of `note`.
pub(super) fn head(note: &Note, words: &Words) -> Value {
    let ticks: Vec<bool> = note.body.lines().filter_map(tick).collect();
    json!({
        "id": note.id, "scope": note.scope, "title": note.title,
        "snippet": snippet(note, words),
        "done": ticks.iter().filter(|done| **done).count(), "total": ticks.len(),
        "rev": note.rev, "created": note.created, "updated": note.updated,
    })
}

/// The whole note.
pub(super) fn whole(note: &Note) -> Value {
    let mut v = head(note, &Words(Vec::new()));
    v["body"] = json!(note.body);
    v["deleted"] = json!(note.deleted);
    v
}

/// The first line after the title, or the line a search found.
fn snippet(note: &Note, words: &Words) -> String {
    let mut lines = note.body.lines().map(plain).filter(|l| !l.is_empty());
    let title = lines.next().unwrap_or_default();
    let mut first = None;
    if !words.0.is_empty() && !words.all_in(&fold(&title)) {
        let mut some = None;
        for line in lines {
            let folded = fold(&line);
            if let Some(at) = words.first_in(&folded) {
                if words.all_in(&folded) {
                    return cut(&line, at);
                }
                some.get_or_insert((line.clone(), at));
            }
            first.get_or_insert(line);
        }
        if let Some((line, at)) = some {
            return cut(&line, at);
        }
    } else {
        first = lines.next();
    }
    cut(&first.unwrap_or_default(), 0)
}

/// As much of `line` as a snippet has, with what stands at `at` in it.
fn cut(line: &str, at: usize) -> String {
    let from = if at > FAR { at - BEFORE } else { 0 };
    let text = line.chars().skip(from).take(SNIPPET);
    if from > 0 {
        std::iter::once('…').chain(text).collect()
    } else {
        text.collect()
    }
}

/// The names of the scopes `keys`. A chat that is gone from the store still has its notes.
pub(super) fn scopes(
    conn: &Connection,
    keys: &[String],
    managers: &BTreeMap<String, String>,
) -> femme_store::Result<Value> {
    let mut out = Map::new();
    for key in keys {
        if out.contains_key(key) {
            continue;
        }
        let named = match key.strip_prefix(CHAT) {
            Some(sid) => {
                let id = sid.parse().ok();
                let s = id.map(|id| sessions::get_session(conn, id)).transpose()?;
                let s = s.flatten();
                let title = s.as_ref().map(|s| {
                    let given = [&s.label, &s.name].into_iter().flatten();
                    let mut given = given.map(|t| t.trim()).filter(|t| !t.is_empty());
                    given.next().unwrap_or(&s.handle).to_owned()
                });
                json!({
                    "kind": "chat", "title": title.unwrap_or_else(|| "a chat that is gone".into()),
                    "sid": sid, "open": s.is_some_and(|s| s.closed.is_none()),
                })
            }
            None => {
                let person = key.strip_prefix(super::ORG).unwrap_or(key);
                let title = managers.get(key).map_or(person, String::as_str);
                let open = managers.contains_key(key);
                json!({ "kind": "manager", "title": title, "person": person, "open": open })
            }
        };
        out.insert(key.clone(), named);
    }
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(body: &str) -> Note {
        Note {
            id: "01KD0000".into(),
            scope: "org:x".into(),
            title: femme_store::notes::title_of(body),
            body: body.into(),
            rev: 1,
            created: 1,
            updated: 1,
            deleted: None,
        }
    }

    #[test]
    fn letters_are_found_without_their_dots_and_accents() {
        let n = note("Değişiklik Listesi\nIŞIK, ılık İstanbul, café\nso\u{327}n");
        let found = [
            "degisiklik",
            "DEĞİŞİKLİK",
            "ışık",
            "isik",
            "ILIK",
            "istanbul cafe",
            "şon",
            "liste ışı",
            "",
        ];
        for q in found {
            assert!(Words::of(q).are_in(&n), "{q}");
        }
        assert!(!Words::of("istanbul ankara").are_in(&n));
    }

    #[test]
    fn a_head_counts_the_ticks_and_shows_the_line_after_the_title() {
        let n = note("# Launch\n\n- [x] ask **Dora**\n  - [ ] price\ntext - [ ] no");
        let v = head(&n, &Words::of(""));
        assert_eq!(
            (&v["title"], &v["snippet"]),
            (&json!("Launch"), &json!("ask Dora"))
        );
        assert_eq!((&v["done"], &v["total"]), (&json!(1), &json!(2)));
        assert_eq!(whole(&n)["body"], json!(n.body));
        assert_eq!(head(&note(""), &Words::of(""))["title"], "");
    }

    #[test]
    fn a_search_shows_the_line_it_found() {
        let long = format!("{} the ĞÜZEL end", "word ".repeat(60));
        let n = note(&format!("Title\nfirst\nguzel alone\nguzel end\n{long}"));
        let shown = |q: &str| snippet(&n, &Words::of(q));
        assert_eq!(shown("end guzel"), "guzel end");
        assert_eq!(shown("guzel first"), "first");
        assert_eq!(shown("title"), "first");
        assert_eq!(shown("nowhere"), "first");
        let far = shown("the end");
        assert!(far.starts_with('…') && far.contains("ĞÜZEL"), "{far}");
        assert!(
            snippet(&note(&format!("a\n{long}")), &Words::of(""))
                .chars()
                .count()
                == SNIPPET
        );
    }
}
