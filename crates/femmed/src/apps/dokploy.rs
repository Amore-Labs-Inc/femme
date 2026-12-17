//! Dokploy as a source of apps: its applications and composes, read through its API.
//!
//! The panel listens on its host's loopback only, so the API is asked from that host:
//! `curl` there, its options (the key among them) on stdin, never in an argument. One `curl`
//! asks for every app in a single connection.

use serde_json::Value;

use super::found::{env_names, Found};
use super::host::{self, Host};

/// What `curl` prints after each answer: its status, then a line of its own.
const MARK: &str = "--femme-apps-next--";

/// A string as curl's config file wants it.
fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The config that asks the panel for each of `routes` (`project.all`,
/// `application.one?applicationId=…`), in order.
fn config(base: &str, key: &str, routes: &[String]) -> String {
    let base = base.trim_end_matches('/');
    let mut out = String::new();
    for (i, route) in routes.iter().enumerate() {
        if i > 0 {
            out.push_str("next\n");
        }
        out.push_str(&format!(
            "url = {}\n",
            quoted(&format!("{base}/api/{route}"))
        ));
        out.push_str(&format!(
            "header = {}\n",
            quoted(&format!("x-api-key: {key}"))
        ));
        out.push_str("header = \"accept: application/json\"\n");
        out.push_str(&format!("write-out = \"\\n%{{http_code}}\\n{MARK}\\n\"\n"));
    }
    out
}

/// What `curl` printed, as one answer per route: its JSON, or why it is not one.
fn answers(printed: &str) -> Vec<Result<Value, String>> {
    printed
        .split(&format!("{MARK}\n"))
        .filter(|part| !part.trim().is_empty())
        .map(|part| {
            let part = part.trim_end();
            let (body, status) = part.rsplit_once('\n').unwrap_or(("", part));
            if status.trim() != "200" {
                let why: Value = serde_json::from_str(body).unwrap_or(Value::Null);
                let why = why["message"].as_str().unwrap_or("no reason given");
                return Err(format!("the panel answered {}: {why}", status.trim()));
            }
            serde_json::from_str(body).map_err(|e| format!("not JSON: {e}"))
        })
        .collect()
}

/// Asks the panel on `host` for each route.
async fn ask(
    host: &Host,
    key: &str,
    routes: &[String],
) -> Result<Vec<Result<Value, String>>, String> {
    let printed = host::run(
        host,
        "curl -sS -m 30 -K -",
        config(&host.dokploy, key, routes).as_bytes(),
    )
    .await?;
    let got = answers(&printed);
    if got.len() != routes.len() {
        return Err(format!(
            "{} answers to {} questions",
            got.len(),
            routes.len()
        ));
    }
    Ok(got)
}

/// The apps of `project.all`, as (project, compose or not, id): the route that tells the rest.
fn listed(projects: &Value) -> Vec<(String, bool, String)> {
    let mut out = Vec::new();
    let empty = Vec::new();
    for p in projects.as_array().unwrap_or(&empty) {
        let project = p["name"].as_str().unwrap_or("").to_owned();
        // Since environments exist the apps are inside them; before, on the project itself.
        let mut holders: Vec<&Value> = p["environments"]
            .as_array()
            .unwrap_or(&empty)
            .iter()
            .collect();
        holders.push(p);
        for h in holders {
            for (list, id, compose) in [
                ("applications", "applicationId", false),
                ("compose", "composeId", true),
            ] {
                for a in h[list].as_array().unwrap_or(&empty) {
                    if let Some(id) = a[id].as_str() {
                        out.push((project.clone(), compose, id.to_owned()));
                    }
                }
            }
        }
    }
    out
}

/// One app from `application.one` or `compose.one`.
fn app(v: &Value, compose: bool, project: &str, host: &str) -> Found {
    let s = |k: &str| v[k].as_str().unwrap_or("").to_owned();
    let empty = Vec::new();
    let status = if compose {
        s("composeStatus")
    } else {
        s("applicationStatus")
    };
    // The newest deployment, whatever order the panel lists them in.
    let last = v["deployments"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .max_by_key(|d| d["createdAt"].as_str().unwrap_or("").to_owned());
    let d = |k: &str| last.and_then(|d| d[k].as_str()).unwrap_or("").to_owned();
    let mut domains: Vec<String> = v["domains"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .filter_map(|d| d["host"].as_str().map(str::to_owned))
        .collect();
    // The address Dokploy made up for it comes after the ones people use.
    domains.sort_by_key(|d| d.ends_with(".traefik.me"));
    Found {
        kind: "dokploy".to_owned(),
        host: host.to_owned(),
        name: s("appName"),
        label: s("name"),
        project: project.to_owned(),
        status: match status.as_str() {
            "done" => "up",
            "idle" => "stopped",
            "running" => "deploying",
            "error" => "error",
            _ => "unknown",
        }
        .to_owned(),
        created: s("createdAt"),
        last_deploy: d("createdAt"),
        deploy_state: d("status"),
        domains,
        repo: match (s("owner"), s("repository"), s("customGitUrl")) {
            (o, r, _) if !o.is_empty() && !r.is_empty() => format!("{o}/{r}"),
            (_, r, _) if !r.is_empty() => r,
            (_, _, url) => url,
        },
        branch: s("branch"),
        env_names: env_names(v["env"].as_str().unwrap_or("")),
        dokploy_id: if compose {
            s("composeId")
        } else {
            s("applicationId")
        },
        compose,
        ..Found::default()
    }
}

/// Every application and compose of the panel on `host` (called `host_name`).
pub(crate) async fn discover(
    host_name: &str,
    host: &Host,
    key: &str,
) -> Result<Vec<Found>, String> {
    let projects = ask(host, key, &["project.all".to_owned()])
        .await?
        .pop()
        .unwrap_or_else(|| Err("no answer".to_owned()))?;
    let apps = listed(&projects);
    if apps.is_empty() {
        return Ok(Vec::new());
    }
    let routes: Vec<String> = apps
        .iter()
        .map(|(_, compose, id)| match compose {
            true => format!("compose.one?composeId={id}"),
            false => format!("application.one?applicationId={id}"),
        })
        .collect();
    let got = ask(host, key, &routes).await?;
    apps.iter()
        .zip(got)
        .map(|((project, compose, _), one)| Ok(app(&one?, *compose, project, host_name)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_key_goes_in_the_config_and_each_answer_is_read_with_its_status() {
        let routes = [
            "project.all".to_owned(),
            "compose.one?composeId=c1".to_owned(),
        ];
        let cfg = config("http://127.0.0.1:3000/", "k\"1", &routes);
        assert!(cfg.contains("url = \"http://127.0.0.1:3000/api/project.all\"\n"));
        assert!(cfg.contains("header = \"x-api-key: k\\\"1\"\n"));
        assert_eq!(
            (cfg.matches("next\n").count(), cfg.matches(MARK).count()),
            (1, 2)
        );
        let printed = format!(
            "[{{\"name\":\"P\"}}]\n200\n{MARK}\n{{\"message\":\"Unauthorized\"}}\n401\n{MARK}\n\n000\n{MARK}\n"
        );
        let got = answers(&printed);
        assert_eq!(got[0], Ok(json!([{"name": "P"}])));
        assert_eq!(
            got[1],
            Err("the panel answered 401: Unauthorized".to_owned())
        );
        assert_eq!(
            got[2],
            Err("the panel answered 000: no reason given".to_owned())
        );
    }

    #[test]
    fn apps_are_listed_from_environments_and_an_app_keeps_only_the_names_of_its_env() {
        let projects = json!([{"name": "Exposure-AI", "environments": [{
            "applications": [{"applicationId": "a1", "name": "exposure-ai"}],
            "compose": [{"composeId": "c1", "name": "monopoly"}],
        }]}, {"name": "Old", "applications": [{"applicationId": "a2"}]}]);
        assert_eq!(
            listed(&projects),
            vec![
                ("Exposure-AI".to_owned(), false, "a1".to_owned()),
                ("Exposure-AI".to_owned(), true, "c1".to_owned()),
                ("Old".to_owned(), false, "a2".to_owned()),
            ]
        );
        let one = json!({
            "applicationId": "a1", "name": "exposure-ai", "appName": "exposureai-webpage-uw78lp",
            "applicationStatus": "done", "createdAt": "2025-12-20T10:00:00.000Z",
            "env": "DATABASE_URL=postgres://user:hunter2@db/x\nNODE_ENV=production\n",
            "owner": "acme", "repository": "Exposure", "branch": "main",
            "domains": [{"host": "x-1-2-3-4.traefik.me"}, {"host": "exposureai.org"}, {"host": "academy.exposureai.org"}],
            "deployments": [
                {"createdAt": "2026-12-16T15:42:32.883Z", "status": "done"},
                {"createdAt": "2026-12-14T14:00:27.519Z", "status": "error"},
            ],
        });
        let f = app(&one, false, "Exposure-AI", "darkosxl");
        assert_eq!(f.name, "exposureai-webpage-uw78lp");
        assert_eq!((f.status.as_str(), f.deploy_state.as_str()), ("up", "done"));
        assert_eq!(f.last_deploy, "2026-12-16T15:42:32.883Z");
        assert_eq!(f.env_names, vec!["DATABASE_URL", "NODE_ENV"]);
        assert_eq!(f.repo, "acme/Exposure");
        assert_eq!(
            f.domains,
            vec![
                "exposureai.org",
                "academy.exposureai.org",
                "x-1-2-3-4.traefik.me"
            ]
        );
        assert!(!serde_json::to_string(&f).unwrap().contains("hunter2"));
        let c = app(
            &json!({"composeId": "c1", "composeStatus": "idle"}),
            true,
            "P",
            "h",
        );
        assert_eq!(
            (c.status.as_str(), c.dokploy_id.as_str(), c.compose),
            ("stopped", "c1", true)
        );
    }
}
