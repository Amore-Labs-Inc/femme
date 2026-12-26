//! The id a message goes under. The daemon may take a message though its answer does not come in
//! time (a chat that has to start first, a link that drops): sent again as it is, it goes under
//! the same id, and the daemon takes it once.
//!
//! Which it is, a second try or the same words anew ("yes"), the box says: a second try is the
//! failed message left there as it was. Under the old id the daemon would take new words for the old
//! ones, and the lead would never get them.
//!
//! Once the message shows among what was said it was sent, and the box it came from hears of it
//! ([`NotSent::came`]): words that stood there under an error would be sent a second time.

use std::collections::{HashMap, HashSet};

use femme_client::RequestError;
use femme_proto::OpId;
use serde_json::Value;
use tokio::sync::oneshot;

use super::model::Org;

/// How many of the newest messages that got a yes are remembered.
const ANSWERED: usize = 20;

/// A message on its way.
#[derive(Clone, Debug, PartialEq)]
pub struct Sent {
    pub body: Value,
    pub id: String,
    /// The talks and rounds that were there before it was first sent; `None` when there was no
    /// org to look at, so nothing can be said to be new.
    before: Option<HashSet<String>>,
}

/// A message that got no yes.
#[derive(Debug)]
pub struct NotSent {
    /// What was wrong, in words for the user.
    pub why: String,
    /// Hears when the message shows after all; ends without a word when nobody looks for it any
    /// more.
    pub came: oneshot::Receiver<()>,
}

/// The message [`Unsure`] looks for.
#[derive(Debug)]
struct Lost {
    sent: Sent,
    tell: oneshot::Sender<()>,
}

#[derive(Debug, Default)]
pub struct Unsure {
    /// The last message of each person's box that got no yes.
    last: HashMap<String, Lost>,
    /// The talks and rounds of messages that did get one, oldest first: they may show later.
    answered: Vec<String>,
}

impl Unsure {
    /// `body` as it goes out: under a new id, unless it is a second try (`again`) of the message
    /// that got no yes.
    pub fn send(&mut self, body: Value, again: bool, org: Option<&Org>) -> Sent {
        match self.last.remove(person(&body)) {
            Some(l) if again && l.sent.body == body => l.sent,
            _ => Sent {
                before: org.map(|o| all(o, &body).map(|e| e.0).collect()),
                id: OpId::new().to_string(),
                body,
            },
        }
    }

    /// The daemon said yes to a message, with the talk or the round it made of it.
    pub fn yes(&mut self, answer: &Value) {
        let made = answer["talk"].as_str().or(answer["round"].as_str());
        self.answered.extend(made.map(str::to_owned));
        let over = self.answered.len().saturating_sub(ANSWERED);
        self.answered.drain(..over);
    }

    /// `sent` got no yes, because of `why`. `None` when it shows in `org` all the same: then the
    /// daemon has it, and it was sent.
    pub fn no(&mut self, sent: Sent, why: String, org: Option<&Org>) -> Option<NotSent> {
        if org.is_some_and(|o| self.shows(&sent, o)) {
            return None;
        }
        let (tell, came) = oneshot::channel();
        let of = person(&sent.body).to_owned();
        self.last.insert(of, Lost { sent, tell });
        let why = plain(why);
        Some(NotSent { why, came })
    }

    /// Forgets the message that got no yes once it shows in `org`, and tells its box.
    pub fn look(&mut self, org: &Org) {
        let shown = |(of, l): (&String, &Lost)| self.shows(&l.sent, org).then(|| of.clone());
        let shown: Vec<String> = self.last.iter().filter_map(shown).collect();
        for lost in shown.iter().filter_map(|of| self.last.remove(of)) {
            lost.tell.send(()).ok();
        }
    }

    fn shows(&self, sent: &Sent, org: &Org) -> bool {
        let said = sent.body["text"].as_str().unwrap_or_default().trim();
        let Some(before) = &sent.before else {
            return false;
        };
        let new = |id: &String| !before.contains(id) && !self.answered.contains(id);
        let same = |text: &str| {
            // the daemon puts the paths of files on its own disk under the words
            let rest = text.strip_prefix(said);
            rest.is_some_and(|r| r.is_empty() || r.starts_with("\n\nAttached: "))
        };
        all(org, &sent.body).any(|(id, text)| new(&id) && same(text))
    }
}

/// What is known of a message no answer came to in time. The box adds what is safe to do while that
/// is so ([`crate::composer`]'s draft), for a pair of leads and for any other chat.
pub(crate) const UNANSWERED: &str = "No answer yet, it may have arrived.";

