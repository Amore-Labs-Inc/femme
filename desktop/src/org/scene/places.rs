//! Who sits where, how large the picture is drawn, and what the mouse finds in it. Pure, so every
//! rule is tested without a window.

use std::collections::HashMap;

use femme_proto::state::{Agent, Attention, Session, SessionStatus};
use femme_proto::Sid;

use super::{key, Cut, Frame, Scene, Seat, Spot, What};
use crate::org::model::{self, Org, Person, SeatState};

/// What must be in view whatever the window's shape: the seats, names and marks, in art pixels.
const SAFE: (f32, f32) = (480., 330.);
/// How many device pixels an art pixel is wide: fewer, and the tree is shown; more is not needed.
const STEPS: std::ops::RangeInclusive<u32> = 2..=6;

/// How many device pixels an art pixel gets in a stage of `wide` by `high` logical pixels: whole
/// ones only, so every edge stays sharp. `None` when the stage is too small for the picture.
pub fn step(wide: f32, high: f32, scale: f32) -> Option<u32> {
    let fits = (wide * scale / SAFE.0).min(high * scale / SAFE.1);
    // A stage a hair too small by rounding still fits.
    let step = (fits + 0.001).floor() as u32;
    (step >= *STEPS.start()).then(|| step.min(*STEPS.end()))
}

/// What a worker's chat is doing, in the seats' words: the daemon says it for seats alone.
pub fn state(chat: Option<&Session>) -> SeatState {
    match chat.map(|s| (s.status, s.attention)) {
        Some((SessionStatus::Working | SessionStatus::Starting, _)) => SeatState::Working,
        Some((SessionStatus::Blocked, _) | (_, Attention::Blocked)) => SeatState::Waiting,
        Some((SessionStatus::Paused, _)) => SeatState::Paused,
        Some((SessionStatus::Interrupted, _)) => SeatState::Interrupted,
        Some((SessionStatus::Crashed, _)) => SeatState::Crashed,
        Some((SessionStatus::Failed, _)) => SeatState::Failed,
        Some((SessionStatus::Idle, _)) => SeatState::Idle,
        // Its process has ended, or the chat has.
        _ => SeatState::Asleep,
    }
}

/// What a scene calls an engine. One it has no picture for is drawn as `other` anyway.
pub fn engine(agent: Agent) -> &'static str {
    match agent {
        Agent::Claude => "claude",
        Agent::Codex => "codex",
        Agent::Antigravity => "antigravity",
        Agent::Qwen => "qwen",
        Agent::Opencode => "opencode",
        Agent::Pi => "pi",
        Agent::Shell => "other",
    }
}

/// The engine a manager's model runs on, when their chat is not there to say it: the start of a word of
/// the model's name decides.
pub fn engine_of(model: &str) -> &'static str {
    const ENGINES: [(&str, &str); 10] = [
        ("claude", "claude"),
        ("opus", "claude"),
        ("fable", "claude"),
        ("sonnet", "claude"),
        ("haiku", "claude"),
        ("gpt", "codex"),
        ("codex", "codex"),
        ("gemini", "antigravity"),
        ("qwen", "qwen"),
        ("deepseek", "pi"),
    ];
    let model = model.to_ascii_lowercase();
    let mut words = model.split(|c: char| !c.is_ascii_alphanumeric());
    let engine = words.find_map(|w| ENGINES.iter().find(|(head, _)| w.starts_with(head)));
    engine.map_or("other", |(_, engine)| engine)
}

/// Somebody who is in the picture.
#[derive(Clone, Copy, Debug)]
pub struct Body<'a> {
    /// Their step of the draw list.
    pub place: usize,
    /// The person whose table they sit at.
    pub table: &'a str,
    /// Their chat, for a worker.
    pub worker: Option<Sid>,
    /// Where they sit.
    pub seat: &'a Seat,
    /// What they are doing.
    pub state: SeatState,
    /// Their feet in every frame.
    pub anchor: Spot,
    /// Their pictures in that state; the first is the one they rest on.
    pub frames: &'a [Frame],
    /// They are drawn at rest.
    pub idle: bool,
}

