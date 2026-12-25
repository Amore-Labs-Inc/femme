//! The people of the org in one painted place, in place of the tree: a picture of a house where the
//! managers sit at their tables with their workers round them (docs/org.md, "Scenes").
//!
//! A scene is a folder of `assets/scenes/`: `scene.json`, which says where everything goes, and the
//! pictures it names, at one art pixel a pixel. `build.rs` embeds whatever folders there are, so a
//! new scene is a new folder and its name in [`pick::SCENES`]. This module is the file: reading it
//! and saying in words what is wrong with it. A scene that does not read is never half drawn; the
//! tree is shown.

pub mod art;
pub mod clock;
pub mod lay;
pub mod pick;
pub mod places;
pub mod walk;

#[cfg(test)]
pub(in crate::org) mod tests;

use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;

use super::model::{self, Org, Person, SeatState};

/// A file of a scene's folder: its name and what is in it.
pub type File = (&'static str, &'static [u8]);

/// The folders of `assets/scenes`, by name (`build.rs`).
pub static FOLDERS: &[(&str, &[File])] = include!(concat!(env!("OUT_DIR"), "/org_scenes.rs"));

/// The most loops a scene has; one with more shows its first ones. One plays at a time ([`clock`]).
const LOOPS: usize = 10;
/// The largest side of a sheet that is read: a wrong file must not take the memory.
const SIDE_MAX: u32 = 8192;
/// How long between two rare eggs when the scene does not say, in ms.
const RARE: [u64; 2] = [120_000, 360_000];
/// The engine whose picture stands in for one that has none.
const OTHER: &str = "other";

/// Whole art pixels from the scene's top left corner.
pub type Spot = [i32; 2];

/// A rectangle of art pixels: x, y, width, height.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
#[serde(from = "[i32; 4]")]
pub struct Cut {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width.
    pub w: i32,
    /// Height.
    pub h: i32,
}

impl From<[i32; 4]> for Cut {
    fn from([x, y, w, h]: [i32; 4]) -> Self {
        Cut { x, y, w, h }
    }
}

impl Cut {
    /// The point in the middle, rounded down.
    pub fn centre(&self) -> Spot {
        [self.x + self.w / 2, self.y + self.h / 2]
    }

    /// Whether the art pixel `at` is in it.
    pub fn has(&self, at: Spot) -> bool {
        (self.x..self.x + self.w).contains(&at[0]) && (self.y..self.y + self.h).contains(&at[1])
    }

    /// Whether the two have an art pixel in common.
    pub fn meets(&self, other: &Cut) -> bool {
        let over = |a: i32, long: i32, b: i32, wide: i32| a < b + wide && b < a + long;
        over(self.x, self.w, other.x, other.w) && over(self.y, self.h, other.y, other.h)
    }

    fn within(&self, (w, h): (u32, u32)) -> bool {
        let inside = |at: i32, len: i32, all: u32| {
            at >= 0 && len > 0 && i64::from(at) + i64::from(len) <= i64::from(all)
        };
        inside(self.x, self.w, w) && inside(self.y, self.h, h)
    }
}

/// A picture of an animation and how long it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct Frame {
    /// Where on its sheet.
    pub src: Cut,
    /// Milliseconds.
    pub ms: u64,
}

/// Somebody who can be drawn: their pictures for each state.
#[derive(Clone, Debug, Deserialize)]
pub struct Sprite {
    /// The feet, in every frame.
    pub anchor: Spot,
    states: HashMap<String, Vec<Frame>>,
}

/// A place somebody sits at.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Seat {
    /// Where the feet go.
    pub foot: Spot,
    /// The middle of the name.
    pub label: Spot,
    /// The middle of the mark over the head.
    pub mark: Spot,
    /// What counts as them for the mouse.
    pub hit: Cut,
}

/// A manager's place.
#[derive(Clone, Debug, Deserialize)]
pub struct Lead {
    /// `<person>/<seat>`.
    pub key: String,
    /// Where it is.
    #[serde(flatten)]
    pub seat: Seat,
}

/// A person's table.
#[derive(Clone, Debug, Deserialize)]
pub struct Group {
    /// The managers' places.
    pub leads: Vec<Lead>,
    /// The workers' places, in the order they fill.
    pub slots: Vec<Seat>,
    /// The middle of the count of those who found no place.
    pub more: Spot,
}

