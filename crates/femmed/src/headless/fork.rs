//! `/fork [prompt]`: a copy of a chat's conversation as a chat of its own, on the same engine
//! and in the same folder, while the original goes on untouched. Every engine makes the copy
//! itself, asked by the new session's first process ([`femme_agents::Launch::fork_from`]): Claude
//! Code resumes the original with `--fork-session` under an id of its own, pi starts with
//! `--fork`, Codex answers `thread/fork`, Antigravity and opencode `session/fork`.
//! The row menu's `fork` and `femmed open --fork` make the same session
//! ([`crate::session`]'s `open_session`); this is what a typed `/fork` adds to it.
//!
//! What the copy shows: Claude Code's reads the history from the conversation's file, as any
//! resumed conversation does. The other engines keep theirs where it is not read from, so their
//! copy is given the original chat's transcript ([`copy_transcript`]).

use femme_proto::state::{Item, ItemKind, ItemStatus, Session};
use femme_proto::{Id, Sid};
use femme_store::items as store_items;

use super::{event_item, put, Put};
use crate::daemon::{now_ms, Daemon};

/// Why a chat shown as a terminal is not forked (Claude Code's is: its conversation is a file).
pub(crate) const TERMINAL: &str = "a terminal chat is not forked: FEMME keeps no transcript of a \
    terminal to give the copy";

/// The state a copied item has in the copy, `None` for one that is left out: a message the
/// agent had not taken yet was not said to the copy's either, what was still running when the
/// copy was made is over there, and a question nobody answered cannot be answered in the copy.
fn copied(kind: ItemKind, status: ItemStatus) -> Option<ItemStatus> {
    match (kind, status) {
        (ItemKind::UserMessage, ItemStatus::Pending | ItemStatus::Failed) => None,
        (ItemKind::Question, ItemStatus::Pending) => Some(ItemStatus::Failed),
        (_, ItemStatus::InProgress) => Some(ItemStatus::Completed),
        (_, s) => Some(s),
    }
}

/// Gives the new session `to` the transcript of chat `from` as it is now (its subagents' items
/// and its pictures too: a long body stays one blob, held by both), and a row that says whose
/// copy it is. The copy's agent has the same history from its engine's own fork.
pub(crate) fn copy_transcript(d: &Daemon, from: &Session, to: Sid) {
    let read = d
        .store
        .read(|c| store_items::page_items(c, from.id, None, usize::MAX));
    let mut items: Vec<Item> = match read {
        Ok(items) => items,
        Err(e) => return tracing::warn!(sid = %to, %e, "fork: the transcript was not read"),
    };
    items.reverse();
    let title = crate::session::label(from);
    let wrote = d.write_items(|tx, now, published| {
        for mut i in items {
            let Some(status) = copied(i.kind, i.status) else {
                continue;
            };
            i.sid = to;
            i.status = status;
            // not published: nothing reads a session that is being made
            tx.put_item(&i)?;
        }
        let said = format!("Forked from {title}");
        let mark = event_item(to, format!("fork-{}", Id::new()), &said, now);
        published.push(tx.put_item(&mark)?);
        Ok(())
    });
    if let Err(e) = wrote {
        tracing::warn!(sid = %to, %e, "fork: the transcript was not copied");
    }
}

/// The first prompt of a `/fork` line's copy (empty: none).
pub(crate) fn prompt(text: &str) -> Option<&str> {
    let p = text.trim_start().strip_prefix("/fork")?;
    (p.is_empty() || p.starts_with(char::is_whitespace)).then(|| p.trim())
}

/// How long the original's title may be in a copy's label.
const TITLE_MAX: usize = 48;

