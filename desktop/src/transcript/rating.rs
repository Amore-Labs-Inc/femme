//! The user's word on a finished turn: `good`, `fine` or `bad`, picked on the turn's fold line
//! ("worked for 3m · 12 tools") and sent to the daemon, which logs it to train its router.
//!
//! The daemon's side, through `Req::BoardApi`: `POST /api/router/rate` with
//! `{"sid","turn","rating"}` (`turn`: the item id of the turn's `TurnEnd`), and
//! `GET /api/router/ratings?sid=` answering `{"ratings":{"<turn>":"good",..}}`, so a rating is back
//! after a restart. A daemon too old for either answers with an error: no ratings, nothing said.

use std::collections::HashMap;

use femme_proto::rpc::{Req, Resp};
use femme_proto::Sid;
use gpui::Context;

use super::live::Transcript;
use super::turns::{FoldInfo, RUN};

/// How a finished turn went, in the user's word.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Rating {
    /// It did what was asked.
    Good,
    /// It did, with something to say about it.
    Fine,
    /// It did not.
    Bad,
}

impl Rating {
    /// The three, in the order the fold line shows them.
    pub const ALL: [Rating; 3] = [Rating::Good, Rating::Fine, Rating::Bad];

    /// Its word, on screen and on the wire.
    pub fn word(self) -> &'static str {
        match self {
            Rating::Good => "good",
            Rating::Fine => "fine",
            Rating::Bad => "bad",
        }
    }

    /// The rating a word names; `None` for any other word.
    pub fn from_word(word: &str) -> Option<Rating> {
        Rating::ALL.into_iter().find(|r| r.word() == word)
    }

    /// A number for a row's `ver`: changes when the rating does (0 is none).
    pub fn code(rating: Option<Rating>) -> u64 {
        match rating {
            None => 0,
            Some(Rating::Good) => 1,
            Some(Rating::Fine) => 2,
            Some(Rating::Bad) => 3,
        }
    }
}

/// The ratings in the answer to `GET /api/router/ratings`, by the item id of the turn's `TurnEnd`.
/// A body that is not that JSON is no ratings; an entry whose word is unknown is skipped.
pub fn parse_ratings(body: &str) -> HashMap<String, Rating> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else {
        return HashMap::new();
    };
    let Some(map) = v.get("ratings").and_then(|r| r.as_object()) else {
        return HashMap::new();
    };
    map.iter()
        .filter_map(|(turn, word)| Some((turn.clone(), Rating::from_word(word.as_str()?)?)))
        .collect()
}

/// The body of `POST /api/router/rate`.
pub fn rate_body(sid: Sid, turn: &str, rating: Rating) -> String {
    serde_json::json!({
        "sid": sid.to_string(),
        "turn": turn,
        "rating": rating.word(),
    })
    .to_string()
}

/// What a fold line shows at its right end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Show {
    /// Nothing: a turn still going, or an older turn nobody rated.
    Nothing,
    /// The three words to pick from, the one picked (if any) lit: the latest finished turn.
    Pick(Option<Rating>),
    /// Only the word picked, not clickable: an older turn that was rated.
    Picked(Rating),
}

/// The fold key of the latest finished turn among the fold lines: the highest `TurnEnd` `seq`
/// (a turn still going is keyed with the [`RUN`] bit and never counts).
pub fn latest_finished(folds: &HashMap<u64, FoldInfo>) -> Option<u64> {
    folds.keys().copied().filter(|k| k & RUN == 0).max()
}

/// What the fold line keyed `fold` shows, given the latest finished turn's key and the rating its
/// turn has.
pub fn show(fold: u64, latest: Option<u64>, rating: Option<Rating>) -> Show {
    if fold & RUN != 0 {
        return Show::Nothing;
    }
    match (latest == Some(fold), rating) {
        (true, picked) => Show::Pick(picked),
        (false, Some(r)) => Show::Picked(r),
        (false, None) => Show::Nothing,
    }
}

impl Transcript {
    /// The rating of the turn whose `TurnEnd` has `seq`.
    pub(super) fn rating_of(&self, seq: u64) -> Option<Rating> {
        let id = &self.items.get(seq)?.item.item_id;
        self.ratings.get(id).copied()
    }

