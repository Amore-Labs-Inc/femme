//! The feed as Bevy sees it: typed, and kept up to date.
//!
//! The feed is the one thing an app is given to draw from (docs/femme-apps.md): every app
//! FEMME knows and what happened to them lately, with nothing secret in it. The host hands
//! over each answer of `GET /api/apps/feed` as it arrives; [`Feed`] is the result.
//!
//! Fields are only ever added to the feed, so every struct here ignores what it does not
//! know and fills in what is missing: an app built today reads tomorrow's feed.

use bevy::prelude::*;
use serde::Deserialize;

/// How many past events [`Feed::events`] keeps. The newest are kept.
pub const EVENTS_KEPT: usize = 200;

/// The latest feed. Read it as `Res<Feed>`; it is there from the first frame, empty until
/// the host has one.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Feed {
    /// The feed's own version number; 1 today.
    pub v: u32,
    /// The number of the newest event the daemon has written. 0 before the first feed.
    pub rev: u64,
    /// When the daemon wrote this answer (RFC 3339), for showing "as of".
    pub now: String,
    /// Every app, as of `now`. Replaced whole by each new feed.
    pub apps: Vec<FeedApp>,
    /// What happened lately, oldest first, at most [`EVENTS_KEPT`]. A new feed adds to it.
    pub events: Vec<FeedEvent>,
}

impl Feed {
    /// The app with this id.
    pub fn app(&self, id: &str) -> Option<&FeedApp> {
        self.apps.iter().find(|a| a.id == id)
    }

    /// Takes in one answer of the feed route. Returns the events it brought that this feed
    /// had not seen, or `None` when the text is not a feed (it is then left as it was).
    pub fn take(&mut self, json: &str) -> Option<Vec<FeedEvent>> {
        let mut value: serde_json::Value = serde_json::from_str(json).ok()?;
        // The daemon writes null for what it does not know (a title an app never got, a
        // deploy outside Dokploy). Null and absent mean the same here, so drop the nulls and
        // let the defaults fill in: one null must not cost the whole feed.
        drop_nulls(&mut value);
        // serde would also read a bare list as "the fields in order"; a feed is an object.
        value.is_object().then_some(())?;
        let answer: Answer = serde_json::from_value(value).ok()?;
        // Events are numbered upwards. A first answer repeats up to 200 old ones, and the
        // host may hand the same answer twice: keep only what is newer than the newest held.
        let newest = self.events.last().map_or(0, |e| e.rev);
        let mut fresh: Vec<FeedEvent> = answer
            .events
            .into_iter()
            .filter(|e| e.rev > newest)
            .collect();
        fresh.sort_by_key(|e| e.rev);

        self.v = answer.v;
        self.rev = answer.rev.max(self.rev);
        self.now = answer.now;
        self.apps = answer.apps;
        self.events.extend(fresh.iter().cloned());
        let over = self.events.len().saturating_sub(EVENTS_KEPT);
        self.events.drain(..over);
        Some(fresh)
    }
}

fn drop_nulls(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(fields) => {
            fields.retain(|_, v| !v.is_null());
            fields.values_mut().for_each(drop_nulls);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(drop_nulls),
        _ => {}
    }
}

// One answer of the route, before it is merged into `Feed`.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Answer {
    v: u32,
    rev: u64,
    now: String,
    apps: Vec<FeedApp>,
    events: Vec<FeedEvent>,
}

/// One app of the feed. The field notes are short; docs/femme-apps.md is the contract.
#[derive(Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(default)]
pub struct FeedApp {
    /// Its name in FEMME; stable. Events and intents name apps by it.
    pub id: String,
    /// From its manifest; may be empty.
    pub title: String,
    /// From its manifest; may be empty.
    pub org: String,
    /// Ties apps that are one thing (`mail`); may be empty.
    pub group: String,
    /// From its manifest (`web`, `worker`, ...); may be empty.
    pub kind: String,
    /// `dokploy`, `docker`, `systemd`, `aws-ec2` or `femme`.
    pub source: String,
    /// The host's name, or `aws:<region>`.
    pub r#where: String,
    /// Its state as the feed spells it; [`FeedApp::status`] gives it as an enum.
    #[serde(rename = "status")]
    pub status_text: String,
    /// When it last changed state or was deployed, if the events kept go back that far.
    pub since: Option<String>,
    /// Whether anything used it in the last 30 days.
    pub in_use: bool,
    /// Its sites, the main one first.
    pub domains: Vec<String>,
    /// How much it is used.
    pub usage: FeedUsage,
    /// Its last deploy.
    pub deploy: FeedDeploy,
    /// How big it is.
    pub size: FeedSize,
    /// Whether it has an admin CLI.
    pub admin_cli: bool,
    /// Whether it is itself a FEMME app with a screen.
    pub has_screen: bool,
}

