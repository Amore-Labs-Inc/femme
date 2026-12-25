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

/// The people of [`row`], from left to right.
pub const ROW: [&str; 7] = [
    "exposure",
    "desk",
    "inference",
    "cola",
    "accountant",
    "femme",
    "academy",
];

/// Another building in the same format, made here: 900x400, everybody in one row in the order of
/// [`ROW`], with two places at a table instead of six and the count over it. Not one position is the
/// bento house's.
pub fn row() -> Vec<File> {
    let people = org().people;
    let (mut groups, mut draw) = (
        json!({}),
        vec![json!({"file": "all.png", "x": 0, "y": 0, "z": 0})],
    );
    let mut sprites = json!({});
    let pose = json!({"anchor": [5, 10], "states": {"idle": [{"src": [0, 0, 10, 10], "ms": 500}]}});
    sprites["other"] = pose.clone();
    for (i, id) in ROW.iter().enumerate() {
        let x = 90 + 120 * i as i32;
        let person = people.iter().find(|p| p.id == *id).unwrap();
        let place = |x: i32, y: i32, w: i32| {
            json!({"foot": [x, y], "label": [x, y - 40], "mark": [x, y - 28],
                "hit": [x - w / 2, y - 20, w, 20]})
        };
        let mut leads = Vec::new();
        for (n, seat) in person.seats.iter().enumerate() {
            let mut lead = place(x + 40 * n as i32, 200, 30);
            lead["key"] = json!(key(id, &seat.key));
            sprites[key(id, &seat.key)] = pose.clone();
            draw.push(json!({"lead": lead["key"], "z": 200}));
            leads.push(lead);
        }
        let slots: Vec<Value> = (0..2).map(|n| place(x + 30 * n, 240, 16)).collect();
        draw.extend((0..2).map(|n| json!({"group": id, "slot": n, "z": 240})));
        groups[*id] = json!({"leads": leads, "slots": slots, "more": [x, 120]});
    }
    let mark = json!({"file": "all.png", "src": [0, 0, 12, 12]});
    let file = json!({
        "size": [900, 400], "atlas": "all.png", "sprites": sprites, "groups": groups, "draw": draw,
        "marks": {"focus": mark, "waiting": mark},
    });
    let mut png = std::io::Cursor::new(Vec::new());
    let sheet = image::RgbaImage::from_pixel(900, 400, image::Rgba([9, 20, 30, 255]));
    sheet
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("a picture");
    vec![
        ("scene.json", file.to_string().into_bytes().leak()),
        ("all.png", png.into_inner().leak()),
    ]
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
        assert_eq!(art.scene.holds(&org()), Ok(()), "{name}");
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
    assert!(scene.holds(&org).is_ok());
    let opus = scene.lead("femme/opus").unwrap().foot;
    let femme = org.person_mut("femme").unwrap();
    femme.seats.reverse();
    let place = key("femme", &femme.seats[1].key);
    assert_eq!(scene.lead(&place).unwrap().foot, opus);
    assert!(scene.holds(&org).is_ok());
    // A manager who has moved to another model takes the place that is left, whichever comes first
    // in the daemon's list; the other one keeps their own.
    for at in [0, 1] {
        let mut org = self::org();
        let femme = org.person_mut("femme").unwrap();
        femme.seats[at].key = "gemini".into();
        assert_eq!(scene.holds(&org), Ok(()));
        let femme = org.person("femme").unwrap();
        for (lead, seat) in scene.seated(femme) {
            let other = ["femme/opus", "femme/astra"][at];
            let own = key("femme", &seat.key);
            assert_eq!(lead.key, if seat.key == "gemini" { other } else { &own });
        }
        assert_eq!(scene.seated(femme).len(), 2);
    }
    // Somebody this picture does not know, or one manager more than it has places for: the tree.
    let mut org = self::org();
    org.people[1].id = "gardener".into();
    assert_eq!(scene.holds(&org), Err("gardener has no table".into()));
    let mut org = self::org();
    let desk = org.person_mut("desk").unwrap();
    desk.seats.push(desk.seats[0].clone());
    assert!(scene
        .holds(&org)
        .unwrap_err()
        .contains("desk has 2 managers"));
    // One who has left leaves the place empty.
    let mut org = self::org();
    org.people.pop();
    assert!(scene.holds(&org).is_ok());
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

/// Nothing is shared between two scenes: seats, tables, the count and the way the arrows go are the
/// shown one's.
#[test]
fn another_building_has_its_own_places_and_the_keys_follow_them() {
    use crate::org::view::tree::Dir;
    let scene = art::Art::load(&row(), 2)
        .unwrap_or_else(|e| panic!("{e}"))
        .scene;
    let house = bento();
    let org = Fixture::new("crowd", Instant::now()).look(Instant::now());
    assert!(scene.holds(&org).is_ok());
    let mut table = places::Table::default();
    for p in &org.people {
        let g = &scene.groups[&p.id];
        table.seat(p, g.slots.len(), |_| SeatState::Idle);
        assert_eq!(
            table.standing(p).count(),
            p.branches.len() - 2,
            "two places"
        );
        let other = &house.groups[&p.id];
        assert_ne!(g.more, other.more);
        for (a, b) in g.leads.iter().zip(&other.leads) {
            assert_ne!((a.seat.foot, a.seat.hit), (b.seat.foot, b.seat.hit));
        }
    }
    let all = places::targets(&scene, &org.people, &table);
    for id in ROW {
        let at = scene.groups[id].leads[0].seat.hit.centre();
        let lead = places::Target::Lead(id.to_owned());
        assert_eq!(places::find(&all, at), Some(&lead));
    }
    // One row: right and left walk it from end to end, and nobody is above or below.
    let on = |id: &str| walk::At::Person(id.to_owned());
    let go = |from: &str, dir| walk::arrow(&scene, &org, &table, &on(from), dir);
    for pair in ROW.windows(2) {
        assert_eq!(go(pair[0], Dir::Right), on(pair[1]));
        assert_eq!(go(pair[1], Dir::Left), on(pair[0]));
        assert_eq!(go(pair[0], Dir::Down), on(pair[0]));
    }
    // Tab goes round a table of this one: the managers, two workers, the count.
    let mut at = on("cola");
    let mut round = 0;
    loop {
        at = walk::tab(&scene, &org, &table, &at, false);
        round += 1;
        if at == on("cola") {
            break;
        }
    }
    assert_eq!(round, 4);
}
