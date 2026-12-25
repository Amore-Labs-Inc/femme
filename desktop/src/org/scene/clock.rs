//! Who moves in a scene, and when: the conductor. A scene is a still picture that is quietly alive.
//! Everybody and everything rests on its first frame; now and then one person has a turn and one of
//! the surroundings plays, far from each other, and once in some minutes an egg comes, alone.
//!
//! Everything is a function of the milliseconds the view hands in, and [`Conductor::turn`] says how long
//! until the picture is another one, so the view sleeps until then.

use std::collections::HashMap;

use super::places::Body;
use super::{Cut, Frame, Loop, Scene, Spot, When};
use crate::rng::Rng;

/// Nothing is going to change.
pub const NEVER: u64 = u64::MAX;

/// Nothing moves for this long after the scene opens or comes back into view, in ms.
pub const QUIET: u64 = 2000;
/// From the start of one person's turn to the start of the next, in ms: the least and the most.
pub const TURNS: [u64; 2] = [5000, 9000];
/// How long the surroundings are still between two loops.
pub const STILL: [u64; 2] = [3000, 6000];
/// How long a loop plays, about: whole rounds, at least one.
const LOOP: u64 = 2500;
/// How long somebody moves who works, waits or sleeps.
const NOD: u64 = 1000;
/// A blink is at least and at most this long, whatever the art says.
const BLINK: [u64; 2] = [90, 400];
/// Two that move are at least this far apart, in art pixels: farther than a table is wide.
pub const APART: i32 = 120;
/// The next person is this far from the last one, if anybody is: across the room.
const ACROSS: i32 = 200;
/// A change this late was not drawn when it was due: nobody was looking.
const MISSED: u64 = 1000;

/// Somebody or something that can move.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Who {
    /// Whoever is painted at this step of the draw list.
    Person(usize),
    /// The scene's loop with this number.
    Loop(usize),
    /// The scene's egg with this number.
    Egg(usize),
}

/// Something in motion: from the first picture that is not the one it rests on until it rests again.
#[derive(Clone, Debug)]
struct Play {
    who: Who,
    /// The frames it goes through and how long each shows.
    steps: Vec<(usize, u64)>,
    since: u64,
    /// The picture it rests on: with another one it is in another state, and its turn is over.
    rest: Cut,
    /// Where it is, and at whose table.
    area: Cut,
    table: Option<String>,
}

impl Play {
    fn end(&self) -> u64 {
        self.since + self.steps.iter().map(|(_, ms)| ms).sum::<u64>()
    }

    /// The frame at `now` and how long until the next one; `None` once it is over.
    fn at(&self, now: u64) -> Option<(usize, u64)> {
        let mut into = now.saturating_sub(self.since);
        for (frame, ms) in &self.steps {
            if into < *ms {
                return Some((*frame, ms - into));
            }
            into -= ms;
        }
        None
    }

    /// Whether somebody at `at`, at the table `table`, is far enough from it to move too.
    fn far_from(&self, at: Spot, table: &str) -> bool {
        self.table.as_deref() != Some(table) && gap(self.area, at) >= f64::from(APART)
    }
}

/// How far `to` is from `area`, in art pixels.
fn gap(area: Cut, to: Spot) -> f64 {
    let off = |at: i32, from: i32, len: i32| (from - at).max(at - (from + len)).max(0);
    let (x, y) = (off(to[0], area.x, area.w), off(to[1], area.y, area.h));
    f64::from(x).hypot(f64::from(y))
}

fn dot([x, y]: Spot) -> Cut {
    Cut { x, y, w: 0, h: 0 }
}

/// The first picture that is another one than the one it rests on: without one it is a still.
fn second(frames: &[Frame]) -> Option<usize> {
    let rest = frames.first()?.src;
    frames.iter().position(|f| f.src != rest)
}

