//! Who waits for what a worker is doing: the user, or its manager, who gave it the work and tells
//! the user what came of it. While it is the manager, the worker's `finished` is no news for the
//! user's phone, nor is a turn that may have asked. Its sure questions still are, unless the turn
//! wrote to its manager, and so is a turn that failed: a chat that hit a limit cannot tell its
//! manager. That is told once, not for every message others send it meanwhile.

use femme_proto::state::{Item, ItemKind, ItemStatus};
use femme_proto::Sid;
use serde_json::Value;

use super::filing::STAYS;
use super::State;
use crate::daemon::Daemon;
use crate::headless::{COMPACT_EFFORT, RESUME};
use crate::scheduler::RESUME_PROMPT;
use crate::sent;

/// Whose a message is, as far as the work goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Whose {
    User,
    /// The one the chat's work belongs to, or the chat that started it.
    Manager,
    /// Another chat, a background task's result, a note of FEMME's: the work in hand goes on, for
    /// whoever waited for it.
    Other,
    /// A step of a compaction FEMME runs: no work at all.
    Chore,
    /// FEMME has the turn go on that a compaction or a usage limit stopped.
    Resume,
}

/// How much of an error a manager reads.
const WHY_MAX: usize = 300;

/// How many of a chat's newest messages and turn ends tell who gave it the work it is at.
const BACK: usize = 200;

/// Who waits for a chat's work, by the messages it read. When they do not say, it is the user: one
/// push too many rather than one too few.
#[derive(Debug, Default)]
pub(crate) struct Waiting {
    manager: bool,
    /// The user spoke in the turn that runs: the manager's word in it does not take that away.
    user_here: bool,
    /// The turn that ended last was not the user's: another chat's word, a background result or
    /// nothing at all began it.
    woken: bool,
    /// The user spoke in the last turn that was more than a chore.
    user_before: bool,
    /// What the turn that runs has read: a chore, and anything else.
    chore: bool,
    spoken: bool,
    /// The turn that ended last was a chore and nothing else.
    chore_done: bool,
    /// The chat has read a message, as far as is known.
    begun: bool,
    /// The turn that ended last failed.
    failed: bool,
    /// It failed at what others sent.
    failed_others: bool,
}

impl Waiting {
    /// Who waits for the work of chat `sid`, by its saved messages: a restart of the daemon does not
    /// make a worker the user's. `running`: a turn of it runs now.
    pub(crate) fn recall(d: &Daemon, sid: Sid, running: bool) -> Waiting {
        let kinds = [
            ItemKind::UserMessage,
            ItemKind::PeerMessage,
            ItemKind::TurnEnd,
        ];
        let newest = |c: &_| femme_store::items::newest_of(c, sid, &kinds, BACK);
        let items = d.store.read(newest).unwrap_or_default();
        // from its very first message on, or from somewhere in between
        let mut task = items.len() < BACK && d.session(sid).is_ok_and(|s| s.parent.is_some());
        let mut w = Waiting::default();
        // Messages sent into a turn are saved before its end and begin the turns after it, one each: how
        // many are not through yet, and whether one of the user's may be among them.
        let (mut queued, mut users) = (0_usize, false);
        let mut silent = true;
        // one that still waits is read later
        let read = |i: &&Item| {
            i.parent.is_none() && i.status == ItemStatus::Completed && !super::word::is_answer(i)
        };
        let items: Vec<&Item> = items.iter().rev().filter(read).collect();
        let steps = unmarked_steps(&items);
        for i in items {
            if i.kind == ItemKind::TurnEnd {
                let body = i.body.as_deref().unwrap_or_default();
                let body: Value = serde_json::from_str(body).unwrap_or_default();
                // one of theirs that waited may have begun it
                w.user_here |= users;
                queued = queued.saturating_sub(1);
                users &= queued > 0;
                silent = true;
                w.turn_ended(body["stop"]["Error"].is_null());
                task = false;
            } else {
                let peer = i.kind == ItemKind::PeerMessage;
                let whose = match sent::is_ours(&i.item_id) || steps.contains(&i.item_id.as_str()) {
                    true => own(&i.preview),
                    false => whose(d, sid, &i.preview, peer, || task && !w.begun),
                };
                queued += 1;
                silent = false;
                w.read(whose);
                users |= whose == Whose::User || whose == Whose::Resume && w.user_before;
            }
        }
        // a turn with no message of its own may be the user's too: one push too many is fine, one of
        // theirs too few is not
        w.user_here = running && (users || silent);
        w.woken = false;
        w
    }