impl FeedApp {
    /// Its state. A FEMME app (one that is itself an app with a screen) runs on no machine
    /// and has no state in the feed: that is [`Status::FemmeApp`], not an unknown.
    pub fn status(&self) -> Status {
        if self.status_text.is_empty() && self.source == "femme" {
            return Status::FemmeApp;
        }
        Status::from_feed(&self.status_text)
    }

    /// What to call it on screen: the title, or the id when it has none.
    pub fn name(&self) -> &str {
        if self.title.is_empty() {
            &self.id
        } else {
            &self.title
        }
    }
}

/// An app's state. Show it with [`Status::label`] next to any colour: colour alone does not
/// reach everyone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Status {
    /// Running and answering.
    Up,
    /// Should be running and is not.
    Down,
    /// Stopped on purpose.
    Stopped,
    /// Its last deploy or start failed.
    Error,
    /// A deploy is under way.
    Deploying,
    /// A timer starts it; it is not meant to run all the time.
    Scheduled,
    /// Its machine could not be asked.
    Unreachable,
    /// A FEMME app: it runs inside FEMME, on no machine, so it is neither up nor down.
    FemmeApp,
    /// A state this build does not know (the feed may add states).
    #[default]
    Unknown,
}

impl Status {
    /// Reads the feed's spelling.
    pub fn from_feed(text: &str) -> Self {
        match text {
            "up" => Self::Up,
            "down" => Self::Down,
            "stopped" => Self::Stopped,
            "error" => Self::Error,
            "deploying" => Self::Deploying,
            "scheduled" => Self::Scheduled,
            "unreachable" => Self::Unreachable,
            _ => Self::Unknown,
        }
    }

    /// The word to show for it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Stopped => "stopped",
            Self::Error => "error",
            Self::Deploying => "deploying",
            Self::Scheduled => "scheduled",
            Self::Unreachable => "unreachable",
            Self::FemmeApp => "FEMME app",
            Self::Unknown => "unknown",
        }
    }
}

/// `usage` of an app.
#[derive(Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(default)]
pub struct FeedUsage {
    /// Web requests over 30 days; `None` when not counted.
    pub requests_30d: Option<u64>,
    /// Megabytes received over 30 days; `None` when not counted.
    pub mb_in_30d: Option<f64>,
    /// The last day it received anything.
    pub last_seen: Option<String>,
}

/// `deploy` of an app.
#[derive(Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(default)]
pub struct FeedDeploy {
    /// When it was last deployed; `None` outside Dokploy.
    pub last: Option<String>,
    /// How that ended: `done`, `error`, `running`.
    pub state: Option<String>,
    /// Deploys seen in the last 30 days.
    pub count_30d: u64,
}

/// `size` of an app.
#[derive(Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(default)]
pub struct FeedSize {
    /// Memory in use now, in megabytes; `None` when unknown.
    pub mem_mb: Option<f64>,
    /// How many variables it has (a count; the feed never carries a name or a value).
    pub env_vars: u64,
}

/// Something that happened to an app.
#[derive(Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(default)]
pub struct FeedEvent {
    /// Its number, rising by one.
    pub rev: u64,
    /// When (RFC 3339).
    pub ts: String,
    /// The app's id.
    pub app: String,
    /// `deployed`, `down`, `up`, ...; see docs/femme-apps.md. An unknown kind is to be ignored.
    pub kind: String,
    /// More about it (`restart by desk`); often empty.
    pub detail: String,
}

/// Written each time a feed arrives, the first one included. Read it with
/// `MessageReader<FeedChanged>`; [`Feed`] already holds the new state by then.
#[derive(Message, Debug, Clone)]
pub struct FeedChanged {
    /// [`Feed::rev`] after the change.
    pub rev: u64,
    /// The events this feed brought, oldest first: the ones to animate.
    pub events: Vec<FeedEvent>,
}