/// `rounds` times through `frames`, which are not a still, from the first change to the last: how it
/// rests is no part of it.
fn rounds(frames: &[Frame], rounds: u64) -> Vec<(usize, u64)> {
    let mut steps: Vec<(usize, u64)> = Vec::new();
    for _ in 0..rounds {
        for (i, f) in frames.iter().enumerate() {
            match steps.last_mut() {
                // The same picture again is no change.
                Some((last, ms)) if frames[*last].src == f.src => *ms += f.ms,
                _ => steps.push((i, f.ms)),
            }
        }
    }
    steps.remove(0);
    while steps
        .last()
        .is_some_and(|(i, _)| frames[*i].src == frames[0].src)
    {
        steps.pop();
    }
    steps
}

/// The conductor of one scene.
#[derive(Debug)]
pub struct Conductor {
    rng: Rng,
    plays: Vec<Play>,
    /// When the next person has their turn, and when the next loop plays.
    person: u64,
    around: u64,
    /// The rare egg that is next, and when.
    rare: Option<(usize, u64)>,
    /// Since when nothing moves because nobody sees it; `None` while it runs.
    resting: Option<u64>,
    /// The moment the last answer named: one that passed long ago was not drawn.
    due: u64,
    /// How many turns each place has had.
    turns: HashMap<usize, u32>,
    last: Option<(usize, String, Spot)>,
    last_loop: Option<usize>,
}

impl Conductor {
    /// Nothing moves yet; the first rare egg of `scene` is on its way.
    pub fn new(scene: &Scene, seed: u64) -> Self {
        let mut c = Conductor {
            rng: Rng::new(seed),
            plays: Vec::new(),
            person: NEVER,
            around: NEVER,
            rare: None,
            resting: Some(0),
            due: NEVER,
            turns: HashMap::new(),
            last: None,
            last_loop: None,
        };
        c.plan_rare(scene, 0);
        c
    }

    fn between(&mut self, [least, most]: [u64; 2]) -> u64 {
        let span = u32::try_from(most - least).unwrap_or(u32::MAX);
        least + u64::from(self.rng.below(span.saturating_add(1)))
    }

    fn one_of<T: Copy>(&mut self, all: &[T]) -> Option<T> {
        let n = self.rng.below(all.len() as u32) as usize;
        all.get(n).copied()
    }

    fn plan_rare(&mut self, scene: &Scene, now: u64) {
        let all = scene.eggs.iter().enumerate();
        let rare: Vec<usize> = all
            .filter(|(_, e)| e.when == When::Rare)
            .map(|(i, _)| i)
            .collect();
        self.rare = self.one_of(&rare).map(|i| {
            let wait = self.between(scene.eggs[i].every);
            (i, now + wait)
        });
    }

    /// Everything rests until the next [`Conductor::turn`]: it is covered, or nothing should move.
    pub fn rest(&mut self, now: u64) {
        self.plays.clear();
        self.due = NEVER;
        self.resting.get_or_insert(now);
    }

    /// It is seen (again), after nobody saw it since `from`: it begins quietly, and what would have
    /// come in the meantime does not.
    fn wake(&mut self, from: u64, now: u64) {
        self.resting = None;
        self.plays.clear();
        self.person = now + self.between([QUIET, TURNS[0]]);
        self.around = now + self.between([QUIET, STILL[1]]);
        if let Some((_, at)) = &mut self.rare {
            *at += now - from;
        }
    }

    /// Takes in that it is `now` and who is there, and answers how long until the picture changes.
    /// Whoever's turn is over rests, and whose time has come begins, as far as there is room for it.
    pub fn turn(&mut self, scene: &Scene, cast: &[Body], now: u64) -> u64 {
        if let Some(from) = self.resting {
            self.wake(from, now);
        } else if self.due != NEVER && now > self.due + MISSED {
            self.wake(self.due, now);
        }
        self.plays.retain(|p| {
            let there = match p.who {
                Who::Person(n) => cast
                    .iter()
                    .any(|b| b.place == n && b.frames.first().is_some_and(|f| f.src == p.rest)),
                _ => true,
            };
            there && now < p.end()
        });
        if self.egg().is_none() {
            match self.rare {
                // It waits until everything rests, and nothing begins before it.
                Some((i, at)) if at <= now => {
                    if self.plays.is_empty() {
                        self.start_egg(scene, i, now);
                        self.plan_rare(scene, now);
                    }
                }
                _ => {
                    self.next_person(cast, now);
                    self.next_loop(scene, now);
                }
            }
        }
        let wait = self.wait(now);
        self.due = now.saturating_add(wait);
        wait
    }