    /// Chat `sid` read `text`, saved as item `id`. `peer`: another Claude session sent it itself.
    /// Whether it was the user who wrote it.
    pub(crate) fn heard(&mut self, d: &Daemon, sid: Sid, id: &str, text: &str, peer: bool) -> bool {
        let task = || !self.begun && first_task(d, sid);
        let whose = match sent::is_ours(id) {
            true => own(text),
            false => whose(d, sid, text, peer, task),
        };
        self.read(whose);
        whose == Whose::User
    }

    fn read(&mut self, whose: Whose) {
        self.chore |= whose == Whose::Chore;
        self.spoken |= whose != Whose::Chore;
        self.begun |= !matches!(whose, Whose::Chore | Whose::Resume);
        match whose {
            Whose::User => (self.manager, self.user_here) = (false, true),
            Whose::Manager => self.manager = !self.user_here,
            Whose::Resume => self.user_here |= self.user_before,
            Whose::Other | Whose::Chore => {}
        }
    }

    /// The turn ended, `well` or with an error.
    pub(crate) fn turn_ended(&mut self, well: bool) {
        let chore = std::mem::take(&mut self.chore) && !self.spoken;
        self.spoken = false;
        self.chore_done = chore && well;
        if !chore {
            self.user_before = self.user_here;
        }
        // when no message of it is known, it is not known who began the turn
        self.woken = well && self.begun && !self.user_here;
        self.failed_others = !well && self.begun && !self.user_here;
        self.failed = !well;
        self.user_here = false;
        self.manager &= well;
    }

    /// Whether the manager waits, and the user hears of it from them.
    pub(crate) fn manager(&self) -> bool {
        self.manager
    }

    /// Whether the turn that ended only set something or compacted the chat: no news for anyone.
    pub(crate) fn chore_done(&self) -> bool {
        self.chore_done
    }

    /// Whether the turn that ended failed.
    pub(crate) fn failed(&self) -> bool {
        self.failed
    }

    /// Whether it failed at what others sent: a worker's manager is told.
    pub(crate) fn failed_others(&self) -> bool {
        self.failed_others
    }

    /// Whether the turn that ended, ended well and without the user in it.
    pub(crate) fn woken(&self) -> bool {
        self.woken
    }
}

/// The handle of the chat that sent `text` with `femmed send`.
fn sender(text: &str) -> Option<&str> {
    let named = text.strip_prefix("[from FEMME chat ")?;
    named.split([' ', ';', ']']).next()
}

/// Whether another chat sent `text`.
pub(crate) fn from_chat(text: &str) -> bool {
    sender(text).is_some()
}

/// Whether `text` is the user's own: neither another chat's nor a note of FEMME's.
pub(crate) fn users(text: &str) -> bool {
    !from_chat(text) && !text.starts_with("(FEMME:")
}

/// Whether `text` is a machine's: a background task's result, a note of FEMME's, or a compaction's
/// summary, which is no message.
fn is_note(text: &str) -> bool {
    let notes = [
        "<task-notification>",
        "(FEMME:",
        "This session is being continued",
    ];
    notes.iter().any(|n| text.starts_with(n))
}

/// Whether the saved message `i` can be the user's: no step of FEMME's own around a compaction
/// ([`sent::is_ours`]), no note and no other chat's. What [`Waiting`] goes by, for who reads the
/// messages later. The task another chat started this one with is not told by it.
pub(crate) fn may_be_users(i: &Item) -> bool {
    // the word that answers an offer has such an id too, and they typed it
    let own_step = sent::is_ours(&i.item_id) && !super::word::is_answer(i);
    !own_step && !from_chat(&i.preview) && !is_note(&i.preview)
}

/// Whether the message `i` is a step of FEMME's own around a compaction, and no work.
pub(crate) fn is_step(i: &Item) -> bool {
    sent::is_ours(&i.item_id) && !super::word::is_answer(i) && i.preview != RESUME
}

/// Chat `to` got `text`: when another chat sent it, that one's turn has told it something
/// ([`Daemon::wrote`]).
pub(crate) fn wrote(d: &Daemon, text: &str, to: Sid) {
    if let Some(handle) = sender(text) {
        let mut wrote = d.wrote.lock().unwrap();
        wrote.entry(handle.to_owned()).or_default().push(to);
    }
}

