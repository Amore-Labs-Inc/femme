//! Which scene is on show: Christmas in its season, the bento house at lunch, the coffee house for
//! the rest of the day, or the one the user has picked. One that is not drawn yet is passed over.

use std::path::{Path, PathBuf};
use std::{env, fs, io};

use super::{File, FOLDERS};
use crate::accounts::clock;

/// The scenes that are switched on, one line each: a folder of `assets/scenes` that is not here is
/// not shown. The first is what any hour gets when the scene for it is not here.
pub const SCENES: &[&str] = &["bento", "coffee"];

/// A local day and time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Local {
    /// 1 to 12.
    pub month: u32,
    /// 1 to 31.
    pub day: u32,
    /// Minutes since midnight.
    pub minute: u32,
}

impl Local {
    /// Now, where the user is.
    pub fn now() -> Self {
        let at = clock::now();
        Self::at(at + clock::local_offset(at))
    }

    /// `secs` since the epoch, already in local time.
    fn at(secs: i64) -> Self {
        let (_, month, day) = clock::civil_from_days(secs.div_euclid(86_400));
        let minute = (secs.rem_euclid(86_400) / 60) as u32;
        Local { month, day, minute }
    }

    /// 20 December to 6 January.
    fn is_christmas(self) -> bool {
        matches!((self.month, self.day), (12, 20..) | (1, ..=6))
    }

    /// 11:30 to 14:30.
    fn is_lunch(self) -> bool {
        (11 * 60 + 30..14 * 60 + 30).contains(&self.minute)
    }
}

/// The scene among `have`: the one `picked`, else what `now` calls for, else any there is.
pub fn choose<'a>(picked: Option<&str>, now: Local, have: &[&'a str]) -> Option<&'a str> {
    let there = |name: &str| have.iter().copied().find(|h| *h == name);
    let christmas = now.is_christmas().then(|| there("christmas")).flatten();
    let bento = now.is_lunch().then(|| there("bento")).flatten();
    picked
        .and_then(there)
        .or(christmas)
        .or(bento)
        .or_else(|| there("coffee"))
        .or(have.first().copied())
}

/// The names of the scenes that are switched on and drawn.
pub fn have() -> Vec<&'static str> {
    let on = SCENES.iter().copied();
    on.filter(|name| files(name).is_some()).collect()
}

/// The files of the scene called `name`.
pub fn files(name: &str) -> Option<&'static [File]> {
    let folder = FOLDERS.iter().find(|(n, _)| *n == name);
    folder.map(|(_, files)| *files)
}

/// What a click on the switch picks after `picked`, with `shown` on the screen: the scenes in turn that
/// are not the clock's choice at `now`, then that choice (`None`). It always brings another scene, as long
/// as there are two.
pub fn next(picked: Option<&str>, shown: &str, now: Local, have: &[&str]) -> Option<String> {
    let clock = choose(None, now, have);
    let others = have.iter().copied().filter(|h| Some(*h) != clock);
    let round: Vec<Option<&str>> = others.map(Some).chain([None]).collect();
    // What is picked and not in the round is the clock's choice by now, or gone.
    let at = round.iter().position(|r| *r == picked);
    let at = at.unwrap_or(round.len() - 1);
    let after = (1..=round.len()).map(|n| round[(at + n) % round.len()]);
    let mut other = after.filter(|to| to.or(clock) != Some(shown));
    other.next().flatten().map(str::to_owned)
}

/// `$XDG_STATE_HOME/femme/org-scene` (or `~/.local/state/femme/org-scene`), beside the theme's file.
fn path_from(state: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    let state = state.filter(|p| p.is_absolute());
    let home = home.filter(|p| p.is_absolute());
    let base = state.or_else(|| Some(home?.join(".local/state")))?;
    Some(base.join("femme/org-scene"))
}

fn path() -> Option<PathBuf> {
    let var = |name| env::var_os(name).map(PathBuf::from);
    path_from(var("XDG_STATE_HOME"), var("HOME"))
}

fn read_from(path: &Path) -> Option<String> {
    let name = fs::read_to_string(path).ok()?;
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

fn write_to(path: &Path, picked: Option<&str>) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, picked.unwrap_or_default())
}

/// The scene the user has picked; `None` leaves it to the clock.
pub fn load() -> Option<String> {
    read_from(&path()?)
}

