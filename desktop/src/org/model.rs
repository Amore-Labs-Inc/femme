//! The org chart's pure half: the daemon's answer to `GET /api/org` (docs/org.md) and the questions
//! the views ask of it. No clock and no window: everything here is tested as it is.
// ponytail: the fields mirror the daemon's JSON, documented in docs/org.md
#![allow(missing_docs)]

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::str::FromStr;

use femme_proto::Sid;
use gpui::Rgba;
use serde::{Deserialize, Deserializer, Serialize};

use super::watched::Watches;
use crate::theme::{muted, rgb8};

/// What a seat's chat is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SeatState {
    /// The seat has no chat yet.
    None,
    /// Its agent's process has ended; the next message wakes it.
    Asleep,
    Working,
    /// It asked the user something.
    Waiting,
    /// Its turn was stopped, mostly by the user: it is at rest, and the words say so.
    Paused,
    Interrupted,
    /// It broke by itself: the user has to look at it.
    Crashed,
    Failed,
    /// At rest, and any word this app does not know.
    #[default]
    #[serde(other)]
    Idle,
}

impl SeatState {
    /// The state in words, under a seat's name.
    pub fn word(self) -> &'static str {
        match self {
            SeatState::None => "not started",
            SeatState::Asleep => "asleep",
            SeatState::Idle => "ready",
            SeatState::Working => "working",
            SeatState::Waiting => "waits for you",
            SeatState::Paused => "paused",
            SeatState::Interrupted => "interrupted",
            SeatState::Crashed => "crashed",
            SeatState::Failed => "failed",
        }
    }

    /// Its chat broke: it is drawn as one that waits, and is red. One that was paused or interrupted
    /// is not: that is mostly the user's own stop.
    pub fn troubled(self) -> bool {
        matches!(self, SeatState::Crashed | SeatState::Failed)
    }

    /// Somebody has to look at it: it asked, or it broke.
    pub fn needs_you(self) -> bool {
        self == SeatState::Waiting || self.troubled()
    }

    /// Its agent sleeps: the head is dimmed. One that was never started is not, it is new.
    pub fn is_out(self) -> bool {
        self == SeatState::Asleep
    }
}

/// A sid that may be missing, `null` or not a sid at all: one bad id must not hide the whole org.
fn maybe_sid<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Sid>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.and_then(|s| s.parse().ok()))
}

/// What the daemon leaves open is `null`, not missing: a seat on a model with no effort, say.
fn or_none<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// The sids of a list, without the ones that do not parse; the newest chat first, as in the sidebar.
fn sids<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Sid>, D::Error> {
    let all = Option::<Vec<String>>::deserialize(d)?.unwrap_or_default();
    let mut sids: Vec<Sid> = all.iter().filter_map(|s| s.parse().ok()).collect();
    sids.sort_unstable_by(|a, b| b.cmp(a));
    Ok(sids)
}

/// One chair of a person: an ordinary chat on one model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Seat {
    pub key: String,
    #[serde(deserialize_with = "or_none")]
    pub name: String,
    /// The head's file name in `assets/org/`.
    #[serde(deserialize_with = "or_none")]
    pub look: String,
    /// `#rrggbb`.
    #[serde(deserialize_with = "or_none")]
    pub color: String,
    #[serde(deserialize_with = "or_none")]
    pub model: String,
    #[serde(deserialize_with = "or_none")]
    pub effort: String,
    #[serde(deserialize_with = "maybe_sid")]
    pub sid: Option<Sid>,
    #[serde(skip_serializing)]
    pub state: SeatState,
}

impl Seat {
    /// The seat's own colour; grey when the daemon names none.
    pub fn tint(&self) -> Rgba {
        color(&self.color).unwrap_or_else(muted)
    }

    /// What the seat is called: its name, else its key.
    pub fn title(&self) -> &str {
        if self.name.trim().is_empty() {
            &self.key
        } else {
            &self.name
        }
    }

