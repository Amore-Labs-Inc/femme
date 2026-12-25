//! Reading a scene's file: the ones that ship, and files with something wrong in them.

use serde_json::{json, Value};

use super::*;
use crate::org::fixture::Fixture;
use std::time::Instant;

/// The folder of the bento house.
pub fn bento_files() -> Vec<File> {
    pick::files("bento").expect("it ships").to_vec()
}

/// Its `scene.json`.
pub fn json() -> &'static [u8] {
    let files = bento_files();
    files.iter().find(|(n, _)| *n == "scene.json").unwrap().1
}

/// The sizes of its pictures, from the files.
fn size(name: &str) -> Result<(u32, u32), String> {
    let file = bento_files().into_iter().find(|(n, _)| *n == name);
    let (_, bytes) = file.ok_or(format!("{name} is not in the folder"))?;
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes));
    let reader = reader.with_guessed_format().map_err(|e| e.to_string())?;
    reader.into_dimensions().map_err(|e| e.to_string())
}

/// The bento house.
pub fn bento() -> Scene {
    Scene::read(json(), size).expect("it reads")
}

fn changed(change: impl Fn(&mut Value)) -> Result<Scene, String> {
    let mut v: Value = serde_json::from_slice(json()).unwrap();
    change(&mut v);
    Scene::read(v.to_string().as_bytes(), size)
}

/// The bento house with something changed in its file.
pub fn with(change: impl Fn(&mut Value)) -> Scene {
    changed(change).expect("it still reads")
}

fn org() -> Org {
    Fixture::new("start", Instant::now()).look(Instant::now())
}

/// Every scene that ships is whole: a broken one would quietly show the tree.
#[test]
fn every_scene_in_the_folder_reads_and_has_a_place_for_everybody() {
    assert!(!FOLDERS.is_empty());
    for (name, files) in FOLDERS {
        let art = art::Art::load(files, 2).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(art.scene.holds(&org()), "{name}");
        for engine in ["claude", "codex", "antigravity", "qwen", "opencode", "pi"] {
            assert!(art.scene.sprites.contains_key(engine), "{name}: {engine}");
        }
        for mark in ["focus", "waiting"] {
            assert!(art.scene.marks.contains_key(mark), "{name}: {mark}");
        }
        for (person, g) in &art.scene.groups {
            assert_eq!(g.slots.len(), 6, "{name}: {person}");
        }
    }
}

#[test]
fn what_is_nearer_is_painted_later_and_what_moves_stands_in_the_same_order() {
    let scene = bento();
    assert!(scene.draw.windows(2).all(|d| d[0].z <= d[1].z));
    let count = |f: fn(&What) -> bool| scene.draw.iter().filter(|d| f(&d.what)).count();
    assert_eq!(count(|w| matches!(w, What::Loop(_))), scene.loops.len());
    assert_eq!(count(|w| matches!(w, What::Egg(_))), scene.eggs.len());
    // Without a height: over the ground and under everybody.
    let low = with(|s| {
        s["loops"][0].as_object_mut().unwrap().remove("z");
    });
    assert_eq!(low.draw[1].what, What::Loop(0));
    // No more than ten run.
    let many = with(|s| {
        let one = s["loops"][0].clone();
        s["loops"] = Value::Array(vec![one; 14]);
    });
    assert_eq!(many.loops.len(), LOOPS);
}

#[test]
fn a_state_the_scene_has_no_picture_for_is_drawn_as_idle_and_an_engine_as_other() {
    let scene = bento();
    let pose = |who: &str, state| scene.pose(who, state).unwrap().1;
    let idle = pose("cola/opus", SeatState::Idle);
    assert_eq!(pose("cola/opus", SeatState::None), idle);
    assert_ne!(pose("cola/opus", SeatState::Waiting), idle);
    assert_eq!(
        pose("an-engine-of-2030", SeatState::Working),
        pose("other", SeatState::Working)
    );
    let bare = with(|s| {
        let states = &mut s["sprites"]["claude"]["states"];
        states.as_object_mut().unwrap().remove("asleep");
    });
    let asleep = bare.pose("claude", SeatState::Asleep).unwrap().1;
    assert_eq!(asleep, bare.pose("claude", SeatState::Idle).unwrap().1);
}

#[test]
fn a_rare_egg_without_a_time_gets_the_usual_one() {
    let scene = with(|s| s["eggs"][1]["everyMs"] = json!([1000, 2000]));
    assert_eq!(scene.eggs[0].every, RARE);
    assert_eq!(scene.eggs[1].every, [1000, 2000]);
    assert_eq!(scene.eggs[0].plays, 1);
}

#[test]
fn leads_are_found_by_person_and_seat_whatever_their_order() {
    let scene = bento();
    let mut org = org();
    assert!(scene.holds(&org));
    let opus = scene.lead("femme/opus").unwrap().foot;
    let femme = org.person_mut("femme").unwrap();
    femme.seats.reverse();
    let key = key("femme", &femme.seats[1].key);
    assert_eq!(scene.lead(&key).unwrap().foot, opus);
    assert!(scene.holds(&org));
    // Somebody this picture does not know, and a seat it does not know: the tree.
    org.person_mut("femme").unwrap().seats[0].key = "gemini".into();
    assert!(!scene.holds(&org));
    let mut org = self::org();
    org.people[1].id = "gardener".into();
    assert!(!scene.holds(&org));
    // One who has left leaves the place empty.
    let mut org = self::org();
    org.people.pop();
    assert!(scene.holds(&org));
}

#[test]
fn a_file_that_would_not_draw_says_what_is_wrong() {
    type Change = fn(&mut Value);
    let wrong: [(Change, &str); 14] = [
        (|s| s["size"] = json!([0, 360]), "a scene of 0x360"),
        (|s| s["size"] = json!("large"), "scene.json"),
        (|s| s["atlas"] = json!("gone.png"), "gone.png"),
        (|s| s["draw"][0]["file"] = json!("gone.png"), "gone.png"),
        (
            |s| s["sprites"]["qwen"]["states"]["idle"][0]["src"] = json!([170, 0, 64, 56]),
            "qwen, idle",
        ),
        (
            |s| s["sprites"]["qwen"]["states"]["idle"][0]["src"] = json!([-1, 0, 64, 56]),
            "qwen, idle",
        ),
        (
            |s| s["sprites"]["qwen"]["states"]["idle"] = json!([]),
            "no frames",
        ),
        (
            |s| {
                let states = s["sprites"]["qwen"]["states"].as_object_mut().unwrap();
                states.remove("idle");
            },
            "qwen has no idle",
        ),
        (
            |s| {
                s["sprites"].as_object_mut().unwrap().remove("cola/opus");
            },
            "no picture for cola/opus",
        ),
        (
            |s| {
                s["sprites"].as_object_mut().unwrap().remove("other");
            },
            "other",
        ),
        (
            |s| s["groups"]["cola"]["leads"][0]["key"] = json!("desk/opus"),
            "at the table of cola",
        ),
        (
            |s| {
                s["draw"].as_array_mut().unwrap().remove(2);
            },
            "is not drawn once",
        ),
        (|s| s["draw"][1]["slot"] = json!(9), "place 9 of femme"),
        (|s| s["loops"][0]["frames"][0]["ms"] = json!(0), "steam"),
    ];
    for (change, why) in wrong {
        let e = changed(change)
            .err()
            .unwrap_or_else(|| panic!("{why}: it read"));
        assert!(e.contains(why), "{e:?} does not say {why:?}");
    }
    assert!(Scene::read(b"<html>", size).is_err());
}
