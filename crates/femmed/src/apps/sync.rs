//! Keeping the vault and Dokploy in step.
//!
//! The vault (`secrets.rs`) is where an app's environment is managed; Dokploy holds the copy
//! the containers start with. Three things happen here:
//!
//! - **taking in** (`take_in`): every look already has each app's environment text as Dokploy
//!   has it, so what someone changed in Dokploy's own UI is pulled into the vault with no extra
//!   call (the old value is kept for `undo`). The first time, for an app the vault does not
//!   know yet, that is the import.
//! - **pushing** (`push`): what was changed in the vault is written to Dokploy, and the app is
//!   restarted, or rebuilt when a build-time variable changed.
//! - **conflicts**: a variable changed on both sides is never overwritten; it waits for
//!   `settle`, where the user says which side wins.
//!
//! Nothing here returns or logs a value: only names.

use std::collections::BTreeMap;
use std::path::Path;

use super::dokploy;
use super::found::Found;
use super::host::Host;
use super::secrets::{self, Step};

/// Whether the vault holds the app's environment already.
pub(crate) fn imported(state: &Path, app: &str) -> bool {
    secrets::list(state, app).is_ok_and(|vars| !vars.is_empty())
}

/// The names a plan has for the steps `wanted` picks, as one string (`A, B`).
fn names(plan: &BTreeMap<String, Step>, wanted: impl Fn(&Step) -> bool) -> Vec<String> {
    plan.iter()
        .filter(|(_, step)| wanted(step))
        .map(|(name, _)| name.clone())
        .collect()
}

/// Takes in each app's environment text as Dokploy has it now. `import` also takes in the
/// apps the vault does not know yet. Answers what happened, as events (app, kind, names).
pub(crate) fn take_in(
    state: &Path,
    envs: &[(String, String)],
    import: bool,
) -> Vec<(String, String, String)> {
    let mut happened = Vec::new();
    for (app, text) in envs {
        let known = imported(state, app);
        if !known && !import {
            continue;
        }
        let plan = match secrets::absorb(state, app, text) {
            Ok(plan) => plan,
            Err(e) => {
                tracing::warn!("apps: {app}: its environment was not taken in: {e}");
                continue;
            }
        };
        let pulled = names(&plan, |s| matches!(s, Step::Pull | Step::PullRemoval));
        let conflicts = names(&plan, |s| matches!(s, Step::Conflict));
        if !known {
            let n = plan.len();
            happened.push((
                app.clone(),
                "env_imported".to_owned(),
                format!("{n} variables"),
            ));
        } else if !pulled.is_empty() {
            let what = format!("changed in Dokploy: {}", pulled.join(", "));
            happened.push((app.clone(), "env_drift".to_owned(), what));
        }
        if !conflicts.is_empty() {
            let what = format!("changed on both sides: {}", conflicts.join(", "));
            happened.push((app.clone(), "env_conflict".to_owned(), what));
        }
    }
    happened
}

/// Takes in one app's environment as Dokploy has it now: what the first change to an app the
/// vault does not know does before it writes, so the write keeps what was there.
pub(crate) async fn take_one(
    host: &Host,
    key: &str,
    state: &Path,
    app: &str,
    f: &Found,
) -> Result<(), String> {
    let now = dokploy::one(host, key, f).await?;
    let text = now["env"].as_str().unwrap_or("");
    let taken = secrets::absorb(state, app, text);
    taken.map(drop).map_err(|e| e.to_string())
}

/// Whether a variable is read when the app is built, so that a restart does not apply it.
fn build_time(name: &str) -> bool {
    ["NEXT_PUBLIC_", "VITE_", "PUBLIC_"]
        .iter()
        .any(|p| name.starts_with(p))
}

/// How a change to these variables is applied: a compose is built again; an application is
/// restarted with its environment as saved, unless one of them is read at build time.
fn apply(compose: bool, changed: &[String]) -> &'static str {
    if compose || changed.iter().any(|n| build_time(n)) {
        "redeploy"
    } else {
        "restart"
    }
}

/// What a push did.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Pushed {
    /// The variables written to Dokploy.
    pub written: Vec<String>,
    /// The variables taken from Dokploy on the way.
    pub pulled: Vec<String>,
    /// How it was applied: `restart`, `redeploy`, or nothing.
    pub applied: Option<&'static str>,
}