    /// The model it is on and how hard that one thinks, as far as the daemon says. Once: some models
    /// carry it in their name (`gemini-4-neon-high`).
    pub fn engine(&self) -> String {
        let named = self.model.strip_suffix(self.effort.as_str());
        if named.is_some_and(|m| m.ends_with('-')) {
            return self.model.clone();
        }
        format!("{} {}", self.model, self.effort).trim().to_owned()
    }

    /// How many of the five effort pips are lit.
    pub fn power(&self) -> usize {
        match self.effort.as_str() {
            "low" => 1,
            "medium" => 2,
            "high" => 3,
            "xhigh" => 4,
            "max" | "ultra" | "persistent" => 5,
            _ => 0,
        }
    }
}

/// `#rrggbb` as a colour.
pub fn color(hex: &str) -> Option<Rgba> {
    let digits = hex.trim().strip_prefix('#')?;
    if digits.len() != 6 {
        return None;
    }
    u32::from_str_radix(digits, 16).ok().map(rgb8)
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Person {
    pub id: String,
    pub title: String,
    #[serde(deserialize_with = "or_none")]
    pub area: String,
    pub top: bool,
    pub seats: Vec<Seat>,
    #[serde(deserialize_with = "sids")]
    pub branches: Vec<Sid>,
    /// Where the switch of a pair stands: [`FIGHT`], or the seat that gets the next message alone.
    /// Empty from a daemon that knows no switch.
    #[serde(deserialize_with = "or_none")]
    pub to: String,
}

/// The switch on both leads at once.
pub const FIGHT: &str = "fight";

impl Person {
    pub fn seat(&self, key: &str) -> Option<&Seat> {
        self.seats.iter().find(|s| s.key == key)
    }

    /// Two seats: a pair of co-leads, talked to on the versus screen.
    pub fn is_pair(&self) -> bool {
        self.seats.len() > 1
    }

    pub fn holds(&self, sid: Sid) -> bool {
        self.seats.iter().any(|s| s.sid == Some(sid))
    }

    /// The daemon lets the user talk to one of the pair alone.
    pub fn has_switch(&self) -> bool {
        self.is_pair() && !self.to.is_empty()
    }

    /// Who gets the next message alone; `None`: both, as a round.
    pub fn alone(&self) -> Option<&Seat> {
        self.seat(&self.to).filter(|_| self.is_pair())
    }

    /// The switch's places from left to right: the left lead, both, the right lead.
    pub fn places(&self) -> [Option<&str>; 3] {
        let seat = |n: usize| self.seats.get(n).map(|s| s.key.as_str());
        match self.has_switch() {
            true => [seat(0), Some(FIGHT), seat(1)],
            false => [None; 3],
        }
    }
}

/// A manager's offer to move the user to someone else.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Offer {
    pub id: String,
    #[serde(deserialize_with = "maybe_sid")]
    pub from: Option<Sid>,
    pub to: String,
    #[serde(deserialize_with = "or_none")]
    pub why: String,
    pub at: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    /// Neither side is shown until both are ready.
    #[default]
    Blind,
    /// Each side takes one shot, having seen the other.
    Fight,
    /// The winner has briefed a worker.
    Running,
    #[serde(other)]
    Open,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SideState {
    #[default]
    Thinking,
    Failed,
    #[serde(other)]
    Ready,
}

/// One co-lead's half of a round.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Side {
    pub state: SideState,
    /// Counterpoints. None at all is a good answer: the idea holds.
    pub roast: Vec<String>,
    pub pitch: Vec<String>,
    pub shot: Vec<String>,
}

/// Which list of a side a line is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Roast,
    Pitch,
    Shot,
}

impl Part {
    fn word(self) -> &'static str {
        match self {
            Part::Roast => "roast",
            Part::Pitch => "pitch",
            Part::Shot => "shot",
        }
    }
}

/// `<seat>:<roast|pitch|shot>:<index>`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LineId {
    pub seat: String,
    pub part: Part,
    pub index: usize,
}

impl fmt::Display for LineId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.seat, self.part.word(), self.index)
    }
}

