//! systemd as a source of apps: the user's own services on a host.
//!
//! Those are every `*.service` file in `~/.config/systemd/user/` (what the user installed:
//! transient and distro units are not there), the user units `hosts.toml` names in `units` and
//! the system units it names in `system_units`. A unit that is not running but whose
//! same-named timer is active is `scheduled`.

use std::collections::BTreeMap;

use super::found::{self, Found};
use super::host::{self, Host};

/// The line before what the user's systemd printed.
const USER: &str = "--femme-apps-user--";
/// The line before what the system's systemd printed.
const SYSTEM: &str = "--femme-apps-system--";

/// The properties read of each unit.
const PROPS: &str =
    "Id,LoadState,Description,ActiveState,ActiveEnterTimestamp,InactiveExitTimestamp";

/// Whether `unit` can go into a script as it is (`cpu-gateway`, `getty@tty1.service`), and
/// not as an option.
fn unit_ok(unit: &str) -> bool {
    !unit.is_empty()
        && !unit.starts_with('-')
        && unit
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "@._-".contains(c))
}

/// A unit's full name: `.service` added when it has no suffix of its own.
fn service(unit: &str) -> String {
    match unit.ends_with(".service") {
        true => unit.to_owned(),
        false => format!("{unit}.service"),
    }
}

