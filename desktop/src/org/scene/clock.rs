//! When a scene's pictures change. Everything is a function of the milliseconds since the view
//! opened, so the view can ask for the next moment something really changes and sleep until then.

use super::{Frame, Scene, When};
use crate::rng::Rng;

/// The least time between two redraws for the animation, in ms: changes that fall close together
/// are shown together. A redraw is the whole window's, and with everybody at their own point of their
/// own loop something changes every few ms: this is what the picture costs. Nearly every frame of the
/// art shows for as long or longer.
pub const PACE: u64 = 200;
/// Nothing is going to change.
pub const NEVER: u64 = u64::MAX;

/// Which of `frames` shows at `t` ms, repeating, and how long until the next one.
pub fn at(frames: &[Frame], t: u64) -> (usize, u64) {
    let all: u64 = frames.iter().map(|f| f.ms).sum();
    if frames.len() < 2 || all == 0 {
        return (0, NEVER);
    }
    let mut into = t % all;
    for (i, f) in frames.iter().enumerate() {
        if into < f.ms {
            return (i, f.ms - into);
        }
        into -= f.ms;
    }
    (0, NEVER)
}

/// How far into their loop the `n`th person starts: neighbours do not nod together, and the steps
/// are whole [`PACE`]s, so they do not each cost a redraw of their own.
pub fn stagger(n: usize) -> u64 {
    (n as u64 * 7 % 11) * PACE
}

/// Which eggs are playing, and when the next rare one comes.
#[derive(Debug)]
pub struct Eggs {
    rng: Rng,
    /// The rare egg that is next and the moment it comes.
    rare: Option<(usize, u64)>,
    /// The eggs that play, each since when.
    playing: Vec<(usize, u64)>,
}

impl Eggs {
    /// Nothing plays; the first rare egg of `scene` is on its way.
    pub fn new(scene: &Scene, seed: u64) -> Self {
        let mut eggs = Eggs {
            rng: Rng::new(seed),
            rare: None,
            playing: Vec::new(),
        };
        eggs.plan(scene, 0);
        eggs
    }

    fn plan(&mut self, scene: &Scene, now: u64) {
        let all = scene.eggs.iter().enumerate();
        let rare: Vec<usize> = all
            .filter(|(_, e)| e.when == When::Rare)
            .map(|(i, _)| i)
            .collect();
        let one = self.rng.below(rare.len() as u32) as usize;
        self.rare = rare.get(one).map(|i| {
            let [least, most] = scene.eggs[*i].every;
            let span = u32::try_from(most - least).unwrap_or(u32::MAX);
            (*i, now + least + u64::from(self.rng.below(span)))
        });
    }

    /// How long egg `i` plays.
    fn length(scene: &Scene, i: usize) -> u64 {
        let egg = &scene.eggs[i];
        egg.show.frames.iter().map(|f| f.ms).sum::<u64>() * egg.plays
    }

    /// Takes in that it is `now`: what has played is over, and a rare egg whose time has come
    /// starts, one at a time.
    pub fn turn(&mut self, scene: &Scene, now: u64) {
        self.playing
            .retain(|(i, since)| now < since + Self::length(scene, *i));
        if let Some((i, _)) = self.rare.filter(|(_, at)| *at <= now) {
            self.playing.push((i, now));
            self.plan(scene, now + Self::length(scene, i));
        }
    }

    /// Sets egg `i` off, unless it is playing.
    pub fn trigger(&mut self, i: usize, now: u64) {
        if self.playing.iter().all(|(p, _)| *p != i) {
            self.playing.push((i, now));
        }
    }

    /// The frame of egg `i` at `now`, when it plays, and how long until that changes.
    pub fn frame(&self, scene: &Scene, i: usize, now: u64) -> Option<(usize, u64)> {
        let (_, since) = self.playing.iter().find(|(p, _)| *p == i)?;
        let into = now.saturating_sub(*since);
        if into >= Self::length(scene, i) {
            return None;
        }
        let (frame, left) = at(&scene.eggs[i].show.frames, into);
        // The only frame there is has an end too.
        Some((frame, left.min(Self::length(scene, i) - into)))
    }

