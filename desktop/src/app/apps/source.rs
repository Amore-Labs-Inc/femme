//! Where the apps card's answers come from: the daemon (`Req::BoardApi` for `/api/apps…`,
//! `Req::Keys` for the vault), or with `FEMME_APPS_FIXTURE=1` the sample answers in
//! `fixture.json`, for screenshots and try-outs without a daemon or the real machines. The fixture
//! keeps what is changed (notes, variables, keys) while the app runs, and acts on nothing.

use std::cell::RefCell;
use std::rc::Rc;

use femme_proto::rpc::{KeyInfo, KeyOp, Req, Resp};
use gpui::{Context, Entity, Task};
use serde_json::{json, Value};

use super::model::FIXTURE;
use crate::net::Net;

/// The daemon, the fixture, or nothing to ask.
pub(crate) enum Source {
    Daemon(Entity<Net>),
    Fixture(Rc<RefCell<Fake>>),
    Detached,
}

impl Source {
    /// The fixture when `FEMME_APPS_FIXTURE` is set, else the daemon `net` reaches.
    pub(crate) fn new(net: Option<Entity<Net>>) -> Self {
        if std::env::var_os("FEMME_APPS_FIXTURE").is_some_and(|v| !v.is_empty()) {
            return Source::Fixture(Rc::new(RefCell::new(Fake::new())));
        }
        match net {
            Some(n) => Source::Daemon(n),
            None => Source::Detached,
        }
    }

    /// One `/api/apps…` call.
    pub(crate) fn board<T: 'static>(
        &self,
        method: &str,
        path: String,
        body: String,
        cx: &mut Context<T>,
    ) -> Task<Result<Resp, String>> {
        match self {
            Source::Daemon(net) => {
                let req = Req::BoardApi {
                    method: method.into(),
                    path,
                    body,
                };
                net.update(cx, |n, cx| n.try_run(req, cx))
            }
            Source::Fixture(f) => {
                let (status, body) = f.borrow_mut().answer(method, &path, &body);
                Task::ready(Ok(Resp::BoardApi { status, body }))
            }
            Source::Detached => Task::ready(Err("no daemon connection".into())),
        }
    }

    /// One call to the key vault; every op answers with the list.
    pub(crate) fn keys<T: 'static>(
        &self,
        op: KeyOp,
        cx: &mut Context<T>,
    ) -> Task<Result<Vec<KeyInfo>, String>> {
        match self {
            Source::Daemon(net) => {
                let sent = net.update(cx, |n, cx| n.try_run(Req::Keys(op), cx));
                cx.spawn(async move |_, _| match sent.await {
                    Ok(Resp::Keys(list)) => Ok(list),
                    Ok(_) => Err("the daemon answered something else than the keys".into()),
                    Err(e) if e.contains("Unsupported") => {
                        Err(format!("daemon too old for the key vault ({e})"))
                    }
                    Err(e) => Err(e),
                })
            }
            Source::Fixture(f) => Task::ready(Ok(f.borrow_mut().keys(op))),
            Source::Detached => Task::ready(Err("no daemon connection".into())),
        }
    }
}

/// The fixture's state.
pub(crate) struct Fake {
    data: Value,
    keys: Vec<KeyInfo>,
}

fn not_found(why: &str) -> (u16, String) {
    (404, json!({ "error": why }).to_string())
}

