//! Antigravity's 5-hour and weekly limits, under `antigravity` in `/api/accounts`: `agy usage --json`,
//! read in the background. `agy` says what is *left*; here it is what is *used*, as for Claude and Codex.
//!
//! One `agy` runs at a time, only when somebody asks for the accounts and the last reading is
//! [`FRESH_SECS`] old. The request itself never waits for it.

use std::process::{Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::AsyncReadExt as _;

use super::util::{last_line, lock, now, tool};
use super::App;
use crate::config::Config;

/// How old a reading may be before the next request starts another.
const FRESH_SECS: u64 = 180;
/// How long `agy` may take (it answers in under three seconds).
const LIMIT: Duration = Duration::from_secs(20);
/// How much of what `agy` prints is read (it is about 1 KiB).
const MOST: u64 = 1 << 20;

/// The last reading.
#[derive(Default)]
pub(super) struct AgyUsage {
    last: Mutex<Last>,
    running: AtomicBool,
}

#[derive(Default)]
struct Last {
    /// When `agy` was last asked, whatever came of it.
    asked: u64,
    /// The windows of the last good answer, and when that was.
    good: Option<(Groups, u64)>,
    problem: Option<String>,
    /// There is no `agy` on this box.
    missing: bool,
}

/// The windows of Antigravity's two groups of models, each with its own limits.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Groups {
    gemini: Vec<Value>,
    /// The Claude and GPT models Antigravity offers.
    others: Vec<Value>,
}

/// Reads what `agy usage --json` printed.
fn parse(out: &str) -> Result<Groups, String> {
    let v: Value = serde_json::from_str(out).map_err(|_| "agy usage: no JSON".to_owned())?;
    let groups = v["command"]["data"]["groups"].as_array();
    let mut read = Groups::default();
    for b in groups
        .into_iter()
        .flatten()
        .filter_map(|g| g["buckets"].as_array())
        .flatten()
    {
        let label = match b["window"].as_str() {
            Some("5h") => "5h",
            Some("weekly") => "7d",
            _ => continue,
        };
        // a window without the number says nothing: neither full nor empty
        let Some(left) = b["remaining_fraction"].as_f64() else {
            continue;
        };
        let used = ((1.0 - left.clamp(0.0, 1.0)) * 1000.0).round() / 10.0;
        let resets = b["reset_time"]
            .as_str()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.timestamp());
        let window = json!({"label": label, "used_percent": used, "resets_at": resets});
        match b["id"].as_str().unwrap_or_default() {
            id if id.starts_with("gemini-") => read.gemini.push(window),
            id if id.starts_with("3p-") => read.others.push(window),
            _ => {}
        }
    }
    for windows in [&mut read.gemini, &mut read.others] {
        windows.sort_by_key(|w| w["label"] != "5h");
    }
    if read.gemini.is_empty() {
        let why = v["error"].as_str().or(v["status"].as_str());
        return Err(match why.filter(|w| *w != "SUCCESS") {
            Some(why) => format!("agy usage: {why}"),
            None => "agy usage names no limits".to_owned(),
        });
    }
    Ok(read)
}

