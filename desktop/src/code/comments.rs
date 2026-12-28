//! The user's comments on lines of code, and the one message they go to the chat in.

use serde::{Deserialize, Serialize};

use super::diff::Which;

/// The most lines of code quoted with a comment, and the longest a quoted line gets.
const QUOTED: usize = 6;
const QUOTED_LINE: usize = 160;

/// A comment on some lines of a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Comment {
    pub id: u64,
    pub root: String,
    /// The repository's name and what of it was on show (`main, not committed`, `1bbd415`).
    pub repo: String,
    pub shown: String,
    pub path: String,
    /// The version the lines are of, its first line and its last, from 0.
    pub which: Which,
    pub from: usize,
    pub to: usize,
    /// The lines as they were when it was written.
    pub quote: Vec<String>,
    pub text: String,
    /// The lines were taken out since, or others stand there: `from`, `to` and `quote` are what they
    /// were when they were last there.
    pub gone: bool,
}

/// What is said of a comment whose lines are gone.
pub(crate) const GONE: &str = "these lines are gone since";

/// `config.go:24-31`, as the user counts lines.
pub(crate) fn place(path: &str, from: usize, to: usize) -> String {
    if from == to {
        format!("{path}:{}", from + 1)
    } else {
        format!("{path}:{}-{}", from + 1, to + 1)
    }
}

fn cut(line: &str) -> String {
    let line = line.trim_end();
    match line.char_indices().nth(QUOTED_LINE) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_owned(),
    }
}

/// How long a fence must be so that nothing in `lines` ends it.
fn fence(lines: &[String]) -> String {
    let longest = lines
        .iter()
        .flat_map(|l| l.split(|c| c != '`').map(str::len))
        .max()
        .unwrap_or(0);
    "`".repeat((longest + 1).max(3))
}

/// All `comments` as one message for the chat: each repository once, with its folder (the one who
/// reads it may have to hand it on), then every comment with its place and the code it is about.
pub(crate) fn message(comments: &[Comment]) -> String {
    let mut out = String::new();
    let mut at: Option<(&str, &str)> = None;
    for c in comments {
        if at != Some((&c.root, &c.shown)) {
            at = Some((&c.root, &c.shown));
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&format!(
                "Review of {} ({}), in {}:\n",
                c.repo, c.shown, c.root
            ));
        }
        let old = match c.which {
            Which::Old => " (the version before)",
            Which::New => "",
        };
        let gone = if c.gone {
            format!(" ({GONE})")
        } else {
            String::new()
        };
        out.push_str(&format!(
            "\n`{}`{old}{gone}\n",
            place(&c.path, c.from, c.to)
        ));
        let mut quote: Vec<String> = c.quote.iter().take(QUOTED).map(|l| cut(l)).collect();
        if c.quote.len() > QUOTED {
            quote.push(format!("… {} more lines", c.quote.len() - QUOTED));
        }
        let fence = fence(&quote);
        out.push_str(&format!("{fence}\n{}\n{fence}\n", quote.join("\n")));
        out.push_str(c.text.trim());
        out.push('\n');
    }
    out
}

/// `2 comments on 1 file`.
pub(crate) fn summary(comments: &[Comment]) -> String {
    let mut files: Vec<_> = comments.iter().map(|c| (&c.root, &c.path)).collect();
    files.sort();
    files.dedup();
    let s = |n: usize| if n == 1 { "" } else { "s" };
    let (n, f) = (comments.len(), files.len());
    format!("{n} comment{} on {f} file{}", s(n), s(f))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comment(path: &str, from: usize, to: usize, text: &str) -> Comment {
        Comment {
            id: 1,
            root: "/w/shop".into(),
            repo: "shop".into(),
            shown: "main, not committed".into(),
            path: path.into(),
            which: Which::New,
            from,
            to,
            quote: (from..=to).map(|i| format!("code {i}")).collect(),
            text: text.into(),
            gone: false,
        }
    }

    #[test]
    fn comments_go_as_one_message_with_their_places() {
        let all = [
            comment("config.go", 23, 24, "why no error here?"),
            comment("cmd/main.go", 11, 11, " rename this \n"),
        ];
        assert_eq!(
            message(&all),
            "Review of shop (main, not committed), in /w/shop:\n\
             \n`config.go:24-25`\n```\ncode 23\ncode 24\n```\nwhy no error here?\n\
             \n`cmd/main.go:12`\n```\ncode 11\n```\nrename this\n"
        );
        assert_eq!(summary(&all), "2 comments on 2 files");
        assert_eq!(summary(&all[..1]), "1 comment on 1 file");
    }

    #[test]
    fn a_long_quote_is_cut_and_code_cannot_end_it() {
        let mut c = comment("a.md", 0, 9, "x");
        c.quote[0] = "````".into();
        c.quote[1] = "y".repeat(200);
        let said = message(&[c]);
        assert!(said.contains("\n`````\n````\n"), "{said}");
        assert!(said.contains("… 4 more lines\n`````\n"));
        assert!(said.contains(&format!("{}…\n", "y".repeat(160))));
    }

    #[test]
    fn a_line_of_the_version_before_says_so() {
        let mut c = comment("a.go", 0, 0, "keep this");
        c.which = Which::Old;
        assert!(message(&[c]).contains("`a.go:1` (the version before)\n"));
    }

    #[test]
    fn lines_that_are_gone_are_quoted_as_they_were_and_said_to_be_gone() {
        let mut c = comment("a.go", 3, 3, "keep this");
        c.gone = true;
        let said = message(&[c]);
        assert!(
            said.contains("`a.go:4` (these lines are gone since)\n```\ncode 3\n"),
            "{said}"
        );
    }
}
