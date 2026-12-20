//! An account's usage windows: wham/usage's `rate_limit` read into `5h` and `7d` windows, and the
//! two-minute cache the page and the rotation share.

use serde_json::{json, Value};

/// How long a usage reading is served before ChatGPT is asked again.
pub const FRESH_SECS: i64 = 120;

/// One window: its label (`5h`, `7d`), the percent used and the unix time it resets.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub label: String,
    pub used_percent: f64,
    pub resets_at: Option<i64>,
}

/// A reading and when it was taken (unix seconds).
#[derive(Clone, Debug, PartialEq)]
pub struct Cached {
    pub at: i64,
    pub windows: Vec<Window>,
}

impl Cached {
    /// Still young enough to serve without asking ChatGPT.
    pub fn fresh(&self, now: i64) -> bool {
        now - self.at < FRESH_SECS
    }

    /// The percent used in the window labelled `label`, if the reading has it.
    pub fn used(&self, label: &str) -> Option<f64> {
        window(&self.windows, label).map(|w| w.used_percent)
    }

    /// When the window labelled `label` resets, if the reading says.
    pub fn resets(&self, label: &str) -> Option<i64> {
        window(&self.windows, label).and_then(|w| w.resets_at)
    }

    /// The reading as the page shows it: `{"windows": [{label, used_percent, resets_at}]}`.
    pub fn json(&self) -> Value {
        let windows: Vec<Value> = self
            .windows
            .iter()
            .map(|w| {
                json!({
                    "label": w.label,
                    "used_percent": w.used_percent,
                    "resets_at": w.resets_at,
                })
            })
            .collect();
        json!({ "windows": windows })
    }
}

fn window<'a>(windows: &'a [Window], label: &str) -> Option<&'a Window> {
    windows.iter().find(|w| w.label == label)
}

/// A window's length as a label: 18000 s is `5h`, 604800 s is `7d`, anything else in hours, days or minutes.
pub fn label_of(secs: i64) -> String {
    match secs {
        s if s >= 86_400 && s % 86_400 == 0 => format!("{}d", s / 86_400),
        s if s >= 3_600 && s % 3_600 == 0 => format!("{}h", s / 3_600),
        s => format!("{}m", s / 60),
    }
}

/// The windows of a wham/usage answer: `rate_limit.primary_window` (labelled by its length, `5h`
/// when the length is missing) and `secondary_window` (`7d`). A null window is not a window.
/// `None` when the answer has no `rate_limit` at all.
/// Whether a usage answer says the account may run now: allowed, and no limit reached.
pub fn may_run(answer: &Value) -> bool {
    let r = &answer["rate_limit"];
    r["allowed"] == true && r["limit_reached"] == false
}

pub fn windows_of(answer: &Value) -> Option<Vec<Window>> {
    let limits = &answer["rate_limit"];
    if !limits.is_object() {
        return None;
    }
    let parts = [("primary_window", "5h"), ("secondary_window", "7d")];
    Some(
        parts
            .iter()
            .filter_map(|(key, default)| {
                let w = &limits[*key];
                let used_percent = w["used_percent"].as_f64()?;
                let label = w["limit_window_seconds"]
                    .as_i64()
                    .map(label_of)
                    .unwrap_or_else(|| default.to_string());
                Some(Window {
                    label,
                    used_percent,
                    resets_at: w["reset_at"].as_i64(),
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {

    #[test]
    fn may_run_only_when_allowed_and_no_limit_reached() {
        let ok = json!({"rate_limit": {"allowed": true, "limit_reached": false}});
        assert!(may_run(&ok));
        assert!(!may_run(
            &json!({"rate_limit": {"allowed": true, "limit_reached": true}})
        ));
        assert!(!may_run(
            &json!({"rate_limit": {"allowed": false, "limit_reached": false}})
        ));
        assert!(!may_run(&json!({"plan_type": "free"})));
    }
    use super::*;

    #[test]
    fn wham_usage_becomes_the_5h_and_7d_windows() {
        let answer = json!({"plan_type": "plus", "rate_limit": {
            "primary_window": {"used_percent": 12.5, "limit_window_seconds": 18000, "reset_at": 1797000000},
            "secondary_window": {"used_percent": 40, "limit_window_seconds": 604800, "reset_at": 1797500000}}});
        let windows = windows_of(&answer).unwrap();
        assert_eq!(
            windows,
            vec![
                Window {
                    label: "5h".into(),
                    used_percent: 12.5,
                    resets_at: Some(1797000000)
                },
                Window {
                    label: "7d".into(),
                    used_percent: 40.0,
                    resets_at: Some(1797500000)
                },
            ]
        );
        let cached = Cached { at: 100, windows };
        assert_eq!(cached.used("7d"), Some(40.0));
        assert_eq!(cached.resets("5h"), Some(1797000000));
        assert_eq!(cached.used("1d"), None);
        assert_eq!(
            cached.json(),
            json!({"windows": [
                {"label": "5h", "used_percent": 12.5, "resets_at": 1797000000},
                {"label": "7d", "used_percent": 40.0, "resets_at": 1797500000},
            ]})
        );
    }

    #[test]
    fn a_null_window_is_skipped_and_a_missing_length_takes_the_position_label() {
        let answer = json!({"rate_limit": {
            "primary_window": null,
            "secondary_window": {"used_percent": 3}}});
        let windows = windows_of(&answer).unwrap();
        assert_eq!(
            windows,
            vec![Window {
                label: "7d".into(),
                used_percent: 3.0,
                resets_at: None
            }]
        );
        assert_eq!(windows_of(&json!({"plan_type": "free"})), None);
        assert_eq!(windows_of(&json!({"rate_limit": null})), None);
    }

    #[test]
    fn readings_are_fresh_for_two_minutes() {
        let c = Cached {
            at: 1000,
            windows: vec![],
        };
        assert!(c.fresh(1000) && c.fresh(1119));
        assert!(!c.fresh(1120));
        assert_eq!(
            [60, 18000, 604800, 7200, 90].map(label_of),
            ["1m", "5h", "7d", "2h", "1m"]
        );
    }
}
