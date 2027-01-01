//! `/api/accounts`: Claude's accounts on the box (cswap's) with the usage of each, and who the
//! box's AWS CLI runs as. Switch the box to another Claude account, or sign in: start a login and
//! open its link, then hand over the code the sign-in page shows.
//!
//! cswap and aws can take a few seconds (network), so they never run inside a page load: a task
//! refreshes [`App::accounts`] every 30 seconds and the routes read that.

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::response::Response;
use serde_json::{json, Value};

use super::login::{discard, Login};
use super::util::{last_line, lock, now, sign_in_code, text, tool};
use super::{blocking, err, ok, App, Req, LINK_SECS};
use crate::codex_accounts::{parse_cap, CodexError};
use crate::config::Config;

/// Runs cswap without a shell. `config` points it at another Claude config dir (a new login).
pub(super) fn cswap(cfg: &Config, args: &[&str], config: Option<&Path>) -> Result<String, String> {
    let mut cmd = tool(cfg, "cswap");
    cmd.args(args).env("NO_COLOR", "1").stdin(Stdio::null());
    if let Some(dir) = config {
        cmd.env("CLAUDE_CONFIG_DIR", dir);
    }
    let out = cmd.output().map_err(|e| format!("cswap: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        return Ok(stdout);
    }
    // With --json, errors come on stdout as {"error": {"message": ...}}.
    let json_error = serde_json::from_str::<Value>(&stdout)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(String::from));
    Err(json_error.unwrap_or_else(|| {
        format!("{stdout}{}", String::from_utf8_lossy(&out.stderr))
            .trim()
            .to_string()
    }))
}

pub(super) fn cswap_list(cfg: &Config) -> Value {
    cswap(cfg, &["list", "--json"], None)
        .and_then(|o| serde_json::from_str(&o).map_err(|e| e.to_string()))
        .unwrap_or_else(|e| json!({"error": e}))
}

/// The accounts window: cswap's list, and who the AWS CLI runs as (the instance role).
pub(super) fn account_status(cfg: &Config) -> Value {
    let aws = tool(cfg, "aws")
        .args([
            "sts",
            "get-caller-identity",
            "--output",
            "json",
            "--cli-connect-timeout",
            "5",
            "--cli-read-timeout",
            "5",
        ])
        .env("AWS_PAGER", "")
        .stdin(Stdio::null())
        .output();
    let aws = match aws {
        Ok(o) if o.status.success() => serde_json::from_slice(&o.stdout).unwrap_or_default(),
        Ok(o) => {
            json!({"error": last_line(&String::from_utf8_lossy(&o.stderr)).unwrap_or("no AWS access")})
        }
        Err(e) => json!({"error": format!("aws: {e}")}),
    };
    json!({"cswap": cswap_list(cfg), "aws": aws})
}

/// The cached status plus the sign-in links of the logins in progress, Codex's accounts under
/// `codex`, and Antigravity's one under `antigravity`.
pub(super) fn accounts_json(app: &App) -> Value {
    let mut v = lock(&app.accounts).clone();
    v["login"] = lock(&app.logins)
        .iter()
        .filter_map(|(k, l)| Some((k.clone(), Value::from(l.url()?))))
        .collect();
    v["codex"] = app.codex_accounts.view();
    if let Some(agy) = super::agy_usage::view(app) {
        v["antigravity"] = agy;
    }
    if let Value::Object(hold) = super::claude_hold::view(app.cfg()) {
        for (k, h) in hold {
            v[k] = h;
        }
    }
    v
}

/// Reads cswap and aws now and stores the result.
pub(super) async fn refresh(app: &Arc<App>) {
    let cfg = app.cfg().clone();
    if let Ok(status) = blocking(move || account_status(&cfg)).await {
        app.core.claude_accounts().heard(&status["cswap"]);
        *lock(&app.accounts) = status;
    }
}

