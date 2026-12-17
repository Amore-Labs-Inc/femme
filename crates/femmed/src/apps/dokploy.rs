//! Dokploy as a source of apps: its applications and composes, read through its API.
//!
//! The panel listens on its host's loopback only, so the API is asked from that host:
//! `curl` there, its options (the key among them) on stdin, never in an argument. One `curl`
//! asks for every app in a single connection.

use serde_json::{json, Value};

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
            if body.trim().is_empty() {
                // A change that has nothing to say.
                return Ok(Value::Null);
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

/// Every application and compose of the panel on `host` (called `host_name`), each with its
/// environment text as the panel has it now. The text is for the vault (`sync.rs`) and is
/// never kept with what was found.
pub(crate) async fn discover(
    host_name: &str,
    host: &Host,
    key: &str,
) -> Result<Vec<(Found, String)>, String> {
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
        .map(|(_, compose, id)| one_route(*compose, id))
        .collect();
    let got = ask(host, key, &routes).await?;
    apps.iter()
        .zip(got)
        .map(|((project, compose, _), one)| {
            let one = one?;
            let env = one["env"].as_str().unwrap_or("").to_owned();
            Ok((app(&one, *compose, project, host_name), env))
        })
        .collect()
}

/// The route that answers one app.
fn one_route(compose: bool, id: &str) -> String {
    match compose {
        true => format!("compose.one?composeId={id}"),
        false => format!("application.one?applicationId={id}"),
    }
}

/// One app as the panel has it now: its environment text (`env`) among the rest.
pub(crate) async fn one(host: &Host, key: &str, f: &Found) -> Result<Value, String> {
    ask(host, key, &[one_route(f.compose, &f.dokploy_id)])
        .await?
        .pop()
        .unwrap_or_else(|| Err("no answer".to_owned()))
}

/// Posts `body` to a route of the panel, and answers what it said.
async fn post(host: &Host, key: &str, route: &str, body: &Value) -> Result<Value, String> {
    let mut cfg = config(&host.dokploy, key, &[route.to_owned()]);
    cfg.push_str("header = \"content-type: application/json\"\n");
    cfg.push_str(&format!("data-raw = {}\n", quoted(&body.to_string())));
    let printed = host::run(host, "curl -sS -m 60 -K -", cfg.as_bytes()).await?;
    answers(&printed)
        .pop()
        .unwrap_or_else(|| Err("no answer".to_owned()))
}

/// The body that names the app in a change.
fn named(f: &Found) -> Value {
    match f.compose {
        true => json!({"composeId": f.dokploy_id}),
        false => json!({"applicationId": f.dokploy_id}),
    }
}

/// The body that saves `env` as the app's environment. `now` is the app as the panel has it:
/// an application's build arguments and build secrets go back as they are.
fn env_body(f: &Found, now: &Value, env: &str) -> Value {
    let mut body = named(f);
    body["env"] = json!(env);
    if !f.compose {
        body["buildArgs"] = now["buildArgs"].clone();
        body["buildSecrets"] = now["buildSecrets"].clone();
        body["createEnvFile"] = json!(now["createEnvFile"].as_bool().unwrap_or(true));
    }
    body
}

/// Writes `env` as the app's environment text. Nothing is deployed by this.
pub(crate) async fn save_env(
    host: &Host,
    key: &str,
    f: &Found,
    now: &Value,
    env: &str,
) -> Result<(), String> {
    let route = match f.compose {
        true => "compose.saveEnvironment",
        false => "application.saveEnvironment",
    };
    post(host, key, route, &env_body(f, now, env))
        .await
        .map(drop)
}

/// The routes and bodies an action is, in order. `restart` of an application is the panel's
/// `reload` (the same image, the environment as saved); a compose has none, so it is stopped
/// and started.
fn steps(f: &Found, action: &str) -> Result<Vec<(String, Value)>, String> {
    let kind = if f.compose { "compose" } else { "application" };
    let route = |verb: &str| (format!("{kind}.{verb}"), named(f));
    Ok(match (action, f.compose) {
        ("deploy" | "redeploy" | "stop" | "start", _) => vec![route(action)],
        ("restart", true) => vec![route("stop"), route("start")],
        ("restart", false) => {
            let mut body = named(f);
            body["appName"] = json!(f.name);
            vec![("application.reload".to_owned(), body)]
        }
        _ => return Err(format!("{action}: not something the panel does")),
    })
}

/// Asks the panel to deploy, redeploy, restart, stop or start the app.
pub(crate) async fn act(host: &Host, key: &str, f: &Found, action: &str) -> Result<(), String> {
    for (route, body) in steps(f, action)? {
        post(host, key, &route, &body).await?;
    }
    Ok(())
}

/// The route and body that delete the app. Only a compose takes its volumes with it there.
fn delete_call(f: &Found, volumes: bool) -> (&'static str, Value) {
    let mut body = named(f);
    if f.compose {
        body["deleteVolumes"] = json!(volumes);
        ("compose.delete", body)
    } else {
        ("application.delete", body)
    }
}

/// Deletes the app from the panel: its service, its domains and its record.
pub(crate) async fn delete(host: &Host, key: &str, f: &Found, volumes: bool) -> Result<(), String> {
    let (route, body) = delete_call(f, volumes);
    post(host, key, route, &body).await.map(drop)
}

/// The named Docker volumes of an application, from what `one` answers.
pub(crate) fn volumes(one: &Value) -> Vec<String> {
    let mounts = one["mounts"].as_array().into_iter().flatten();
    mounts
        .filter(|m| m["type"] == "volume")
        .filter_map(|m| m["volumeName"].as_str())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The body that gives the app a domain, with a certificate. A compose says which service.
fn domain_body(f: &Found, domain: &str, port: Option<u16>, service: &str) -> Value {
    let mut body = named(f);
    body["host"] = json!(domain);
    body["https"] = json!(true);
    body["certificateType"] = json!("letsencrypt");
    body["domainType"] = json!(if f.compose { "compose" } else { "application" });
    if let Some(port) = port {
        body["port"] = json!(port);
    }
    if f.compose {
        body["serviceName"] = json!(service);
    }
    body
}

/// Gives the app a domain.
pub(crate) async fn add_domain(
    host: &Host,
    key: &str,
    f: &Found,
    domain: &str,
    port: Option<u16>,
    service: &str,
) -> Result<(), String> {
    post(
        host,
        key,
        "domain.create",
        &domain_body(f, domain, port, service),
    )
    .await
    .map(drop)
}

/// Takes a domain from the app; false when it has no such domain.
pub(crate) async fn remove_domain(
    host: &Host,
    key: &str,
    f: &Found,
    domain: &str,
) -> Result<bool, String> {
    let route = match f.compose {
        true => format!("domain.byComposeId?composeId={}", f.dokploy_id),
        false => format!("domain.byApplicationId?applicationId={}", f.dokploy_id),
    };
    let has = ask(host, key, &[route])
        .await?
        .pop()
        .unwrap_or_else(|| Err("no answer".to_owned()))?;
    let found = has.as_array().into_iter().flatten();
    let Some(id) = found
        .filter(|d| d["host"] == domain)
        .find_map(|d| d["domainId"].as_str())
    else {
        return Ok(false);
    };
    post(host, key, "domain.delete", &json!({"domainId": id})).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleting_and_domains_name_the_app_and_only_a_compose_takes_volumes() {
        let app = Found {
            dokploy_id: "a1".to_owned(),
            ..Found::default()
        };
        let compose = Found {
            dokploy_id: "c1".to_owned(),
            compose: true,
            ..Found::default()
        };
        assert_eq!(
            delete_call(&app, true),
            ("application.delete", json!({"applicationId": "a1"}))
        );
        assert_eq!(
            delete_call(&compose, true),
            (
                "compose.delete",
                json!({"composeId": "c1", "deleteVolumes": true})
            )
        );
        let body = domain_body(&compose, "x.example.org", Some(8080), "web");
        assert_eq!(
            (
                &body["composeId"],
                &body["serviceName"],
                &body["port"],
                &body["domainType"]
            ),
            (&json!("c1"), &json!("web"), &json!(8080), &json!("compose"))
        );
        assert!(domain_body(&app, "x.example.org", None, "")
            .get("port")
            .is_none());
        let one = json!({"mounts": [{"type": "volume", "volumeName": "data"},
                                    {"type": "bind", "volumeName": ""}]});
        assert_eq!(volumes(&one), vec!["data"]);
    }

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

    #[test]
    fn a_change_names_the_app_and_keeps_what_it_does_not_change() {
        let app = Found {
            name: "shop-abc".to_owned(),
            dokploy_id: "a1".to_owned(),
            ..Found::default()
        };
        let now = json!({"buildArgs": "A=1", "buildSecrets": null, "createEnvFile": false});
        assert_eq!(
            env_body(&app, &now, "K=v\n"),
            json!({"applicationId": "a1", "env": "K=v\n", "buildArgs": "A=1",
                   "buildSecrets": null, "createEnvFile": false})
        );
        let compose = Found {
            compose: true,
            dokploy_id: "c1".to_owned(),
            ..Found::default()
        };
        assert_eq!(
            env_body(&compose, &now, "K=v"),
            json!({"composeId": "c1", "env": "K=v"})
        );
        let routes = |f: &Found, action: &str| -> Vec<String> {
            steps(f, action)
                .unwrap()
                .into_iter()
                .map(|(r, _)| r)
                .collect()
        };
        assert_eq!(routes(&app, "deploy"), vec!["application.deploy"]);
        assert_eq!(routes(&app, "restart"), vec!["application.reload"]);
        assert_eq!(steps(&app, "restart").unwrap()[0].1["appName"], "shop-abc");
        assert_eq!(
            routes(&compose, "restart"),
            vec!["compose.stop", "compose.start"]
        );
        assert!(steps(&app, "delete").is_err());
        // A change that answers nothing is still an answer.
        assert_eq!(answers(&format!("\n200\n{MARK}\n"))[0], Ok(Value::Null));
    }
}
