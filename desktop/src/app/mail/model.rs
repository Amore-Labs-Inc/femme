//! The mail panel's pure parts: merging a refresh into the list, an action's effect on it, and the
//! words a reply starts with.

use femme_proto::rpc::{MailAct, MailHead};

/// A refreshed first page `fresh` laid over the list there is: the fresh mails, then the older ones
/// already loaded (pages past the first, kept across a refresh). A mail of the first page's span
/// that the refresh no longer has (archived elsewhere) goes.
pub(crate) fn merge(old: &[MailHead], fresh: Vec<MailHead>) -> Vec<MailHead> {
    let Some(oldest) = fresh.iter().map(|m| m.date).min() else {
        return fresh;
    };
    let mut out = fresh;
    let tail: Vec<MailHead> = old
        .iter()
        .filter(|m| m.date < oldest && !out.iter().any(|f| f.id == m.id))
        .cloned()
        .collect();
    out.extend(tail);
    out
}

/// Applies `act` to mail `id` in `heads`, as the list should show it at once. True when the mail
/// leaves the list (archived, trashed).
pub(crate) fn apply(heads: &mut Vec<MailHead>, id: &str, act: MailAct) -> bool {
    match act {
        MailAct::Archive | MailAct::Trash => {
            let before = heads.len();
            heads.retain(|m| m.id != id);
            heads.len() != before
        }
        _ => {
            if let Some(m) = heads.iter_mut().find(|m| m.id == id) {
                flag(m, act);
            }
            false
        }
    }
}

/// A read, unread, star or unstar on one head.
pub(crate) fn flag(m: &mut MailHead, act: MailAct) {
    match act {
        MailAct::Read => m.unread = false,
        MailAct::Unread => m.unread = true,
        MailAct::Star => m.starred = true,
        MailAct::Unstar => m.starred = false,
        MailAct::Archive | MailAct::Trash => {}
    }
}

/// The name of `Name <address>`, or the address when there is no name.
pub(crate) fn sender(from: &str) -> &str {
    match from.split_once('<') {
        Some((name, addr)) => {
            let name = name.trim().trim_matches('"').trim();
            if name.is_empty() {
                addr.trim_end_matches('>').trim()
            } else {
                name
            }
        }
        None => from.trim(),
    }
}

/// The address of `Name <address>`.
pub(crate) fn address(from: &str) -> &str {
    match from.split_once('<') {
        Some((_, addr)) => addr.trim_end_matches('>').trim(),
        None => from.trim(),
    }
}

/// `Re: subject`, once.
pub(crate) fn reply_subject(subject: &str) -> String {
    let s = subject.trim();
    if s.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("re:")) {
        s.to_owned()
    } else {
        format!("Re: {s}")
    }
}

/// Where the web addresses are in a mail's text: from `http://` or `https://` to the next space,
/// without the `<>`, quotes or end punctuation around one.
pub(crate) fn links(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = ["https://", "http://"]
        .iter()
        .filter_map(|p| text[from..].find(p))
        .min()
    {
        let start = from + at;
        let len = text[start..]
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\''))
            .unwrap_or(text.len() - start);
        let url = text[start..start + len].trim_end_matches(['.', ',', ')', ';', ':', '!', '?']);
        out.push(start..start + url.len());
        from = start + len.max(1);
    }
    out
}

#[cfg(test)]
mod tests {

    #[test]
    fn links_are_found_without_what_surrounds_them() {
        let t =
            "Download data <https://x.test/d?a=1&b=2>\nsee http://y.test/p. or (https://z.test)";
        let found: Vec<&str> = links(t).into_iter().map(|r| &t[r]).collect();
        assert_eq!(
            found,
            [
                "https://x.test/d?a=1&b=2",
                "http://y.test/p",
                "https://z.test"
            ]
        );
        assert!(links("no address here").is_empty());
    }
    use super::*;

    fn head(id: &str, date: i64) -> MailHead {
        MailHead {
            account: "a@x".into(),
            id: id.into(),
            thread: id.into(),
            from: "A <a@x>".into(),
            subject: "s".into(),
            snippet: String::new(),
            date,
            unread: true,
            starred: false,
        }
    }

    fn ids(v: &[MailHead]) -> Vec<&str> {
        v.iter().map(|m| m.id.as_str()).collect()
    }

    #[test]
    fn a_refresh_keeps_the_older_pages_and_drops_what_left_the_first() {
        let old = vec![
            head("c", 30),
            head("b", 20),
            head("x", 15),
            head("a", 10),
            head("z", 5),
        ];
        // "x" was archived elsewhere; "d" is new
        let fresh = vec![head("d", 40), head("c", 30), head("b", 20), head("a", 10)];
        assert_eq!(ids(&merge(&old, fresh)), vec!["d", "c", "b", "a", "z"]);
        assert!(merge(&old, Vec::new()).is_empty());
    }

    #[test]
    fn actions_show_at_once() {
        let mut v = vec![head("a", 1), head("b", 2)];
        assert!(!apply(&mut v, "a", MailAct::Read));
        assert!(!v[0].unread);
        assert!(!apply(&mut v, "b", MailAct::Star));
        assert!(v[1].starred);
        assert!(apply(&mut v, "a", MailAct::Archive));
        assert_eq!(ids(&v), vec!["b"]);
        assert!(!apply(&mut v, "nope", MailAct::Trash));
    }

    #[test]
    fn names_addresses_and_replies() {
        assert_eq!(sender("\"Ada Park\" <ada@x.org>"), "Ada Park");
        assert_eq!(sender("<ada@x.org>"), "ada@x.org");
        assert_eq!(sender("ada@x.org"), "ada@x.org");
        assert_eq!(address("Ada <ada@x.org>"), "ada@x.org");
        assert_eq!(address("ada@x.org"), "ada@x.org");
        assert_eq!(reply_subject("Lunch"), "Re: Lunch");
        assert_eq!(reply_subject("RE: Lunch"), "RE: Lunch");
        assert_eq!(reply_subject("Ré"), "Re: Ré");
        assert_eq!(reply_subject("aaé"), "Re: aaé");
    }
}
