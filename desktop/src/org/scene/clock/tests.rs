//! The conductor over whole minutes: every scene that ships, with everybody the fakes put there.

use std::collections::HashSet;
use std::time::Instant;

use super::super::art::Art;
use super::super::places::{self, Table};
use super::super::tests::{bento, with};
use super::super::FOLDERS;
use super::*;
use crate::org::fixture::{branch_look, Fixture};
use crate::org::model::{Org, SeatState};

const MINUTE: u64 = 60_000;

/// A scene with the people of a fake at its tables.
struct Room {
    scene: Scene,
    org: Org,
    table: Table,
}

fn room(scene: Scene, fake: &str) -> Room {
    let org = Fixture::new(fake, Instant::now()).look(Instant::now());
    let mut table = Table::default();
    for p in &org.people {
        let places = scene.groups[&p.id].slots.len();
        table.seat(p, places, |sid| branch_look(sid).unwrap().1);
    }
    Room { scene, org, table }
}

impl Room {
    fn cast(&self) -> Vec<Body<'_>> {
        let chat = |sid| {
            let (agent, state) = branch_look(sid).unwrap();
            (places::engine(agent), state)
        };
        places::cast(&self.scene, &self.org, &self.table, chat, |s| {
            places::engine_of(&s.model)
        })
    }

    /// The picture everybody and everything shows at `now`.
    fn picture(&self, c: &Conductor, now: u64) -> Vec<Option<Cut>> {
        let loops = self.scene.loops.iter().enumerate();
        let eggs = self.scene.eggs.iter().enumerate();
        let mut all: Vec<Option<Cut>> = self
            .cast()
            .iter()
            .map(|b| Some(b.frames[c.frame(Who::Person(b.place), now).unwrap()].src))
            .collect();
        all.extend(loops.map(|(i, l)| Some(l.frames[c.frame(Who::Loop(i), now).unwrap()].src)));
        all.extend(eggs.map(|(i, e)| Some(e.show.frames[c.frame(Who::Egg(i), now)?].src)));
        all
    }

    fn at(&self, who: Who) -> Cut {
        match who {
            Who::Person(n) => dot(self.cast().iter().find(|b| b.place == n).unwrap().at()),
            Who::Loop(i) => area(&self.scene.loops[i]),
            Who::Egg(i) => area(&self.scene.eggs[i].show),
        }
    }
}

/// Goes from one wake-up to the next until `end`, and hands each to `look`.
fn run(r: &Room, c: &mut Conductor, from: u64, end: u64, mut look: impl FnMut(&Conductor, u64)) {
    let cast = r.cast();
    let mut now = from;
    while now < end {
        let wait = c.turn(&r.scene, &cast, now);
        look(c, now);
        if wait == NEVER {
            return;
        }
        assert!(wait > 0, "it would not sleep");
        now += wait;
    }
}

fn every_scene() -> Vec<(&'static str, Scene)> {
    let all = FOLDERS.iter();
    all.map(|(name, files)| (*name, Art::load(files, 2).unwrap().scene))
        .collect()
}