impl Fake {
    fn new() -> Self {
        let data: Value = serde_json::from_str(FIXTURE).unwrap_or_default();
        let keys = data["keys"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|k| KeyInfo {
                        name: k["name"].as_str().unwrap_or("").into(),
                        about: k["about"].as_str().unwrap_or("").into(),
                        added: k["added"].as_i64().unwrap_or(0),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Fake { data, keys }
    }

    fn keys(&mut self, op: KeyOp) -> Vec<KeyInfo> {
        match op {
            KeyOp::List => {}
            KeyOp::Put { name, about, .. } => {
                self.keys.retain(|k| k.name != name);
                self.keys.push(KeyInfo {
                    name,
                    about,
                    added: 0,
                });
            }
            KeyOp::Remove { name } => self.keys.retain(|k| k.name != name),
        }
        self.keys.clone()
    }

    /// The list entry of app `id`.
    fn listed(&self, id: &str) -> Option<Value> {
        self.data["list"]["apps"]
            .as_array()?
            .iter()
            .find(|a| a["id"] == id)
            .cloned()
    }

    /// App `id` opened: its own sample, else its list entry with what every app has.
    fn detail(&self, id: &str) -> Option<Value> {
        if let Some(d) = self.data["detail"].get(id) {
            return Some(d.clone());
        }
        let mut a = self.listed(id)?;
        let dokploy = a["source"] == "dokploy";
        a["actions"] = if dokploy {
            json!(["deploy", "redeploy", "restart", "stop"])
        } else {
            json!(["restart", "stop", "start"])
        };
        a["notes"] = json!("");
        a["delete"] = if dokploy {
            json!({"sentence": format!("delete {id} for good"),
                   "what": [format!("the service {}", a["name"].as_str().unwrap_or(id))],
                   "volumes": false})
        } else {
            Value::Null
        };
        Some(a)
    }

    fn answer(&mut self, method: &str, path: &str, body: &str) -> (u16, String) {
        let (route, _query) = path.split_once('?').unwrap_or((path, ""));
        let rest = route.strip_prefix("/api/apps").unwrap_or("");
        let parts: Vec<&str> = rest.trim_start_matches('/').split('/').collect();
        let sent: Value = serde_json::from_str(body).unwrap_or_default();
        let ok = |v: Value| (200, v.to_string());
        match (method, parts.as_slice()) {
            ("GET", [""]) => ok(self.data["list"].clone()),
            ("GET", ["events"]) => ok(self.data["events"].clone()),
            ("POST", ["vault", _, "reveal"]) => ok(json!({"value": self.data["revealed"]})),
            ("GET", [id]) => self.detail(id).map_or_else(|| not_found("no app"), ok),
            ("PATCH", [id]) => {
                let Some(mut d) = self.detail(id) else {
                    return not_found("no app");
                };
                if let Some(n) = sent.get("notes") {
                    d["notes"] = n.clone();
                }
                self.data["detail"][*id] = d.clone();
                ok(d)
            }
            ("GET", [id, "logs"]) if self.listed(id).is_some() => ok(self.data["logs"].clone()),
            ("POST", [id, "action"]) => ok(json!({
                "done": format!("{} {id} (fixture: nothing was done)", sent["action"].as_str().unwrap_or("?"))
            })),
            ("POST", [id, "delete"]) => {
                let want = self
                    .detail(id)
                    .and_then(|d| d["delete"]["sentence"].as_str().map(str::to_owned));
                if want.is_some() && sent["confirm"].as_str() == want.as_deref() {
                    ok(json!({"done": format!("{id} deleted (fixture: nothing was done)")}))
                } else {
                    (
                        400,
                        json!({"error": "the sentence is not the one asked"}).to_string(),
                    )
                }
            }
            (_, [id, "env", ..]) if self.listed(id).is_some_and(|a| a["source"] != "dokploy") => (
                400,
                json!({"error": "only Dokploy apps have an environment"}).to_string(),
            ),
            ("GET", [_, "env"]) => ok(self.data["env"].clone()),
            ("PUT", [_, "env"]) => {
                let name = sent["name"].as_str().unwrap_or("").to_owned();
                let vars = self.data["env"]["vars"].as_array_mut();
                if let Some(vars) = vars {
                    let secret = sent["secret"].as_bool();
                    match vars.iter_mut().find(|v| v["name"] == name.as_str()) {
                        Some(v) => {
                            let secret = secret.unwrap_or(v["secret"] == true);
                            v["secret"] = json!(secret);
                            v["value"] = if secret { Value::Null } else { sent["value"].clone() };
                            v["state"] = json!("synced");
                        }
                        None => vars.push(json!({
                            "name": name, "secret": secret.unwrap_or(false), "len": 0,
                            "value": if secret == Some(true) { Value::Null } else { sent["value"].clone() },
                            "state": "synced", "has_prev": false
                        })),
                    }
                }
                ok(json!({"written": [name], "pulled": [], "applied": null}))
            }
            ("DELETE", [_, "env", name]) => {
                if let Some(vars) = self.data["env"]["vars"].as_array_mut() {
                    vars.retain(|v| v["name"] != *name);
                }
                ok(json!({"written": [name]}))
            }
            ("POST", [id, "domains"]) => {
                let Some(mut d) = self.detail(id) else {
                    return not_found("no app");
                };
                if let Some(list) = d["domains"].as_array_mut() {
                    list.push(sent["host"].clone());
                }
                self.data["detail"][*id] = d.clone();
                ok(d)
            }
            ("DELETE", [id, "domains", host]) => {
                let Some(mut d) = self.detail(id) else {
                    return not_found("no app");
                };
                if let Some(list) = d["domains"].as_array_mut() {
                    list.retain(|h| h != *host);
                }
                self.data["detail"][*id] = d.clone();
                ok(d)
            }
            ("POST", [_, "env", name, "flag"]) => {
                if let Some(v) = self.data["env"]["vars"]
                    .as_array_mut()
                    .and_then(|vars| vars.iter_mut().find(|v| v["name"] == *name))
                {
                    let secret = sent["secret"].as_bool().unwrap_or(true);
                    v["secret"] = json!(secret);
                    v["value"] = if secret {
                        Value::Null
                    } else {
                        json!("plain in the fixture")
                    };
                }
                ok(json!({"name": name, "secret": sent["secret"]}))
            }
            ("POST", [_, "env", "sync"]) => {
                if let Some(vars) = self.data["env"]["vars"].as_array_mut() {
                    for v in vars {
                        v["state"] = json!("synced");
                    }
                }
                ok(json!({"written": [], "pulled": []}))
            }
            ("POST", [_, "env", "undo"]) => (409, json!({"error": "nothing to undo"}).to_string()),
            ("POST", [_, "env", _, "reveal"]) => ok(json!({"value": self.data["revealed"]})),
            _ => not_found("not an apps route"),
        }
    }
}
