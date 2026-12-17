//! Docker as a source of apps: the containers of a host, one app per Swarm service, compose
//! project or lone container, with what they received and the memory they hold.

use std::collections::BTreeMap;

use serde_json::Value;

use super::found::Found;
use super::host::{self, Host};

/// The line between the two listings.
const STATS: &str = "--femme-apps-stats--";

/// Lists every container, then what each running one has used.
fn script() -> String {
    format!(
        "docker ps -a --no-trunc --format '{{{{json .}}}}' && echo {STATS} && \
         docker stats --no-stream --format '{{{{json .}}}}'"
    )
}

/// A size as Docker prints it (`998MB`, `3.72kB`, `1.143GiB`), in bytes.
fn size(s: &str) -> Option<u64> {
    let s = s.trim();
    let digits = s.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(s.len());
    let n: f64 = s[..digits].trim().parse().ok()?;
    let times: f64 = match &s[digits..] {
        "B" | "" => 1.0,
        "kB" | "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((n * times) as u64)
}

/// The first of `a / b`, as a size.
fn first(pair: &str) -> Option<u64> {
    size(pair.split('/').next()?)
}

/// One label of a container's `k=v,k=v` list.
fn label<'a>(labels: &'a str, key: &str) -> Option<&'a str> {
    labels
        .split(',')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v)
}

/// The apps in what the script printed.
fn parse(printed: &str, host: &str) -> Vec<Found> {
    let (ps, stats) = printed.split_once(STATS).unwrap_or((printed, ""));
    let json = |text: &str| -> Vec<Value> {
        text.lines()
            .filter_map(|l| serde_json::from_str(l.trim()).ok())
            .collect()
    };
    // What each container used, by its name.
    let used: BTreeMap<String, (Option<u64>, Option<u64>)> = json(stats)
        .iter()
        .filter_map(|s| {
            let name = s["Name"].as_str()?.to_owned();
            let rx = first(s["NetIO"].as_str().unwrap_or(""));
            let mem = first(s["MemUsage"].as_str().unwrap_or(""));
            Some((name, (rx, mem)))
        })
        .collect();
    let mut apps: BTreeMap<String, Found> = BTreeMap::new();
    for c in json(ps) {
        let s = |k: &str| c[k].as_str().unwrap_or("");
        let labels = s("Labels");
        let service = label(labels, "com.docker.compose.service");
        let app = label(labels, "com.docker.swarm.service.name")
            .or_else(|| label(labels, "com.docker.compose.project"))
            .unwrap_or(s("Names"));
        if app.is_empty() {
            continue;
        }
        let running = s("State") == "running";
        let f = apps.entry(app.to_owned()).or_insert_with(|| Found {
            kind: "docker".to_owned(),
            host: host.to_owned(),
            name: app.to_owned(),
            status: "stopped".to_owned(),
            image: s("Image").to_owned(),
            ..Found::default()
        });
        if running {
            "up".clone_into(&mut f.status);
        }
        // The oldest container's making is the app's (a service's tasks come and go).
        if f.created.is_empty()
            || (!s("CreatedAt").is_empty() && s("CreatedAt") < f.created.as_str())
        {
            s("CreatedAt").clone_into(&mut f.created);
        }
        if let Some(service) = service.filter(|_| running) {
            f.services.push(service.to_owned());
        }
        for port in s("Ports").split(", ").filter(|p| !p.is_empty()) {
            if !f.ports.iter().any(|p| p == port) {
                f.ports.push(port.to_owned());
            }
        }
        if let Some((rx, mem)) = used.get(s("Names")) {
            let add = |sum: &mut Option<u64>, n: &Option<u64>| {
                if let Some(n) = n {
                    *sum = Some(sum.unwrap_or(0) + n);
                }
            };
            add(&mut f.rx_bytes, rx);
            add(&mut f.mem_bytes, mem);
        }
    }
    apps.into_values().collect()
}

/// The apps Docker runs on `host` (called `host_name`).
pub(crate) async fn discover(host_name: &str, host: &Host) -> Result<Vec<Found>, String> {
    let printed = host::run(host, &script(), b"").await?;
    Ok(parse(&printed, host_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_read_in_both_kinds_of_unit() {
        assert_eq!(size("998MB"), Some(998_000_000));
        assert_eq!(size("3.72kB"), Some(3_720));
        assert_eq!(size("0B"), Some(0));
        assert_eq!(size("416KiB"), Some(416 * 1024));
        assert_eq!(first("1.5GiB / 61.64GiB"), Some(1_610_612_736));
        assert_eq!(size("lots"), None);
    }

    #[test]
    fn containers_become_one_app_per_service_project_or_lone_container() {
        let printed = [
            r#"{"Names":"exposureai-webpage-uw78lp.1.27vp","Image":"exposureai-webpage-uw78lp:latest","State":"running","CreatedAt":"2026-12-16 15:44:29 +0000 UTC","Labels":"com.docker.swarm.service.name=exposureai-webpage-uw78lp,x=y","Ports":""}"#,
            r#"{"Names":"exposureai-webpage-uw78lp.1.old","Image":"exposureai-webpage-uw78lp:latest","State":"exited","CreatedAt":"2026-12-14 14:02:00 +0000 UTC","Labels":"com.docker.swarm.service.name=exposureai-webpage-uw78lp","Ports":""}"#,
            r#"{"Names":"mail-stalwart-mail-1","Image":"stalwartlabs/stalwart","State":"running","CreatedAt":"2026-05-19 10:00:00 +0000 UTC","Labels":"com.docker.compose.project=mail,com.docker.compose.service=stalwart-mail","Ports":"0.0.0.0:25->25/tcp, 0.0.0.0:993->993/tcp"}"#,
            r#"{"Names":"wilo-flume","Image":"wilo-flume","State":"running","CreatedAt":"2026-12-05 13:49:53 +0000 UTC","Labels":"","Ports":"127.0.0.1:4121->8000/tcp"}"#,
            r#"{"Names":"gone","Image":"x","State":"exited","CreatedAt":"2026-01-01 00:00:00 +0000 UTC","Labels":"","Ports":""}"#,
            STATS,
            r#"{"Name":"exposureai-webpage-uw78lp.1.27vp","NetIO":"998MB / 475MB","MemUsage":"279.9MiB / 61.64GiB"}"#,
            r#"{"Name":"mail-stalwart-mail-1","NetIO":"3.48GB / 797MB","MemUsage":"289.6MiB / 61.64GiB"}"#,
            r#"{"Name":"wilo-flume","NetIO":"46.7MB / 10.2MB","MemUsage":"7.941MiB / 1.465GiB"}"#,
        ]
        .join("\n");
        let apps = parse(&printed, "darkosxl");
        let by = |name: &str| apps.iter().find(|f| f.name == name).unwrap();
        assert_eq!(apps.len(), 4);
        let web = by("exposureai-webpage-uw78lp");
        assert_eq!(
            (web.status.as_str(), web.rx_bytes),
            ("up", Some(998_000_000))
        );
        assert_eq!(web.created, "2026-12-14 14:02:00 +0000 UTC");
        let mail = by("mail");
        assert_eq!(mail.services, vec!["stalwart-mail"]);
        assert_eq!(mail.ports.len(), 2);
        assert_eq!(by("wilo-flume").ports, vec!["127.0.0.1:4121->8000/tcp"]);
        assert_eq!(
            (by("gone").status.as_str(), by("gone").rx_bytes),
            ("stopped", None)
        );
        assert!(apps
            .iter()
            .all(|f| f.kind == "docker" && f.host == "darkosxl"));
    }
}