/// Ten minutes in every scene, for every fake: this is what the user looks at.
#[test]
fn never_more_than_two_move_far_apart_and_everybody_has_a_turn() {
    for (name, scene) in every_scene() {
        for fake in ["crowd", "quiet", "busy", "waiting", "failed"] {
            let r = room(scene.clone(), fake);
            let bodies = r.cast();
            for seed in 0..12 {
                let case = format!("{name}, {fake}, seed {seed}");
                let mut c = Conductor::new(&r.scene, seed);
                let mut had: HashSet<usize> = HashSet::new();
                let mut turns: Vec<(u64, usize)> = Vec::new();
                let mut eggs: Vec<u64> = Vec::new();
                let mut before: Vec<Who> = Vec::new();
                let (mut wakes, mut idle_wakes) = (0, 0);
                let mut shown = r.picture(&c, 0);
                run(&r, &mut c, 0, 10 * MINUTE, |c, now| {
                    let moving = c.moving();
                    assert!(moving.is_empty() || now >= QUIET, "{case}: {now}");
                    assert!(moving.len() <= 2, "{case}: {moving:?}");
                    if moving.iter().any(|w| matches!(w, Who::Egg(_))) {
                        assert_eq!(moving.len(), 1, "{case}: an egg is alone");
                    }
                    if let [a, b] = moving[..] {
                        let people = [a, b]
                            .iter()
                            .filter(|w| matches!(w, Who::Person(_)))
                            .count();
                        assert_eq!(people, 1, "{case}: a person and a loop");
                        let (person, other) = match a {
                            Who::Person(_) => (a, b),
                            _ => (b, a),
                        };
                        let p = r.at(person);
                        let off = gap(r.at(other), [p.x, p.y]);
                        assert!(
                            off >= f64::from(APART),
                            "{case}: {off} between {a:?}, {b:?}"
                        );
                    }
                    for who in moving.iter().filter(|w| !before.contains(w)) {
                        match who {
                            Who::Person(n) => {
                                had.insert(*n);
                                turns.push((now, *n));
                            }
                            Who::Egg(_) => eggs.push(now),
                            Who::Loop(_) => {}
                        }
                    }
                    before = moving;
                    let is = r.picture(c, now);
                    wakes += 1;
                    idle_wakes += usize::from(is == shown);
                    shown = is;
                });
                assert_eq!(had.len(), bodies.len(), "{case}: somebody never moved");
                for two in turns.windows(2) {
                    let ((from, a), (to, b)) = (two[0], two[1]);
                    assert_ne!(a, b, "{case}: twice in a row");
                    assert!(to - from >= TURNS[0], "{case}: {}", to - from);
                    let egg = eggs.iter().any(|e| (from..to).contains(e));
                    assert!(egg || to - from <= TURNS[1] + 3500, "{case}: {}", to - from);
                }
                for two in eggs.windows(2) {
                    let wait = two[1] - two[0];
                    assert!((2 * MINUTE..=6 * MINUTE + 5000).contains(&wait), "{case}");
                }
                assert!((1..=5).contains(&eggs.len()), "{case}: {} eggs", eggs.len());
                // It wakes for a change of the picture; the first look and one that finds nobody far
                // enough are the few that show the same.
                assert!(
                    idle_wakes * 50 <= wakes,
                    "{case}: {idle_wakes} of {wakes} for nothing"
                );
            }
        }
    }
}

/// A redraw costs battery: while everything rests there is none until something begins to move.
#[test]
fn from_rest_nothing_is_drawn_until_something_begins() {
    for (name, scene) in every_scene() {
        let r = room(scene, "crowd");
        for seed in 0..5 {
            let mut c = Conductor::new(&r.scene, seed);
            let mut last: Option<(Vec<Option<Cut>>, bool)> = None;
            let mut begun = 0;
            run(&r, &mut c, 0, 10 * MINUTE, |c, now| {
                let (picture, rests) = (r.picture(c, now), c.moving().is_empty());
                if let Some((before, true)) = &last {
                    assert!(!rests, "{name}, seed {seed}: woken for nothing at {now}");
                    assert_ne!(before, &picture, "{name}, seed {seed}: the same at {now}");
                    begun += 1;
                }
                last = Some((picture, rests));
            });
            assert!(begun > 50, "{name}, seed {seed}: {begun} beginnings");
        }
    }
}

#[test]
fn the_next_one_is_across_the_room() {
    let r = room(bento(), "crowd");
    let (mut near, mut all) = (0, 0);
    for seed in 0..20 {
        let mut c = Conductor::new(&r.scene, seed);
        let mut last: Option<Cut> = None;
        run(&r, &mut c, 0, 10 * MINUTE, |c, _| {
            let person = |w: &Who| matches!(w, Who::Person(_));
            let Some(at) = c.moving().into_iter().find(person).map(|w| r.at(w)) else {
                return;
            };
            if let Some(from) = last.replace(at).filter(|l| *l != at) {
                all += 1;
                near += usize::from(gap(from, [at.x, at.y]) < f64::from(ACROSS));
            }
        });
    }
    assert!(near * 10 < all, "{near} of {all} were near the last one");
}