    /// How long until the next rare egg comes.
    pub fn wait(&self, now: u64) -> u64 {
        self.rare.map_or(NEVER, |(_, at)| at.saturating_sub(now))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{bento, with};
    use super::super::Cut;
    use super::*;

    fn frames(ms: &[u64]) -> Vec<Frame> {
        let src = Cut::default();
        ms.iter().map(|ms| Frame { src, ms: *ms }).collect()
    }

    #[test]
    fn a_loop_shows_each_frame_for_its_time_and_says_when_it_changes() {
        let f = frames(&[320, 200, 260]);
        assert_eq!(at(&f, 0), (0, 320));
        assert_eq!(at(&f, 319), (0, 1));
        assert_eq!(at(&f, 320), (1, 200));
        assert_eq!(at(&f, 779), (2, 1));
        assert_eq!(at(&f, 780), (0, 320), "round again");
        assert_eq!(at(&frames(&[500]), 77), (0, NEVER), "one picture stands");
        assert_eq!(at(&[], 77), (0, NEVER));
    }

    #[test]
    fn a_rare_egg_comes_in_its_time_plays_once_and_alone() {
        let scene = bento();
        let length = |i: usize| scene.eggs[i].show.frames.iter().map(|f| f.ms).sum::<u64>();
        for seed in 0..50 {
            let mut eggs = Eggs::new(&scene, seed);
            let mut now = 0;
            for _ in 0..4 {
                let wait = eggs.wait(now);
                assert!((120_000..370_000).contains(&wait), "{wait}");
                eggs.turn(&scene, now + wait - 1);
                assert!(eggs.playing.is_empty(), "before its time");
                now += wait;
                eggs.turn(&scene, now);
                assert_eq!(eggs.playing.len(), 1);
                let (i, _) = eggs.playing[0];
                assert_eq!(eggs.frame(&scene, i, now).unwrap().0, 0);
                let end = now + length(i);
                let last = scene.eggs[i].show.frames.len() - 1;
                assert_eq!(eggs.frame(&scene, i, end - 1), Some((last, 1)));
                assert_eq!(eggs.frame(&scene, i, end), None, "once");
                eggs.turn(&scene, end);
                assert!(eggs.playing.is_empty());
                now = end;
            }
        }
    }

    #[test]
    fn a_click_sets_an_egg_off_once_and_again_when_it_is_over() {
        let scene = with(|s| {
            s["eggs"][0]["when"] = "click".into();
            s["eggs"][0]["plays"] = 2.into();
        });
        let length = Eggs::length(&scene, 0);
        let one: u64 = scene.eggs[0].show.frames.iter().map(|f| f.ms).sum();
        assert_eq!(length, 2 * one);
        let mut eggs = Eggs::new(&scene, 1);
        assert_eq!(eggs.frame(&scene, 0, 5), None, "not there at rest");
        eggs.trigger(0, 10);
        eggs.trigger(0, 10 + one);
        assert_eq!(eggs.playing, [(0, 10)], "a second click changes nothing");
        assert_eq!(
            eggs.frame(&scene, 0, 10 + one).unwrap().0,
            0,
            "twice through"
        );
        assert_eq!(eggs.frame(&scene, 0, 10 + length), None);
        eggs.turn(&scene, 10 + length);
        eggs.trigger(0, 10 + length);
        assert_eq!(eggs.playing.len(), 1);
    }

    #[test]
    fn a_scene_without_eggs_waits_for_nothing() {
        let scene = with(|s| s["eggs"] = serde_json::json!([]));
        assert_eq!(Eggs::new(&scene, 3).wait(0), NEVER);
    }
}