/// What is painted at one step of the draw list.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum What {
    /// A piece of a picture. The file may leave `src` out for all of it; once read it is there.
    Piece {
        /// The sheet.
        file: String,
        /// Which part.
        src: Option<Cut>,
        /// Left edge in the scene.
        x: i32,
        /// Top edge.
        y: i32,
    },
    /// A manager.
    Lead {
        /// `<person>/<seat>`.
        lead: String,
    },
    /// A worker.
    Slot {
        /// The person.
        group: String,
        /// Which of the places.
        slot: usize,
    },
    /// The scene's loop with this number: put in when the file is read.
    #[serde(skip)]
    Loop(usize),
    /// The scene's egg with this number.
    #[serde(skip)]
    Egg(usize),
}

/// A step of the draw list. Higher is nearer to the viewer.
#[derive(Clone, Debug, Deserialize)]
pub struct Draw {
    z: i32,
    /// What is painted.
    #[serde(flatten)]
    pub what: What,
}

/// A small animation of the place itself.
#[derive(Clone, Debug, Deserialize)]
pub struct Loop {
    /// Its name.
    pub id: String,
    /// The sheet.
    pub file: String,
    /// Left edge in the scene.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    z: Option<i32>,
    /// Its pictures; it rests on the first one, and with only that one it is a still.
    pub frames: Vec<Frame>,
}

/// What sets an egg off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum When {
    /// By itself, once in some minutes.
    Rare,
    /// The pointer comes over it.
    Hover,
    /// A click on it.
    Click,
}

/// An animation that plays once when something sets it off, and is not there otherwise.
#[derive(Clone, Debug, Deserialize)]
pub struct Egg {
    /// Its pictures and where they go.
    #[serde(flatten)]
    pub show: Loop,
    /// What sets it off.
    pub when: When,
    /// Where the mouse finds it.
    pub hit: Option<Cut>,
    /// For a rare one: the least and the most time before it comes, in ms.
    #[serde(rename = "everyMs", default = "rare")]
    pub every: [u64; 2],
    /// How often it plays for one trigger.
    #[serde(default = "once")]
    pub plays: u64,
}

fn rare() -> [u64; 2] {
    RARE
}

fn once() -> u64 {
    1
}

/// A picture the app puts over somebody.
#[derive(Clone, Debug, Deserialize)]
pub struct Mark {
    /// The sheet.
    pub file: String,
    /// Which part.
    pub src: Cut,
}

/// A scene as its file says it, whole: [`Scene::read`] has checked it.
#[derive(Clone, Debug, Deserialize)]
pub struct Scene {
    /// Width and height in art pixels.
    pub size: [u32; 2],
    /// The sheet everybody is on.
    pub atlas: String,
    sprites: HashMap<String, Sprite>,
    #[serde(default)]
    aliases: HashMap<String, String>,
    #[serde(default = "idle")]
    fallback: String,
    /// The tables, by person.
    pub groups: BTreeMap<String, Group>,
    /// What is painted, from the back to the front, the loops and eggs included.
    pub draw: Vec<Draw>,
    /// What moves by itself.
    #[serde(default)]
    pub loops: Vec<Loop>,
    /// What is found.
    #[serde(default)]
    pub eggs: Vec<Egg>,
    /// `focus`, `waiting` and what else the app may put over a head.
    #[serde(default)]
    pub marks: HashMap<String, Mark>,
}

fn idle() -> String {
    "idle".into()
}

/// The word a scene's file has for a state.
fn word(state: SeatState) -> &'static str {
    match state {
        SeatState::None => "none",
        SeatState::Asleep => "asleep",
        SeatState::Working => "working",
        SeatState::Waiting => "waiting",
        // It broke: drawn as one that waits, and the words say which way it stopped.
        SeatState::Crashed | SeatState::Failed => "waiting",
        // Mostly the user's own stop: at rest, and only the words say so.
        SeatState::Idle | SeatState::Paused | SeatState::Interrupted => "idle",
    }
}