    /// Asks the daemon for what was rated in the session shown; the answer fills
    /// [`Transcript::ratings`] unless another session is shown by then. A failure is nothing.
    pub(super) fn load_ratings(&mut self, cx: &mut Context<Self>) {
        let (Some(net), Some(sid)) = (self.net.clone(), self.items.sid()) else {
            return;
        };
        let req = Req::BoardApi {
            method: "GET".into(),
            path: format!("/api/router/ratings?sid={sid}"),
            body: String::new(),
        };
        let answer = net.update(cx, |n, cx| {
            let on = n.model.box_of(sid);
            n.try_run_on(on, req, cx)
        });
        cx.spawn(async move |this, cx| {
            let Ok(Resp::BoardApi { status, body }) = answer.await else {
                return;
            };
            if !(200..300).contains(&status) {
                return;
            }
            let got = parse_ratings(&body);
            this.update(cx, |this, cx| {
                if this.items.sid() == Some(sid) && !got.is_empty() {
                    // a click made while the answer was on its way wins
                    for (turn, r) in got {
                        this.ratings.entry(turn).or_insert(r);
                    }
                    this.refresh(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The user picked `rating` for the turn whose `TurnEnd` has `seq`: shown at once and sent to
    /// the daemon. Picking the word already picked does nothing; a failure is not shown.
    pub(super) fn rate(&mut self, seq: u64, rating: Rating, cx: &mut Context<Self>) {
        let (Some(net), Some(sid)) = (self.net.clone(), self.items.sid()) else {
            return;
        };
        let Some(turn) = self.items.get(seq).map(|e| e.item.item_id.clone()) else {
            return;
        };
        if self.ratings.get(&turn) == Some(&rating) {
            return;
        }
        let req = Req::BoardApi {
            method: "POST".into(),
            path: "/api/router/rate".into(),
            body: rate_body(sid, &turn, rating),
        };
        self.ratings.insert(turn, rating);
        self.refresh(cx);
        net.update(cx, |n, cx| {
            let on = n.model.box_of(sid);
            n.try_run_on(on, req, cx).detach();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use femme_proto::Id;

    #[test]
    fn words_round_trip() {
        for r in Rating::ALL {
            assert_eq!(Rating::from_word(r.word()), Some(r));
        }
        assert_eq!(Rating::from_word("great"), None);
        assert_eq!(Rating::from_word("Good"), None);
        let codes: Vec<u64> = Rating::ALL.iter().map(|r| Rating::code(Some(*r))).collect();
        assert_eq!(codes, [1, 2, 3]);
        assert_eq!(Rating::code(None), 0);
    }

    #[test]
    fn ratings_body() {
        let got = parse_ratings(r#"{"ratings":{"t1":"good","t2":"bad","t3":"meh","t4":3}}"#);
        assert_eq!(got.len(), 2);
        assert_eq!(got["t1"], Rating::Good);
        assert_eq!(got["t2"], Rating::Bad);
        assert!(parse_ratings("").is_empty());
        assert!(parse_ratings("not json").is_empty());
        assert!(parse_ratings(r#"{"ratings":[]}"#).is_empty());
        assert!(parse_ratings(r#"{"other":{}}"#).is_empty());
    }

    #[test]
    fn rate_body_names_the_turn() {
        let sid = Id(3);
        let v: serde_json::Value =
            serde_json::from_str(&rate_body(sid, "end-7", Rating::Fine)).unwrap();
        assert_eq!(v["sid"], sid.to_string());
        assert_eq!(v["turn"], "end-7");
        assert_eq!(v["rating"], "fine");
    }

    #[test]
    fn which_fold_shows_what() {
        let latest = Some(9);
        assert_eq!(show(9, latest, None), Show::Pick(None));
        assert_eq!(
            show(9, latest, Some(Rating::Bad)),
            Show::Pick(Some(Rating::Bad))
        );
        assert_eq!(
            show(5, latest, Some(Rating::Good)),
            Show::Picked(Rating::Good)
        );
        assert_eq!(show(5, latest, None), Show::Nothing);
        // a turn still going never gets the words, rated or not
        assert_eq!(show(RUN | 12, latest, None), Show::Nothing);
        assert_eq!(
            show(RUN | 9, Some(RUN | 9), Some(Rating::Good)),
            Show::Nothing
        );
    }

    #[test]
    fn latest_skips_running_turns() {
        let mut folds = HashMap::new();
        assert_eq!(latest_finished(&folds), None);
        folds.insert(5, FoldInfo::default());
        folds.insert(9, FoldInfo::default());
        folds.insert(RUN | 12, FoldInfo::default());
        assert_eq!(latest_finished(&folds), Some(9));
    }
}