#[test]
fn a_turn_is_one_blink_or_two_or_three_nods_and_it_ends_at_rest() {
    let r = room(bento(), "crowd");
    let cast = r.cast();
    let mut c = Conductor::new(&r.scene, 4);
    let mut seen = HashSet::new();
    run(&r, &mut c, 0, 30 * MINUTE, |c, now| {
        for p in c.plays.iter().filter(|p| p.since == now) {
            let Who::Person(n) = p.who else { continue };
            let b = cast.iter().find(|b| b.place == n).unwrap();
            let long = p.end() - now;
            let small = p.steps.iter().filter(|(f, _)| *f != 0).count();
            if b.idle {
                assert_eq!((p.steps.len(), small), (1, 1));
                assert!((BLINK[0]..=BLINK[1]).contains(&long), "{long}");
            } else {
                assert!((2..=3).contains(&small), "{small}");
                assert!((NOD - 5..=NOD).contains(&long), "{long}");
                seen.insert((b.state.word(), small));
            }
            assert_ne!(p.steps.first().unwrap().0, 0, "it begins with a change");
            assert_ne!(p.steps.last().unwrap().0, 0, "and rests after the last");
        }
    });
    for state in [SeatState::Working, SeatState::Waiting, SeatState::Asleep] {
        assert!(seen.iter().any(|(s, _)| *s == state.word()), "{state:?}");
    }
}

#[test]
fn a_loop_plays_whole_rounds_for_two_to_three_seconds_and_a_still_never() {
    let frames = |ms: &[u64]| -> Vec<Frame> {
        let src = |i| Cut::from([i as i32, 0, 1, 1]);
        let all = ms.iter().enumerate();
        all.map(|(i, ms)| Frame {
            src: src(i),
            ms: *ms,
        })
        .collect()
    };
    assert_eq!(rounds(&frames(&[400, 300, 200]), 1), [(1, 300), (2, 200)]);
    let twice = [(1, 300), (2, 200), (0, 400), (1, 300), (2, 200)];
    assert_eq!(rounds(&frames(&[400, 300, 200]), 2), twice);
    // The same picture twice is one that stands longer; a loop that is only that picture is a still.
    let mut f = frames(&[100, 100, 100, 100]);
    f[2].src = f[1].src;
    f[3].src = f[0].src;
    assert_eq!(rounds(&f, 1), [(1, 200)]);
    f[1].src = f[0].src;
    f[2].src = f[0].src;
    assert_eq!(second(&f), None);

    let r = room(bento(), "crowd");
    let stills = r.scene.loops.iter().filter(|l| second(&l.frames).is_none());
    let moving = r.scene.loops.len() - stills.count();
    let mut played = HashSet::new();
    let mut last: Option<(usize, u64)> = None;
    let mut c = Conductor::new(&r.scene, 9);
    run(&r, &mut c, 0, 10 * MINUTE, |c, now| {
        for p in c.plays.iter().filter(|p| p.since == now) {
            let Who::Loop(i) = p.who else { continue };
            assert!(
                (1500..=3500).contains(&(p.end() - now)),
                "{}",
                p.end() - now
            );
            played.insert(i);
            if let Some((before, end)) = last.replace((i, p.end())) {
                assert!(before != i || moving == 1, "another one");
                assert!(now - end >= STILL[0], "{}", now - end);
            }
        }
    });
    assert_eq!(played.len(), moving);
}

#[test]
fn a_changed_state_shows_at_once_and_ends_the_turn() {
    let mut r = room(bento(), "crowd");
    let mut c = Conductor::new(&r.scene, 2);
    let mut now = 0;
    let who = loop {
        now += c.turn(&r.scene, &r.cast(), now);
        let person = |w: &Who| matches!(w, Who::Person(_));
        c.turn(&r.scene, &r.cast(), now);
        if let Some(Who::Person(n)) = c.moving().into_iter().find(person) {
            if r.cast().iter().any(|b| b.place == n && b.worker.is_none()) {
                break n;
            }
        }
    };
    assert_ne!(c.frame(Who::Person(who), now), Some(0));
    for s in r.org.people.iter_mut().flat_map(|p| &mut p.seats) {
        s.state = match s.state {
            SeatState::Waiting => SeatState::Working,
            _ => SeatState::Waiting,
        };
    }
    c.turn(&r.scene, &r.cast(), now + 1);
    assert_eq!(c.frame(Who::Person(who), now + 1), Some(0));
    assert!(!c.moving().contains(&Who::Person(who)));
}