impl Body<'_> {
    /// Their middle.
    pub fn at(&self) -> Spot {
        self.seat.hit.centre()
    }
}

/// Everybody in the picture, in the order they are painted. `chat` says of a worker's chat what its
/// engine is and what it is doing, `runs` on which engine a manager is.
pub fn cast<'a>(
    scene: &'a Scene,
    org: &'a Org,
    table: &Table,
    chat: impl Fn(Sid) -> (&'static str, SeatState),
    runs: impl Fn(&model::Seat) -> &'static str,
) -> Vec<Body<'a>> {
    let steps = scene.draw.iter().enumerate();
    let all = steps.filter_map(|(place, d)| {
        let (table, who, state, seat, worker) = match &d.what {
            What::Lead { lead } => {
                let person = org.person(lead.split_once('/')?.0)?;
                let seated = scene.seated(person);
                let (_, s) = seated.into_iter().find(|(l, _)| l.key == *lead)?;
                // A manager on another model than the one that is painted here looks like one of that
                // model's workers: the painted face is somebody else's.
                let own = key(&person.id, &s.key) == *lead;
                let who = if own { lead.as_str() } else { runs(s) };
                (person.id.as_str(), who, s.state, scene.lead(lead)?, None)
            }
            What::Slot { group, slot } => {
                let sid = table.at(group, *slot)?;
                let (engine, state) = chat(sid);
                let seat = scene.slot(group, *slot)?;
                (group.as_str(), engine, state, seat, Some(sid))
            }
            _ => return None,
        };
        let (anchor, frames) = scene.pose(who, state)?;
        let rest = scene.pose(who, SeatState::Idle);
        Some(Body {
            place,
            table,
            worker,
            seat,
            state,
            anchor,
            frames,
            idle: rest.is_some_and(|(_, idle)| idle == frames),
        })
    });
    all.collect()
}

/// Which chat has which place at each table. Whoever sits keeps the place while the view is open;
/// an empty one goes to somebody who has none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    seats: HashMap<String, Vec<Option<Sid>>>,
}

impl Table {
    /// Whoever is not among `people` any more leaves with their workers.
    pub fn keep(&mut self, people: &[Person]) {
        self.seats
            .retain(|id, _| people.iter().any(|p| p.id == *id));
    }

    /// Seats the workers of `p` at `places` places: who waits for the user first, then who works,
    /// then who is at rest or was stopped, then who sleeps; the newest chats first among them.
    pub fn seat(&mut self, p: &Person, places: usize, state: impl Fn(Sid) -> SeatState) {
        let seats = self.seats.entry(p.id.clone()).or_default();
        seats.resize(places, None);
        for s in seats.iter_mut() {
            *s = s.filter(|sid| p.branches.contains(sid));
        }
        if !seats.contains(&None) {
            return;
        }
        let mut standing: Vec<Sid> = p.branches.clone();
        standing.retain(|sid| !seats.contains(&Some(*sid)));
        standing.sort_by_key(|sid| match state(*sid) {
            s if s.needs_you() => 0,
            SeatState::Working => 1,
            // One the user stopped is at rest, not away.
            SeatState::Idle | SeatState::Paused | SeatState::Interrupted => 2,
            _ => 3,
        });
        let mut next = standing.into_iter();
        for s in seats.iter_mut().filter(|s| s.is_none()) {
            *s = next.next();
        }
    }

    /// Who sits at place `n` of `person`.
    pub fn at(&self, person: &str, n: usize) -> Option<Sid> {
        *self.seats.get(person)?.get(n)?
    }

    /// The place of `sid` at the table of `person`.
    pub fn place(&self, person: &str, sid: Sid) -> Option<usize> {
        let seats = self.seats.get(person)?;
        seats.iter().position(|s| *s == Some(sid))
    }