    /// The egg that plays.
    fn egg(&self) -> Option<&Play> {
        self.plays.iter().find(|p| matches!(p.who, Who::Egg(_)))
    }

    fn wait(&self, now: u64) -> u64 {
        let steps = self.plays.iter().filter_map(|p| Some(p.at(now)?.1));
        let next = steps.min().unwrap_or(NEVER);
        let rare = self.rare.map_or(NEVER, |(_, at)| at);
        if self.egg().is_some() || rare <= now {
            return next;
        }
        let begins = self.person.min(self.around).min(rare);
        next.min(match begins {
            NEVER => NEVER,
            at => at.saturating_sub(now),
        })
    }

    /// Sets egg `i` off, at once and alone; not while another plays, nor while everything rests.
    pub fn trigger(&mut self, scene: &Scene, i: usize, now: u64) {
        if self.egg().is_none() && self.resting.is_none() {
            self.start_egg(scene, i, now);
        }
    }

    fn start_egg(&mut self, scene: &Scene, i: usize, now: u64) {
        let egg = &scene.eggs[i];
        let show = &egg.show;
        let once = show.frames.iter().enumerate().map(|(n, f)| (n, f.ms));
        let steps: Vec<(usize, u64)> = (0..egg.plays).flat_map(|_| once.clone()).collect();
        self.plays = vec![Play {
            who: Who::Egg(i),
            steps,
            since: now,
            rest: Cut::default(),
            area: area(show),
            table: None,
        }];
        let end = self.plays[0].end();
        // After it the picture is still for a while, whatever fell due meanwhile.
        self.person = end + self.between(TURNS);
        self.around = end + self.between(STILL);
        if let Some((_, at)) = &mut self.rare {
            *at = (*at).max(end + TURNS[1]);
        }
    }

    fn next_person(&mut self, cast: &[Body], now: u64) {
        let can: Vec<Body> = cast
            .iter()
            .filter(|b| second(b.frames).is_some())
            .copied()
            .collect();
        if can.is_empty() {
            self.person = NEVER;
            return;
        }
        if self.person == NEVER {
            self.person = now + self.between(TURNS);
        }
        if self.person > now {
            return;
        }
        // One who has just sat down has missed nothing.
        let known = can.iter().filter_map(|b| self.turns.get(&b.place));
        let fewest = known.min().copied().unwrap_or(0);
        for b in &can {
            self.turns.entry(b.place).or_insert(fewest);
        }
        let Some(b) = self.pick(&can) else {
            // Nobody is far enough from what moves: when that rests somebody will be.
            let end = self.plays.iter().map(Play::end).max().unwrap_or(now);
            self.person = end + self.between([500, QUIET]);
            return;
        };
        let small = second(b.frames).unwrap_or(0);
        let steps = if b.idle {
            vec![(small, b.frames[small].ms.clamp(BLINK[0], BLINK[1]))]
        } else {
            let times = 2 + self.rng.below(2) as usize;
            let all = 2 * times - 1;
            let step = |n| if n % 2 == 0 { small } else { 0 };
            (0..all).map(|n| (step(n), NOD / all as u64)).collect()
        };
        *self.turns.entry(b.place).or_default() += 1;
        self.last = Some((b.place, b.table.to_owned(), b.at()));
        self.plays.push(Play {
            who: Who::Person(b.place),
            steps,
            since: now,
            rest: b.frames[0].src,
            area: dot(b.at()),
            table: Some(b.table.to_owned()),
        });
        self.person = now + self.between(TURNS);
    }