/// The label of a copy of `parent` (`None`: no session holds the original, `cwd` names it):
/// `<title> · fork`, then `· fork 2`, ... while an open session in `open` has that one.
pub(crate) fn label(parent: Option<&Session>, cwd: &str, open: &[Session]) -> String {
    let filled = |o: &Option<String>| o.clone().filter(|t| !t.trim().is_empty());
    let title = parent
        .and_then(|p| filled(&p.label).or_else(|| filled(&p.name)))
        .or_else(|| {
            cwd.trim_end_matches('/')
                .rsplit('/')
                .next()
                .map(str::to_owned)
        })
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "chat".to_owned());
    let title: String = title.chars().take(TITLE_MAX).collect();
    let taken = |l: &str| open.iter().any(|s| s.label.as_deref() == Some(l));
    let first = format!("{title} · fork");
    if !taken(&first) {
        return first;
    }
    (2..)
        .map(|n| format!("{first} {n}"))
        .find(|l| !taken(l))
        .unwrap_or(first)
}

/// The row in the original that says where its copy is. The original's agent never sees it.
pub(crate) fn note(d: &Daemon, sid: Sid, label: &str) {
    let text = format!("forked into {label}");
    let item = event_item(sid, format!("fork-{}", Id::new()), &text, now_ms());
    if let Err(e) = d.write_items(|tx, _, published| put(tx, sid, &Put::Done(item), published)) {
        tracing::warn!(%sid, %e, "fork note not stored");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_leaves_out_what_was_not_said_and_ends_what_was_running() {
        use ItemKind::{AssistantMessage, Question, ToolCall, UserMessage};
        use ItemStatus::{Answered, Completed, Failed, InProgress, Pending};
        // a message the agent had not taken (still waiting, or never received) is not history
        assert_eq!(copied(UserMessage, Pending), None);
        assert_eq!(copied(UserMessage, Failed), None);
        assert_eq!(copied(UserMessage, Completed), Some(Completed));
        // what ran when the copy was made does not run in the copy
        assert_eq!(copied(AssistantMessage, InProgress), Some(Completed));
        assert_eq!(copied(ToolCall, InProgress), Some(Completed));
        assert_eq!(copied(ToolCall, Failed), Some(Failed));
        // an open question has nobody to answer it there; an answered one is history
        assert_eq!(copied(Question, Pending), Some(Failed));
        assert_eq!(copied(Question, Answered), Some(Answered));
    }

    #[test]
    fn only_fork_and_its_prompt() {
        assert_eq!(prompt("/fork say hi"), Some("say hi"));
        assert_eq!(prompt(" /fork"), Some(""));
        assert_eq!(prompt("/forked hi"), None);
        assert_eq!(prompt("please /fork"), None);
    }

    #[test]
    fn a_copy_is_named_after_the_original_and_numbered_when_the_name_is_taken() {
        let row = |label: Option<&str>| Session {
            id: Id(1),
            handle: "h".into(),
            rev: 1,
            name: None,
            owner: "board".into(),
            agent: femme_proto::state::Agent::Claude,
            mode: femme_proto::state::Mode::Headless,
            cwd: "/srv/shop/".into(),
            label: label.map(str::to_owned),
            agent_sid: None,
            model: None,
            status: femme_proto::state::SessionStatus::Idle,
            attention: femme_proto::state::Attention::None,
            created: 0,
            closed: None,
            permission: None,
            context: None,
            effort: None,
            goal: None,
            bg_tasks: Vec::new(),
            parent: None,
        };
        let parent = row(Some("Fix the cart"));
        assert_eq!(label(Some(&parent), "/x", &[]), "Fix the cart · fork");
        let open = [
            row(Some("Fix the cart · fork")),
            row(Some("Fix the cart · fork 2")),
        ];
        assert_eq!(label(Some(&parent), "/x", &open), "Fix the cart · fork 3");
        // no title, or no session at all: the folder names it, as in the sidebar
        assert_eq!(label(Some(&row(None)), "/srv/shop/", &[]), "shop · fork");
        assert_eq!(label(None, "/srv/shop", &[]), "shop · fork");
        let long = row(Some(&"x".repeat(80)));
        assert_eq!(label(Some(&long), "/x", &[]).chars().count(), TITLE_MAX + 7);
    }
}