/// Keeps the status fresh every 30 seconds until the router is dropped. No runtime, no task.
pub(super) fn spawn_refresh(app: &Arc<App>) {
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let weak = Arc::downgrade(app);
    rt.spawn(async move {
        loop {
            let Some(app) = weak.upgrade() else { return };
            refresh(&app).await;
            drop(app);
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    });
}

/// The accounts. With `agy_last` (`?agy=last`, a desktop with no Antigravity chat on show) its last reading
/// will do, however old, and `agy` is not asked.
pub(super) async fn list(app: &Arc<App>, agy_last: bool) -> Response {
    // Their codes would have expired.
    let expired: Vec<Login> = {
        let mut logins = lock(&app.logins);
        let stale: Vec<String> = logins
            .iter()
            .filter(|(_, l)| now() > l.started + LINK_SECS)
            .map(|(k, _)| k.clone())
            .collect();
        stale.iter().filter_map(|k| logins.remove(k)).collect()
    };
    for l in expired {
        discard(Some(l)).await;
    }
    if !agy_last {
        super::agy_usage::refresh_if_old(app);
    }
    ok(accounts_json(app))
}

pub(super) async fn switch(app: &Arc<App>, req: &mut Req) -> Response {
    let input = match req.json_or_400().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let n = text(&input, "account").to_string();
    if n.is_empty() || n.len() > 3 || !n.bytes().all(|b| b.is_ascii_digit()) {
        return err(400, "account must be a number");
    }
    let cfg = app.cfg().clone();
    let switched = blocking(move || {
        // held first, so the rotation cannot take the box back between the switch and the hold
        let before = super::claude_hold::start(&cfg, &n)?;
        match cswap(&cfg, &["switch", &n, "--json"], None) {
            Ok(_) => Ok(cswap_list(&cfg)),
            Err(e) => {
                super::claude_hold::restore(&cfg, before);
                Err(e)
            }
        }
    })
    .await;
    match switched {
        Ok(Ok(list)) => {
            lock(&app.accounts)["cswap"] = list;
            ok(accounts_json(app))
        }
        Ok(Err(e)) => err(502, &e),
        Err(r) => r,
    }
}

/// Gives the account the user holds back to the rotation.
pub(super) async fn release(app: &Arc<App>) -> Response {
    match super::claude_hold::release(app.cfg()) {
        Ok(()) => ok(accounts_json(app)),
        Err(e) => err(500, &e),
    }
}

/// Starts a sign-in (`kind` is `claude`): its link shows in the accounts window.
pub(super) async fn login(app: &Arc<App>, kind: &str) -> Response {
    let old = lock(&app.logins).remove(kind); // ends an earlier attempt first
    discard(old).await;
    let (cfg, dir, k) = (
        app.cfg().clone(),
        app.cfg().state_path(&format!("{kind}-login")),
        kind.to_string(),
    );
    match blocking(move || Login::start(&cfg, &k, dir)).await {
        Ok(Ok(login)) => {
            lock(&app.logins).insert(kind.to_string(), login);
            ok(accounts_json(app))
        }
        Ok(Err(e)) => err(502, &e),
        Err(r) => r,
    }
}

/// Hands the code the sign-in page showed to the waiting login, then stores the account with `cswap add`.
pub(super) async fn code(app: &Arc<App>, req: &mut Req, kind: &str) -> Response {
    let input = match req.json_or_400().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(code) = sign_in_code(text(&input, "code")) else {
        return err(400, "paste the code exactly as the sign-in page shows it");
    };
    let waiting = lock(&app.logins).remove(kind); // consumed on the blocking thread below
    let Some(mut login) = waiting else {
        return err(409, "that sign-in ended; start again");
    };
    let cfg = app.cfg().clone();
    let done = blocking(move || {
        let mut done = login.finish(&code);
        if done.is_ok() {
            done = cswap(&cfg, &["add"], Some(&login.dir)).map(drop);
        }
        drop(login);
        done
    })
    .await;
    refresh(app).await;
    match done {
        Ok(Ok(())) => ok(accounts_json(app)),
        Ok(Err(e)) => err(502, &e),
        Err(r) => r,
    }
}

pub(super) async fn cancel(app: &Arc<App>, kind: &str) -> Response {
    let old = lock(&app.logins).remove(kind);
    discard(old).await;
    ok(accounts_json(app))
}

// ---- Codex's accounts: the same window, its `codex` key and these routes -----------------------

fn codex_err(e: CodexError) -> Response {
    err(e.status(), e.message())
}

/// The account number a request names: a whole number, as a JSON number or as digits.
fn codex_number(input: &Value) -> Result<u32, Response> {
    let n = match &input["account"] {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.parse::<u64>().ok(),
        _ => None,
    };
    n.and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n > 0)
        .ok_or_else(|| err(400, "account must be a number"))
}

/// The answer of a Codex route: the window again, or the refusal.
fn codex_answer(app: &App, done: Result<(), CodexError>) -> Response {
    match done {
        Ok(()) => ok(accounts_json(app)),
        Err(e) => codex_err(e),
    }
}

pub(super) async fn codex_switch(app: &Arc<App>, req: &mut Req) -> Response {
    let input = match req.json_or_400().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let n = match codex_number(&input) {
        Ok(n) => n,
        Err(r) => return r,
    };
    codex_answer(app, app.codex_accounts.switch(n).await)
}

pub(super) async fn codex_release(app: &Arc<App>) -> Response {
    codex_answer(app, app.codex_accounts.release().await)
}

/// `five_hour` and `weekly` are each a cap (50 to 99) or `null` for the default; a key left out keeps its cap.
pub(super) async fn codex_caps(app: &Arc<App>, req: &mut Req) -> Response {
    let input = match req.json_or_400().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let n = match codex_number(&input) {
        Ok(n) => n,
        Err(r) => return r,
    };
    let cap = |key: &str| input.get(key).map(parse_cap).transpose();
    let (five, weekly) = match (cap("five_hour"), cap("weekly")) {
        (Ok(f), Ok(w)) => (f, w),
        (Err(e), _) | (_, Err(e)) => return codex_err(e),
    };
    codex_answer(app, app.codex_accounts.set_caps(n, five, weekly).await)
}

pub(super) async fn codex_disable(app: &Arc<App>, req: &mut Req) -> Response {
    let input = match req.json_or_400().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let n = match codex_number(&input) {
        Ok(n) => n,
        Err(r) => return r,
    };
    let Some(disabled) = input["disabled"].as_bool() else {
        return err(400, "disabled must be true or false");
    };
    codex_answer(app, app.codex_accounts.set_disabled(n, disabled).await)
}

pub(super) async fn codex_rotate(app: &Arc<App>, req: &mut Req) -> Response {
    let input = match req.json_or_400().await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let Some(on) = input["on"].as_bool() else {
        return err(400, "on must be true or false");
    };
    codex_answer(app, app.codex_accounts.set_rotate(on).await)
}

/// Starts a device sign-in; answers once its link and code are out.
pub(super) async fn codex_login(app: &Arc<App>) -> Response {
    codex_answer(app, app.codex_accounts.login_start().await)
}

pub(super) async fn codex_login_cancel(app: &Arc<App>) -> Response {
    app.codex_accounts.login_cancel();
    ok(accounts_json(app))
}

pub(super) async fn codex_remove(app: &Arc<App>, n: &str) -> Response {
    let Ok(n) = n.parse::<u32>() else {
        return err(400, "account must be a number");
    };
    codex_answer(app, app.codex_accounts.remove(n).await)
}