/// Whether worker `sid` sent one of its managers something in its last turn.
pub(crate) fn told_manager(d: &Daemon, sid: Sid) -> bool {
    let Ok(s) = d.session(sid) else { return false };
    let to = d.wrote.lock().unwrap().get(&s.handle).cloned();
    let managers = managers(d, sid);
    to.is_some_and(|to| to.iter().any(|t| managers.contains(t)))
}

/// Tells the managers of worker `sid` that its turn failed with `why`, which it cannot do itself: whether
/// one of them has it.
pub(crate) async fn tell_failed(d: &Daemon, sid: Sid, why: &str) -> bool {
    let Ok(s) = d.session(sid) else { return false };
    let name = s.label.as_deref().unwrap_or("a worker");
    let why: String = why.chars().take(WHY_MAX).collect();
    let text = format!(
        "(FEMME: your worker {name} ({}) could not go on: {why}. What it was sent last is not done. \
         You are told this once, until a turn of it ends well.)",
        s.handle
    );
    let mut told = false;
    for boss in managers(d, sid) {
        // One that waits for an account itself would read it too late. One that says no time and is not
        // out has messages in front of this at most.
        let waits = d.waits_for_account(boss).await;
        if waits.is_none_or(|until| until.is_empty()) && !d.codex_accounts.is_out(boss) {
            told |= super::rounds::send(d, boss, &text, &[], None, None)
                .await
                .is_ok();
        }
        if told {
            break;
        }
    }
    told
}

/// Whether `text` is a lead's closing report of a job (the briefs ask for this start).
pub(crate) fn closes(text: &str) -> bool {
    text.trim_start().starts_with("DONE:")
}

/// What the message `text` is that FEMME wrote around a compaction.
fn own(text: &str) -> Whose {
    match text == RESUME {
        true => Whose::Resume,
        false => Whose::Chore,
    }
}

/// The ids of FEMME's steps around a compaction from before they had a mark ([`sent::is_ours`]).
/// The user can type each of them, so they are known only by standing one right after the other.
fn unmarked_steps<'a>(items: &[&'a Item]) -> Vec<&'a str> {
    let messages: Vec<&Item> = items
        .iter()
        .copied()
        .filter(|i| i.kind != ItemKind::TurnEnd)
        .collect();
    let mut steps = Vec::new();
    for (n, w) in messages.windows(3).enumerate() {
        let compacts = w[1].preview.split_whitespace().next() == Some("/compact");
        let old = !w.iter().any(|i| sent::is_ours(&i.item_id));
        if old && w[0].preview == COMPACT_EFFORT && compacts && w[2].preview.starts_with("/effort ")
        {
            let goes_on = messages.get(n + 3).filter(|i| i.preview == RESUME);
            steps.extend(w.iter().chain(goes_on).map(|i| i.item_id.as_str()));
        }
    }
    steps
}

/// Whose the message `text` is that chat `sid` reads; `task`: it may be the task another chat
/// started it with. Only a worker's messages can be its manager's: a seat's chat is where the user
/// gets the news.
fn whose(d: &Daemon, sid: Sid, text: &str, peer: bool, task: impl FnOnce() -> bool) -> Whose {
    // the user pressed a button, and the turn answers what they had said
    if text.starts_with(STAYS) {
        return Whose::User;
    }
    if text == RESUME_PROMPT {
        return Whose::Resume;
    }
    if peer || is_note(text) {
        return Whose::Other;
    }
    let sender = sender(text);
    if sender.is_none() && !task() {
        return Whose::User;
    }
    let managers = managers(d, sid);
    let handle = |s: &Sid| d.session(*s).ok().map(|s| s.handle);
    match sender {
        // started by a chat: that chat's task is the work, and the user hears from the manager
        None if managers.is_empty() => Whose::User,
        None => Whose::Manager,
        Some(from) if managers.iter().filter_map(handle).any(|m| m == from) => Whose::Manager,
        Some(_) => Whose::Other,
    }
}

/// Whether the message chat `sid` reads now is the task it was started with by another chat: no
/// turn of it has ended yet.
fn first_task(d: &Daemon, sid: Sid) -> bool {
    let started = d.session(sid).is_ok_and(|s| s.parent.is_some());
    let page = |c: &_| femme_store::items::page_items(c, sid, None, 200);
    started
        && d.store
            .read(page)
            .is_ok_and(|p| p.iter().all(|i| i.kind != ItemKind::TurnEnd))
}

/// Whether chat `sid` is a manager's own or a worker that has a manager.
pub(crate) fn in_org(d: &Daemon, sid: Sid) -> bool {
    d.org.read(|st| st.seat_of(sid).is_some()) || !managers(d, sid).is_empty()
}