/// `why` in words for the user. A refusal says itself what is wrong. No answer in time says
/// nothing about the message.
pub(crate) fn plain(why: String) -> String {
    if why == RequestError::Timeout.to_string() {
        return UNANSWERED.to_owned();
    }
    why
}

/// A chat that takes no message now, for which the daemon has only a code.
const NOT_NOW: &str =
    "The chat takes no message right now: it is starting or switching, or waits for your answer to a question.";

/// The daemon's refusal in its words: the code before them is for programs.
pub(crate) fn refused(why: &RequestError) -> String {
    match why {
        RequestError::Server { msg, .. } if msg == "agent_not_ready" => NOT_NOW.to_owned(),
        RequestError::Server { msg, .. } => msg.clone(),
        why => why.to_string(),
    }
}

/// Whose box `body` comes from.
fn person(body: &Value) -> &str {
    body["person"].as_str().unwrap_or_default()
}

/// What was said where `body` goes, to one lead alone or in rounds: ids and words.
fn all<'a>(org: &'a Org, body: &Value) -> impl Iterator<Item = (String, &'a str)> {
    let person = person(body);
    let to = body["to"].as_str().unwrap_or_default().to_owned();
    let talks = org.talks.get(person).into_iter().flatten();
    let talks = talks.filter(move |t| t.asked() && t.seat == to);
    // only a lead's own key stands in a talk, so for a round there is none
    let alone = org.person(person).zip(body["to"].as_str());
    let alone = alone.is_some_and(|(p, to)| p.seats.iter().any(|s| s.key == to));
    let rounds = org.rounds_of(person).iter().filter(move |_| !alone);
    let talks = talks.map(|t| (t.id.clone(), t.text.as_str()));
    talks.chain(rounds.map(|r| (r.id.clone(), r.text.as_str())))
}

#[cfg(test)]
mod tests {
    use femme_proto::rpc::ErrCode;
    use serde_json::json;

    use super::*;

    /// An org with talks (id, lead, words) and rounds (id, words).
    fn org(talks: &[(&str, &str, &str)], rounds: &[(&str, &str)]) -> Org {
        let talk = |t: &(&str, &str, &str)| json!({ "id": t.0, "seat": t.1, "text": t.2 });
        let round = |r: &(&str, &str)| json!({ "id": r.0, "person": "femme", "text": r.1 });
        serde_json::from_value(json!({
            "rev": 1,
            "people": [{ "id": "femme", "seats": [{ "key": "opus" }, { "key": "astra" }] }],
            "talks": { "femme": talks.iter().map(talk).collect::<Vec<_>>() },
            "rounds": { "femme": rounds.iter().map(round).collect::<Vec<_>>() },
        }))
        .unwrap()
    }

    fn said(to: &str, text: &str) -> Value {
        json!({ "person": "femme", "to": to, "text": text, "files": [] })
    }

    #[test]
    fn a_refusal_shows_no_code() {
        let of = |code, msg: &str| {
            let msg = msg.to_owned();
            refused(&RequestError::Server { code, msg })
        };
        let words = "the chat did not start, so it did not get this message.";
        assert_eq!(of(ErrCode::Internal, words), words);
        assert_eq!(of(ErrCode::Bad, "a: b"), "a: b");
        assert_eq!(of(ErrCode::Busy, "agent_not_ready"), NOT_NOW);
        assert_eq!(plain(refused(&RequestError::Timeout)), UNANSWERED);
    }

    /// Whether `sent` counts as not sent when its answer fails.
    fn no(u: &mut Unsure, sent: &Sent, org: &Org) -> bool {
        u.no(sent.clone(), "no answer".into(), Some(org)).is_some()
    }

    #[test]
    fn a_second_try_keeps_its_id_and_the_same_words_anew_do_not() {
        let (mut u, o) = (Unsure::default(), org(&[], &[]));
        let green = said("opus", "paint it green");
        let first = u.send(green.clone(), false, Some(&o));
        assert!(no(&mut u, &first, &o));
        u.look(&o);
        let again = u.send(green.clone(), true, Some(&o));
        assert_eq!(again.id, first.id);

        assert!(no(&mut u, &again, &o));
        assert_ne!(u.send(green.clone(), false, Some(&o)).id, first.id, "anew");
        assert_ne!(u.send(green.clone(), true, Some(&o)).id, first.id, "gone");

        assert!(no(&mut u, &first, &o));
        let other = u.send(said("astra", "paint it green"), true, Some(&o));
        assert_ne!(other.id, first.id, "to the other lead");
    }

