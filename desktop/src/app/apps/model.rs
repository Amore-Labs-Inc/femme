//! The apps card's rules, apart from drawing: what the daemon's `/api/apps` answers mean, how the
//! list is grouped, filtered and counted, what a status reads as, and the bodies the card sends.
//! Everything here is pure, so it is tested without a window. The routes are described in
//! `docs/apps.md`; secrets a reveal brings back are kept by [`super::secret`], never here.

use femme_proto::rpc::Resp;
use serde_json::{json, Value};

/// Sample answers for every route the card asks, for tests and `FEMME_APPS_FIXTURE`.
pub(crate) const FIXTURE: &str = include_str!("fixture.json");

/// Where every apps route starts.
pub(crate) const PATH: &str = "/api/apps";

/// One app of the list (`GET /api/apps`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct App {
    pub id: String,
    pub title: String,
    pub org: String,
    pub kind: String,
    /// `dokploy`, `docker`, `systemd`, `aws-ec2`, `femme`.
    pub source: String,
    /// The host it runs on, or an AWS region for a machine (the API's `where`).
    pub place: String,
    pub name: String,
    /// `up`, `down`, `stopped`, `error`, `deploying`, `scheduled`, `unreachable`, or empty.
    pub status: String,
    pub in_use: bool,
    pub evidence: String,
    pub domains: Vec<String>,
    pub last_deploy: Option<String>,
    pub env_vars: Option<u64>,
    pub admin_cli: bool,
    pub has_screen: bool,
}

/// The list as it came in: when it was looked at, what could not be reached, the apps.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct List {
    pub at: String,
    pub problems: Vec<String>,
    pub apps: Vec<App>,
}

/// An app's admin command line (`admin` of `GET /api/apps/<id>`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Admin {
    pub cli: String,
    pub place: String,
    pub service: String,
}

/// What a delete takes away and the sentence the user types to do it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct DeletePlan {
    pub sentence: String,
    pub what: Vec<String>,
    /// There is data (volumes) to tick a box about.
    pub volumes: bool,
}

/// One app opened (`GET /api/apps/<id>`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Detail {
    pub app: App,
    pub admin: Admin,
    pub notes: String,
    pub repo: String,
    pub image: String,
    /// The actions this app has, in the order the daemon gives them.
    pub actions: Vec<String>,
    /// `None`: this app cannot be deleted from FEMME.
    pub delete: Option<DeletePlan>,
}

/// One line of an app's history (`GET /api/apps/events`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Event {
    pub rev: i64,
    pub ts: String,
    pub kind: String,
    pub detail: String,
}

/// One environment variable. `value` is `None` for a secret: it is never in this answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Var {
    pub name: String,
    pub secret: bool,
    pub len: u64,
    pub value: Option<String>,
    pub state: String,
}

/// An app's environment (`GET /api/apps/<id>/env`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Env {
    pub imported: bool,
    pub vars: Vec<Var>,
}

/// Which apps the list shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Show {
    #[default]
    InUse,
    All,
}

/// How a status is coloured; the mark and the word say it without the colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    Good,
    Idle,
    Busy,
    Bad,
    Unknown,
}

/// A status as the card draws it: a mark, a word and a colour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mark {
    pub glyph: &'static str,
    pub word: String,
    pub tone: Tone,
}

/// A call that did not go through: the HTTP status when there was one, and why in words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Failure {
    pub status: Option<u16>,
    pub why: String,
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_owned()
}

