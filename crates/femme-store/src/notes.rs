//! The user's notes (docs/notes.md): Markdown, each in one scope (`chat:<sid>` or `org:<person>`).
//!
//! `rev` comes from the store's one counter, so `WHERE rev > ?` is every change. They are not in
//! the global feed of [`crate::sync`]: the apps read them through the daemon's `/api/notes`.
//! Deleting one only marks it, and [`crate::retain`] never touches them.

use rusqlite::{params, Connection, Row};

use crate::{all, one, Error, Result, Tx};

/// The longest title, in characters.
const TITLE_MAX: usize = 200;
/// How far into a line its marks are looked for, in bytes: a line may be a whole note.
const MARKS_IN: usize = 2000;

/// One note, a deleted one too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// Chosen by the app that made it.
    pub id: String,
    /// Whose it is.
    pub scope: String,
    /// The first line with something in it, without its marks.
    pub title: String,
    /// The whole text.
    pub body: String,
    /// The rev of its last change.
    pub rev: u64,
    /// Unix ms.
    pub created: i64,
    /// When its text last changed, unix ms.
    pub updated: i64,
    /// When it was deleted, unix ms.
    pub deleted: Option<i64>,
}

const COLS: &str = "id, scope, title, body, rev, created, updated, deleted";

fn from_row(r: &Row<'_>) -> Result<Note> {
    Ok(Note {
        id: r.get(0)?,
        scope: r.get(1)?,
        title: r.get(2)?,
        body: r.get(3)?,
        rev: r.get(4)?,
        created: r.get(5)?,
        updated: r.get(6)?,
        deleted: r.get(7)?,
    })
}

/// The note `id`, deleted or not.
pub fn get_note(conn: &Connection, id: &str) -> Result<Option<Note>> {
    let sql = format!("SELECT {COLS} FROM notes WHERE id = ?1");
    one(conn, &sql, [id], from_row)
}

/// The notes there are, newest change first: of `scope`, or all of them.
pub fn list_notes(conn: &Connection, scope: Option<&str>) -> Result<Vec<Note>> {
    let sql = format!(
        "SELECT {COLS} FROM notes WHERE deleted IS NULL AND (?1 IS NULL OR scope = ?1)
         ORDER BY rev DESC"
    );
    all(conn, &sql, [scope], from_row)
}

/// The notes deleted at `since` (unix ms) or later, the last one first.
pub fn deleted_notes(conn: &Connection, since: i64) -> Result<Vec<Note>> {
    let sql =
        format!("SELECT {COLS} FROM notes WHERE deleted >= ?1 ORDER BY deleted DESC, rev DESC");
    all(conn, &sql, [since], from_row)
}

/// The notes changed after `since`, deleted ones too, oldest change first, and whether there are
/// more: a page ends once it has `limit` bytes of text, and holds at least one.
pub fn notes_since(conn: &Connection, since: u64, limit: usize) -> Result<(Vec<Note>, bool)> {
    let sql = format!("SELECT {COLS} FROM notes WHERE rev > ?1 ORDER BY rev");
    let mut stmt = conn.prepare_cached(&sql)?;
    let mut rows = stmt.query([since])?;
    let (mut out, mut size) = (Vec::new(), 0);
    while let Some(r) = rows.next()? {
        let note = from_row(r)?;
        size += note.body.len();
        if !out.is_empty() && size > limit {
            return Ok((out, true));
        }
        out.push(note);
    }
    Ok((out, false))
}

/// The rev of the newest change of any note, 0 when there never was one.
pub fn newest_rev(conn: &Connection) -> Result<u64> {
    let sql = "SELECT coalesce(max(rev), 0) FROM notes";
    Ok(one(conn, sql, [], |r| Ok(r.get(0)?))?.unwrap_or(0))
}

impl Tx<'_> {
    /// Makes the note `id`. `Exists` when there is one, deleted or not.
    pub fn note_create(&mut self, id: &str, scope: &str, body: &str) -> Result<Note> {
        if get_note(self, id)?.is_some() {
            return Err(Error::Exists("note"));
        }
        let (rev, now) = (self.next_rev(), self.now());
        self.execute(
            "INSERT INTO notes (id, scope, title, body, rev, created, updated)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            params![id, scope, title_of(body), body, rev, now],
        )?;
        self.note(id)
    }

    /// Gives the note `id` the text `body`, and brings it back when it was deleted.
    pub fn note_save(&mut self, id: &str, body: &str) -> Result<Note> {
        let (rev, now) = (self.next_rev(), self.now());
        self.execute(
            "UPDATE notes SET title = ?2, body = ?3, rev = ?4, updated = ?5, deleted = NULL
             WHERE id = ?1",
            params![id, title_of(body), body, rev, now],
        )?;
        self.note(id)
    }

    /// Marks the note `id` as deleted, or takes the mark away. The text stays either way.
    pub fn note_mark(&mut self, id: &str, deleted: bool) -> Result<Note> {
        let (rev, now) = (self.next_rev(), self.now());
        self.execute(
            "UPDATE notes SET deleted = ?2, rev = ?3 WHERE id = ?1",
            params![id, deleted.then_some(now), rev],
        )?;
        self.note(id)
    }

    fn note(&self, id: &str) -> Result<Note> {
        get_note(self, id)?.ok_or(Error::NotFound)
    }
}

