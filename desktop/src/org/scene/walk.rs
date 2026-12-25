//! How the keys walk through a scene. An arrow goes to the nearest one in its direction: from table
//! to table, or among the people of one table once Tab has gone in there.

use femme_proto::Sid;

use super::places::Table;
use super::{Scene, Spot};
use crate::org::model::{Org, Person};
use crate::org::view::tree::Dir;

/// Where the cursor is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum At {
    /// On a person: their managers.
    Person(String),
    /// On one of their workers.
    Worker(String, Sid),
    /// On the count of those who found no place.
    More(String),
}

impl At {
    /// Whose table it is at.
    pub fn person(&self) -> &str {
        match self {
            At::Person(p) | At::Worker(p, _) | At::More(p) => p,
        }
    }
}

/// The middle between the managers of `person`.
fn head(scene: &Scene, person: &str) -> Option<Spot> {
    let leads = &scene.groups.get(person)?.leads;
    let n = i32::try_from(leads.len()).ok().filter(|n| *n > 0)?;
    let sum = leads.iter().fold([0, 0], |[x, y], l| {
        let [cx, cy] = l.seat.hit.centre();
        [x + cx, y + cy]
    });
    Some([sum[0] / n, sum[1] / n])
}

fn spot(scene: &Scene, table: &Table, at: &At) -> Option<Spot> {
    match at {
        At::Person(p) => head(scene, p),
        At::Worker(p, sid) => Some(scene.slot(p, table.place(p, *sid)?)?.hit.centre()),
        At::More(p) => Some(scene.groups.get(p)?.more),
    }
}

/// Everybody at the table of `p` in the order Tab takes them: the managers, the workers, the count.
fn round(p: &Person, scene: &Scene, table: &Table) -> Vec<At> {
    let places = scene.groups.get(&p.id).map_or(0, |g| g.slots.len());
    let workers = (0..places).filter_map(|n| table.at(&p.id, n));
    let mut all = vec![At::Person(p.id.clone())];
    all.extend(workers.map(|sid| At::Worker(p.id.clone(), sid)));
    if table.standing(p).next().is_some() {
        all.push(At::More(p.id.clone()));
    }
    all
}

/// The nearest of `all` in direction `dir` from `from`; one that is off to the side counts as
/// farther away, and one that is more to the side than ahead is not in that direction.
fn nearest(from: Spot, dir: Dir, all: impl Iterator<Item = (At, Spot)>) -> Option<At> {
    let far = |to: Spot| {
        let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
        let (ahead, aside) = match dir {
            Dir::Left => (-dx, dy.abs()),
            Dir::Right => (dx, dy.abs()),
            Dir::Up => (-dy, dx.abs()),
            Dir::Down => (dy, dx.abs()),
        };
        (ahead > 0 && aside <= 3 * ahead).then_some(ahead + 2 * aside)
    };
    all.filter_map(|(at, to)| Some((far(to)?, at)))
        .min_by_key(|(far, _)| *far)
        .map(|(_, at)| at)
}

/// Where an arrow takes the cursor; with nobody that way it stays.
pub fn arrow(scene: &Scene, org: &Org, table: &Table, from: &At, dir: Dir) -> At {
    let Some(here) = spot(scene, table, from) else {
        return At::Person(from.person().to_owned());
    };
    let places = |all: Vec<At>| {
        let spots = all.into_iter().filter(|at| at != from);
        spots.filter_map(|at| spot(scene, table, &at).map(|s| (at, s)))
    };
    let own = org
        .person(from.person())
        .filter(|_| !matches!(from, At::Person(_)));
    let beside = own.and_then(|p| nearest(here, dir, places(round(p, scene, table))));
    let people = org.people.iter().map(|p| At::Person(p.id.clone()));
    let away = || {
        let others = people.filter(|at| at.person() != from.person());
        nearest(here, dir, places(others.collect()))
    };
    beside.or_else(away).unwrap_or_else(|| from.clone())
}

/// Whether there is nobody below the person the cursor is on: Down goes in to their chats then.
pub fn at_the_bottom(scene: &Scene, org: &Org, table: &Table, from: &At) -> bool {
    matches!(from, At::Person(_)) && arrow(scene, org, table, from, Dir::Down) == *from
}

/// Where Tab takes the cursor (`back`: Shift+Tab): round the table it is at.
pub fn tab(scene: &Scene, org: &Org, table: &Table, from: &At, back: bool) -> At {
    let Some(p) = org.person(from.person()) else {
        return from.clone();
    };
    let all = round(p, scene, table);
    let at = all.iter().position(|a| a == from).unwrap_or(0);
    let step = if back { all.len() - 1 } else { 1 };
    all[(at + step) % all.len()].clone()
}

