//! How an app asks FEMME for something.
//!
//! Version 1 has one request an app makes on purpose, "open this app's card", and one the
//! bed makes for it, "close me" when the app has ended. An app reads; FEMME acts.

use bevy::prelude::*;
use femme_app_abi::intent;
use serde_json::json;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

// A host that never asks must not make the list grow for ever; the oldest go first.
const WAITING_AT_MOST: usize = 64;

/// Ask FEMME for something: take it as `Res<Intents>` in any system or observer.
///
/// ```ignore
/// fn on_click(click: On<PointerClick>, boxes: Query<&AppBox>, intents: Res<Intents>) {
///     if let Ok(app) = boxes.get(click.entity) {
///         intents.open_app(&app.id);
///     }
/// }
/// ```
#[derive(Resource, Clone, Default)]
pub struct Intents(Arc<Mutex<VecDeque<String>>>);

impl Intents {
    /// Asks FEMME to show the card of the app with this id (an id from the [`Feed`]).
    ///
    /// [`Feed`]: crate::Feed
    pub fn open_app(&self, id: &str) {
        self.raise(json!({"v": intent::VERSION, "kind": intent::OPEN_APP, "app": id}));
    }

    /// Tells FEMME this app is over, with the reason in plain words. FEMME stops it.
    pub fn close(&self, reason: &str) {
        self.raise(json!({"v": intent::VERSION, "kind": intent::CLOSE, "reason": reason}));
    }

    fn raise(&self, mut request: serde_json::Value) {
        let mut text = request.to_string();
        if text.len() > intent::MAX_LEN {
            // Only a free-text field can be this long: cut it, keep the request.
            for field in ["reason", "app"] {
                if let Some(serde_json::Value::String(s)) = request.get_mut(field) {
                    let mut keep = 200.min(s.len());
                    while !s.is_char_boundary(keep) {
                        keep -= 1;
                    }
                    s.truncate(keep);
                }
            }
            text = request.to_string();
        }
        let mut waiting = self.lock();
        if waiting.len() == WAITING_AT_MOST {
            waiting.pop_front();
        }
        waiting.push_back(text);
    }

    /// The host's side of `femme_app_intent`: the oldest request, if it fits in `cap` bytes.
    /// Returns the request when it was taken, else only its length (0: nothing waits).
    pub(crate) fn take(&self, cap: usize) -> (usize, Option<String>) {
        let mut waiting = self.lock();
        match waiting.front().map(String::len) {
            None => (0, None),
            Some(len) if len > cap => (len, None),
            Some(len) => (len, waiting.pop_front()),
        }
    }

    // A panic while the list was locked leaves it usable: it holds whole strings only.
    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<String>> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_come_out_oldest_first_as_json() {
        let intents = Intents::default();
        assert_eq!(intents.take(1024), (0, None));
        intents.open_app("harbor-site");
        intents.close("done");
        let (len, first) = intents.take(1024);
        let first = first.unwrap();
        assert_eq!(len, first.len());
        let json = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        assert_eq!(
            json(&first),
            json!({"v": 1, "kind": "open_app", "app": "harbor-site"})
        );
        let second = intents.take(1024).1.unwrap();
        assert_eq!(
            json(&second),
            json!({"v": 1, "kind": "close", "reason": "done"})
        );
        assert_eq!(intents.take(1024), (0, None));
    }

    #[test]
    fn a_request_that_does_not_fit_waits() {
        let intents = Intents::default();
        intents.open_app("a");
        let (len, taken) = intents.take(3);
        assert!(len > 3 && taken.is_none());
        assert_eq!(intents.take(len).1.map(|t| t.len()), Some(len));
    }

    #[test]
    fn an_id_with_quotes_stays_one_json_string() {
        let intents = Intents::default();
        intents.open_app("we\"ird\\id\n");
        let text = intents.take(1024).1.unwrap();
        let back: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(back["app"], "we\"ird\\id\n");
    }

    #[test]
    fn a_long_reason_is_cut_to_fit_the_interface() {
        let intents = Intents::default();
        intents.close(&"ş".repeat(5000));
        let text = intents.take(intent::MAX_LEN).1.expect("fits after the cut");
        let back: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(back["kind"], "close");
        assert!(back["reason"].as_str().unwrap().chars().all(|c| c == 'ş'));
    }

    #[test]
    fn a_host_that_never_asks_does_not_grow_the_list() {
        let intents = Intents::default();
        for n in 0..WAITING_AT_MOST + 10 {
            intents.open_app(&format!("app-{n}"));
        }
        assert_eq!(intents.lock().len(), WAITING_AT_MOST);
        assert!(intents.take(1024).1.unwrap().contains("app-10"));
    }
}