/// The script that shows every unit (and its same-named timer) of both scopes. `user` and
/// `system` are the named units, already checked. Times are printed in UTC.
fn script(user: &[String], system: &[String]) -> String {
    let named = |units: &[String]| {
        units
            .iter()
            .map(|u| {
                let unit = service(u);
                let timer = format!("{}.timer", unit.strip_suffix(".service").unwrap_or(&unit));
                format!("{unit} {timer}")
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut s = String::from("export TZ=UTC LC_ALL=C\nset --\n");
    // The user's unit files; a template (`x@.service`) is not a unit that can run.
    s.push_str(
        "for f in ~/.config/systemd/user/*.service; do\n\
         \x20 [ -e \"$f\" ] || [ -L \"$f\" ] || continue\n\
         \x20 f=${f##*/}\n\
         \x20 case $f in *@.service) continue ;; esac\n\
         \x20 set -- \"$@\" \"$f\" \"${f%.service}.timer\"\n\
         done\n",
    );
    if !user.is_empty() {
        s.push_str(&format!("set -- \"$@\" {}\n", named(user)));
    }
    s.push_str(&format!("echo {USER}\n"));
    s.push_str(&format!(
        "if [ $# -gt 0 ]; then systemctl --user show \"$@\" -p {PROPS} --no-pager || exit; fi\n"
    ));
    s.push_str(&format!("echo {SYSTEM}\n"));
    if !system.is_empty() {
        s.push_str(&format!(
            "systemctl show {} -p {PROPS} --no-pager\n",
            named(system)
        ));
    }
    s
}

/// The `Key=Value` blocks of `systemctl show`, one per unit.
fn blocks(text: &str) -> Vec<BTreeMap<&str, &str>> {
    let mut out = vec![BTreeMap::new()];
    for line in text.lines() {
        match line.split_once('=') {
            Some((k, v)) => {
                if let Some(last) = out.last_mut() {
                    last.insert(k.trim(), v.trim());
                }
            }
            None if line.trim().is_empty() => out.push(BTreeMap::new()),
            None => {}
        }
    }
    out.retain(|b| !b.is_empty());
    out
}

/// One property of a block, or empty.
fn get<'a>(block: &BTreeMap<&str, &'a str>, key: &str) -> &'a str {
    block.get(key).copied().unwrap_or("")
}

/// The units in what the script printed, those of one scope after the other.
fn parse(printed: &str, host: &str) -> Vec<Found> {
    let rest = printed.split_once(USER).map_or(printed, |(_, r)| r);
    let (user, system) = rest.split_once(SYSTEM).unwrap_or((rest, ""));
    let mut out = Vec::new();
    for scope in [user, system] {
        let units = blocks(scope);
        let timed: Vec<&str> = units
            .iter()
            .filter(|b| get(b, "ActiveState") == "active")
            .filter_map(|b| get(b, "Id").strip_suffix(".timer"))
            .collect();
        let mut here: Vec<Found> = Vec::new();
        for b in &units {
            let Some(name) = get(b, "Id").strip_suffix(".service") else {
                continue;
            };
            if get(b, "LoadState") == "not-found" || here.iter().any(|f| f.name == name) {
                continue;
            }
            // A oneshot never enters `active`: its last start is when it left `inactive`.
            let started = match get(b, "ActiveEnterTimestamp") {
                "" => get(b, "InactiveExitTimestamp"),
                t => t,
            };
            here.push(Found {
                kind: "systemd".to_owned(),
                host: host.to_owned(),
                name: name.to_owned(),
                label: get(b, "Description").to_owned(),
                status: match get(b, "ActiveState") {
                    "active" => "up",
                    "failed" => "error",
                    _ if timed.contains(&name) => "scheduled",
                    _ => "stopped",
                }
                .to_owned(),
                last_active: found::time(started)
                    .map(|t| t.to_rfc3339())
                    .unwrap_or_default(),
                ..Found::default()
            });
        }
        out.extend(here);
    }
    out
}

/// The user's services and the named units on `host` (called `host_name`). A name that cannot
/// be a unit's is why nothing is read.
pub(crate) async fn discover(host_name: &str, host: &Host) -> Result<Vec<Found>, String> {
    if let Some(bad) = host
        .units
        .iter()
        .chain(&host.system_units)
        .find(|u| !unit_ok(u))
    {
        return Err(format!("{bad:?} is not a unit's name"));
    }
    let printed = host::run(host, &script(&host.units, &host.system_units), b"").await?;
    Ok(parse(&printed, host_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unit_names_go_into_the_script_and_an_empty_list_runs_nothing() {
        assert!(unit_ok("cpu-gateway") && unit_ok("getty@tty1.service"));
        assert!(!unit_ok("") && !unit_ok("x; reboot") && !unit_ok("a b") && !unit_ok("-h"));
        let none = script(&[], &[]);
        assert!(none.contains("if [ $# -gt 0 ]") && !none.contains("systemctl show"));
        let both = script(&["imagegen".to_owned()], &["caddy.service".to_owned()]);
        assert!(both.contains("set -- \"$@\" imagegen.service imagegen.timer\n"));
        assert!(both.contains("systemctl show caddy.service caddy.timer -p "));
    }

    #[tokio::test]
    async fn the_script_runs_in_a_home_with_no_user_units() {
        let home = std::env::temp_dir().join(format!("femme-apps-systemd-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        // With no unit files and none named, no systemctl runs: only the two markers print.
        let run = format!("HOME={}; {}", home.display(), script(&[], &[]));
        let printed = host::run(&Host::default(), &run, b"").await.unwrap();
        assert_eq!(printed, format!("{USER}\n{SYSTEM}\n"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn units_are_read_with_their_state_timer_and_last_start() {
        let printed = format!(
            "{USER}\n\
             Id=cpu-gateway.service\nLoadState=loaded\nDescription=CPU gateway\n\
             ActiveState=active\nInactiveExitTimestamp=Fri 2026-12-04 14:10:15 UTC\n\
             ActiveEnterTimestamp=Fri 2026-12-04 14:10:19 UTC\n\n\
             Id=cpu-gateway.timer\nLoadState=not-found\nActiveState=inactive\n\
             ActiveEnterTimestamp=\nInactiveExitTimestamp=\n\n\
             Id=sweep.service\nLoadState=loaded\nDescription=Sweep, every hour\n\
             ActiveState=inactive\nActiveEnterTimestamp=\n\
             InactiveExitTimestamp=Thu 2026-12-17 08:52:48 UTC\n\n\
             Id=sweep.timer\nLoadState=loaded\nActiveState=active\n\n\
             Id=broken.service\nLoadState=loaded\nDescription=Broken\nActiveState=failed\n\n\
             Id=old.service\nLoadState=loaded\nDescription=Old\nActiveState=inactive\n\
             ActiveEnterTimestamp=\nInactiveExitTimestamp=\n\n\
             Id=cpu-gateway.service\nLoadState=loaded\nActiveState=active\n\n\
             Id=typo.service\nLoadState=not-found\nActiveState=inactive\n\
             {SYSTEM}\n\
             Id=caddy.service\nLoadState=loaded\nDescription=Caddy\nActiveState=active\n\
             ActiveEnterTimestamp=Mon 2026-12-14 10:00:00 UTC\n"
        );
        let found = parse(&printed, "agentbox");
        let got: Vec<(&str, &str, &str, &str)> = found
            .iter()
            .map(|f| {
                (
                    f.name.as_str(),
                    f.label.as_str(),
                    f.status.as_str(),
                    f.last_active.as_str(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                (
                    "cpu-gateway",
                    "CPU gateway",
                    "up",
                    "2026-12-04T14:10:19+00:00"
                ),
                (
                    "sweep",
                    "Sweep, every hour",
                    "scheduled",
                    "2026-12-17T08:52:48+00:00"
                ),
                ("broken", "Broken", "error", ""),
                ("old", "Old", "stopped", ""),
                ("caddy", "Caddy", "up", "2026-12-14T10:00:00+00:00"),
            ]
        );
        assert!(found
            .iter()
            .all(|f| f.kind == "systemd" && f.host == "agentbox"));
        assert!(parse("", "agentbox").is_empty());
    }
}
