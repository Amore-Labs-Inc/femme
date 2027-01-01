//! Messages that stand in a chat as the user's but are not: another chat's (`femmed send`) and
//! FEMME's own. They are told by how the text starts; the daemon adds what the text cannot say
//! (`crates/femmed/src/quiet.rs`). Plain data, tested without gpui.

use femme_proto::state::{Item, ItemKind};
use serde_json::Value;

use super::{attach, body};

/// How a message of FEMME's starts.
const FEMME: &str = "(FEMME:";
/// How a message of another chat's starts, and what follows its name there.
const CHAT: &str = "[from FEMME chat ";
const ANSWER: &str = "; answer with:";

/// The most of a message that is looked at for its closed row, in characters.
const HEAD_MAX: usize = 300;

/// Such a message, as its row shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Quiet {
    /// The chat that says it, by its name, else by its handle; none is FEMME.
    pub chat: Option<String>,
    /// What the closed row says, in one line.
    pub line: String,
    /// The line is no beginning of the text: it stays while the row is open.
    pub short: bool,
    /// All of it, without the head that is for the agent.
    pub text: String,
    /// When it happened, when that is not when it came.
    pub at: Option<i64>,
}

impl Quiet {
    /// The row's own line: who, and `words` of theirs when there are any. What FEMME says in a few
    /// words needs no name before it. A chat's name may have a dot in it, so a colon ends it.
    pub fn says(&self, words: Option<&str>) -> String {
        match (&self.chat, words) {
            (Some(chat), Some(words)) => format!("{chat}: {words}"),
            (Some(chat), None) => chat.clone(),
            (None, Some(words)) if self.short => words.to_owned(),
            (None, Some(words)) => format!("FEMME · {words}"),
            (None, None) => "FEMME".to_owned(),
        }
    }

    /// Who, and all of it: what a copy of the closed row has.
    pub fn whole(&self) -> String {
        format!("{}: {}", self.says(None), self.text)
    }
}

/// `text`, a user message with the body `json`, when it is no message of the user's.
pub fn of(text: &str, json: Option<&str>) -> Option<Quiet> {
    let text = text.trim_start();
    if !text.starts_with(FEMME) && !text.starts_with(CHAT) {
        return None;
    }
    let body: Value = json
        .and_then(|j| serde_json::from_str(j).ok())
        .unwrap_or_default();
    if body["pasted"] == true {
        return None;
    }
    let Some(head) = text.strip_prefix(CHAT) else {
        let mut q = femme(text);
        if let Some(short) = body["short"].as_str().filter(|s| !s.is_empty()) {
            (q.line, q.short) = (short.to_owned(), true);
            q.at = body["at"].as_i64();
        }
        return Some(q);
    };
    let (head, said) = head.split_once('\n').unwrap_or((head, ""));
    let from = head.split_once(ANSWER).map_or(head, |(from, _)| from);
    let (handle, name) = from.split_once(' ').unwrap_or((from, ""));
    let name = name.trim().trim_matches('"');
    let who = if name.is_empty() { handle } else { name };
    Some(Quiet {
        chat: Some(who.trim_end_matches(']').to_owned()),
        line: line(said),
        short: false,
        text: said.trim().to_owned(),
        at: None,
    })
}

/// The user's message `text` without the note FEMME put under it for the agent, and that note.
pub fn split_note(text: &str) -> (&str, Option<Quiet>) {
    match text.rsplit_once("\n\n") {
        Some((said, note)) if note.starts_with(FEMME) && note.trim_end().ends_with(')') => {
            (said.trim_end(), Some(femme(note)))
        }
        _ => (text, None),
    }
}

/// Whether the message `item` is not the user's.
pub fn is(item: &Item) -> bool {
    let whole = item.body.as_deref().and_then(body::text);
    let text = whole.as_deref().unwrap_or(&item.preview);
    item.kind == ItemKind::UserMessage && of(text, item.body.as_deref()).is_some()
}