fn texts(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn json_of(body: &str) -> Result<Value, String> {
    serde_json::from_str(body).map_err(|e| format!("the daemon's answer is not JSON: {e}"))
}

fn app_of(v: &Value) -> Option<App> {
    let id = text(v, "id");
    if id.is_empty() {
        return None;
    }
    Some(App {
        title: text(v, "title"),
        org: text(v, "org").trim().to_owned(),
        kind: text(v, "kind"),
        source: text(v, "source"),
        place: text(v, "where"),
        name: text(v, "name"),
        status: text(v, "status"),
        in_use: flag(v, "in_use"),
        evidence: text(v, "evidence"),
        domains: texts(v, "domains"),
        last_deploy: v
            .get("last_deploy")
            .and_then(Value::as_str)
            .map(str::to_owned),
        env_vars: v.get("env_vars").and_then(Value::as_u64),
        admin_cli: flag(v, "admin_cli"),
        has_screen: flag(v, "has_screen"),
        id,
    })
}

/// The list; an app with no id is left out.
pub(crate) fn parse_list(body: &str) -> Result<List, String> {
    let v = json_of(body)?;
    let apps = v
        .get("apps")
        .and_then(Value::as_array)
        .ok_or("the daemon's answer has no apps")?;
    Ok(List {
        at: text(&v, "at"),
        problems: texts(&v, "problems"),
        apps: apps.iter().filter_map(app_of).collect(),
    })
}

/// One app opened.
pub(crate) fn parse_detail(body: &str) -> Result<Detail, String> {
    let v = json_of(body)?;
    let app = app_of(&v).ok_or("the daemon's answer is not an app")?;
    let admin = v.get("admin").cloned().unwrap_or_default();
    let repo = v.get("repo").cloned().unwrap_or_default();
    let repo = [text(&repo, "github"), text(&repo, "path")]
        .into_iter()
        .find(|s| !s.is_empty())
        .map(|r| match text(&repo, "branch") {
            b if b.is_empty() => r,
            b => format!("{r} · {b}"),
        })
        .unwrap_or_default();
    let delete = v.get("delete").filter(|d| d.is_object()).and_then(|d| {
        let sentence = text(d, "sentence");
        (!sentence.is_empty()).then(|| DeletePlan {
            sentence,
            what: texts(d, "what"),
            volumes: flag(d, "volumes"),
        })
    });
    Ok(Detail {
        admin: Admin {
            cli: text(&admin, "cli"),
            place: text(&admin, "where"),
            service: text(&admin, "service"),
        },
        notes: text(&v, "notes"),
        repo,
        image: text(&v, "image"),
        actions: texts(&v, "actions"),
        delete,
        app,
    })
}

/// The events, newest first.
pub(crate) fn parse_events(body: &str) -> Result<Vec<Event>, String> {
    let v = json_of(body)?;
    let mut events: Vec<Event> = v
        .get("events")
        .and_then(Value::as_array)
        .ok_or("the daemon's answer has no events")?
        .iter()
        .map(|e| Event {
            rev: e.get("rev").and_then(Value::as_i64).unwrap_or(0),
            ts: text(e, "ts"),
            kind: text(e, "kind"),
            detail: text(e, "detail"),
        })
        .collect();
    events.sort_by_key(|e| std::cmp::Reverse(e.rev));
    Ok(events)
}

/// The log lines, secrets already replaced by their names.
pub(crate) fn parse_logs(body: &str) -> Result<String, String> {
    let v = json_of(body)?;
    v.get("lines")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "the daemon's answer has no log lines".into())
}

/// The environment. A value is only ever taken for a plain variable.
pub(crate) fn parse_env(body: &str) -> Result<Env, String> {
    let v = json_of(body)?;
    let vars = v
        .get("vars")
        .and_then(Value::as_array)
        .ok_or("the daemon's answer has no variables")?
        .iter()
        .filter_map(|e| {
            let name = text(e, "name");
            let secret = flag(e, "secret");
            (!name.is_empty()).then(|| Var {
                value: if secret {
                    None
                } else {
                    e.get("value").and_then(Value::as_str).map(str::to_owned)
                },
                len: e.get("len").and_then(Value::as_u64).unwrap_or(0),
                state: text(e, "state"),
                secret,
                name,
            })
        })
        .collect();
    Ok(Env {
        imported: v.get("imported").and_then(Value::as_bool).unwrap_or(true),
        vars,
    })
}

/// The value a reveal brings back. A failure says so without repeating the answer.
pub(crate) fn parse_revealed(body: &str) -> Result<String, String> {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("value").and_then(Value::as_str).map(str::to_owned))
        .ok_or_else(|| "the daemon's answer has no value".into())
}

