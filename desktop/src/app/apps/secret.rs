//! Values the eye button brought back (`…/reveal`): each is held for 30 seconds and then dropped
//! from memory, its bytes zeroed. A value never reaches a log line, a debug print, an error text or
//! the disk: [`Secret`]'s `Debug` prints dots, and nothing here is `Display` or `Serialize`.

use std::time::{Duration, Instant};

/// How long a revealed value stays.
pub(crate) const SHOWN_FOR: Duration = Duration::from_secs(30);

/// A revealed value. Its `Debug` never shows it, and its bytes are zeroed when it is dropped.
pub(crate) struct Secret(String);

impl Secret {
    pub(crate) fn new(value: String) -> Self {
        Secret(value)
    }

    /// The value, to draw it or put it on the clipboard.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(••••)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        // SAFETY: zeros are valid UTF-8, and the string is not read again.
        unsafe { self.0.as_mut_vec() }.fill(0);
    }
}

/// A fingerprint of a value, to know later whether the clipboard still holds it without keeping
/// the value itself.
pub(crate) fn fingerprint(value: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

/// Whose value it is: an app's variable, or a key of the vault.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Whose {
    Var { app: String, name: String },
    Key(String),
}

/// The values on show, each with when it was revealed.
#[derive(Default)]
pub(crate) struct Reveals {
    shown: Vec<(Whose, Secret, Instant)>,
}

impl std::fmt::Debug for Reveals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.shown.iter().map(|(w, _, _)| w))
            .finish()
    }
}

impl Reveals {
    /// Shows `value` for `whose` from `now`, in place of one shown before.
    pub(crate) fn put(&mut self, whose: Whose, value: String, now: Instant) {
        self.hide(&whose);
        self.shown.push((whose, Secret::new(value), now));
    }

    /// The value of `whose`, while its 30 seconds last.
    pub(crate) fn get(&self, whose: &Whose, now: Instant) -> Option<&str> {
        self.shown
            .iter()
            .find(|(w, _, at)| w == whose && now.duration_since(*at) < SHOWN_FOR)
            .map(|(_, s, _)| s.expose())
    }

    /// Whole seconds left for `whose`, rounded up.
    pub(crate) fn left(&self, whose: &Whose, now: Instant) -> Option<u64> {
        let (_, _, at) = self.shown.iter().find(|(w, _, _)| w == whose)?;
        let gone = now.duration_since(*at);
        (gone < SHOWN_FOR).then(|| (SHOWN_FOR - gone).as_millis().div_ceil(1000) as u64)
    }

    /// Drops every value whose time is up; whether any went.
    pub(crate) fn sweep(&mut self, now: Instant) -> bool {
        let before = self.shown.len();
        self.shown
            .retain(|(_, _, at)| now.duration_since(*at) < SHOWN_FOR);
        self.shown.len() != before
    }

    /// Drops the value of `whose` now.
    pub(crate) fn hide(&mut self, whose: &Whose) {
        self.shown.retain(|(w, _, _)| w != whose);
    }

    /// Drops every value of app `id`'s variables.
    pub(crate) fn hide_app(&mut self, id: &str) {
        self.shown
            .retain(|(w, _, _)| !matches!(w, Whose::Var { app, .. } if app == id));
    }

    /// Drops everything.
    pub(crate) fn clear(&mut self) {
        self.shown.clear();
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALUE: &str = "postgres://u:s3cr3t-v4lue@db/x";

    fn var(name: &str) -> Whose {
        Whose::Var {
            app: "acme-site".into(),
            name: name.into(),
        }
    }

    #[test]
    fn a_revealed_value_is_dropped_after_30_seconds() {
        let t0 = Instant::now();
        let mut r = Reveals::default();
        r.put(var("DATABASE_URL"), VALUE.into(), t0);
        let at = |s: u64| t0 + Duration::from_secs(s);
        assert_eq!(r.get(&var("DATABASE_URL"), at(29)), Some(VALUE));
        assert_eq!(r.left(&var("DATABASE_URL"), at(0)), Some(30));
        assert_eq!(r.left(&var("DATABASE_URL"), at(29)), Some(1));
        assert_eq!(r.get(&var("DATABASE_URL"), at(30)), None);
        assert_eq!(r.left(&var("DATABASE_URL"), at(30)), None);
        assert!(!r.sweep(at(29)));
        assert!(r.sweep(at(30)));
        assert!(r.is_empty());
        assert_eq!(r.get(&var("DATABASE_URL"), t0), None);
    }

    #[test]
    fn a_value_never_shows_in_a_debug_print() {
        let t0 = Instant::now();
        let mut r = Reveals::default();
        r.put(var("DATABASE_URL"), VALUE.into(), t0);
        r.put(Whose::Key("GROQ_KEY".into()), VALUE.into(), t0);
        let printed = format!("{r:?} {:?}", Secret::new(VALUE.into()));
        assert!(!printed.contains("s3cr3t"), "{printed}");
        assert!(printed.contains("DATABASE_URL") && printed.contains("GROQ_KEY"));
    }

    #[test]
    fn a_fingerprint_tells_values_apart_and_is_stable() {
        assert_eq!(fingerprint(VALUE), fingerprint(VALUE));
        assert_ne!(fingerprint(VALUE), fingerprint("other"));
        assert!(!format!("{}", fingerprint(VALUE)).contains("s3cr3t"));
    }

    #[test]
    fn hiding_an_app_drops_its_values_and_keeps_the_vaults() {
        let t0 = Instant::now();
        let mut r = Reveals::default();
        r.put(var("A"), "1".into(), t0);
        r.put(var("B"), "2".into(), t0);
        r.put(Whose::Key("K".into()), "3".into(), t0);
        r.put(var("A"), "4".into(), t0);
        assert_eq!(r.get(&var("A"), t0), Some("4"));
        r.hide(&var("B"));
        assert_eq!(r.get(&var("B"), t0), None);
        r.hide_app("acme-site");
        assert_eq!(r.get(&var("A"), t0), None);
        assert_eq!(r.get(&Whose::Key("K".into()), t0), Some("3"));
        r.clear();
        assert!(r.is_empty());
    }
}