#[cfg(test)]
mod tests {
    use super::super::tests::bento;
    use super::*;
    use crate::org::fixture::Fixture;
    use crate::org::model::SeatState;
    use std::collections::HashSet;
    use std::time::Instant;

    const DIRS: [Dir; 4] = [Dir::Left, Dir::Right, Dir::Up, Dir::Down];

    fn crowd() -> (Scene, Org, Table) {
        let org = Fixture::new("crowd", Instant::now()).look(Instant::now());
        let scene = bento();
        let mut table = Table::default();
        for p in &org.people {
            table.seat(p, scene.groups[&p.id].slots.len(), |_| SeatState::Idle);
        }
        (scene, org, table)
    }

    fn on(p: &str) -> At {
        At::Person(p.into())
    }

    #[test]
    fn an_arrow_goes_to_who_is_that_way_in_the_picture() {
        let (scene, org, table) = crowd();
        let go = |from: &str, dir| arrow(&scene, &org, &table, &on(from), dir);
        assert_eq!(go("femme", Dir::Right), on("inference"));
        assert_eq!(go("inference", Dir::Left), on("femme"));
        assert_eq!(go("exposure", Dir::Right), on("cola"));
        assert_eq!(go("cola", Dir::Left), on("exposure"));
        assert_eq!(go("femme", Dir::Down), on("exposure"));
        assert_eq!(go("inference", Dir::Down), on("cola"));
        assert_eq!(go("exposure", Dir::Down), on("desk"));
        assert_eq!(go("desk", Dir::Down), on("desk"), "nobody below");
        assert_eq!(go("femme", Dir::Up), on("femme"));
        let bottom = |p: &str| at_the_bottom(&scene, &org, &table, &on(p));
        assert!(bottom("desk") && !bottom("femme"));
    }

    #[test]
    fn the_arrows_reach_everybody_from_everybody() {
        let (scene, org, table) = crowd();
        for p in &org.people {
            let mut seen = HashSet::from([p.id.clone()]);
            let mut todo = vec![p.id.clone()];
            while let Some(at) = todo.pop() {
                for dir in DIRS {
                    let to = arrow(&scene, &org, &table, &on(&at), dir);
                    assert!(matches!(to, At::Person(_)));
                    if seen.insert(to.person().to_owned()) {
                        todo.push(to.person().to_owned());
                    }
                }
            }
            assert_eq!(seen.len(), org.people.len(), "from {}", p.id);
        }
    }

    #[test]
    fn tab_goes_round_one_table_the_workers_and_the_count() {
        let (scene, org, table) = crowd();
        let femme = org.person("femme").unwrap();
        assert!(femme.branches.len() > 6);
        let mut at = on("femme");
        let mut seen = vec![at.clone()];
        loop {
            let to = tab(&scene, &org, &table, &at, false);
            assert_eq!(tab(&scene, &org, &table, &to, true), at, "and back");
            at = to;
            if at == seen[0] {
                break;
            }
            seen.push(at.clone());
        }
        assert_eq!(seen.len(), 1 + 6 + 1);
        assert_eq!(seen[7], At::More("femme".into()));
        let workers: HashSet<Sid> = seen
            .iter()
            .filter_map(|a| match a {
                At::Worker(_, sid) => Some(*sid),
                _ => None,
            })
            .collect();
        assert_eq!(workers.len(), 6);
    }

    #[test]
    fn an_arrow_at_a_table_goes_to_who_is_beside_and_then_away() {
        let (scene, org, table) = crowd();
        for p in &org.people {
            for at in round(p, &scene, &table).into_iter().skip(1) {
                for dir in DIRS {
                    let to = arrow(&scene, &org, &table, &at, dir);
                    let here = spot(&scene, &table, &at).unwrap();
                    let there = spot(&scene, &table, &to).unwrap();
                    let ahead = match dir {
                        Dir::Left => here[0] - there[0],
                        Dir::Right => there[0] - here[0],
                        Dir::Up => here[1] - there[1],
                        Dir::Down => there[1] - here[1],
                    };
                    assert!(to == at || ahead > 0, "{at:?} {dir:?} went to {to:?}");
                }
            }
        }
    }

    #[test]
    fn a_worker_who_has_left_gives_the_cursor_to_the_table() {
        let (scene, org, table) = crowd();
        let gone = At::Worker("cola".into(), femme_proto::Id(77));
        assert_eq!(arrow(&scene, &org, &table, &gone, Dir::Left), on("cola"));
    }
}
