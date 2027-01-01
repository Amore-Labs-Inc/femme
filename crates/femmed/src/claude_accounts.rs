//! Whether Claude's accounts on this box have room. cswap has them and moves the box between them;
//! the accounts window asks it every 30 seconds ([`crate::compat`]), and what it said last is kept
//! here for the rest of the daemon. Where nobody asks (the laptop's `femmed local`) nothing is known.

use std::sync::Mutex;

use serde_json::Value;

/// From this much of a window on an account is taken as used up, in percent: the readings are some
/// minutes old, and the one that was just refused reads a little less than all.
const FULL: f64 = 95.;

/// cswap's last list, as `cswap list --json` prints it.
#[derive(Default)]
pub struct ClaudeAccounts(Mutex<Value>);

impl ClaudeAccounts {
    /// What cswap said now.
    pub fn heard(&self, list: &Value) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = list.clone();
    }

    /// Whether any account has room after a turn was refused with `refusal`: a limit of one model
    /// (`You've hit your Fable limit`) asks for room on that model too. `None` when it is not known.
    pub(crate) fn any_free(&self, refusal: &str) -> Option<bool> {
        let list = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let all = list["accounts"].as_array().filter(|a| !a.is_empty())?;
        let on = all.iter().filter(|a| a["disabled"] != true);
        let usage: Vec<Option<&Value>> = on
            .map(|a| Some(&a["usage"]).filter(|u| a["usageStatus"] == "ok" && u.is_object()))
            .collect();
        if usage.iter().flatten().any(|u| has_room(u, refusal)) {
            return Some(true);
        }
        // one that could not be read may have room
        usage.iter().all(Option::is_some).then_some(false)
    }
}

fn has_room(usage: &Value, refusal: &str) -> bool {
    let room = |window: &Value| window["pct"].as_f64().unwrap_or(0.) < FULL;
    let scoped = usage["scoped"].as_array().into_iter().flatten();
    let mut of_it = scoped.filter(|w| {
        let model = w["name"].as_str().unwrap_or_default();
        !model.is_empty() && refusal.contains(model)
    });
    room(&usage["fiveHour"]) && room(&usage["sevenDay"]) && of_it.all(room)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn account(five: f64, week: f64, fable: f64) -> Value {
        json!({ "usageStatus": "ok", "usage": {
            "fiveHour": { "pct": five }, "sevenDay": { "pct": week },
            "scoped": [{ "name": "Fable", "pct": fable }],
        }})
    }

    fn free(accounts: Value, refusal: &str) -> Option<bool> {
        let c = ClaudeAccounts::default();
        c.heard(&json!({ "accounts": accounts }));
        c.any_free(refusal)
    }

    const FIVE: &str = "You've hit your 5-hour limit · resets 3am (UTC)";
    const FABLE: &str = "You've hit your Fable limit · resets 12am (UTC)";

    #[test]
    fn an_account_has_room_when_all_its_windows_do() {
        let spent = account(97., 30., 10.);
        assert_eq!(
            free(json!([spent, account(10., 30., 99.)]), FIVE),
            Some(true)
        );
        assert_eq!(
            free(json!([spent, account(10., 99., 0.)]), FIVE),
            Some(false)
        );
        assert_eq!(
            free(json!([spent, account(10., 30., 99.)]), FABLE),
            Some(false)
        );
        let mut off = account(0., 0., 0.);
        off["disabled"] = json!(true);
        assert_eq!(free(json!([spent, off]), FIVE), Some(false));
    }

    #[test]
    fn what_was_not_read_is_not_known() {
        assert_eq!(ClaudeAccounts::default().any_free(FIVE), None);
        assert_eq!(free(json!([]), FIVE), None);
        let unread = json!({ "usageStatus": "error", "usage": null });
        assert_eq!(free(json!([account(97., 0., 0.), unread]), FIVE), None);
    }
}