impl FromStr for LineId {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        let mut it = s.rsplitn(3, ':');
        let index = it.next().and_then(|n| n.parse().ok()).ok_or(())?;
        let part = match it.next() {
            Some("roast") => Part::Roast,
            Some("pitch") => Part::Pitch,
            Some("shot") => Part::Shot,
            _ => return Err(()),
        };
        let seat = it.next().filter(|s| !s.is_empty()).ok_or(())?.to_owned();
        Ok(LineId { seat, part, index })
    }
}

/// What the winner reported, or the checker found.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Note {
    pub seat: String,
    pub text: String,
    pub at: i64,
}

/// One message to a pair and what came of it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Round {
    pub id: String,
    pub person: String,
    pub text: String,
    pub at: i64,
    pub stage: Stage,
    pub sides: HashMap<String, Side>,
    pub same: Vec<Vec<String>>,
    pub kept: Vec<String>,
    pub winner: Option<String>,
    pub notes: Vec<Note>,
}

impl Round {
    /// The words of a line, when the round has it.
    pub fn line(&self, id: &LineId) -> Option<&str> {
        let side = self.sides.get(&id.seat)?;
        let list = match id.part {
            Part::Roast => &side.roast,
            Part::Pitch => &side.pitch,
            Part::Shot => &side.shot,
        };
        list.get(id.index).map(String::as_str)
    }

    pub fn is_kept(&self, id: &LineId) -> bool {
        let id = id.to_string();
        self.kept.contains(&id)
    }

    /// The kept lines that are still there, in the order they were kept.
    pub fn plan(&self) -> Vec<(LineId, &str)> {
        let ids = self.kept.iter().filter_map(|k| k.parse::<LineId>().ok());
        ids.filter_map(|id| self.line(&id).map(|text| (id.clone(), text)))
            .collect()
    }

    /// The other side said the same thing without having seen this one.
    pub fn is_same(&self, id: &LineId) -> bool {
        let id = id.to_string();
        self.same.iter().any(|pair| pair.contains(&id))
    }

    /// How many of `seat`'s lines are in the plan.
    pub fn score(&self, seat: &str) -> usize {
        self.plan().iter().filter(|(id, _)| id.seat == seat).count()
    }

    /// The seat with the most kept lines; `None` while it is a tie.
    pub fn leader<'a>(&self, seats: &'a [Seat]) -> Option<&'a Seat> {
        let best = seats.iter().map(|s| self.score(&s.key)).max()?;
        let mut top = seats.iter().filter(|s| self.score(&s.key) == best);
        let first = top.next()?;
        top.next().is_none().then_some(first)
    }

    fn thinking(&self) -> bool {
        self.sides.values().any(|s| s.state == SideState::Thinking)
    }

    /// Both answers may be read.
    pub fn is_open(&self) -> bool {
        self.stage != Stage::Blind
    }

    /// Somebody runs with the plan: it is settled.
    pub fn is_running(&self) -> bool {
        self.stage == Stage::Running
    }

    /// The fight has begun and a side is still writing: neither shot shows yet.
    pub fn shots_pending(&self) -> bool {
        self.stage == Stage::Fight && self.thinking()
    }

    /// Both have answered and neither had a counterpoint: the idea holds.
    pub fn holds(&self) -> bool {
        self.is_open()
            && self.sides.len() > 1
            && self
                .sides
                .values()
                .all(|s| s.state == SideState::Ready && s.roast.is_empty())
    }
}

/// How a message to one lead alone is getting on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TalkState {
    /// Sent, and not read yet: the lead is still on something else.
    Waiting,
    Working,
    Stopped,
    Failed,
    #[default]
    #[serde(other)]
    Done,
}

/// Something a lead said to the user, as it said it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Words {
    pub text: String,
    pub at: i64,
}

/// A message to one lead alone and what came back. Without `text` the lead spoke by itself.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Talk {
    pub id: String,
    pub seat: String,
    pub text: String,
    pub files: Vec<String>,
    pub at: i64,
    pub state: TalkState,
    pub said: Vec<Words>,
    /// Why there is no answer.
    pub why: Option<String>,
    /// The later message whose answer is the one to this too; empty when that is no talk on show.
    pub with: Option<String>,
}

impl Talk {
    /// The user said it; else the lead spoke by itself.
    pub fn asked(&self) -> bool {
        !self.text.is_empty() || !self.files.is_empty()
    }

