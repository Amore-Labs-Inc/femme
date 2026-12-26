//! The switch of a pair as the user last moved it, until the daemon's answers show it too: one
//! that was asked for before the click still says where the switch stood then, and a message goes
//! to whom the switch shows.

use std::collections::BTreeMap;

use super::model::Org;

/// The switches on their way, by person.
#[derive(Debug, Default)]
pub struct Turned {
    on: BTreeMap<String, Turn>,
    clicks: u64,
}

#[derive(Debug)]
struct Turn {
    /// Which click it was: the same side may be clicked again while the first is on its way.
    click: u64,
    to: String,
    /// The daemon's answers show it from this state of the org on; `None` until it said so.
    from: Option<u64>,
}

impl Turned {
    /// The user moved `person`'s switch to `to`; the click's number.
    pub fn moved(&mut self, person: &str, to: &str) -> u64 {
        self.clicks += 1;
        let (click, to) = (self.clicks, to.to_owned());
        let turn = Turn {
            click,
            to,
            from: None,
        };
        self.on.insert(person.to_owned(), turn);
        click
    }

    /// The daemon took `click`, as the state `rev`; an older daemon does not say which.
    pub fn taken(&mut self, person: &str, click: u64, rev: Option<u64>) {
        let Some(t) = self.on.get_mut(person).filter(|t| t.click == click) else {
            return; // moved again since
        };
        match rev {
            Some(_) => t.from = rev,
            None => {
                self.on.remove(person);
            }
        }
    }

    /// The daemon did not take `click`. True when it was the newest one: the switch goes back.
    pub fn refused(&mut self, person: &str, click: u64) -> bool {
        let newest = self.on.get(person).is_some_and(|t| t.click == click);
        if newest {
            self.on.remove(person);
        }
        newest
    }

    /// Puts the switches still on their way into an answer that follows the state `last`.
    pub fn show(&mut self, org: &mut Org, last: u64) {
        if org.rev < last {
            self.on.clear(); // another daemon's count
        }
        self.on.retain(|id, t| {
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
        let click = t.moved("femme", "opus");
        assert_eq!(shown(&mut t, 5, "astra"), "opus", "not taken yet");
        t.taken("femme", click, Some(7));
        assert_eq!(shown(&mut t, 6, "astra"), "opus", "asked for before");
        assert_eq!(shown(&mut t, 7, "opus"), "opus");
        // a run moved it since: the daemon has the last word again
        assert_eq!(shown(&mut t, 8, "astra"), "astra");
    }

    #[test]
    fn the_newest_of_quick_clicks_counts_also_back_to_the_first_side() {
        let mut t = Turned::default();
        let first = t.moved("femme", "opus");
        let second = t.moved("femme", "fight");
        t.taken("femme", first, Some(6));
        assert_eq!(shown(&mut t, 6, "opus"), "fight");
        let third = t.moved("femme", "opus");
        t.taken("femme", second, Some(7));
        assert_eq!(shown(&mut t, 7, "fight"), "opus");
        t.taken("femme", third, Some(8));
        assert_eq!(shown(&mut t, 8, "opus"), "opus");
        assert_eq!(shown(&mut t, 9, "astra"), "astra");

        // the answer to the first click comes last of all before the third one's
        let first = t.moved("femme", "opus");
        t.moved("femme", "fight");
        t.moved("femme", "opus");
        t.taken("femme", first, Some(10));
        assert_eq!(shown(&mut t, 11, "fight"), "opus");
    }

    #[test]
    fn nothing_is_held_after_a_refusal_an_older_daemon_or_a_new_count() {
        let mut t = Turned::default();
        let old = t.moved("femme", "opus");
        let click = t.moved("femme", "opus");
        assert!(!t.refused("femme", old), "a newer click stands");
        assert_eq!(shown(&mut t, 5, "astra"), "opus");
        assert!(t.refused("femme", click));
        assert_eq!(shown(&mut t, 5, "astra"), "astra");
        let click = t.moved("femme", "opus");
        t.taken("femme", click, None);
        assert_eq!(shown(&mut t, 5, "astra"), "astra");
        let click = t.moved("femme", "opus");
        t.taken("femme", click, Some(900));
        assert_eq!(shown(&mut t, 1, "astra"), "astra");
    }
}
