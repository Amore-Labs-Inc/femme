//! A fake org (`FEMME_ORG_FIXTURE`, [`super::source`]): the daemon's side of docs/org.md in memory,
//! with invented people's words, so that every screen and button of the org can be tried and
//! photographed. It thinks for a few seconds, holds back a side that is ready early, and withholds
//! the shots the same way.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use femme_proto::state::Agent;
use femme_proto::{Id, Sid};
use serde_json::{json, Value};

use super::model::{
    Note, Offer, Org, Person, Round, Seat, SeatState, Side, SideState, Stage, Talk, TalkState,
    Words, FIGHT,
};

mod script;

/// How long the quicker side thinks; the other takes [`GAP`] longer.
const THINK: Duration = Duration::from_millis(2500);
const GAP: Duration = Duration::from_millis(2000);
/// How long after `run` the winner reports; the checker takes as long again.
const REPORT: Duration = Duration::from_millis(2500);

/// Something that happens later.
struct Due {
    at: Instant,
    round: String,
    what: Event,
}

enum Event {
    /// A side has written its answer or its shot.
    Ready(&'static str),
    Note(&'static str, &'static str),
    /// The lead reads the message of a talk, says a part of its answer, and is done, or cannot go on.
    Read,
    Part(&'static str),
    End(&'static str),
    Fail(&'static str),
}

/// The fake.
pub struct Fixture {
    org: Org,
    due: Vec<Due>,
    /// What each round's sides will have said, held back until the round opens.
    held: HashMap<String, HashMap<String, Side>>,
    said: usize,
}

fn seat(key: &str, name: &str, look: &str, color: &str, model: &str, effort: &str) -> Seat {
    Seat {
        key: key.into(),
        name: name.into(),
        look: look.into(),
        color: color.into(),
        model: model.into(),
        effort: effort.into(),
        sid: None,
        state: SeatState::Idle,
    }
}

fn person(id: &str, title: &str, area: &str, seats: Vec<Seat>) -> Person {
    Person {
        id: id.into(),
        title: title.into(),
        area: area.into(),
        top: id == "desk",
        to: if seats.len() > 1 { FIGHT } else { "" }.into(),
        seats,
        branches: Vec::new(),
    }
}

fn people() -> Vec<Person> {
    let opus = |look: &str| seat("opus", "Opus", look, "#d97757", "claude-opus-5-6", "medium");
    let astra = |look: &str| seat("astra", "Astra", look, "#10a37f", "gpt-6.3-astra", "medium");
    let mut all = vec![
        person(
            "desk",
            "Desk",
            "Mail, calendar, and who should hear about what",
            vec![seat(
                "opus",
                "Neon",
                "desk-neon",
                "#8e75f0",
                "gemini-4-neon-xhigh",
                "xhigh",
            )],
        ),
        person(
            "accountant",
            "Accountant",
            "Books and tax, invoices, bank accounts and what things cost",
            vec![seat(
                "qwen",
                "Qwen",
                "accountant-qwen",
                "#6a5cf0",
                "qwen4-35b-a3b",
                "",
            )],
        ),
        person(
            "femme",
            "FEMME",
            "The app itself: desktop, phone and daemon",
            vec![opus("femme-opus"), astra("femme-astra")],
        ),
        person(
            "inference",
            "Inference",
            "Model servers, speed and what they cost",
            vec![
                seat(
                    "deepseek",
                    "DeepSeek",
                    "inference-deepseek",
                    "#4d6bfe",
                    "deepseek-v4.1",
                    "high",
                ),
                seat(
                    "neon",
                    "Neon",
                    "inference-neon",
                    "#9b72cb",
                    "gemini-4-neon",
                    "high",
                ),
            ],
        ),
        person(
            "academy",
            "Academy",
            "Lessons, decks and the students' questions",
            vec![seat(
                "fable",
                "Fable",
                "academy-fable",
                "#c9a227",
                "claude-fable-5-2",
                "medium",
            )],
        ),
        person(
            "cola",
            "Coca-Cola",
            "The campaign and its contract",
            vec![opus("cola-opus")],
        ),
        person(
            "exposure",
            "Exposure & art",
            "The site, the shop and the pictures",
            vec![astra("exposure-astra")],
        ),
    ];
    all[2].seats[0].state = SeatState::Working;
    all[3].seats[1].state = SeatState::Asleep;
    all[4].seats[0].state = SeatState::Waiting;
    all[5].seats[0].state = SeatState::Asleep;
    all
}

/// An invented id: the same for the same name.
fn id(kind: u128, n: usize) -> Sid {
    Id((kind << 96) | (n as u128 + 1))
}

/// Branches of each person when the daemon lists no chats of its own.
const BRANCHES: [usize; 7] = [2, 2, 7, 4, 3, 1, 5];
/// The same when everybody has more than a table holds, or hardly anybody.
const CROWD: [usize; 7] = [8, 6, 14, 9, 7, 6, 11];
const FEW: [usize; 7] = [1, 2, 1, 1, 2, 2, 3];
/// What a branch does, by the number in its id.
const DOING: [SeatState; 4] = [
    SeatState::Idle,
    SeatState::Working,
    SeatState::Waiting,
    SeatState::Asleep,
];

impl Fixture {
    /// The org with the pair's last round at `scene`.
    pub fn new(scene: &str, now: Instant) -> Self {
        let mut org = Org {
            v: 1,
            rev: 1,
            people: people(),
            ..Org::default()
        };
        let mut n = 0;
        let counts = match scene {
            "crowd" => CROWD,
            "quiet" | "waiting" | "failed" => FEW,
            _ => BRANCHES,
        };
        for (p, branches) in org.people.iter_mut().zip(counts) {
            for s in &mut p.seats {
                s.sid = Some(id(1, n));
                n += 1;
            }
            p.branches = (0..branches)
                .map(|i| {
                    let Id(plain) = id(2, n * 100 + i);
                    Id(plain | doing(scene, n + i) << 64)
                })
                .collect();
        }
        let mut fake = Fixture {
            org,
            due: Vec::new(),
            held: HashMap::new(),
            said: 0,
        };
        fake.pose(scene);
        fake.file_branches();
        fake.org.offers = vec![fake.offer()];
        fake.play(scene, now);
        fake
    }

    /// What the managers do in the scenes that are about the picture of them.
    /// `newcomer` is `busy` with somebody no picture has a place for: that org is shown as the tree.
    fn pose(&mut self, scene: &str) {
        if scene == "newcomer" {
            let seat = seat("opus", "Opus", "", "#5b8c5a", "claude-opus-5-6", "low");
            let area = "Plants, water and light";
            let who = person("gardener", "Gardener", area, vec![seat]);
            self.org.people.push(who);
        }
        let seats = self.org.people.iter_mut().flat_map(|p| &mut p.seats);
        for (i, s) in seats.enumerate() {
            s.state = match scene {
                "quiet" if i % 4 == 3 => SeatState::Asleep,
                "quiet" => SeatState::Idle,
                "busy" | "newcomer" => SeatState::Working,
                "waiting" if i % 3 == 0 => SeatState::Waiting,
                "waiting" => SeatState::Idle,
                "failed" => [
                    SeatState::Crashed,
                    SeatState::Idle,
                    SeatState::Interrupted,
                    SeatState::Working,
                    SeatState::Failed,
                    SeatState::Paused,
                ][i % 6],
                "crowd" => DOING[i % DOING.len()],
                _ => continue,
            };
        }
    }

    /// The scene's rounds, each brought to where it should be.
    fn play(&mut self, scene: &str, now: Instant) {
        let past = now - Duration::from_secs(600);
        let still = matches!(
            scene,
            "start" | "quiet" | "busy" | "waiting" | "failed" | "crowd" | "newcomer"
        );
        if !still {
            let first = self.say("femme", script::SAID[0], past);
            self.settle();
            for line in ["opus:pitch:0", "astra:pitch:1"] {
                self.keep(&first, line, true);
            }
        }
        if still || scene == "blind" {
            if scene == "blind" {
                self.say("femme", script::SAID[1], now);
            }
            return;
        }
        let round = self.say("femme", script::SAID[1], past);
        self.settle();
        for line in ["opus:pitch:0", "astra:roast:0", "opus:pitch:2"] {
            self.keep(&round, line, true);
        }
        if matches!(scene, "fight" | "run" | "solo" | "limit" | "astra") {
            self.fight(&round, past).ok();
            self.settle();
        }
        if scene == "astra" {
            if let Some(p) = self.org.person_mut("femme") {
                p.to = "astra".into();
            }
        }
        if matches!(scene, "run" | "solo" | "limit") {
            self.run(&round, Some("opus"), past).ok();
            self.settle();
        }
        if matches!(scene, "solo" | "limit") {
            for n in 0..2 {
                self.tell("femme", "opus", script::ALONE[n], past);
                self.settle();
            }
        }
        if scene == "limit" {
            self.tell("femme", "opus", script::ALONE[2], past);
            self.due.clear();
            let id = format!("talk-{}", self.said);
            self.happen(&id, Event::Fail(script::LIMIT));
        }
    }

    /// Everything that is due happens now.
    fn settle(&mut self) {
        while let Some(at) = self.due.iter().map(|d| d.at).max() {
            self.look(at);
        }
    }

    fn file_branches(&mut self) {
        self.org.filed = self
            .org
            .people
            .iter()
            .flat_map(|p| p.branches.iter().map(|b| (b.to_string(), p.id.clone())))
            .collect();
    }

    /// The offer is made in the academy's seat, about the campaign.
    fn offer(&self) -> Offer {
        Offer {
            id: "offer-1".into(),
            from: self.org.person("academy").and_then(|p| p.seats[0].sid),
            to: "cola".into(),
            why: "You asked about the delivery dates, and the signed contract is with them.".into(),
            at: 1_798_136_000_000,
        }
    }

    /// Sits the people in the chats a real daemon lists, oldest first: the seats, then branches.
    pub fn sit(&mut self, live: &[Sid]) {
        let seats: usize = self.org.people.iter().map(|p| p.seats.len()).sum();
        if live.len() <= seats || self.org.people[0].seats[0].sid == Some(live[0]) {
            return;
        }
        let (chairs, rest) = live.split_at(seats);
        let mut chairs = chairs.iter();
        for p in &mut self.org.people {
            for s in &mut p.seats {
                s.sid = chairs.next().copied();
            }
            p.branches.clear();
        }
        // The last two stay unfiled.
        let filed = rest.len().saturating_sub(2);
        for (i, sid) in rest[..filed].iter().enumerate() {
            self.org.people[[2, 3, 2, 4, 6, 2, 1][i % 7]]
                .branches
                .push(*sid);
        }
        self.file_branches();
        self.org.offers = vec![self.offer()];
        self.org.rev += 1;
    }

    /// The org at `now`, with everything that has happened by then.
    pub fn look(&mut self, now: Instant) -> Org {
        let (past, due) = std::mem::take(&mut self.due)
            .into_iter()
            .partition(|d| d.at <= now);
        self.due = due;
        for Due { round, what, .. } in past {
            self.happen(&round, what);
        }
        self.org.clone()
    }

    fn happen(&mut self, round: &str, what: Event) {
        self.org.rev += 1;
        let talks = self.org.talks.values_mut().flatten();
        if let Some(t) = talks.into_iter().find(|t| t.id == round) {
            let mut say = |text: &str| {
                let (text, at) = (text.to_owned(), t.at + 1000);
                t.said.push(Words { text, at });
            };
            match what {
                Event::Part(text) => say(text),
                Event::End(text) => {
                    say(text);
                    t.state = TalkState::Done;
                }
                Event::Fail(why) => (t.state, t.why) = (TalkState::Failed, Some(why.into())),
                _ => t.state = TalkState::Working,
            }
            return;
        }
        let Some(r) = self.org.round_mut(round) else {
            return;
        };
        match what {
            Event::Ready(seat) => {
                if let Some(side) = r.sides.get_mut(seat) {
                    side.state = SideState::Ready;
                }
                let all = r.sides.values().all(|s| s.state == SideState::Ready);
                if all || r.stage == Stage::Open {
                    self.open(round);
                }
            }
            Event::Note(seat, text) => r.notes.push(Note {
                seat: seat.into(),
                text: text.into(),
                at: r.at + 60_000,
            }),
            _ => {}
        }
    }

    /// What was held back is shown: the answers of a blind round, or the shots of a fight.
    fn open(&mut self, round: &str) {
        let held = self.held.get(round).cloned().unwrap_or_default();
        let Some(r) = self.org.round_mut(round) else {
            return;
        };
        let fight = r.stage == Stage::Fight;
        for (seat, full) in held {
            let Some(side) = r.sides.get_mut(&seat) else {
                continue;
            };
            // Opened early: a side that is still writing has nothing to show yet.
            if side.state == SideState::Thinking {
                continue;
            }
            if fight {
                side.shot = full.shot;
            } else {
                (side.roast, side.pitch) = (full.roast, full.pitch);
            }
        }
        if !fight {
            r.stage = Stage::Open;
            r.same = script::same(&r.text);
        }
    }

    fn later(&mut self, at: Instant, round: &str, what: Event) {
        let round = round.to_owned();
        self.due.push(Due { at, round, what });
    }

    fn say(&mut self, person: &str, text: &str, now: Instant) -> String {
        self.said += 1;
        let id = format!("round-{}", self.said);
        let answers = script::answers(self.said - 1);
        let sides = ["opus", "astra"].map(|k| (k.to_owned(), Side::default()));
        self.held.insert(id.clone(), answers.into());
        let round = Round {
            id: id.clone(),
            person: person.into(),
            text: text.into(),
            at: 1_798_136_000_000 + self.said as i64 * 900_000,
            sides: sides.into(),
            ..Round::default()
        };
        let rounds = self.org.rounds.entry(person.to_owned()).or_default();
        rounds.push(round);
        self.later(now + THINK, &id, Event::Ready("astra"));
        self.later(now + THINK + GAP, &id, Event::Ready("opus"));
        self.org.rev += 1;
        id
    }

    /// A message to one lead alone: read after a moment, answered in two parts.
    fn tell(&mut self, person: &str, seat: &str, text: &str, now: Instant) -> String {
        self.said += 1;
        let id = format!("talk-{}", self.said);
        let talk = Talk {
            id: id.clone(),
            seat: seat.into(),
            text: text.into(),
            at: 1_798_136_000_000 + self.said as i64 * 900_000,
            state: TalkState::Waiting,
            ..Talk::default()
        };
        self.org
            .talks
            .entry(person.to_owned())
            .or_default()
            .push(talk);
        self.answer(&id, now);
        id
    }

    fn answer(&mut self, talk: &str, now: Instant) {
        let (part, end) = script::told(self.said);
        self.later(now + THINK / 4, talk, Event::Read);
        self.later(now + THINK, talk, Event::Part(part));
        self.later(now + THINK + GAP, talk, Event::End(end));
        self.org.rev += 1;
    }

    fn keep(&mut self, round: &str, line: &str, on: bool) {
        if let Some(r) = self.org.round_mut(round) {
            r.kept.retain(|k| k != line);
            if on {
                r.kept.push(line.into());
            }
            self.org.rev += 1;
        }
    }

    fn fight(&mut self, round: &str, now: Instant) -> Result<(), String> {
        let r = self.org.round_mut(round).ok_or("that round is gone")?;
        if r.stage != Stage::Open {
            return Err("they have not both answered yet".into());
        }
        r.stage = Stage::Fight;
        for side in r.sides.values_mut() {
            side.state = SideState::Thinking;
        }
        self.later(now + THINK, round, Event::Ready("opus"));
        self.later(now + THINK + GAP, round, Event::Ready("astra"));
        self.org.rev += 1;
        Ok(())
    }

    fn run(&mut self, round: &str, winner: Option<&str>, now: Instant) -> Result<(), String> {
        let seats = self.org.person("femme").map(|p| p.seats.clone());
        let r = self.org.round_mut(round).ok_or("that round is gone")?;
        let lead = r.leader(&seats.unwrap_or_default()).map(|s| s.key.clone());
        let winner = winner.map(str::to_owned).or(lead);
        r.winner = Some(winner.ok_or("it is a tie: say who runs it")?);
        r.stage = Stage::Running;
        let who = match r.winner.as_deref() {
            Some("astra") => "astra",
            _ => "opus",
        };
        self.later(now + REPORT, round, Event::Note(who, script::REPORT));
        // whoever runs it is who the user goes on with, and who hears what the other one found
        if let Some(p) = self.org.person_mut("femme") {
            p.to = who.into();
        }
        self.org.rev += 1;
        Ok(())
    }

    /// Does what `POST /api/org/<what>` would.
    pub fn post(&mut self, what: &str, body: &Value, now: Instant) -> Result<Value, String> {
        let text = |key: &str| body.get(key).and_then(Value::as_str);
        let on = |key: &str| body.get(key).and_then(Value::as_bool) == Some(true);
        let round = text("round").unwrap_or_default().to_owned();
        self.look(now);
        match what {
            "say" => {
                let person = text("person").unwrap_or_default().to_owned();
                let said = text("text").unwrap_or_default().to_owned();
                if !self.org.person(&person).is_some_and(Person::is_pair) {
                    return Err("only a pair takes a round here".into());
                }
                let stands = self.org.person(&person).map(|p| p.to.clone());
                let to = text("to").map(str::to_owned).or(stands).unwrap_or_default();
                if to != FIGHT {
                    return Ok(json!({"talk": self.tell(&person, &to, &said, now)}));
                }
                Ok(json!({"round": self.say(&person, &said, now)}))
            }
            "talk" => {
                let to = text("to").unwrap_or(FIGHT).to_owned();
                let who = text("person").unwrap_or_default();
                let p = self.org.person_mut(who).ok_or("nobody has that name")?;
                p.to = to;
                self.org.rev += 1;
                Ok(Value::Null)
            }
            "again" => {
                let id = text("talk").unwrap_or_default().to_owned();
                let all = self.org.talks.values_mut().flatten();
                let t = all
                    .into_iter()
                    .find(|t| t.id == id)
                    .ok_or("that message is gone")?;
                (t.state, t.why) = (TalkState::Waiting, None);
                t.said.clear();
                self.answer(&id, now);
                Ok(Value::Null)
            }
            "keep" => {
                self.keep(&round, text("line").unwrap_or_default(), on("on"));
                Ok(Value::Null)
            }
            "peek" => {
                self.open(&round);
                self.org.rev += 1;
                Ok(Value::Null)
            }
            "fight" => self.fight(&round, now).map(|()| Value::Null),
            "run" => {
                let winner = text("winner").map(str::to_owned);
                self.run(&round, winner.as_deref(), now)?;
                Ok(Value::Null)
            }
            "offer" => {
                let id = text("id").unwrap_or_default();
                self.org.offers.retain(|o| o.id != id);
                self.org.rev += 1;
                Ok(Value::Null)
            }
            "file" => {
                let sid: Sid = text("sid")
                    .and_then(|s| s.parse().ok())
                    .ok_or("no such chat")?;
                for p in &mut self.org.people {
                    p.branches.retain(|b| *b != sid);
                    if Some(p.id.as_str()) == text("person") {
                        p.branches.insert(0, sid);
                    }
                }
                self.file_branches();
                self.org.rev += 1;
                Ok(Value::Null)
            }
            "open" => {
                let person = text("person").and_then(|p| self.org.person(p));
                let person = person.ok_or("nobody has that name")?;
                let sids: Vec<String> = person
                    .seats
                    .iter()
                    .filter_map(|s| s.sid.map(|s| s.to_string()))
                    .collect();
                Ok(json!({ "sids": sids }))
            }
            _ => Err(format!("the fixture has no {what}")),
        }
    }
}

/// What branch `i` does in `scene`, as an index of [`DOING`].
fn doing(scene: &str, i: usize) -> u128 {
    match scene {
        "quiet" => [0, 3, 0][i % 3],
        "busy" | "newcomer" => [1, 1, 0][i % 3],
        "waiting" => [2, 0][i % 2],
        "failed" => [1, 0, 3][i % 3],
        _ => [1, 0, 3, 0, 2, 1][i % 6],
    }
}

/// The engine of an invented branch and what it does, when no daemon lists it.
pub fn branch_look(sid: Sid) -> Option<(Agent, SeatState)> {
    const AGENTS: [Agent; 7] = [
        Agent::Claude,
        Agent::Codex,
        Agent::Qwen,
        Agent::Claude,
        Agent::Antigravity,
        Agent::Pi,
        Agent::Opencode,
    ];
    let doing = DOING[(sid.0 >> 64) as usize % DOING.len()];
    (sid.0 >> 96 == 2).then(|| (AGENTS[sid.0 as usize % AGENTS.len()], doing))
}

/// What the invented branches are called when no daemon lists them.
pub fn branch_title(sid: Sid) -> Option<&'static str> {
    (sid.0 >> 96 == 2).then(|| script::BRANCHES[(sid.0 as usize) % script::BRANCHES.len()])
}

#[cfg(test)]
mod tests;