#[test]
fn a_clicked_egg_plays_once_at_once_and_alone() {
    let scene = with(|s| {
        s["eggs"][0]["when"] = "click".into();
        s["eggs"][0]["plays"] = 2.into();
        s["eggs"][1]["when"] = "hover".into();
    });
    let r = room(scene, "crowd");
    let one: u64 = r.scene.eggs[0].show.frames.iter().map(|f| f.ms).sum();
    let mut c = Conductor::new(&r.scene, 1);
    c.trigger(&r.scene, 0, 0);
    assert!(c.moving().is_empty(), "nothing plays before it is seen");
    // Somebody is in the middle of their turn.
    let mut now = 0;
    while c.moving().is_empty() {
        now += c.turn(&r.scene, &r.cast(), now);
        c.turn(&r.scene, &r.cast(), now);
    }
    assert_eq!(c.frame(Who::Egg(0), now), None, "not there at rest");
    c.trigger(&r.scene, 0, now);
    c.trigger(&r.scene, 0, now + 5);
    c.trigger(&r.scene, 1, now + 5);
    assert_eq!(c.moving(), [Who::Egg(0)], "a second one changes nothing");
    assert_eq!(c.frame(Who::Egg(0), now), Some(0));
    let end = now + 2 * one;
    run(&r, &mut c, now, end, |c, at| {
        if at < end {
            assert_eq!(c.moving(), [Who::Egg(0)], "nothing new begins");
        }
    });
    let wait = c.turn(&r.scene, &r.cast(), end);
    assert!(c.moving().is_empty() && wait >= QUIET);
    c.trigger(&r.scene, 1, end);
    assert_eq!(c.moving(), [Who::Egg(1)]);
}

#[test]
fn it_begins_quietly_again_after_nobody_saw_it_and_catches_up_on_nothing() {
    let r = room(bento(), "crowd");
    for hidden in [true, false] {
        let mut c = Conductor::new(&r.scene, 5);
        let mut now = 0;
        while now < MINUTE {
            now += c.turn(&r.scene, &r.cast(), now);
        }
        let egg = c.rare.unwrap().1;
        // Covered it is told so; hidden it is only not asked any more, from the next change on.
        let from = if hidden {
            now
        } else {
            c.rest(now);
            c.rest(now + 9);
            assert!(c.moving().is_empty());
            now
        };
        let back = from + 3 * 60 * MINUTE;
        let wait = c.turn(&r.scene, &r.cast(), back);
        assert!(
            c.moving().is_empty() && wait >= QUIET,
            "hidden: {hidden}, {wait}"
        );
        assert_eq!(
            c.rare.unwrap().1,
            egg + (back - from),
            "the egg waits as long as before"
        );
    }
}

#[test]
fn a_scene_where_nothing_can_move_waits_for_nothing() {
    let r = room(
        with(|s| {
            s["eggs"] = serde_json::json!([]);
            for l in s["loops"].as_array_mut().unwrap() {
                l["frames"].as_array_mut().unwrap().truncate(1);
            }
        }),
        "crowd",
    );
    let mut c = Conductor::new(&r.scene, 3);
    assert_eq!(c.turn(&r.scene, &[], 0), NEVER);
    // Somebody comes in: they have their turn in time.
    let wait = c.turn(&r.scene, &r.cast()[..1], 50_000);
    assert!((TURNS[0]..=TURNS[1]).contains(&wait), "{wait}");
    c.turn(&r.scene, &r.cast()[..1], 50_000 + wait);
    assert_eq!(c.moving().len(), 1);
}