/// A note's title: its first line with something in it, without marks.
pub fn title_of(body: &str) -> String {
    let line = body.lines().map(plain).find(|l| !l.is_empty());
    line.unwrap_or_default().chars().take(TITLE_MAX).collect()
}

/// Whether a line is a tick, and a done one.
pub fn tick(line: &str) -> Option<bool> {
    let rest = line.trim_start().strip_prefix(['-', '*'])?;
    let rest = rest.strip_prefix(" [")?;
    let done = match rest.chars().next()? {
        ' ' => false,
        'x' | 'X' => true,
        _ => return None,
    };
    let after = rest[1..].strip_prefix(']')?;
    (after.is_empty() || after.starts_with(' ')).then_some(done)
}

/// One line of Markdown as it reads: without what makes it a heading, a list or a tick, and
/// without the marks inside it.
pub fn plain(line: &str) -> String {
    let line = line.trim();
    let text = if tick(line).is_some() {
        &line[5..]
    } else if let Some(rest) = line.strip_prefix("- ").or(line.strip_prefix("* ")) {
        rest
    } else {
        let marks = line.trim_start_matches('#');
        let digits = line.trim_start_matches(|c: char| c.is_ascii_digit());
        match digits.strip_prefix(". ") {
            Some(rest) if digits.len() < line.len() => rest,
            _ if digits == "." && line.len() > 1 => "",
            _ if marks.starts_with(' ') || marks.is_empty() => marks,
            _ => line,
        }
    };
    // a bullet with nothing after it
    if matches!(text.trim(), "-" | "*") {
        return String::new();
    }
    let text = text.trim();
    let mut end = text.len().min(MARKS_IN);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(text.len());
    inline(&text[..end], &mut out);
    out.push_str(&text[end..]);
    out.trim().to_owned()
}

/// Adds `text` to `out` without its `**`, `*`, `` ` `` pairs and with a link's words alone. Goes
/// over the text once; what has no end is written as it is.
fn inline(text: &str, out: &mut String) {
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let pair = |mark: &str| {
            let inner = rest.strip_prefix(mark)?;
            let end = inner.find(mark)?;
            let words = &inner[..end];
            let holds = !words.is_empty() && !words.starts_with(' ') && !words.ends_with(' ');
            holds.then(|| (words, &inner[end + mark.len()..]))
        };
        let link = || {
            let (words, after) = rest.strip_prefix('[')?.split_once("](")?;
            let (_, after) = after.split_once(')')?;
            (!words.contains(['[', ']'])).then_some((words, after))
        };
        let found = match c {
            '`' => pair("`").map(|(words, after)| {
                out.push_str(words);
                after
            }),
            '*' => pair("**").or_else(|| pair("*")).map(|(words, after)| {
                inline(words, out);
                after
            }),
            '[' => link().map(|(words, after)| {
                inline(words, out);
                after
            }),
            _ => None,
        };
        rest = found.unwrap_or_else(|| {
            out.push(c);
            &rest[c.len_utf8()..]
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_reads_without_its_marks() {
        for (line, reads) in [
            ("# Launch", "Launch"),
            ("### Later on ", "Later on"),
            ("#tag", "#tag"),
            ("  - [ ] milk", "milk"),
            ("- [x] **oat** milk", "oat milk"),
            ("- [y] milk", "[y] milk"),
            ("* one", "one"),
            ("12. twelve", "twelve"),
            ("1.5 litres", "1.5 litres"),
            ("2 * 3 * 4", "2 * 3 * 4"),
            ("**bold *and* italic**", "bold and italic"),
            ("run `a * b` now", "run a * b now"),
            (
                "see [the *plan*](https://x.org/a) first",
                "see the plan first",
            ),
            ("a [b] (c) **d", "a [b] (c) **d"),
            ("- [ ]", ""),
            ("-", ""),
            ("3. ", ""),
            ("##", ""),
            ("çöp ğ **ş**", "çöp ğ ş"),
        ] {
            assert_eq!(plain(line), reads, "{line}");
        }
    }

    #[test]
    fn the_title_is_the_first_line_with_something_in_it() {
        assert_eq!(title_of("\n  \n- [ ] \n# **Plan** B\nmore"), "Plan B");
        assert_eq!(title_of(""), "");
        assert_eq!(title_of(&"é".repeat(500)).chars().count(), TITLE_MAX);
    }

    #[test]
    fn a_tick_is_open_or_done() {
        let ticks = ["- [ ] a", "  - [x] a", "* [X]", "- [x]a", "- [] a", "[ ] a"];
        let is = [Some(false), Some(true), Some(true), None, None, None];
        assert_eq!(ticks.map(tick), is);
    }

    #[test]
    fn a_long_line_of_marks_is_read_quickly() {
        let started = std::time::Instant::now();
        assert_eq!(plain(&"[a](".repeat(60_000)).len(), 240_000);
        plain(&"*a".repeat(120_000));
        assert!(started.elapsed().as_secs() < 5);
    }
}
