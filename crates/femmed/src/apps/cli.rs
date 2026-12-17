//! `femmed apps`: the apps' routes as a command, and their answers as text.

use std::path::Path;

use serde_json::{json, Value};

use super::{call, manifest, PREFIX};

/// What `femmed apps` was asked to do.
pub(crate) enum Ask {
    List {
        all: bool,
        fresh: bool,
        json: bool,
    },
    /// The apps that have no admin CLI: what is administered through `exec` alone.
    NoAdmin {
        all: bool,
    },
    Show {
        id: String,
        json: bool,
    },
    Notes {
        id: String,
        set: Option<String>,
        append: Option<String>,
    },
    Edit {
        id: String,
        fields: Vec<String>,
    },
    New {
        id: String,
    },
    Adopt,
    Doctor,
    Events {
        last: usize,
        json: bool,
    },
    Act {
        id: String,
        action: &'static str,
    },
    /// The app's variables: names, and values only where they are not secrets.
    Env {
        id: String,
    },
    /// Sets a variable; `how` says where the value comes from and how it is applied.
    EnvSet {
        id: String,
        how: Value,
    },
    EnvRm {
        id: String,
        name: String,
        deploy: bool,
    },
    /// An app's domains: listed, or one added (`true`) or taken away, as the route's body.
    Domains {
        id: String,
        change: Option<(bool, Value)>,
    },
    EnvSecret {
        id: String,
        name: String,
    },
    EnvUndo {
        id: String,
    },
    /// Writes the vault's changes; `side` first settles what changed on both sides.
    EnvSync {
        id: String,
        side: Option<&'static str>,
    },
    Import,
}

/// What a push answered, as a line.
fn pushed(done: &Value) -> String {
    let list = |k: &str| -> Vec<&str> {
        let items = done[k].as_array().into_iter().flatten();
        items.filter_map(Value::as_str).collect()
    };
    let (written, pulled) = (list("written"), list("pulled"));
    let mut parts = Vec::new();
    if !written.is_empty() {
        let how = done["applied"].as_str().unwrap_or("not applied yet");
        parts.push(format!(
            "written to Dokploy: {} ({how})",
            written.join(", ")
        ));
    }
    if !pulled.is_empty() {
        parts.push(format!("taken from Dokploy: {}", pulled.join(", ")));
    }
    if parts.is_empty() {
        parts.push("nothing to write: the vault and Dokploy agree".to_owned());
    }
    parts.join("\n")
}

/// An app's variables as lines: name, value or a mask, and whether Dokploy has it.
fn variables(got: &Value) -> String {
    let empty = Vec::new();
    let vars = got["vars"].as_array().unwrap_or(&empty);
    if got["imported"] != true {
        return "its environment is not in the vault yet: `femmed apps secrets import`".to_owned();
    }
    let wide = vars
        .iter()
        .map(|v| v["name"].as_str().unwrap_or("").len())
        .max()
        .unwrap_or(0);
    let lines: Vec<String> = vars
        .iter()
        .map(|v| {
            let shown = match v["value"].as_str() {
                Some(value) => value.to_owned(),
                None => format!("•••• (secret, {} chars)", v["len"]),
            };
            let state = match v["state"].as_str().unwrap_or("") {
                "synced" => String::new(),
                other => format!("  [{other}]"),
            };
            format!(
                "{:<wide$}  {shown}{state}",
                v["name"].as_str().unwrap_or("")
            )
        })
        .collect();
    lines.join("\n")
}

/// A call's JSON, or why there is none.
async fn json_of(
    home: &Path,
    state: &Path,
    method: &str,
    path: &str,
    body: &Value,
) -> Result<Value, String> {
    let body = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    let (status, text) = call(home, state, method, &format!("{PREFIX}{path}"), &body).await;
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if (200..300).contains(&status) {
        Ok(v)
    } else {
        Err(v["error"].as_str().unwrap_or("no reason given").to_owned())
    }
}