/// Merges one feed text into the world: the resource, then the message.
pub(crate) fn apply(world: &mut World, json: &str) {
    let mut feed = world.resource_mut::<Feed>();
    match feed.take(json) {
        Some(events) => {
            let rev = feed.rev;
            world.write_message(FeedChanged { rev, events });
        }
        None => warn!("the host sent text that is not a feed; keeping the last one"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = include_str!("../../sample-feed.json");

    #[test]
    fn the_sample_feed_is_read_whole() {
        let mut feed = Feed::default();
        let events = feed.take(SAMPLE).expect("the sample is a feed");
        assert_eq!(feed.v, 1);
        assert!(feed.rev > 0 && !feed.now.is_empty());
        assert!(feed.apps.len() >= 5, "{} apps", feed.apps.len());
        assert_eq!(events.len(), feed.events.len());

        // every state the contract lists appears in the sample, and none is unknown
        let states: std::collections::HashSet<_> = feed.apps.iter().map(FeedApp::status).collect();
        assert!(!states.contains(&Status::Unknown));
        for wanted in [
            Status::Up,
            Status::Down,
            Status::Stopped,
            Status::Error,
            Status::Deploying,
        ] {
            assert!(
                states.contains(&wanted),
                "no app is {wanted:?} in the sample"
            );
        }
        for app in &feed.apps {
            assert!(!app.id.is_empty() && !app.source.is_empty() && !app.r#where.is_empty());
        }
    }

    #[test]
    fn unknown_fields_are_ignored_and_missing_ones_filled() {
        let mut feed = Feed::default();
        let events = feed
            .take(
                r#"{"v":3,"rev":9,"later":{"a":1},
                    "apps":[{"id":"x","status":"hibernating","new_field":[1,2],
                             "usage":{"requests_30d":null,"cpu":0.5}}],
                    "events":[{"rev":9,"app":"x","kind":"froze","extra":true}]}"#,
            )
            .unwrap();
        assert_eq!((feed.v, feed.rev), (3, 9));
        let x = feed.app("x").unwrap();
        assert_eq!(x.status(), Status::Unknown);
        assert_eq!(x.status_text, "hibernating");
        assert_eq!(
            (x.name(), x.usage.requests_30d, x.deploy.count_30d),
            ("x", None, 0)
        );
        assert!(x.domains.is_empty() && x.since.is_none() && !x.has_screen);
        assert_eq!(events[0].kind, "froze");
        assert_eq!(events[0].detail, "");
    }

    #[test]
    fn a_null_is_read_as_absent() {
        let mut feed = Feed::default();
        feed.take(
            r#"{"v":1,"rev":1,"now":null,
                "apps":[{"id":"a","title":null,"status":"up","since":null,"domains":null,
                         "usage":null,"deploy":{"last":null,"state":null,"count_30d":0},
                         "size":{"mem_mb":null,"env_vars":3},"in_use":null}],
                "events":null}"#,
        )
        .expect("nulls do not make it less of a feed");
        let a = feed.app("a").unwrap();
        assert_eq!(
            (a.name(), a.status(), a.size.env_vars),
            ("a", Status::Up, 3)
        );
        assert_eq!(a.usage, FeedUsage::default());
        assert!(a.deploy.last.is_none() && a.size.mem_mb.is_none() && !a.in_use);
    }

    #[test]
    fn a_later_answer_replaces_the_apps_and_adds_only_new_events() {
        let mut feed = Feed::default();
        feed.take(r#"{"v":1,"rev":2,"apps":[{"id":"a","status":"up"},{"id":"b","status":"up"}],
                      "events":[{"rev":1,"app":"a","kind":"created"},{"rev":2,"app":"b","kind":"created"}]}"#)
            .unwrap();
        // the answer to ?since=2: all apps again, one new event; rev 2 repeated by a careless host
        let fresh = feed
            .take(r#"{"v":1,"rev":3,"apps":[{"id":"a","status":"down"}],
                      "events":[{"rev":2,"app":"b","kind":"created"},{"rev":3,"app":"b","kind":"removed"}]}"#)
            .unwrap();
        assert_eq!(fresh.iter().map(|e| e.rev).collect::<Vec<_>>(), [3]);
        assert_eq!(feed.apps.len(), 1);
        assert_eq!(feed.app("a").unwrap().status(), Status::Down);
        assert_eq!(
            feed.events.iter().map(|e| e.rev).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert_eq!(feed.rev, 3);
    }

    #[test]
    fn what_is_not_a_feed_changes_nothing() {
        let mut feed = Feed::default();
        feed.take(r#"{"v":1,"rev":5,"apps":[{"id":"a"}]}"#).unwrap();
        let before = feed.clone();
        for bad in ["", "nope", "[1,2]", r#"{"apps":"many"}"#] {
            assert!(feed.take(bad).is_none(), "{bad:?}");
            assert_eq!(feed, before);
        }
    }

    #[test]
    fn only_the_newest_events_are_kept() {
        let mut feed = Feed::default();
        let events: Vec<String> = (1..=EVENTS_KEPT as u64 + 50)
            .map(|rev| format!(r#"{{"rev":{rev},"app":"a","kind":"up"}}"#))
            .collect();
        feed.take(&format!(
            r#"{{"v":1,"rev":250,"events":[{}]}}"#,
            events.join(",")
        ))
        .unwrap();
        assert_eq!(feed.events.len(), EVENTS_KEPT);
        assert_eq!(feed.events.first().unwrap().rev, 51);
        assert_eq!(feed.events.last().unwrap().rev, 250);
    }

    #[test]
    fn a_status_has_a_word_and_reads_back() {
        for status in [
            Status::Up,
            Status::Down,
            Status::Stopped,
            Status::Error,
            Status::Deploying,
            Status::Scheduled,
            Status::Unreachable,
        ] {
            assert_eq!(Status::from_feed(status.label()), status);
        }
        assert_eq!(Status::from_feed(""), Status::Unknown);
        // No state, but a FEMME app: it is called that, not "unknown".
        let town = FeedApp {
            source: "femme".into(),
            ..Default::default()
        };
        assert_eq!(town.status(), Status::FemmeApp);
        assert_eq!(town.status().label(), "FEMME app");
        assert_eq!(Status::Unknown.label(), "unknown");
    }
}