    /// The chats of `p` that found no place, in the order of the list.
    pub fn standing<'a>(&'a self, p: &'a Person) -> impl Iterator<Item = Sid> + 'a {
        let all = p.branches.iter().copied();
        all.filter(|sid| self.place(&p.id, *sid).is_none())
    }
}

/// Something the mouse finds in the picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// The scene's egg with this number.
    Egg(usize),
    /// A worker of a person.
    Worker(String, Sid),
    /// A manager: the person.
    Lead(String),
}

/// Everything the mouse can find, from the back to the front: of two in one place the later one is
/// meant. A person is always in front of an egg, and of two people the nearer one is.
pub fn targets(scene: &Scene, people: &[Person], table: &Table) -> Vec<(Target, Cut)> {
    let eggs = scene.eggs.iter().enumerate();
    let mut all: Vec<(Target, Cut)> = eggs
        .filter(|(_, e)| e.when != super::When::Rare)
        .filter_map(|(i, e)| Some((Target::Egg(i), e.hit?)))
        .collect();
    let mut persons: Vec<(i32, Target, Cut)> = Vec::new();
    for p in people {
        let Some(group) = scene.groups.get(&p.id) else {
            continue;
        };
        for (lead, _) in scene.seated(p) {
            let at = &lead.seat;
            persons.push((at.foot[1], Target::Lead(p.id.clone()), at.hit));
        }
        for (n, at) in group.slots.iter().enumerate() {
            if let Some(sid) = table.at(&p.id, n) {
                persons.push((at.foot[1], Target::Worker(p.id.clone(), sid), at.hit));
            }
        }
    }
    persons.sort_by_key(|(foot, ..)| *foot);
    all.extend(persons.into_iter().map(|(_, target, hit)| (target, hit)));
    all
}

