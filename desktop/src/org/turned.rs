//! The switch of a pair as the user last moved it, until the daemon's answers show it too: one
//! that was asked for before the click still says where the switch stood then, and a message goes
//! to whom the switch shows.

use std::collections::BTreeMap;

use super::model::Org;

/// The switches on their way, by person.
#[derive(Debug, Default)]
pub struct Turned(BTreeMap<String, Turn>);

#[derive(Debug)]
struct Turn {
    to: String,
    /// The daemon's answers show it from this state of the org on; `None` until it said so.
    from: Option<u64>,
}

impl Turned {
    /// The user moved `person`'s switch to `to`.
    pub fn moved(&mut self, person: &str, to: &str) {
        let to = to.to_owned();
        self.0.insert(person.to_owned(), Turn { to, from: None });
    }

    /// The daemon took it, as the state `rev`; an older daemon does not say which.
    pub fn taken(&mut self, person: &str, to: &str, rev: Option<u64>) {
        let Some(t) = self.0.get_mut(person).filter(|t| t.to == to) else {
            return; // moved again since
        };
        match rev {
            Some(_) => t.from = rev,
            None => self.forget(person, to),
        }
    }

    /// The daemon did not take it.
    pub fn forget(&mut self, person: &str, to: &str) {
        if self.0.get(person).is_some_and(|t| t.to == to) {
            self.0.remove(person);
        }
    }

    /// Puts the switches still on their way into an answer that follows the state `last`.
    pub fn show(&mut self, org: &mut Org, last: u64) {
        if org.rev < last {
            self.0.clear(); // another daemon's count
        }
        self.0.retain(|id, t| {
            if t.from.is_some_and(|rev| org.rev >= rev) {
                return false;
            }
            if let Some(p) = org.person_mut(id) {
                p.to.clone_from(&t.to);
            }
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(rev: u64, to: &str) -> Org {
        let people = serde_json::json!([{ "id": "femme", "to": to }]);
        serde_json::from_value(serde_json::json!({ "rev": rev, "people": people })).unwrap()
    }

    /// Where the switch stands once an answer is taken in.
    fn shown(t: &mut Turned, rev: u64, to: &str) -> String {
        let mut org = answer(rev, to);
        t.show(&mut org, 4);
        org.people[0].to.clone()
    }

    #[test]
    fn an_answer_from_before_the_click_does_not_move_the_switch_back() {
        let mut t = Turned::default();
        t.moved("femme", "opus");
        assert_eq!(shown(&mut t, 5, "astra"), "opus", "not taken yet");
        t.taken("femme", "opus", Some(7));
        assert_eq!(shown(&mut t, 6, "astra"), "opus", "asked for before");
        assert_eq!(shown(&mut t, 7, "opus"), "opus");
        // a run moved it since: the daemon has the last word again
        assert_eq!(shown(&mut t, 8, "astra"), "astra");
    }

    #[test]
    fn the_newest_of_two_quick_clicks_counts() {
        let mut t = Turned::default();
        t.moved("femme", "opus");
        t.moved("femme", "fight");
        t.taken("femme", "opus", Some(6));
        assert_eq!(shown(&mut t, 6, "opus"), "fight");
        t.taken("femme", "fight", Some(7));
        assert_eq!(shown(&mut t, 7, "fight"), "fight");
        assert_eq!(shown(&mut t, 8, "astra"), "astra");
    }

    #[test]
    fn nothing_is_held_after_a_refusal_an_older_daemon_or_a_new_count() {
        let mut t = Turned::default();
        t.moved("femme", "opus");
        t.forget("femme", "opus");
        assert_eq!(shown(&mut t, 5, "astra"), "astra");
        t.moved("femme", "opus");
        t.taken("femme", "opus", None);
        assert_eq!(shown(&mut t, 5, "astra"), "astra");
        t.moved("femme", "opus");
        t.taken("femme", "opus", Some(900));
        assert_eq!(shown(&mut t, 1, "astra"), "astra");
    }
}