    /// Whose turn it is: somebody far from what moves, not the last one nor anybody near them, and of
    /// those one with the fewest turns so far, across the room if there is one.
    fn pick<'a>(&mut self, can: &[Body<'a>]) -> Option<Body<'a>> {
        let last = self.last.clone();
        let from_last = |b: &Body| {
            last.as_ref().map_or(f64::MAX, |(_, table, at)| {
                if table == b.table {
                    0.
                } else {
                    gap(dot(*at), b.at())
                }
            })
        };
        let only = can.len() == 1;
        let free: Vec<Body<'a>> = can
            .iter()
            .filter(|b| self.plays.iter().all(|p| p.far_from(b.at(), b.table)))
            .filter(|b| only || last.as_ref().is_none_or(|(place, ..)| *place != b.place))
            .copied()
            .collect();
        let had = |b: &Body| self.turns.get(&b.place).copied().unwrap_or(0);
        let fewest = free.iter().map(had).min()?;
        let those = |far: i32, most: u32| -> Vec<Body<'a>> {
            let far = |b: &&Body<'a>| from_last(b) >= f64::from(far);
            let due = |b: &&Body<'a>| had(b) <= most;
            free.iter().filter(far).filter(due).copied().collect()
        };
        // With only people near the last one left over, somebody goes before them from whom one of
        // those is across the room, so the next turn is theirs. Somebody in the middle of the room is
        // never far from anybody: they come when they are two turns behind.
        let left = those(0, fewest);
        let mut between = those(ACROSS, fewest + 1);
        between.retain(|b| {
            let mut off = left.iter().map(|l| gap(dot(b.at()), l.at()));
            off.any(|off| off >= f64::from(ACROSS))
        });
        let tiers = [
            those(ACROSS, fewest),
            between,
            those(APART, fewest),
            those(APART, fewest + 1),
            left,
        ];
        let of = tiers.into_iter().find(|t| !t.is_empty())?;
        self.one_of(&of)
    }

    fn next_loop(&mut self, scene: &Scene, now: u64) {
        let all = scene.loops.iter().enumerate();
        let can: Vec<usize> = all
            .filter(|(_, l)| second(&l.frames).is_some())
            .map(|(i, _)| i)
            .collect();
        if can.is_empty() {
            self.around = NEVER;
            return;
        }
        if self.around > now {
            return;
        }
        let far = |l: &Loop| {
            self.plays.iter().all(|p| match (&p.table, p.who) {
                (Some(_), Who::Person(_)) => gap(area(l), [p.area.x, p.area.y]) >= f64::from(APART),
                _ => false,
            })
        };
        let free: Vec<usize> = can
            .iter()
            .filter(|i| far(&scene.loops[**i]))
            .filter(|i| can.len() == 1 || self.last_loop != Some(**i))
            .copied()
            .collect();
        let Some(i) = self.one_of(&free) else {
            let end = self.plays.iter().map(Play::end).max().unwrap_or(now);
            self.around = end + self.between([500, QUIET]);
            return;
        };
        let l = &scene.loops[i];
        let all: u64 = l.frames.iter().map(|f| f.ms).sum();
        let play = Play {
            who: Who::Loop(i),
            steps: rounds(&l.frames, ((LOOP + all / 2) / all).max(1)),
            since: now,
            rest: l.frames[0].src,
            area: area(l),
            table: None,
        };
        self.around = play.end() + self.between(STILL);
        self.last_loop = Some(i);
        self.plays.push(play);
    }

    /// Which frame `who` shows at `now`: the first one unless it is its turn; `None` for an egg that
    /// does not play, which is not there.
    pub fn frame(&self, who: Who, now: u64) -> Option<usize> {
        let play = self.plays.iter().find(|p| p.who == who);
        let frame = play.and_then(|p| p.at(now)).map(|(frame, _)| frame);
        match who {
            Who::Egg(_) => frame,
            _ => Some(frame.unwrap_or(0)),
        }
    }

    /// Who moves.
    #[cfg(test)]
    pub fn moving(&self) -> Vec<Who> {
        self.plays.iter().map(|p| p.who).collect()
    }
}

/// Where a loop or an egg is painted.
fn area(l: &Loop) -> Cut {
    let side = |of: fn(&Cut) -> i32| l.frames.iter().map(|f| of(&f.src)).max().unwrap_or(0);
    Cut {
        x: l.x,
        y: l.y,
        w: side(|c| c.w),
        h: side(|c| c.h),
    }
}

#[cfg(test)]
mod tests;