/// The manager chats that worker `sid` belongs to: none for a manager's own chat, a
/// chat that is nobody's, and one whose manager has no chat yet.
fn managers(d: &Daemon, sid: Sid) -> Vec<Sid> {
    let parent = |s: Sid| d.session(s).ok().and_then(|s| s.parent);
    let seats = |st: &State| -> Vec<Sid> {
        if st.seat_of(sid).is_some() {
            return Vec::new();
        }
        let person = st.person_of(sid, parent).and_then(|p| st.person(p));
        person.map_or(Vec::new(), |p| {
            p.seats.iter().filter_map(|s| s.sid).collect()
        })
    };
    let there = |s: &Sid| d.session(*s).is_ok();
    d.org.read(seats).into_iter().filter(there).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(turns: &[&[Whose]]) -> bool {
        let mut w = Waiting::default();
        for (n, turn) in turns.iter().enumerate() {
            if n > 0 {
                w.turn_ended(true);
            }
            turn.iter().for_each(|f| w.read(*f));
        }
        w.manager()
    }

    #[test]
    fn the_one_who_gave_the_work_waits_for_it() {
        use Whose::*;
        assert!(!after(&[]), "nothing known: the user");
        assert!(after(&[&[Manager]]));
        assert!(!after(&[&[User]]));
        assert!(!after(&[&[Manager], &[User]]), "the user came to it");
        assert!(after(&[&[User], &[Manager]]), "then the manager did");
    }

    /// A manager hears of what its worker failed at, unless the user was in it: they see it.
    #[test]
    fn a_failure_is_the_others_unless_the_user_was_in_the_turn() {
        use Whose::*;
        let mut w = Waiting::default();
        let mut fails = |whose, well| {
            w.read(whose);
            w.turn_ended(well);
            (w.failed(), w.failed_others())
        };
        assert_eq!(fails(Manager, false), (true, true));
        assert_eq!(fails(Other, false), (true, true));
        assert_eq!(fails(User, false), (true, false));
        assert_eq!(fails(Other, true), (false, false));
    }

    #[test]
    fn another_chats_word_or_a_background_result_changes_nothing() {
        use Whose::*;
        assert!(after(&[&[Manager], &[Other]]));
        assert!(
            !after(&[&[User], &[Other]]),
            "the answer the user's work needed"
        );
    }

    #[test]
    fn the_user_in_a_turn_still_waits_when_the_manager_joins_it() {
        use Whose::*;
        assert!(!after(&[&[User, Manager]]));
        assert!(!after(&[&[Manager, User]]));
        assert!(
            after(&[&[User, Manager], &[Manager]]),
            "the next turn is the manager's"
        );
    }

    #[test]
    fn a_compaction_changes_neither_whose_the_work_is_nor_whose_the_turn() {
        use Whose::*;
        for (from, woken) in [(User, false), (Manager, true), (Other, true)] {
            let mut w = Waiting::default();
            w.read(from);
            w.turn_ended(true);
            let manager = w.manager();
            for _ in 0..3 {
                w.read(Chore);
                w.turn_ended(true);
                assert!(w.chore_done(), "a step of its own");
            }
            w.read(Resume);
            w.turn_ended(true);
            assert!(!w.chore_done());
            assert_eq!((w.manager(), w.woken()), (manager, woken), "{from:?}");
        }
        // a command that is read beside a message, or fails, is not all there was
        let mut w = Waiting::default();
        w.read(Chore);
        w.read(User);
        w.turn_ended(true);
        assert!(!w.chore_done());
        w.read(Chore);
        w.turn_ended(false);
        assert!(!w.chore_done());
    }

    #[test]
    fn a_turn_that_failed_is_the_users_to_hear_of() {
        let mut w = Waiting::default();
        w.read(Whose::Manager);
        w.turn_ended(false);
        assert!(!w.manager());
        assert!(!w.woken());
    }

    #[test]
    fn a_turn_without_the_user_is_a_woken_one() {
        use Whose::*;
        let mut w = Waiting::default();
        w.turn_ended(true);
        assert!(!w.woken(), "nothing is known of it");
        for (turn, woken) in [
            (&[Other][..], true),
            (&[Manager], true),
            (&[], true),
            (&[User], false),
            (&[Other, User], false),
            (&[Other], true),
        ] {
            turn.iter().for_each(|f| w.read(*f));
            w.turn_ended(true);
            assert_eq!(w.woken(), woken, "{turn:?}");
        }
    }
}