    /// Something may still come.
    pub fn is_on(&self) -> bool {
        matches!(self.state, TalkState::Waiting | TalkState::Working)
    }
}

/// One entry of a pair's history.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Entry<'a> {
    /// A round and its number, counted from one.
    Round(usize, &'a Round),
    Talk(&'a Talk),
}

impl Entry<'_> {
    fn at(&self) -> i64 {
        match self {
            Entry::Round(_, r) => r.at,
            Entry::Talk(t) => t.at,
        }
    }
}

/// Everything `GET /api/org` says.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Org {
    pub v: u32,
    pub rev: u64,
    pub people: Vec<Person>,
    pub filed: HashMap<String, String>,
    pub offers: Vec<Offer>,
    pub rounds: HashMap<String, Vec<Round>>,
    pub talks: HashMap<String, Vec<Talk>>,
    /// The chats the lists put away, by their ids.
    pub archive: HashSet<String>,
    /// What each chat keeps an eye on.
    pub watch: Watches,
}

/// Where a chat stands in the org.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place<'a> {
    Seat(&'a Person, &'a Seat),
    Branch(&'a Person),
}

impl<'a> Place<'a> {
    pub fn person(self) -> &'a Person {
        match self {
            Place::Seat(p, _) | Place::Branch(p) => p,
        }
    }
}

impl Org {
    pub fn person(&self, id: &str) -> Option<&Person> {
        self.people.iter().find(|p| p.id == id)
    }

    /// The person on top, then the managers, each in the daemon's order.
    pub fn ranks(&self) -> (Vec<&Person>, Vec<&Person>) {
        self.people.iter().partition(|p| p.top)
    }

    /// Whose seat `sid` is, or whom it is filed under.
    pub fn place(&self, sid: Sid) -> Option<Place<'_>> {
        for p in &self.people {
            if let Some(seat) = p.seats.iter().find(|s| s.sid == Some(sid)) {
                return Some(Place::Seat(p, seat));
            }
        }
        if let Some(p) = self.filed.get(&sid.to_string()) {
            return self.person(p).map(Place::Branch);
        }
        let holds = |p: &&Person| p.branches.contains(&sid);
        self.people.iter().find(holds).map(Place::Branch)
    }

    /// The newest open offer made in one of `chats`, when its target exists.
    pub fn offer_from(&self, chats: &[Sid]) -> Option<(&Offer, &Person)> {
        self.offers
            .iter()
            .rev()
            .filter(|o| o.from.is_some_and(|s| chats.contains(&s)))
            .find_map(|o| self.person(&o.to).map(|p| (o, p)))
    }

    /// The rounds of `person`, oldest first.
    pub fn rounds_of(&self, person: &str) -> &[Round] {
        self.rounds.get(person).map_or(&[], Vec::as_slice)
    }

    /// The history of a pair: its rounds and what was said to one of them alone, oldest first.
    pub fn history(&self, person: &str) -> Vec<Entry<'_>> {
        let rounds = self.rounds_of(person).iter().enumerate();
        let talks = self.talks.get(person).into_iter().flatten();
        let mut all: Vec<Entry> = rounds.map(|(i, r)| Entry::Round(i + 1, r)).collect();
        all.extend(talks.map(Entry::Talk));
        all.sort_by_key(Entry::at);
        all
    }

    pub fn person_mut(&mut self, id: &str) -> Option<&mut Person> {
        self.people.iter_mut().find(|p| p.id == id)
    }

    /// Finds a round by its id.
    pub fn round_mut(&mut self, id: &str) -> Option<&mut Round> {
        self.rounds.values_mut().flatten().find(|r| r.id == id)
    }

    /// Any seat is working: heads move.
    pub fn is_busy(&self) -> bool {
        let mut seats = self.people.iter().flat_map(|p| &p.seats);
        seats.any(|s| s.state == SeatState::Working)
    }
}

/// Reads the daemon's JSON.
pub fn parse(body: &str) -> Result<Org, String> {
    serde_json::from_str(body).map_err(|e| format!("the org could not be read: {e}"))
}

#[cfg(test)]
mod tests;