impl Scene {
    /// Reads a scene's file. `size` says how large a picture of its folder is, or why it cannot.
    pub fn read(
        json: &[u8],
        size: impl Fn(&str) -> Result<(u32, u32), String>,
    ) -> Result<Scene, String> {
        let mut scene: Scene =
            serde_json::from_slice(json).map_err(|e| format!("scene.json: {e}"))?;
        let sizes = scene.check(size)?;
        for d in &mut scene.draw {
            if let What::Piece { file, src, .. } = &mut d.what {
                let (w, h) = sizes[file];
                src.get_or_insert(Cut::from([0, 0, w as i32, h as i32]));
            }
        }
        scene.loops.truncate(LOOPS);
        scene.stack();
        Ok(scene)
    }

    /// Puts the loops and eggs into the draw list where their height says; without one, right over
    /// the ground.
    fn stack(&mut self) {
        let ground = self.draw.first().map_or(0, |d| d.z);
        let height = |l: &Loop| l.z.unwrap_or(ground);
        let loops = self.loops.iter().enumerate();
        let mut more: Vec<Draw> = loops
            .map(|(i, l)| Draw {
                z: height(l),
                what: What::Loop(i),
            })
            .collect();
        more.extend(self.eggs.iter().enumerate().map(|(i, e)| Draw {
            z: height(&e.show),
            what: What::Egg(i),
        }));
        self.draw.extend(more);
        // Stable: of two at one height the list's order counts, and what moves is on top.
        self.draw.sort_by_key(|d| d.z);
    }

    /// Everything that could go wrong while it is drawn; the size of each sheet when nothing does.
    fn check(
        &self,
        size: impl Fn(&str) -> Result<(u32, u32), String>,
    ) -> Result<HashMap<String, (u32, u32)>, String> {
        let [w, h] = self.size;
        if !(1..=SIDE_MAX).contains(&w) || !(1..=SIDE_MAX).contains(&h) {
            return Err(format!("a scene of {w}x{h}"));
        }
        let mut sizes: HashMap<String, (u32, u32)> = HashMap::new();
        for file in self.files() {
            let is = size(file)?;
            if is.0.max(is.1) > SIDE_MAX {
                return Err(format!("{file} is {}x{}", is.0, is.1));
            }
            sizes.insert(file.to_owned(), is);
        }
        let cut = |who: &str, file: &str, src: &Cut| {
            let all = sizes.get(file).copied().unwrap_or_default();
            let ok = src.within(all);
            ok.then_some(())
                .ok_or_else(|| format!("{who}: {src:?} is not inside {file}, {}x{}", all.0, all.1))
        };
        let frames = |who: &str, file: &str, frames: &[Frame]| {
            if frames.is_empty() || frames.iter().any(|f| f.ms == 0) {
                return Err(format!("{who}: no frames, or one of no length"));
            }
            frames.iter().try_for_each(|f| cut(who, file, &f.src))
        };
        for (name, sprite) in &self.sprites {
            for (state, list) in &sprite.states {
                frames(&format!("{name}, {state}"), &self.atlas, list)?;
            }
            if self.frames_of(sprite, SeatState::Idle).is_none() {
                return Err(format!("{name} has no {} state", self.fallback));
            }
        }
        if !self.sprites.contains_key(OTHER) {
            return Err(format!("no picture for {OTHER:?}"));
        }
        for (person, group) in &self.groups {
            for lead in &group.leads {
                if lead.key.split_once('/').map(|(p, _)| p) != Some(person) {
                    return Err(format!("{} sits at the table of {person}", lead.key));
                }
                if !self.sprites.contains_key(&lead.key) {
                    return Err(format!("no picture for {}", lead.key));
                }
            }
        }
        for d in &self.draw {
            match &d.what {
                What::Piece {
                    file,
                    src: Some(src),
                    ..
                } => cut("a piece", file, src)?,
                What::Lead { lead } if self.lead(lead).is_none() => {
                    return Err(format!("{lead} is drawn and has no place"));
                }
                What::Slot { group, slot } if self.slot(group, *slot).is_none() => {
                    return Err(format!("place {slot} of {group} is drawn and is not there"));
                }
                _ => {}
            }
        }
        // Nobody may be left out of the picture, or a chat would be missing without a word.
        let drawn = |what: &What| self.draw.iter().filter(|d| d.what == *what).count() == 1;
        for (person, group) in &self.groups {
            for lead in group.leads.iter().map(|l| l.key.clone()) {
                if !drawn(&What::Lead { lead: lead.clone() }) {
                    return Err(format!("{lead} is not drawn once"));
                }
            }
            for slot in 0..group.slots.len() {
                let group = person.clone();
                if !drawn(&What::Slot { group, slot }) {
                    return Err(format!("place {slot} of {person} is not drawn once"));
                }
            }
        }
        for l in &self.loops {
            frames(&l.id, &l.file, &l.frames)?;
        }
        for e in &self.eggs {
            frames(&e.show.id, &e.show.file, &e.show.frames)?;
            if e.every[0] > e.every[1] || e.plays == 0 {
                return Err(format!("{}: never comes", e.show.id));
            }
        }
        for (name, mark) in &self.marks {
            cut(name, &mark.file, &mark.src)?;
        }
        Ok(sizes)
    }

