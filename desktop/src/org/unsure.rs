//! The id a message goes under. The daemon may take a message though its answer does not come in
//! time (a chat that has to start first, a link that drops): sent again as it is, it goes under
//! the same id, and the daemon takes it once.
//!
//! The id is kept only while nobody knows. Once the message shows among what was said it was sent,
//! and the box it came from hears of it ([`NotSent::came`]): words that stood there under an error
//! would be sent a second time. After [`KEPT`] the same words are far more likely a new message ("go on"):
//! under the old id the daemon would take them for the old one, and the lead would never get them.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use femme_proto::OpId;
use serde_json::Value;
use tokio::sync::oneshot;

use super::model::Org;

/// How long after no answer the same words still count as the same message.
const KEPT: Duration = Duration::from_secs(120);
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
    /// Those that were there when it was last sent.
    there: HashSet<String>,
}

/// A message that got no yes.
#[derive(Debug)]
pub struct NotSent {
    pub why: String,
    /// Hears when the message shows after all; ends without a word when nobody looks for it any
    /// more.
    pub came: oneshot::Receiver<()>,
}

/// The message [`Unsure`] looks for.
#[derive(Debug)]
struct Lost {
    sent: Sent,
    since: Instant,
    why: String,
    tell: oneshot::Sender<()>,
}

#[derive(Debug, Default)]
pub struct Unsure {
    /// The last message that got no yes.
    last: Option<Lost>,
    /// The talks and rounds of messages that did get one, oldest first: they may show later.
    answered: Vec<String>,
}

impl Unsure {
    /// `body` as it goes out: under a new id, unless it is the message that got no yes.
    pub fn send(&mut self, body: Value, org: Option<&Org>, now: Instant) -> Sent {
        let there = org.map(|o| all(o, &body).map(|e| e.0).collect::<HashSet<_>>());
        match self.last.take() {
            Some(l) if l.sent.body == body && now < l.since + KEPT => Sent {
                there: there.unwrap_or_default(),
                ..l.sent
            },
            _ => Sent {
                before: there.clone(),
                there: there.unwrap_or_default(),
                id: OpId::new().to_string(),
                body,
            },
        }
    }

    /// The daemon said yes to `sent`, with the talk or the round it made of it. False when that
    /// one was on show already as the user sent this: the daemon took it for the older one, and
    /// the lead does not get it.
    #[must_use]
    pub fn yes(&mut self, sent: &Sent, answer: &Value) -> bool {
        let made = answer["talk"].as_str().or(answer["round"].as_str());
        if made.is_some_and(|m| sent.there.contains(m)) {
            return false;
        }
        self.answered.extend(made.map(str::to_owned));
        let over = self.answered.len().saturating_sub(ANSWERED);
        self.answered.drain(..over);
        true
    }

    /// `sent` got no yes, because of `why`. `None` when it shows in `org` all the same: then the
    /// daemon has it, and it was sent.
    pub fn no(
        &mut self,
        sent: Sent,
        why: String,
        org: Option<&Org>,
        now: Instant,
    ) -> Option<NotSent> {
        if org.is_some_and(|o| self.shows(&sent, o)) {
            return None;
        }
        let (tell, came) = oneshot::channel();
        self.last = Some(Lost {
            sent,
            since: now,
            why: why.clone(),
            tell,
        });
        Some(NotSent { why, came })
    }