/// What `cmd` printed, at most [`MOST`] of each stream; one that prints more is stuck on its pipe until
/// the caller gives up.
async fn output(mut cmd: tokio::process::Command) -> std::io::Result<Output> {
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    if let (Some(o), Some(e)) = (child.stdout.take(), child.stderr.take()) {
        let (mut o, mut e) = (o.take(MOST), e.take(MOST));
        tokio::try_join!(o.read_to_end(&mut stdout), e.read_to_end(&mut stderr))?;
    }
    let status = child.wait().await?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// Runs `agy usage --json`. `None`: there is no `agy` here.
async fn read(cfg: &Config) -> Option<Result<Groups, String>> {
    let mut cmd = tokio::process::Command::from(tool(cfg, "agy"));
    cmd.args(["usage", "--json"])
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let out = match tokio::time::timeout(LIMIT, output(cmd)).await {
        Err(_) => return Some(Err("agy usage took too long".into())),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Ok(Err(e)) => return Some(Err(format!("agy: {e}"))),
        Ok(Ok(out)) => out,
    };
    let said = String::from_utf8_lossy(&out.stdout);
    if out.status.success() {
        return Some(parse(&said));
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let why = short(&err);
    tracing::debug!("{why}");
    Some(Err(why))
}

/// Why `agy` failed, for a line on a card: what it was doing, without the chain of causes and addresses
/// behind it.
fn short(err: &str) -> String {
    let line = last_line(err).unwrap_or_default();
    let line = line.strip_prefix("Error: ").unwrap_or(line);
    match line.split(": ").next().filter(|w| !w.is_empty()) {
        Some(why) => format!("agy usage: {why}"),
        None => "agy usage failed".to_owned(),
    }
}

/// Reads the limits now, unless that is already under way. An error keeps the last good reading.
pub(super) async fn refresh(app: &App) {
    let usage = &app.agy_usage;
    if usage.running.swap(true, Ordering::AcqRel) {
        return;
    }
    let got = read(app.cfg()).await;
    {
        let mut last = lock(&usage.last);
        last.asked = now();
        last.missing = got.is_none();
        match got {
            Some(Ok(groups)) => (last.good, last.problem) = (Some((groups, now())), None),
            Some(Err(why)) => last.problem = Some(why),
            None => {}
        }
    }
    usage.running.store(false, Ordering::Release);
}

/// Starts a reading in the background when the last one is old. No runtime, no reading.
pub(super) fn refresh_if_old(app: &Arc<App>) {
    let old = now().saturating_sub(lock(&app.agy_usage.last).asked) >= FRESH_SECS;
    if !old || app.agy_usage.running.load(Ordering::Acquire) {
        return;
    }
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        let app = app.clone();
        rt.spawn(async move { refresh(&app).await });
    }
}

/// The account as `/api/accounts` shows it, shaped like Codex's; `None` without `agy`, or before the
/// first reading. `agy` knows one account and does not say whose it is.
pub(super) fn view(app: &App) -> Option<Value> {
    let last = lock(&app.agy_usage.last);
    if last.missing || (last.good.is_none() && last.problem.is_none()) {
        return None;
    }
    let (groups, at) = last.good.clone().unzip();
    let windows = |w: Option<Vec<Value>>| w.map(|w| json!({ "windows": w }));
    Some(json!({
        "active": 1,
        "accounts": [{
            "number": 1,
            "email": null,
            "active": true,
            "signed_in": true,
            "problem": last.problem,
            "usage": windows(groups.as_ref().map(|g| g.gemini.clone())),
            "usage_others": windows(groups.map(|g| g.others)),
            "usage_at": at,
        }],
    }))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// As if `agy` had last been asked at `at`.
    pub(in super::super) fn asked(app: &App, at: u64) {
        lock(&app.agy_usage.last).asked = at;
    }

    /// What `agy usage --json` printed (its descriptions cut).
    pub(in super::super) const SAID: &str = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[
      {"name":"Gemini Models","buckets":[
        {"id":"gemini-weekly","window":"weekly","remaining_fraction":0.8586401343345642,"reset_time":"2027-01-03T17:27:19Z"},
        {"id":"gemini-5h","window":"5h","remaining_fraction":0.9800000190734863,"reset_time":"2026-12-28T16:23:27Z"}]},
      {"name":"Claude and GPT models","buckets":[
        {"id":"3p-weekly","window":"weekly","remaining_fraction":1},
        {"id":"3p-5h","window":"5h","remaining_fraction":0}]}]}}}"#;

    #[tokio::test]
    async fn no_more_than_the_limit_is_read_of_what_it_prints() {
        let sh = |script: &str| {
            let mut c = tokio::process::Command::new("sh");
            c.args(["-c", script]).kill_on_drop(true);
            c
        };
        let out = output(sh("echo said; echo why >&2; exit 3")).await.unwrap();
        assert_eq!(
            (&out.stdout[..], &out.stderr[..]),
            (&b"said\n"[..], &b"why\n"[..])
        );
        assert_eq!(out.status.code(), Some(3));
        let out = output(sh("exec 2>&-; exec head -c 3000000 /dev/zero"))
            .await
            .unwrap();
        assert_eq!(out.stdout.len() as u64, MOST);
    }

    #[test]
    fn what_is_left_becomes_what_is_used() {
        let g = parse(SAID).unwrap();
        assert_eq!(
            g.gemini,
            [
                json!({"label": "5h", "used_percent": 2.0, "resets_at": 1_798_475_007}),
                json!({"label": "7d", "used_percent": 14.1, "resets_at": 1_798_997_239}),
            ]
        );
        assert_eq!(
            g.others,
            [
                json!({"label": "5h", "used_percent": 100.0, "resets_at": null}),
                json!({"label": "7d", "used_percent": 0.0, "resets_at": null}),
            ]
        );
    }

    #[test]
    fn an_answer_without_limits_says_why() {
        assert_eq!(parse("Please sign in"), Err("agy usage: no JSON".into()));
        let no = |s: &str| parse(s).unwrap_err();
        assert_eq!(no(r#"{"status":"ERROR"}"#), "agy usage: ERROR");
        let said = r#"{"status":"ERROR","error":"not signed in"}"#;
        assert_eq!(no(said), "agy usage: not signed in");
        assert_eq!(no(r#"{"status":"SUCCESS"}"#), "agy usage names no limits");
        let chain = "Error: retrieving quota summary: Post \"https://example.test/token\": refused";
        assert_eq!(short(chain), "agy usage: retrieving quota summary");
        assert_eq!(short("\n"), "agy usage failed");
        // no number is not a full window, and not an empty one
        let odd = SAID.replace("\"remaining_fraction\":0.9800000190734863,", "");
        assert_eq!(parse(&odd).unwrap().gemini.len(), 1);
    }
}