/// The apps as lines: id, status, where, why it counts as in use, its first domain.
fn listing(list: &Value) -> String {
    let empty = Vec::new();
    let apps = list["apps"].as_array().unwrap_or(&empty);
    let s = |a: &Value, k: &str| a[k].as_str().unwrap_or("").to_owned();
    let wide = |k: &str| apps.iter().map(|a| s(a, k).len()).max().unwrap_or(0);
    let (w_id, w_status, w_where) = (wide("id"), wide("status"), wide("where"));
    let mut lines: Vec<String> = apps
        .iter()
        .map(|a| {
            let domains = a["domains"].as_array().unwrap_or(&empty);
            let domain = match (domains.first().and_then(Value::as_str), domains.len()) {
                (Some(d), 1) => d.to_owned(),
                (Some(d), n) => format!("{d} +{}", n - 1),
                _ => String::new(),
            };
            let evidence = a["evidence"].as_str().unwrap_or("not in use");
            format!(
                "{:<w_id$}  {:<w_status$}  {:<w_where$}  {evidence}  {domain}",
                s(a, "id"),
                s(a, "status"),
                s(a, "where"),
            )
            .trim_end()
            .to_owned()
        })
        .collect();
    if lines.is_empty() {
        lines.push("no apps (`femmed apps --all` adds the ones not in use)".to_owned());
    }
    for p in list["problems"].as_array().unwrap_or(&empty) {
        lines.push(format!("! {}", p.as_str().unwrap_or("")));
    }
    lines.join("\n")
}