    /// Forgets the message that got no yes once it shows in `org`, and tells its box. Answers what
    /// had been said to be wrong with it.
    pub fn look(&mut self, org: &Org) -> Option<String> {
        let shows = self.last.as_ref().is_some_and(|l| self.shows(&l.sent, org));
        let lost = self.last.take_if(|_| shows)?;
        lost.tell.send(()).ok();
        Some(lost.why)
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

/// What was said where `body` goes, to one lead alone or in rounds: ids and words.
fn all<'a>(org: &'a Org, body: &Value) -> impl Iterator<Item = (String, &'a str)> {
    let person = body["person"].as_str().unwrap_or_default();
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

    /// Whether `sent` counts as not sent when its answer fails.
    fn no(u: &mut Unsure, sent: &Sent, org: Option<&Org>, now: Instant) -> bool {
        u.no(sent.clone(), "no answer".into(), org, now).is_some()
    }

    #[test]
    fn a_message_sent_again_after_no_answer_keeps_its_id() {
        let (mut u, o, now) = (Unsure::default(), org(&[], &[]), Instant::now());
        let green = said("opus", "paint it green");
        let first = u.send(green.clone(), Some(&o), now);
        assert!(no(&mut u, &first, Some(&o), now));
        u.look(&o);
        assert_eq!(u.send(green.clone(), Some(&o), now).id, first.id);
        // it was taken: the same words are a new message now
        assert_ne!(u.send(green.clone(), Some(&o), now).id, first.id);

        assert!(no(&mut u, &first, Some(&o), now));
        let other = u.send(said("astra", "paint it green"), Some(&o), now);
        assert_ne!(other.id, first.id, "to the other lead");
        assert_ne!(u.send(green, Some(&o), now).id, first.id);
    }

    #[test]
    fn the_same_words_are_a_new_message_once_the_first_one_shows() {
        let (mut u, now) = (Unsure::default(), Instant::now());
        // the same was said before: that one does not count
        let before = org(&[("t1", "opus", "go on")], &[]);
        let first = u.send(said("opus", "go on"), Some(&before), now);
        assert!(no(&mut u, &first, Some(&before), now));
        u.look(&before);
        let to_astra = org(&[("t1", "opus", "go on"), ("t2", "astra", "go on")], &[]);
        u.look(&to_astra);
        let again = u.send(said("opus", "go on"), Some(&before), now);
        assert_eq!(again.id, first.id, "nothing new to this lead");

        assert!(no(&mut u, &again, Some(&before), now));
        let there = org(&[("t1", "opus", "go on"), ("t3", "opus", "go on")], &[]);
        u.look(&there);
        assert_ne!(
            u.send(said("opus", "go on"), Some(&there), now).id,
            first.id
        );
    }

    #[test]
    fn the_box_hears_when_the_message_shows_after_its_error() {
        let (mut u, now, none) = (Unsure::default(), Instant::now(), org(&[], &[]));
        let there = org(&[("t1", "opus", "go on")], &[]);
        let sent = u.send(said("opus", "go on"), Some(&none), now);
        let mut lost = u.no(sent, "no answer".into(), Some(&none), now).unwrap();
        assert_eq!(u.look(&none), None);
        assert!(lost.came.try_recv().is_err(), "nothing to say yet");
        assert_eq!(u.look(&there).as_deref(), Some("no answer"));
        assert_eq!(lost.came.try_recv(), Ok(()));
        assert_eq!(u.look(&there), None, "once");

        // sent again before it showed: the first try has nothing more to hear
        let sent = u.send(said("opus", "yes"), Some(&there), now);
        let mut first = u.no(sent, "no answer".into(), Some(&there), now).unwrap();
        let again = u.send(said("opus", "yes"), Some(&there), now);
        assert_eq!(
            first.came.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        );
        assert!(u.yes(&again, &json!({ "talk": "t2" })));
    }

    #[test]
    fn without_an_org_at_the_send_nothing_counts_as_the_message() {
        let (mut u, now) = (Unsure::default(), Instant::now());
        let old = org(&[("t1", "opus", "go on")], &[]);
        let sent = u.send(said("opus", "go on"), None, now);
        assert!(no(&mut u, &sent, Some(&old), now));
        assert_eq!(u.look(&old), None);
    }

    #[test]
    fn a_message_that_shows_when_its_answer_fails_was_sent() {
        let (mut u, now) = (Unsure::default(), Instant::now());
        let first = u.send(said("opus", " go on\n"), Some(&org(&[], &[])), now);
        let there = org(&[("t1", "opus", "go on\n\nAttached: /tmp/a.png")], &[]);
        assert!(!no(&mut u, &first, Some(&there), now));

        let longer = org(&[("t2", "opus", "go on with it")], &[]);
        let next = u.send(said("opus", "go on"), Some(&org(&[], &[])), now);
        assert!(no(&mut u, &next, Some(&longer), now), "other words");
    }

    #[test]
    fn a_round_is_found_among_the_rounds() {
        let (mut u, now, none) = (Unsure::default(), Instant::now(), org(&[], &[]));
        let first = u.send(said("fight", "go on"), Some(&none), now);
        assert!(no(
            &mut u,
            &first,
            Some(&org(&[("t1", "opus", "go on")], &[])),
            now
        ));
        let again = u.send(said("fight", "go on"), Some(&none), now);
        assert_eq!(again.id, first.id);
        assert!(!no(
            &mut u,
            &again,
            Some(&org(&[], &[("r1", "go on")])),
            now
        ));

        let alone = u.send(said("opus", "go on"), Some(&none), now);
        assert!(
            no(&mut u, &alone, Some(&org(&[], &[("r2", "go on")])), now),
            "a round is no talk"
        );
    }

    #[test]
    fn a_message_that_got_its_yes_is_not_taken_for_the_next_one() {
        let (mut u, now, none) = (Unsure::default(), Instant::now(), org(&[], &[]));
        let first = u.send(said("opus", "go on"), Some(&none), now);
        assert!(u.yes(&first, &json!({ "talk": "t1" })));
        // said again before the first one shows, and this one gets no answer
        let second = u.send(said("opus", "go on"), Some(&none), now);
        assert_ne!(second.id, first.id);
        let one = org(&[("t1", "opus", "go on")], &[]);
        assert!(
            no(&mut u, &second, Some(&one), now),
            "that is the first one"
        );
        assert_eq!(u.send(said("opus", "go on"), Some(&one), now).id, second.id);
    }

    #[test]
    fn a_yes_that_names_an_older_message_on_show_is_none() {
        let (mut u, now, none) = (Unsure::default(), Instant::now(), org(&[], &[]));
        let first = u.send(said("opus", "go on"), Some(&none), now);
        assert!(no(&mut u, &first, Some(&none), now));
        // it shows, but in other words than were sent, so it is not known for the same one
        let there = org(&[("t1", "opus", "Go on.")], &[]);
        u.look(&there);
        let again = u.send(said("opus", "go on"), Some(&there), now);
        assert_eq!(again.id, first.id);
        assert!(!u.yes(&again, &json!({ "talk": "t1" })), "taken before");
        let anew = u.send(said("opus", "go on"), Some(&there), now);
        assert_ne!(anew.id, first.id);
        assert!(u.yes(&anew, &json!({ "talk": "t2" })));

        // sent again before anything shows: the daemon has it once, and that is this one
        let first = u.send(said("opus", "yes"), Some(&there), now);
        assert!(no(&mut u, &first, Some(&there), now));
        let again = u.send(said("opus", "yes"), Some(&there), now);
        assert!(u.yes(&again, &json!({ "talk": "t3" })));
    }

    #[test]
    fn after_two_minutes_the_same_words_are_a_new_message() {
        let (mut u, now) = (Unsure::default(), Instant::now());
        // a person with one chat: nothing of what is said to it shows here
        let yes = json!({ "person": "exposure", "text": "yes", "files": [] });
        let first = u.send(yes.clone(), None, now);
        assert!(no(&mut u, &first, None, now));
        let soon = u.send(yes.clone(), None, now + KEPT - Duration::from_secs(1));
        assert_eq!(soon.id, first.id);
        assert!(no(&mut u, &soon, None, now));
        assert_ne!(u.send(yes, None, now + KEPT).id, first.id);
    }
}