/// Keeps what the user has picked. Where it cannot be written it holds until the app is closed.
pub fn save(picked: Option<&str>) {
    // A test must not change what the user has picked.
    if cfg!(test) {
        return;
    }
    if let Some(path) = path() {
        let _ = write_to(&path, picked);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [&str; 3] = ["bento", "christmas", "coffee"];

    fn local(month: u32, day: u32, hour: u32, min: u32) -> Local {
        let minute = hour * 60 + min;
        Local { month, day, minute }
    }

    #[test]
    fn the_day_and_the_hour_choose() {
        let on = |at| choose(None, at, &ALL).unwrap();
        for (at, scene) in [
            (local(12, 19, 23, 59), "coffee"),
            (local(12, 20, 0, 0), "christmas"),
            (local(12, 25, 12, 0), "christmas"),
            (local(1, 6, 23, 59), "christmas"),
            (local(1, 7, 0, 0), "coffee"),
            (local(3, 2, 11, 29), "coffee"),
            (local(3, 2, 11, 30), "bento"),
            (local(3, 2, 14, 29), "bento"),
            (local(3, 2, 14, 30), "coffee"),
            (local(6, 20, 9, 0), "coffee"),
        ] {
            assert_eq!(on(at), scene, "{at:?}");
        }
    }

    #[test]
    fn a_scene_that_is_not_drawn_is_passed_over() {
        let xmas_noon = local(12, 25, 12, 0);
        assert_eq!(choose(None, xmas_noon, &["bento"]), Some("bento"));
        assert_eq!(
            choose(None, local(12, 25, 20, 0), &["bento", "coffee"]),
            Some("coffee")
        );
        assert_eq!(choose(Some("coffee"), xmas_noon, &["bento"]), Some("bento"));
        assert_eq!(choose(None, xmas_noon, &["harbour"]), Some("harbour"));
        assert_eq!(choose(None, xmas_noon, &[]), None);
    }

    #[test]
    fn what_the_user_picked_stays_until_the_switch_is_back_on_the_clock() {
        let noon = local(3, 2, 12, 0);
        assert_eq!(choose(Some("christmas"), noon, &ALL), Some("christmas"));
    }

    #[test]
    fn every_click_on_the_switch_brings_another_scene_and_the_last_one_the_clock() {
        for now in [local(3, 2, 12, 0), local(3, 2, 20, 0), local(12, 25, 12, 0)] {
            let clock = choose(None, now, &ALL).unwrap();
            let (mut picked, mut shown) = (None, clock);
            let mut seen = vec![shown];
            for click in 1..=3 {
                picked = next(picked.as_deref(), shown, now, &ALL);
                shown = choose(picked.as_deref(), now, &ALL).unwrap();
                assert_ne!(Some(&shown), seen.last(), "{now:?}, click {click}");
                assert_eq!(picked.is_none(), click == 3, "{now:?}, click {click}");
                seen.push(shown);
            }
            seen[..3].sort_unstable();
            assert_eq!(seen, ["bento", "christmas", "coffee", clock]);
        }
        let (noon, evening) = (local(3, 2, 12, 0), local(3, 2, 20, 0));
        let click = |picked, shown, now| next(picked, shown, now, &ALL);
        // Opened at lunch and still open in the evening: the clock's choice is another one by now.
        assert_eq!(click(None, "bento", evening).as_deref(), Some("christmas"));
        // Picked, and by now the clock's choice as well.
        assert_eq!(
            click(Some("bento"), "bento", noon).as_deref(),
            Some("christmas")
        );
        assert_eq!(
            click(Some("gone"), "bento", noon).as_deref(),
            Some("christmas")
        );
        assert_eq!(next(None, "bento", noon, &["bento"]), None);
    }

    #[test]
    fn the_pick_is_kept_in_a_file() {
        let dir = env::temp_dir().join(format!("femme-org-scene-{}", std::process::id()));
        let file = path_from(Some(dir.clone()), None).unwrap();
        assert_eq!(read_from(&file), None);
        write_to(&file, Some("bento")).unwrap();
        assert_eq!(read_from(&file).as_deref(), Some("bento"));
        write_to(&file, None).unwrap();
        assert_eq!(read_from(&file), None);
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(path_from(Some("rel".into()), None), None);
        let home = path_from(None, Some("/home/u".into())).unwrap();
        assert_eq!(home, Path::new("/home/u/.local/state/femme/org-scene"));
    }

    #[test]
    fn a_moment_is_a_local_day_and_minute() {
        // 2026-12-25 00:00 UTC, seen two hours west of it.
        assert_eq!(Local::at(1_798_156_800 - 7200), local(12, 24, 22, 0));
        assert_eq!(Local::at(1_798_156_800), local(12, 25, 0, 0));
    }
}
