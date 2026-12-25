//! The user's hold on a Claude account: whoever switches by hand keeps that account for two hours,
//! or until it has run out. `<state>/claude-hold.json` is the hold (`account`, `since`, `until`, unix
//! seconds): written here, read by `server/cswap-auto.sh` and `server/fable-cap.sh`, which keep the
//! box on the account. `fable-cap.sh` ends it early and says why in `claude-hold-ended.json`.

use std::fs;
use std::io::ErrorKind;

use serde_json::{json, Value};

use super::util::now;
use crate::config::Config;

/// How long a switch by hand holds, and how long the line about an early end is shown.
const HOLD_SECS: u64 = 2 * 3600;
const FILE: &str = "claude-hold.json";
const ENDED: &str = "claude-hold-ended.json";

fn put(cfg: &Config, text: &str) -> Result<(), String> {
    let tmp = cfg.state_path("claude-hold.json.new");
    fs::write(&tmp, text)
        .and_then(|()| fs::rename(&tmp, cfg.state_path(FILE)))
        .map_err(|e| format!("{FILE}: {e}"))
}

/// Holds account `n` from now. Answers the hold there was, for [`restore`] when the switch fails.
pub(super) fn start(cfg: &Config, n: &str) -> Result<Option<String>, String> {
    let n: u32 = n.parse().map_err(|_| "account must be a number")?;
    let before = fs::read_to_string(cfg.state_path(FILE)).ok();
    let hold = json!({"account": n, "since": now(), "until": now() + HOLD_SECS});
    put(cfg, &hold.to_string())?;
    Ok(before)
}

/// The switch failed: the hold is what it was before [`start`].
pub(super) fn restore(cfg: &Config, before: Option<String>) {
    let done = match before {
        Some(text) => put(cfg, &text),
        None => release(cfg),
    };
    if let Err(e) = done {
        tracing::warn!("claude hold: {e}");
    }
}

pub(super) fn release(cfg: &Config) -> Result<(), String> {
    match fs::remove_file(cfg.state_path(FILE)) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(format!("{FILE}: {e}")),
        _ => Ok(()),
    }
}

/// `{"hold": {account, until}}` while one stands, else `{"hold_ended": {account, at, why}}` for a
/// while after one ended early, else `{}`.
pub(super) fn view(cfg: &Config) -> Value {
    let read = |name: &str| -> Option<Value> {
        serde_json::from_str(&fs::read_to_string(cfg.state_path(name)).ok()?).ok()
    };
    let hold = read(FILE);
    if let Some(h) = hold.filter(|h| h["until"].as_u64().is_some_and(|t| t > now())) {
        return json!({"hold": {"account": h["account"], "until": h["until"]}});
    }
    match read(ENDED).filter(|e| e["at"].as_u64().is_some_and(|t| t + HOLD_SECS > now())) {
        Some(e) => json!({ "hold_ended": e }),
        None => json!({}),
    }
}