/// What is at the art pixel `at`.
pub fn find(targets: &[(Target, Cut)], at: Spot) -> Option<&Target> {
    let mut from_front = targets.iter().rev();
    from_front.find(|(_, hit)| hit.has(at)).map(|(t, _)| t)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{bento, with};
    use super::*;
    use crate::org::fixture::Fixture;
    use femme_proto::Id;
    use std::time::Instant;

    fn person(id: &str, branches: std::ops::Range<u128>) -> Person {
        Person {
            id: id.into(),
            branches: branches.map(Id).collect(),
            ..Person::default()
        }
    }

    fn idle(_: Sid) -> SeatState {
        SeatState::Idle
    }

    #[test]
    fn the_picture_takes_whole_steps_and_a_small_stage_gets_the_tree() {
        assert_eq!(step(960., 660., 1.), Some(2));
        assert_eq!(step(959., 800., 1.), None);
        assert_eq!(step(1400., 659., 1.), None);
        assert_eq!(
            step(480., 330., 2.),
            Some(2),
            "a dense screen has the pixels"
        );
        assert_eq!(step(1600., 1000., 1.), Some(3));
        assert_eq!(step(2200., 1330., 1.), Some(4));
        assert_eq!(step(1280., 880., 1.5), Some(4));
        assert_eq!(step(9000., 9000., 2.), Some(6));
        assert_eq!(step(0., 0., 1.), None);
    }

    #[test]
    fn those_who_wait_and_work_sit_first_and_the_rest_are_counted() {
        let p = person("femme", 0..9);
        let doing = |sid: Sid| match sid.0 {
            8 => SeatState::Waiting,
            7 => SeatState::Working,
            0 => SeatState::Asleep,
            _ => SeatState::Idle,
        };
        let mut t = Table::default();
        t.seat(&p, 6, doing);
        let at: Vec<u128> = (0..6).map(|n| t.at("femme", n).unwrap().0).collect();
        assert_eq!(at, [8, 7, 1, 2, 3, 4]);
        let standing: Vec<u128> = t.standing(&p).map(|s| s.0).collect();
        assert_eq!(standing, [0, 5, 6]);
        assert_eq!(
            standing.len() + at.len(),
            p.branches.len(),
            "nobody is missing"
        );
    }

    #[test]
    fn a_chat_that_broke_sits_first_and_one_the_user_stopped_after_the_working_ones() {
        let p = person("femme", 0..9);
        let doing = |sid: Sid| match sid.0 {
            7 => SeatState::Working,
            6 => SeatState::Crashed,
            5 => SeatState::Failed,
            4 => SeatState::Interrupted,
            3 => SeatState::Paused,
            _ => SeatState::Asleep,
        };
        let mut t = Table::default();
        t.seat(&p, 6, doing);
        let at: Vec<u128> = (0..6).map(|n| t.at("femme", n).unwrap().0).collect();
        assert_eq!(at, [5, 6, 7, 3, 4, 0], "broken, working, stopped, asleep");
        let broke = [SeatState::Crashed, SeatState::Failed];
        assert!(broke.iter().all(|s| s.needs_you() && s.troubled()));
        let stopped = [SeatState::Interrupted, SeatState::Paused];
        assert!(!stopped.iter().any(|s| s.needs_you() || s.troubled()));
        assert!(!SeatState::Asleep.needs_you() && !SeatState::Working.needs_you());
    }

    #[test]
    fn a_manager_on_another_model_looks_like_that_models_workers_and_the_other_one_stays() {
        let scene = bento();
        let table = Table::default();
        let models = [
            ("gemini-4-neon", "antigravity"),
            ("claude-opus-5-6", "claude"),
            ("gpt-6.3-astra", "codex"),
            ("qwen4-35b-a3b", "qwen"),
            ("deepseek-v4.1", "pi"),
            ("a-model-of-2030", "other"),
        ];
        for (at, painted) in [(0, "femme/opus"), (1, "femme/astra")] {
            for (model, engine) in models {
                let mut org = Fixture::new("crowd", Instant::now()).look(Instant::now());
                let femme = org.people.iter_mut().find(|p| p.id == "femme").unwrap();
                femme.seats[at].key = "newcomer".into();
                femme.seats[at].model = model.into();
                femme.seats[at].state = SeatState::Waiting;
                let all = cast(
                    &scene,
                    &org,
                    &table,
                    |_| ("other", SeatState::Idle),
                    |s| engine_of(&s.model),
                );
                let on = |lead: &str| {
                    let seat = scene.lead(lead).unwrap();
                    *all.iter().find(|b| b.seat.foot == seat.foot).unwrap()
                };
                let (anchor, frames) = scene.pose(engine, SeatState::Waiting).unwrap();
                assert_eq!((on(painted).anchor, on(painted).frames), (anchor, frames));
                assert_eq!(on(painted).state, SeatState::Waiting);
                let other = ["femme/astra", "femme/opus"][at];
                let own = scene.pose(other, on(other).state).unwrap().1;
                assert_eq!(on(other).frames, own, "the other one has their own face");
                assert_eq!(all.len(), 9, "nobody is missing");
            }
        }
    }

    /// The count at a table must not read as another table's.
    #[test]
    fn every_count_is_nearest_to_its_own_table_in_every_scene() {
        for (name, files) in super::super::FOLDERS {
            let art = super::super::art::Art::load(files, 2).unwrap_or_else(|e| panic!("{e}"));
            for (person, g) in &art.scene.groups {
                let [mx, my] = g.more;
                let far = |of: &super::super::Group| {
                    let seats = of.leads.iter().map(|l| &l.seat).chain(&of.slots);
                    let off = seats.map(|s| {
                        let [x, y] = s.hit.centre();
                        (x - mx).pow(2) + (y - my).pow(2)
                    });
                    off.min().unwrap()
                };
                let nearest = art.scene.groups.iter().min_by_key(|(_, other)| far(other));
                assert_eq!(nearest.unwrap().0, person, "{name}: {:?}", g.more);
            }
        }
    }

    #[test]
    fn a_worker_keeps_the_place_and_an_empty_one_is_filled() {
        let mut p = person("femme", 0..8);
        let mut t = Table::default();
        t.seat(&p, 6, idle);
        // One who stands begins to wait: whoever sits still keeps the place.
        t.seat(&p, 6, |s| match s.0 {
            7 => SeatState::Waiting,
            _ => SeatState::Idle,
        });
        assert_eq!(t.place("femme", Id(0)), Some(0));
        assert_eq!(t.place("femme", Id(7)), None);
        // One leaves: the place goes to who is standing, nobody else moves.
        p.branches.retain(|s| s.0 != 2);
        t.seat(&p, 6, |s| match s.0 {
            7 => SeatState::Waiting,
            _ => SeatState::Idle,
        });
        assert_eq!(t.place("femme", Id(7)), Some(2));
        assert_eq!(t.place("femme", Id(3)), Some(3));
        assert_eq!(t.standing(&p).map(|s| s.0).collect::<Vec<_>>(), [6]);
        // With three the places after them are empty.
        let few = person("cola", 0..3);
        t.seat(&few, 6, idle);
        assert_eq!(t.at("cola", 2), Some(Id(2)));
        assert_eq!(t.at("cola", 3), None);
        assert_eq!(t.standing(&few).count(), 0);
        // A person goes: nobody is left at their table.
        t.keep(&[few]);
        assert_eq!((t.at("femme", 0), t.at("cola", 2)), (None, Some(Id(2))));
    }

    #[test]
    fn a_person_is_found_before_an_egg_and_the_nearer_of_two_people_first() {
        let org = Fixture::new("crowd", Instant::now()).look(Instant::now());
        // Every egg lies over the whole picture and is clicked.
        let scene = with(|s| {
            for e in s["eggs"].as_array_mut().unwrap() {
                e["when"] = "click".into();
                e["hit"] = serde_json::json!([0, 0, 640, 360]);
            }
        });
        let mut table = Table::default();
        for p in &org.people {
            table.seat(p, scene.groups[&p.id].slots.len(), idle);
        }
        let all = targets(&scene, &org.people, &table);
        assert!(matches!(find(&all, [2, 2]), Some(Target::Egg(_))));
        for p in &org.people {
            for s in &p.seats {
                let key = super::super::key(&p.id, &s.key);
                let at = scene.lead(&key).unwrap().hit.centre();
                assert_eq!(find(&all, at), Some(&Target::Lead(p.id.clone())), "{key}");
            }
            for n in 0..scene.groups[&p.id].slots.len() {
                let Some(sid) = table.at(&p.id, n) else {
                    continue;
                };
                let at = scene.slot(&p.id, n).unwrap().hit.centre();
                let worker = Target::Worker(p.id.clone(), sid);
                assert_eq!(find(&all, at), Some(&worker), "{} {n}", p.id);
            }
        }
        // A rare egg is nothing to click.
        let rare = targets(&bento(), &org.people, &table);
        assert_eq!(find(&rare, [2, 2]), None);
    }

    #[test]
    fn of_two_people_in_one_place_the_nearer_one_is_meant() {
        let org = Fixture::new("crowd", Instant::now()).look(Instant::now());
        let scene = with(|s| {
            s["groups"]["desk"]["slots"][0]["hit"] = serde_json::json!([0, 0, 640, 360]);
            s["groups"]["desk"]["slots"][0]["foot"] = serde_json::json!([282, 1]);
        });
        let mut table = Table::default();
        for p in &org.people {
            table.seat(p, 6, idle);
        }
        let all = targets(&scene, &org.people, &table);
        let at = scene.lead("cola/opus").unwrap().hit.centre();
        assert_eq!(find(&all, at), Some(&Target::Lead("cola".into())));
    }
}