/// How a written variable reached the app (`applied` of a PUT …/env): `restart`, `redeploy`, or
/// `None` when it was not applied.
pub(crate) fn parse_applied(body: &str) -> Option<String> {
    serde_json::from_str::<Value>(body)
        .ok()?
        .get("applied")?
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// What an action says it did (`{"done": "…"}`).
pub(crate) fn parse_done(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .map(|v| text(&v, "done"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "done".into())
}

/// A status as a mark and a word: never the colour alone.
pub(crate) fn mark(status: &str) -> Mark {
    let (glyph, tone) = match status {
        "up" => ("●", Tone::Good),
        "down" => ("▼", Tone::Bad),
        "stopped" => ("○", Tone::Idle),
        "error" => ("▲", Tone::Bad),
        "deploying" => ("◐", Tone::Busy),
        "scheduled" => ("◌", Tone::Idle),
        "unreachable" => ("?", Tone::Bad),
        _ => ("·", Tone::Unknown),
    };
    let word = if status.is_empty() {
        "unknown".to_owned()
    } else {
        status.to_owned()
    };
    Mark { glyph, word, tone }
}

/// The mark of app `a`. A FEMME app runs inside FEMME, on no machine: it has no state to be up
/// or down in, so it is called what it is, with no mark that would suggest either.
pub(crate) fn mark_of(a: &App) -> Mark {
    if a.source == "femme" && a.status.is_empty() {
        return Mark {
            glyph: "",
            word: "FEMME app".to_owned(),
            tone: Tone::Unknown,
        };
    }
    mark(&a.status)
}

/// The heading an app is listed under: its organisation, else where it runs and how.
pub(crate) fn group_name(a: &App) -> String {
    if !a.org.is_empty() {
        return a.org.clone();
    }
    let place = if a.place.is_empty() { "here" } else { &a.place };
    match a.source.as_str() {
        "aws-ec2" => "AWS machines".into(),
        "femme" => "FEMME apps".into(),
        "dokploy" => format!("{place} · Dokploy"),
        "docker" => format!("{place} · Docker"),
        "systemd" => format!("{place} · services"),
        "" => format!("{place} · other"),
        other => format!("{place} · {other}"),
    }
}

/// Whether `a` matches what is typed in the filter: any of its names, where it runs, its domains.
pub(crate) fn matches(a: &App, filter: &str) -> bool {
    let f = filter.trim().to_lowercase();
    if f.is_empty() {
        return true;
    }
    [
        &a.id, &a.title, &a.name, &a.org, &a.place, &a.source, &a.status,
    ]
    .into_iter()
    .chain(&a.domains)
    .any(|s| s.to_lowercase().contains(&f))
}

/// How many apps are in use, and how many there are.
pub(crate) fn counts(apps: &[App]) -> (usize, usize) {
    (apps.iter().filter(|a| a.in_use).count(), apps.len())
}

/// The apps shown, grouped: organisations first by name, then the places, FEMME's own apps last;
/// within a group by id.
pub(crate) fn grouped<'a>(
    apps: &'a [App],
    show: Show,
    filter: &str,
) -> Vec<(String, Vec<&'a App>)> {
    let mut groups: Vec<(String, Vec<&App>)> = Vec::new();
    for a in apps {
        if (show == Show::InUse && !a.in_use) || !matches(a, filter) {
            continue;
        }
        let name = group_name(a);
        match groups.iter_mut().find(|(n, _)| *n == name) {
            Some((_, list)) => list.push(a),
            None => groups.push((name, vec![a])),
        }
    }
    let rank = |name: &str, first: &App| {
        if !first.org.is_empty() {
            0
        } else if name == "FEMME apps" {
            2
        } else {
            1
        }
    };
    groups.sort_by(|(a, la), (b, lb)| {
        (rank(a, la[0]), a.to_lowercase()).cmp(&(rank(b, lb[0]), b.to_lowercase()))
    });
    for (_, list) in &mut groups {
        list.sort_by(|a, b| a.id.cmp(&b.id));
    }
    groups
}

/// The line under an opened app's title: `● up · web1 · deployed 1d ago`.
pub(crate) fn status_line(a: &App, now: i64) -> String {
    let m = mark_of(a);
    let mut parts = vec![format!("{} {}", m.glyph, m.word).trim().to_owned()];
    if !a.place.is_empty() {
        parts.push(a.place.clone());
    }
    let deployed = a
        .last_deploy
        .as_deref()
        .and_then(crate::accounts::clock::parse_iso)
        .map(|at| format!("deployed {}", crate::accounts::clock::ago(now - at)));
    match deployed {
        Some(d) => parts.push(d),
        None if !a.evidence.is_empty() => parts.push(a.evidence.clone()),
        None => {}
    }
    parts.join(" · ")
}

/// The admin command line to show, or `None` for the muted "no admin CLI" chip.
pub(crate) fn admin_line(d: &Detail) -> Option<String> {
    let cli = d.admin.cli.trim();
    if cli.is_empty() || cli == "none" {
        return None;
    }
    let mut at = Vec::new();
    if !d.admin.place.is_empty() {
        at.push(d.admin.place.clone());
    }
    if !d.admin.service.is_empty() {
        at.push(d.admin.service.clone());
    }
    Some(if at.is_empty() {
        format!("admin CLI: {cli}")
    } else {
        format!("admin CLI: {cli} (in {})", at.join(" "))
    })
}

/// How many variables are in conflict between the vault and the app.
pub(crate) fn conflicts(env: &Env) -> usize {
    env.vars.iter().filter(|v| v.state == "conflict").count()
}

/// The right side of the ENV heading: conflicts first, then a push on its way, else in sync.
pub(crate) fn env_state(env: &Env) -> String {
    let c = conflicts(env);
    if c > 0 {
        format!("conflict: {c}")
    } else if env.vars.iter().any(|v| v.state == "to_push") {
        "pushing…".into()
    } else if env
        .vars
        .iter()
        .all(|v| v.state == "synced" || v.state.is_empty())
    {
        "in sync".into()
    } else {
        "changed".into()
    }
}

/// The small word next to a variable that is not in step: `None` when it is.
pub(crate) fn state_word(state: &str) -> Option<String> {
    match state {
        "" | "synced" => None,
        s => Some(s.replace('_', " ")),
    }
}

/// An event as one line: `12-16 15:42 deployed (push to main)`, local time `offset` seconds east.
pub(crate) fn event_line(e: &Event, offset: i64) -> String {
    let when = crate::accounts::clock::parse_iso(&e.ts)
        .map(|at| {
            let local = at + offset;
            let (_, m, d) = civil(local.div_euclid(86_400));
            let s = local.rem_euclid(86_400);
            format!("{m:02}-{d:02} {:02}:{:02}", s / 3600, s % 3600 / 60)
        })
        .unwrap_or_else(|| e.ts.clone());
    let kind = e.kind.replace('_', " ");
    if e.detail.is_empty() {
        format!("{when} {kind}")
    } else {
        format!("{when} {kind} ({})", e.detail)
    }
}

/// Year, month, day of `days` since 1970-01-01 (Howard Hinnant's `civil_from_days`).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// A path segment, percent-encoded past letters, digits, `-`, `_` and `.`.
pub(crate) fn seg(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `/api/apps/<id>` and what follows it.
pub(crate) fn app_path(id: &str, rest: &str) -> String {
    format!("{PATH}/{}{rest}", seg(id))
}

/// The list, every app or only those in use (always every app: the card filters, so both counts
/// are known).
pub(crate) fn list_path(fresh: bool) -> String {
    if fresh {
        format!("{PATH}?all=1&fresh=1")
    } else {
        format!("{PATH}?all=1")
    }
}

pub(crate) fn events_path(id: &str) -> String {
    format!("{PATH}/events?app={}&last=20", seg(id))
}

pub(crate) fn action_body(action: &str) -> String {
    json!({ "action": action }).to_string()
}

pub(crate) fn notes_body(notes: &str) -> String {
    json!({ "notes": notes }).to_string()
}

pub(crate) fn delete_body(confirm: &str, volumes: bool) -> String {
    json!({ "confirm": confirm, "volumes": volumes }).to_string()
}

/// A variable to write; `secret` is left out to keep what it is.
pub(crate) fn env_body(name: &str, value: &str, secret: Option<bool>, deploy: bool) -> String {
    let mut v = json!({ "name": name, "value": value, "deploy": deploy });
    if let Some(s) = secret {
        v["secret"] = Value::Bool(s);
    }
    v.to_string()
}

/// Makes a variable a secret or plain (`…/env/<NAME>/flag`).
pub(crate) fn flag_body(secret: bool) -> String {
    json!({ "secret": secret }).to_string()
}

/// Settles conflicts: `pull` takes Dokploy's values, `push` keeps the vault's.
pub(crate) fn sync_body(side: &str) -> String {
    json!({ "side": side }).to_string()
}

/// A domain to add; the port and the service are left out when not given.
pub(crate) fn domain_body(host: &str, port: Option<u16>, service: Option<&str>) -> String {
    let mut v = json!({ "host": host });
    if let Some(p) = port {
        v["port"] = json!(p);
    }
    if let Some(s) = service.filter(|s| !s.is_empty()) {
        v["service"] = json!(s);
    }
    v.to_string()
}

/// A port as typed: empty is none, else a number from 1 to 65535.
pub(crate) fn parse_port(typed: &str) -> Result<Option<u16>, String> {
    let t = typed.trim();
    if t.is_empty() {
        return Ok(None);
    }
    match t.parse::<u16>() {
        Ok(p) if p > 0 => Ok(Some(p)),
        _ => Err(format!("{t:?} is not a port")),
    }
}

/// A host as typed: a name with a dot, letters, digits, `-` and `.` only.
pub(crate) fn valid_host(host: &str) -> bool {
    host.contains('.')
        && !host.starts_with('.')
        && !host.ends_with('.')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
}

/// The services a compose app's domain may go to, when the daemon asked which
/// (`which service gets it? one of: web, worker`).
pub(crate) fn services_asked(why: &str) -> Option<Vec<String>> {
    if !why.contains("which service") {
        return None;
    }
    let (_, list) = why.split_once("one of:")?;
    let names: Vec<String> = list
        .split(',')
        .map(|s| s.trim().trim_end_matches('.').to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    (!names.is_empty()).then_some(names)
}

/// A variable's name as the daemon takes it: `[A-Z_][A-Z0-9_]*`.
pub(crate) fn valid_name(name: &str) -> bool {
    let mut b = name.bytes();
    b.next()
        .is_some_and(|c| c.is_ascii_uppercase() || c == b'_')
        && b.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
}

/// The delete button works only when the typed text is the sentence, exactly.
pub(crate) fn may_delete(typed: &str, plan: &DeletePlan) -> bool {
    !plan.sentence.is_empty() && typed == plan.sentence
}

/// The words of an error answer: its `error`, else the body, else the status.
fn error_text(status: u16, body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    let said = match v.get("error").and_then(Value::as_str) {
        Some(e) => e.trim().to_owned(),
        None if v.is_null() => body.trim().chars().take(300).collect(),
        None => String::new(),
    };
    if said.is_empty() {
        format!("HTTP {status}")
    } else {
        said
    }
}

/// A daemon that does not know a route says so in one of these ways.
fn too_old(why: &str) -> bool {
    why.contains("Unsupported")
        || why.contains("not an apps route")
        || why.contains("not an env route")
        || why.contains("path must be under")
}

/// The body of a call that went through, else why not, a daemon too old said plainly.
pub(crate) fn answer(got: Result<Resp, String>) -> Result<String, Failure> {
    let failure = |status: Option<u16>, why: String| Failure {
        why: if too_old(&why) {
            format!("daemon too old for this, update it ({why})")
        } else {
            why
        },
        status,
    };
    match got {
        Ok(Resp::BoardApi { status, body }) if (200..300).contains(&status) => Ok(body),
        Ok(Resp::BoardApi { status, body }) => {
            Err(failure(Some(status), error_text(status, &body)))
        }
        Ok(_) => Err(failure(None, "the daemon answered something else".into())),
        Err(e) => Err(failure(None, e)),
    }
}

#[cfg(test)]
mod tests;