fn femme(text: &str) -> Quiet {
    let text = text.trim();
    let inner = text.strip_prefix(FEMME).unwrap_or(text).trim_start();
    let inner = inner.strip_suffix(')').unwrap_or(inner);
    Quiet {
        chat: None,
        line: line(inner),
        short: false,
        text: inner.to_owned(),
        at: None,
    }
}

/// The first words of `text` on one line; the row cuts them to its width.
fn line(text: &str) -> String {
    let (text, files) = attach::split(text);
    let mut words = String::new();
    for w in text.split_whitespace() {
        if words.chars().count() > HEAD_MAX {
            break;
        }
        if !words.is_empty() {
            words.push(' ');
        }
        words.push_str(w);
    }
    match (words.is_empty(), files.first()) {
        (true, Some(f)) => f.name.clone(),
        _ => words,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(name: &str, said: &str) -> String {
        format!(
            "[from FEMME chat ab12cd{name}; answer with: femmed send ab12cd \"<text>\"]\n{said}"
        )
    }

    #[test]
    fn a_message_of_another_chat_says_who_and_the_first_words() {
        let q = of(
            &chat(" \"FEMME · Opus\"", "Two things:\n- one\n- two"),
            None,
        )
        .unwrap();
        assert_eq!(
            q.says(Some(&q.line)),
            "FEMME · Opus: Two things: - one - two"
        );
        assert_eq!(q.says(None), "FEMME · Opus");
        assert_eq!(q.text, "Two things:\n- one\n- two");
        assert_eq!(of(&chat("", "hi"), None).unwrap().says(None), "ab12cd");
        // the preview of a long one may end in its head
        let cut = of("[from FEMME chat ab12cd \"Ti", None).unwrap();
        assert_eq!(cut.says(None), "Ti");
        let long = of(&chat("", &"word ".repeat(900)), None).unwrap();
        assert!(long.line.len() < 320 && long.text.len() > 4000);
        let picture = of(&chat("", "Attached: /tmp/a/map.png"), None).unwrap();
        assert_eq!(picture.line, "map.png");
    }

    #[test]
    fn femmes_own_says_it_in_the_words_of_the_daemon_when_there_are_any() {
        let text = "(FEMME: the user stays here. Answer their last message yourself.)";
        let q = of(text, Some(r#"{"text":"…","read_at":1}"#)).unwrap();
        assert_eq!((q.says(None), q.at), ("FEMME".to_owned(), None));
        assert_eq!(
            q.says(Some(&q.line)),
            "FEMME · the user stays here. Answer their last message yourself."
        );
        let b = r#"{"text":"…","short":"Tide ran out of tokens","at":5}"#;
        let q = of(
            "(FEMME: from your watch: at 14:02 UTC Tide is out.)",
            Some(b),
        )
        .unwrap();
        assert_eq!(q.says(Some(&q.line)), "Tide ran out of tokens");
        assert_eq!(q.at, Some(5));
        assert_eq!(q.text, "from your watch: at 14:02 UTC Tide is out.");
    }

    #[test]
    fn what_the_user_wrote_or_pasted_is_theirs() {
        assert_eq!(of("what does (FEMME: mean?", None), None);
        assert_eq!(of("fix it", Some(r#"{"text":"fix it"}"#)), None);
        let b = r#"{"text":"…","pasted":true}"#;
        assert_eq!(of(&chat("", "hi"), Some(b)), None);
    }

    #[test]
    fn a_note_under_a_message_is_taken_off_it() {
        let note = "(FEMME: you were started by chat ab12cd. `femmed chats` lists them.)";
        let text = format!("Draw the map.\n\nIn blue (light).\n\n{note}");
        let (said, q) = split_note(&text);
        assert_eq!(said, "Draw the map.\n\nIn blue (light).");
        assert!(q
            .unwrap()
            .line
            .starts_with("you were started by chat ab12cd"));
        assert_eq!(split_note("a\n\nb (c)"), ("a\n\nb (c)", None));
    }
}