    #[test]
    fn only_a_new_message_to_the_same_one_in_the_same_words_counts() {
        let mut u = Unsure::default();
        let before = org(&[("t1", "opus", "go on")], &[("r1", "go on")]);
        let sent = u.send(said("opus", " go on\n"), false, Some(&before));
        assert!(no(&mut u, &sent, &before), "said before");
        for (id, seat, text) in [("t2", "astra", "go on"), ("t2", "opus", "go on with it")] {
            let o = org(&[("t1", "opus", "go on"), (id, seat, text)], &[]);
            assert!(no(&mut u, &sent, &o), "{seat}: {text}");
        }
        let round = org(&[("t1", "opus", "go on")], &[("r2", "go on")]);
        assert!(no(&mut u, &sent, &round), "a round is no talk");
        let there = org(&[("t2", "opus", "go on\n\nAttached: /tmp/a.png")], &[]);
        assert!(!no(&mut u, &sent, &there));

        let sent = u.send(said("fight", "go on"), false, Some(&before));
        assert!(no(&mut u, &sent, &there), "a talk is no round");
        assert!(!no(&mut u, &sent, &round));
    }

    #[test]
    fn the_box_hears_when_the_message_shows_after_its_error() {
        let (mut u, none) = (Unsure::default(), org(&[], &[]));
        let there = org(&[("t1", "opus", "go on")], &[]);
        let sent = u.send(said("opus", "go on"), false, Some(&none));
        let mut lost = u.no(sent, "no answer".into(), Some(&none)).unwrap();
        u.look(&none);
        assert!(lost.came.try_recv().is_err(), "nothing to say yet");
        u.look(&there);
        assert_eq!(lost.came.try_recv(), Ok(()));

        // sent again before it showed: the first try has nothing more to hear
        let sent = u.send(said("opus", "yes"), false, Some(&there));
        let mut first = u.no(sent, "no answer".into(), Some(&there)).unwrap();
        u.send(said("opus", "yes"), true, Some(&there));
        let closed = oneshot::error::TryRecvError::Closed;
        assert_eq!(first.came.try_recv(), Err(closed));
    }

    #[test]
    fn a_message_to_somebody_else_leaves_the_second_try_what_it_is() {
        let (mut u, o) = (Unsure::default(), org(&[], &[]));
        let first = u.send(said("opus", "yes"), false, Some(&o));
        let mut lost = u.no(first.clone(), "no answer".into(), Some(&o)).unwrap();
        let other = json!({ "person": "inference", "to": "neon", "text": "hello" });
        let sent = u.send(other.clone(), false, Some(&o));
        assert!(no(&mut u, &sent, &o));
        assert_eq!(u.send(other, true, Some(&o)).id, sent.id);
        u.look(&org(&[("t1", "opus", "yes")], &[]));
        assert_eq!(lost.came.try_recv(), Ok(()), "still looked for");

        assert!(no(&mut u, &first, &o));
        assert!(no(&mut u, &sent, &o));
        assert_eq!(u.send(said("opus", "yes"), true, Some(&o)).id, first.id);
    }

    #[test]
    fn without_an_org_at_the_send_nothing_counts_as_the_message() {
        let mut u = Unsure::default();
        let old = org(&[("t1", "opus", "go on")], &[]);
        let sent = u.send(said("opus", "go on"), false, None);
        let mut lost = u.no(sent, "no answer".into(), Some(&old)).unwrap();
        u.look(&old);
        assert!(lost.came.try_recv().is_err());
    }

    #[test]
    fn only_a_message_nobody_answered_may_have_arrived() {
        let (mut u, o) = (Unsure::default(), org(&[], &[]));
        let mut why = |e: &str| {
            let sent = u.send(said("opus", "yes"), false, Some(&o));
            u.no(sent, e.to_owned(), Some(&o)).unwrap().why
        };
        // what is safe to do is the box's to say: it knows whether the words still stand
        let late = why(&RequestError::Timeout.to_string());
        assert_eq!(late, UNANSWERED);
        assert!(late.contains("may have arrived"), "{late}");
        assert_eq!(
            why("opus: nobody on that side"),
            "opus: nobody on that side"
        );
    }

    #[test]
    fn a_message_that_got_its_yes_is_not_taken_for_the_next_one() {
        let (mut u, none) = (Unsure::default(), org(&[], &[]));
        let first = u.send(said("opus", "go on"), false, Some(&none));
        u.yes(&json!({ "talk": "t1" }));
        // said again before the first one shows, and this one gets no answer
        let second = u.send(said("opus", "go on"), false, Some(&none));
        assert_ne!(second.id, first.id);
        let one = org(&[("t1", "opus", "go on")], &[]);
        assert!(no(&mut u, &second, &one), "that is the first one");
        assert_eq!(
            u.send(said("opus", "go on"), true, Some(&one)).id,
            second.id
        );
    }
}