/// Writes the vault's environment of an app to Dokploy and applies it (`deploy`). Dokploy's
/// own changes are taken in first; a variable changed on both sides stops the push.
pub(crate) async fn push(
    host: &Host,
    key: &str,
    state: &Path,
    app: &str,
    f: &Found,
    deploy: bool,
) -> Result<Pushed, String> {
    let now = dokploy::one(host, key, f).await?;
    let text = now["env"].as_str().unwrap_or("");
    let plan = secrets::absorb(state, app, text).map_err(|e| e.to_string())?;
    let conflicts = names(&plan, |s| matches!(s, Step::Conflict));
    if !conflicts.is_empty() {
        return Err(format!(
            "{} changed on both sides: `femmed apps env {app} sync --pull` takes Dokploy's, \
             `--push` keeps the vault's",
            conflicts.join(", ")
        ));
    }
    let mut done = Pushed {
        written: names(&plan, |s| matches!(s, Step::Push | Step::PushRemoval)),
        pulled: names(&plan, |s| matches!(s, Step::Pull | Step::PullRemoval)),
        applied: None,
    };
    if done.written.is_empty() {
        return Ok(done);
    }
    let env = secrets::env_text(state, app).map_err(|e| e.to_string())?;
    dokploy::save_env(host, key, f, &now, &env).await?;
    secrets::pushed(state, app).map_err(|e| e.to_string())?;
    if deploy {
        let how = apply(f.compose, &done.written);
        dokploy::act(host, key, f, how).await?;
        done.applied = Some(how);
    }
    Ok(done)
}

/// Settles every variable changed on both sides the same way: the vault's value wins
/// (`vault_wins`) or Dokploy's. Answers their names. A push after it writes what the vault won.
pub(crate) async fn settle(
    host: &Host,
    key: &str,
    state: &Path,
    app: &str,
    f: &Found,
    vault_wins: bool,
) -> Result<Vec<String>, String> {
    let now = dokploy::one(host, key, f).await?;
    let text = now["env"].as_str().unwrap_or("");
    let plan = secrets::absorb(state, app, text).map_err(|e| e.to_string())?;
    let theirs: BTreeMap<String, String> = secrets::parse(text).0.into_iter().collect();
    let conflicts = names(&plan, |s| matches!(s, Step::Conflict));
    for name in &conflicts {
        let their = theirs.get(name).map(String::as_str);
        secrets::resolve(state, app, name, their, vault_wins).map_err(|e| e.to_string())?;
    }
    Ok(conflicts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("femme-apps-sync-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_look_imports_when_asked_and_then_takes_in_what_dokploy_changed() {
        let state = scratch("take");
        let envs = |text: &str| vec![("shop".to_owned(), text.to_owned())];
        // Not imported and not asked to: nothing is taken.
        assert!(take_in(&state, &envs("TOKEN=s3cr3t-value-one\nPORT=3000\n"), false).is_empty());
        assert!(!imported(&state, "shop"));
        let first = take_in(&state, &envs("TOKEN=s3cr3t-value-one\nPORT=3000\n"), true);
        assert_eq!(
            first,
            vec![(
                "shop".to_owned(),
                "env_imported".to_owned(),
                "2 variables".to_owned()
            )]
        );
        assert!(imported(&state, "shop"));
        // The same text again says nothing; a change in Dokploy is pulled and named, not shown.
        assert!(take_in(&state, &envs("TOKEN=s3cr3t-value-one\nPORT=3000\n"), false).is_empty());
        let drift = take_in(
            &state,
            &envs("TOKEN=s3cr3t-value-two\nPORT=3000\nNEW=1\n"),
            false,
        );
        assert_eq!(drift.len(), 1);
        assert_eq!(drift[0].1, "env_drift");
        assert_eq!(drift[0].2, "changed in Dokploy: NEW, TOKEN");
        assert_eq!(
            secrets::get(&state, "shop", "TOKEN").unwrap().as_deref(),
            Some("s3cr3t-value-two")
        );
        // Changed here and there: it waits, and the vault's value stays.
        secrets::put(&state, "shop", "TOKEN", "s3cr3t-value-mine", None).unwrap();
        let both = take_in(
            &state,
            &envs("TOKEN=s3cr3t-value-theirs\nPORT=3000\nNEW=1\n"),
            false,
        );
        assert_eq!(both[0].1, "env_conflict");
        assert!(!format!("{both:?}").contains("s3cr3t"));
        assert_eq!(
            secrets::get(&state, "shop", "TOKEN").unwrap().as_deref(),
            Some("s3cr3t-value-mine")
        );
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn a_build_time_variable_or_a_compose_is_built_again() {
        let v = |names: &[&str]| -> Vec<String> { names.iter().map(|s| (*s).to_owned()).collect() };
        assert_eq!(apply(false, &v(&["DATABASE_URL", "PORT"])), "restart");
        assert_eq!(
            apply(false, &v(&["PORT", "NEXT_PUBLIC_SITE_URL"])),
            "redeploy"
        );
        assert_eq!(apply(false, &v(&["VITE_API_URL"])), "redeploy");
        assert_eq!(apply(true, &v(&["PORT"])), "redeploy");
    }
}