    /// The pictures the scene names, each once.
    pub fn files(&self) -> Vec<&str> {
        let pieces = self.draw.iter().filter_map(|d| match &d.what {
            What::Piece { file, .. } => Some(file),
            _ => None,
        });
        let mut all: Vec<&str> = pieces
            .chain([&self.atlas])
            .chain(self.loops.iter().map(|l| &l.file))
            .chain(self.eggs.iter().map(|e| &e.show.file))
            .chain(self.marks.values().map(|m| &m.file))
            .map(String::as_str)
            .collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// Every frame of everybody.
    pub fn poses(&self) -> impl Iterator<Item = &Frame> {
        self.sprites
            .values()
            .flat_map(|s| s.states.values())
            .flatten()
    }

    /// The frames of `sprite` in `state`: under that word, the word it is an alias of, or the
    /// scene's fallback.
    fn frames_of<'a>(&self, sprite: &'a Sprite, state: SeatState) -> Option<&'a [Frame]> {
        let word = word(state);
        let other = self.aliases.get(word).map_or(word, String::as_str);
        [word, other, &self.fallback]
            .into_iter()
            .find_map(|w| sprite.states.get(w))
            .map(Vec::as_slice)
    }

    /// Who is drawn as `name` in `state`: a lead's key or a worker's engine. An engine the scene
    /// does not know is `other`.
    pub fn pose(&self, name: &str, state: SeatState) -> Option<(Spot, &[Frame])> {
        let sprite = self.sprites.get(name).or(self.sprites.get(OTHER))?;
        Some((sprite.anchor, self.frames_of(sprite, state)?))
    }

    /// The place of the lead `<person>/<seat>`.
    pub fn lead(&self, key: &str) -> Option<&Seat> {
        let person = key.split_once('/')?.0;
        let leads = &self.groups.get(person)?.leads;
        leads.iter().find(|l| l.key == key).map(|l| &l.seat)
    }

    /// Place `n` at the table of `person`.
    pub fn slot(&self, person: &str, n: usize) -> Option<&Seat> {
        self.groups.get(person)?.slots.get(n)
    }

    /// Who of `p` sits at which of their managers' places: at the one of the same name, and a seat
    /// this scene has no name for (a manager on another model) at one that is left free.
    pub fn seated<'a>(&'a self, p: &'a Person) -> Vec<(&'a Lead, &'a model::Seat)> {
        let places = self.groups.get(&p.id).map_or(&[][..], |g| &g.leads);
        let own = |l: &Lead| p.seats.iter().find(|s| l.key == key(&p.id, &s.key));
        let named = |s: &&model::Seat| places.iter().any(|l| l.key == key(&p.id, &s.key));
        let mut others = p.seats.iter().filter(|s| !named(s));
        let seats = places.iter().map(|l| (l, own(l).or_else(|| others.next())));
        seats.filter_map(|(l, s)| Some((l, s?))).collect()
    }

    /// Whether everybody in `org` has a place here, or for whom there is none: the people are the
    /// daemon's to change, and nobody may be missing, so then there is the tree.
    pub fn holds(&self, org: &Org) -> Result<(), String> {
        for p in &org.people {
            if !self.groups.contains_key(&p.id) {
                return Err(format!("{} has no table", p.id));
            }
            let (all, seated) = (p.seats.len(), self.seated(p).len());
            if seated < all {
                return Err(format!("{} has {all} managers, places for {seated}", p.id));
            }
        }
        Ok(())
    }
}

/// `<person>/<seat>`: what a lead is called in a scene.
pub fn key(person: &str, seat: &str) -> String {
    format!("{person}/{seat}")
}