/// One app as text.
fn page(a: &Value) -> String {
    let s = |k: &str| a[k].as_str().unwrap_or("");
    let list = |v: &Value| -> String {
        let items: Vec<&str> = v
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        items.join(", ")
    };
    let mut out = vec![format!(
        "{}  {}  {} ({}{})",
        s("id"),
        s("status"),
        s("where"),
        s("source"),
        if s("project").is_empty() {
            String::new()
        } else {
            format!(", project {}", s("project"))
        },
    )];
    let mut line = |label: &str, value: String| {
        if !value.trim().is_empty() {
            out.push(format!("{label}: {value}"));
        }
    };
    line("title", s("title").to_owned());
    line(
        "org",
        [s("org"), s("group")]
            .iter()
            .filter(|x| !x.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(", group "),
    );
    line(
        "in use",
        a["evidence"]
            .as_str()
            .unwrap_or("no (nothing in the last 30 days)")
            .to_owned(),
    );
    line("name there", s("name").to_owned());
    line("domains", list(&a["domains"]));
    line(
        "repo",
        [
            a["repo"]["github"].as_str().unwrap_or(""),
            a["repo"]["branch"].as_str().unwrap_or(""),
            a["repo"]["path"].as_str().unwrap_or(""),
        ]
        .iter()
        .filter(|x| !x.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("  "),
    );
    line("created", s("created").to_owned());
    line(
        "last deploy",
        format!("{} {}", s("last_deploy"), s("deploy_state")),
    );
    line("services", list(&a["services"]));
    line("ports", list(&a["ports"]));
    line(&format!("env ({})", a["env_vars"]), list(&a["env_names"]));
    line(
        "admin CLI",
        if a["admin_cli"] == true {
            format!(
                "{} ({})",
                a["admin"]["cli"].as_str().unwrap_or(""),
                a["admin"]["where"].as_str().unwrap_or("")
            )
        } else {
            "none (no admin CLI)".to_owned()
        },
    );
    if a["has_manifest"] != true {
        line(
            "manifest",
            "none yet (`femmed apps adopt` writes one)".to_owned(),
        );
    }
    let notes = s("notes").trim();
    if !notes.is_empty() {
        out.push(format!("notes:\n{notes}"));
    }
    out.join("\n")
}

/// `femmed apps …`: does it and prints what it found.
pub(crate) async fn cli(home: &Path, state: &Path, ask: Ask) -> Result<String, String> {
    let pretty = |v: &Value| serde_json::to_string_pretty(v).unwrap_or_default();
    match ask {
        Ask::List { all, fresh, json } => {
            let flags: Vec<&str> = [(all, "all=1"), (fresh, "fresh=1")]
                .iter()
                .filter_map(|(on, f)| on.then_some(*f))
                .collect();
            let path = if flags.is_empty() {
                String::new()
            } else {
                format!("?{}", flags.join("&"))
            };
            let list = json_of(home, state, "GET", &path, &Value::Null).await?;
            Ok(if json { pretty(&list) } else { listing(&list) })
        }
        Ask::NoAdmin { all } => {
            let path = if all { "?all=1" } else { "" };
            let mut list = json_of(home, state, "GET", path, &Value::Null).await?;
            let total = list["apps"].as_array().map_or(0, Vec::len);
            if let Some(apps) = list["apps"].as_array_mut() {
                apps.retain(|a| a["admin_cli"] != true);
            }
            let without = list["apps"].as_array().map_or(0, Vec::len);
            let head = format!("{without} of {total} apps have no admin CLI:");
            Ok(format!("{head}\n{}", listing(&list)))
        }
        Ask::Show { id, json } => {
            let app = json_of(home, state, "GET", &format!("/{id}"), &Value::Null).await?;
            Ok(if json { pretty(&app) } else { page(&app) })
        }
        Ask::Notes { id, set, append } => {
            let body = match (set, append) {
                (Some(text), _) => json!({"notes.text": text}),
                (None, Some(text)) => json!({"notes.append": text}),
                (None, None) => {
                    let app = json_of(home, state, "GET", &format!("/{id}"), &Value::Null).await?;
                    return Ok(app["notes"].as_str().unwrap_or("").trim_end().to_owned());
                }
            };
            let app = json_of(home, state, "PATCH", &format!("/{id}"), &body).await?;
            Ok(app["notes"].as_str().unwrap_or("").trim_end().to_owned())
        }
        Ask::Edit { id, fields } => {
            let mut body = serde_json::Map::new();
            for pair in fields {
                let (k, v) = pair
                    .split_once('=')
                    .ok_or(format!("{pair}: write field=value"))?;
                body.insert(k.trim().to_owned(), json!(v));
            }
            let app = json_of(
                home,
                state,
                "PATCH",
                &format!("/{id}"),
                &Value::Object(body),
            )
            .await?;
            Ok(page(&app))
        }
        Ask::New { id } => {
            json_of(home, state, "POST", "/new", &json!({"id": id})).await?;
            Ok(format!("wrote {}/{id}.toml", manifest::dir(home).display()))
        }
        Ask::Adopt => {
            let got = json_of(home, state, "POST", "/adopt", &Value::Null).await?;
            let ids: Vec<&str> = got["adopted"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            Ok(match ids.len() {
                0 => "every app found has a manifest".to_owned(),
                n => format!(
                    "wrote {n} manifests in {}:\n{}",
                    manifest::dir(home).display(),
                    ids.join("\n")
                ),
            })
        }
        Ask::Events { last, json } => {
            let got = json_of(
                home,
                state,
                "GET",
                &format!("/events?last={last}"),
                &Value::Null,
            )
            .await?;
            if json {
                return Ok(pretty(&got));
            }
            let events: Vec<String> = got["events"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|e| {
                    let s = |k: &str| e[k].as_str().unwrap_or("");
                    let when = s("ts").get(..16).unwrap_or("").replace('T', " ");
                    format!("{when}  {}  {}  {}", s("app"), s("kind"), s("detail"))
                        .trim_end()
                        .to_owned()
                })
                .collect();
            Ok(match events.is_empty() {
                true => "nothing happened yet".to_owned(),
                false => events.join("\n"),
            })
        }
        Ask::Act { id, action } => {
            let body = json!({"action": action});
            let done = json_of(home, state, "POST", &format!("/{id}/action"), &body).await?;
            Ok(done["done"].as_str().unwrap_or("done").to_owned())
        }
        Ask::Domains { id, change } => {
            let got = match change {
                None => json_of(home, state, "GET", &format!("/{id}"), &Value::Null).await?,
                Some((true, how)) => {
                    json_of(home, state, "POST", &format!("/{id}/domains"), &how).await?
                }
                Some((false, how)) => {
                    let host = how["host"].as_str().unwrap_or("");
                    let path = format!("/{id}/domains/{host}");
                    json_of(home, state, "DELETE", &path, &Value::Null).await?
                }
            };
            let has = got["domains"].as_array().into_iter().flatten();
            let has: Vec<&str> = has.filter_map(Value::as_str).collect();
            Ok(match has.is_empty() {
                true => format!("{id} has no domain"),
                false => has.join("\n"),
            })
        }
        Ask::Env { id } => {
            let got = json_of(home, state, "GET", &format!("/{id}/env"), &Value::Null).await?;
            Ok(variables(&got))
        }
        Ask::EnvSet { id, how } => {
            let done = json_of(home, state, "PUT", &format!("/{id}/env"), &how).await?;
            Ok(pushed(&done))
        }
        Ask::EnvRm { id, name, deploy } => {
            let path = format!("/{id}/env/{name}{}", if deploy { "" } else { "?deploy=0" });
            let done = json_of(home, state, "DELETE", &path, &Value::Null).await?;
            Ok(pushed(&done))
        }
        Ask::EnvSecret { id, name } => {
            let body = json!({"secret": true});
            json_of(
                home,
                state,
                "POST",
                &format!("/{id}/env/{name}/flag"),
                &body,
            )
            .await?;
            Ok(format!("{name} is a secret now"))
        }
        Ask::EnvUndo { id } => {
            let done = json_of(
                home,
                state,
                "POST",
                &format!("/{id}/env/undo"),
                &Value::Null,
            )
            .await?;
            Ok(pushed(&done))
        }
        Ask::EnvSync { id, side } => {
            let body = side.map_or(Value::Null, |side| json!({"side": side}));
            let done = json_of(home, state, "POST", &format!("/{id}/env/sync"), &body).await?;
            Ok(pushed(&done))
        }
        Ask::Import => {
            let got = json_of(home, state, "POST", "/secrets/import", &Value::Null).await?;
            let n = got["imported"].as_array().map_or(0, Vec::len);
            let mut out = vec![format!("the vault holds the environment of {n} apps")];
            for p in got["problems"].as_array().into_iter().flatten() {
                out.push(format!("! {}", p.as_str().unwrap_or("")));
            }
            Ok(out.join("\n"))
        }
        Ask::Doctor => {
            let list = json_of(home, state, "GET", "?all=1&fresh=1", &Value::Null).await?;
            let empty = Vec::new();
            let apps = list["apps"].as_array().unwrap_or(&empty);
            let count = |f: &dyn Fn(&Value) -> bool| apps.iter().filter(|a| f(a)).count();
            let mut out = vec![format!(
                "{} apps, {} in use, {} without a manifest",
                apps.len(),
                count(&|a| a["in_use"] == true),
                count(&|a| a["has_manifest"] != true),
            )];
            for a in apps.iter().filter(|a| a["status"] == "not found") {
                out.push(format!(
                    "! {}: its manifest names {} {} on {}, and nothing there is called that",
                    a["id"].as_str().unwrap_or(""),
                    a["source"].as_str().unwrap_or(""),
                    a["name"].as_str().unwrap_or(""),
                    a["where"].as_str().unwrap_or(""),
                ));
            }
            for p in list["problems"].as_array().unwrap_or(&empty) {
                out.push(format!("! {}", p.as_str().unwrap_or("")));
            }
            if out.len() == 1 {
                out.push("nothing wrong".to_owned());
            }
            Ok(out.join("\n"))
        }
    }
}
