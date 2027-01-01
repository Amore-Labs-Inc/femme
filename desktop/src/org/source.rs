//! Who answers the org's requests: the daemon (`GET /api/org`, `POST /api/org/...` through
//! `Req::BoardApi`, docs/org.md), or a fake over invented people for screenshots and try-outs.
//!
//! # `FEMME_ORG_FIXTURE=<scene>`
//!
//! With this variable set the org comes from [`Fixture`]: `start`, `blind`, `open`, `fight` or `run`
//! is how far the pair's last round has got; `quiet`, `busy`, `waiting` or `crowd` is what everybody
//! does in the picture of them ([`super::scene`]), with no round, and `newcomer` has somebody the picture
//! does not know. The fake thinks for a few seconds and every button
//! works; nothing is sent anywhere. When the daemon lists chats the fake sits its people in them, so
//! the head in the corner, the sidebar's groups and the offer can be tried on a scratch daemon.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use femme_proto::rpc::{Req, Resp};
use femme_proto::Sid;
use gpui::{Context, Entity, Task};
use serde_json::Value;

use super::fixture::Fixture;
use super::model::{self, Org};
use crate::net::{BoxId, Net};

/// The environment variable that puts the org on the fake.
pub const FIXTURE_ENV: &str = "FEMME_ORG_FIXTURE";

/// How long the daemon holds a request with nothing new to say, in seconds: its limit.
pub(super) const WAIT: u32 = 25;
/// How often the fake is looked at.
const TICK: Duration = Duration::from_millis(150);

/// What asking for the org came to.
#[derive(Debug, PartialEq)]
pub enum Fetched {
    /// The org as it is now.
    Data(Box<Org>),
    /// The daemon has no org: it is older than this app, or it is switched off.
    Missing,
    /// Why there is no answer.
    Failed(String),
}

/// Who answers.
#[derive(Clone)]
pub enum Source {
    /// Nobody: the app was started without a daemon.
    Detached,
    /// The box's daemon.
    Daemon(Entity<Net>),
    /// The fake.
    Fixture(Rc<RefCell<Fixture>>, Option<Entity<Net>>),
}

impl Source {
    /// The fake when [`FIXTURE_ENV`] names a scene, else the daemon `net` talks to, else nobody.
    pub fn pick(net: Option<Entity<Net>>) -> Self {
        match std::env::var(FIXTURE_ENV).ok().filter(|v| !v.is_empty()) {
            Some(scene) => Self::Fixture(
                Rc::new(RefCell::new(Fixture::new(&scene, Instant::now()))),
                net,
            ),
            None => net.map_or(Self::Detached, Self::Daemon),
        }
    }

    /// Asks for the org once it is newer than `since` (`None`: as it is).
    pub fn ask<T: 'static>(&self, since: Option<u64>, cx: &mut Context<T>) -> Task<Fetched> {
        match self {
            Self::Detached => Task::ready(Fetched::Missing),
            Self::Daemon(net) => {
                let path = match since {
                    Some(rev) => format!("/api/org?since={rev}&wait={WAIT}"),
                    None => "/api/org".into(),
                };
                let sent = send(net, "GET", path, String::new(), cx);
                cx.spawn(async move |_, _| read(sent.await))
            }
            Self::Fixture(fake, net) => {
                if let Some(net) = net {
                    let live = net.read(cx).model.live();
                    let mut sids: Vec<_> = live.iter().map(|s| (s.created, s.id)).collect();
                    sids.sort();
                    let sids: Vec<_> = sids.into_iter().map(|(_, id)| id).collect();
                    fake.borrow_mut().sit(&sids);
                }
                let fake = fake.clone();
                cx.spawn(async move |_, cx| {
                    if since.is_some() {
                        cx.background_executor().timer(TICK).await;
                    }
                    Fetched::Data(Box::new(fake.borrow_mut().look(Instant::now())))
                })
            }
        }
    }

    /// `POST /api/org/<what>`; the answer's JSON, or why not, in words for the user.
    pub fn post<T: 'static>(
        &self,
        what: &str,
        body: Value,
        cx: &mut Context<T>,
    ) -> Task<Result<Value, String>> {
        match self {
            Self::Detached => Task::ready(Err("no daemon connection".into())),
            Self::Daemon(net) => {
                let sent = send(
                    net,
                    "POST",
                    format!("/api/org/{what}"),
                    body.to_string(),
                    cx,
                );
                cx.spawn(async move |_, _| said(sent.await))
            }
            Self::Fixture(fake, _) => {
                Task::ready(fake.borrow_mut().post(what, &body, Instant::now()))
            }
        }
    }

    /// The same for something of chat `sid`, whose daemon may be the one of this machine.
    pub fn post_for<T: 'static>(
        &self,
        sid: Sid,
        what: &str,
        body: Value,
        cx: &mut Context<T>,
    ) -> Task<Result<Value, String>> {
        let Self::Daemon(net) = self else {
            return self.post(what, body, cx);
        };
        let req = Req::BoardApi {
            method: "POST".into(),
            path: format!("/api/org/{what}"),
            body: body.to_string(),
        };
        let sent = net.update(cx, |n, cx| n.try_run_on(n.model.box_of(sid), req, cx));
        cx.spawn(async move |_, _| said(sent.await))
    }
}

/// The org lives on the box, whatever chat is on show.
fn send<T: 'static>(
    net: &Entity<Net>,
    method: &str,
    path: String,
    body: String,
    cx: &mut Context<T>,
) -> Task<Result<Resp, String>> {
    let req = Req::BoardApi {
        method: method.into(),
        path,
        body,
    };
    net.update(cx, |n, cx| n.try_run_on(BoxId::Remote, req, cx))
}

fn read(answer: Result<Resp, String>) -> Fetched {
    match answer {
        Ok(Resp::BoardApi { status: 404, .. }) => Fetched::Missing,
        Ok(Resp::BoardApi { status, body }) if (200..300).contains(&status) => {
            match model::parse(&body) {
                Ok(org) => Fetched::Data(Box::new(org)),
                Err(e) => Fetched::Failed(e),
            }
        }
        Ok(Resp::BoardApi { status, body }) => Fetched::Failed(words(status, &body)),
        Ok(_) => Fetched::Failed("the daemon answered something else than the org".into()),
        // A daemon that refuses the path itself is one that has no org.
        Err(e) if e.starts_with("Bad") || e.starts_with("NotFound") => Fetched::Missing,
        Err(e) => Fetched::Failed(e),
    }
}

fn said(answer: Result<Resp, String>) -> Result<Value, String> {
    match answer {
        Ok(Resp::BoardApi { status, body }) if (200..300).contains(&status) => {
            Ok(serde_json::from_str(&body).unwrap_or(Value::Null))
        }
        Ok(Resp::BoardApi { status, body }) => Err(words(status, &body)),
        Ok(_) => Err("the daemon answered something else than the org".into()),
        Err(e) => Err(crate::google::tidy(&e)),
    }
}

/// `{"error": "words"}`, else the status.
fn words(status: u16, body: &str) -> String {
    let json: Option<Value> = serde_json::from_str(body).ok();
    json.as_ref()
        .and_then(|v| v.get("error"))
        .and_then(Value::as_str)
        .map_or_else(|| format!("the daemon answered {status}"), str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(status: u16, body: &str) -> Result<Resp, String> {
        Ok(Resp::BoardApi {
            status,
            body: body.into(),
        })
    }

    #[test]
    fn a_daemon_without_an_org_is_not_a_failure() {
        assert_eq!(read(board(404, "")), Fetched::Missing);
        assert_eq!(
            read(Err("Bad: path not allowed".into())),
            Fetched::Missing,
            "a daemon that refuses the path has none either"
        );
        assert!(matches!(
            read(board(200, r#"{"rev": 3}"#)),
            Fetched::Data(org) if org.rev == 3
        ));
        assert!(matches!(read(board(200, "<html>")), Fetched::Failed(_)));
        assert!(matches!(read(Err("closed".into())), Fetched::Failed(_)));
    }

    #[test]
    fn a_refusal_is_said_in_the_daemons_words() {
        assert_eq!(
            said(board(409, r#"{"error": "both sides are still writing"}"#)),
            Err("both sides are still writing".into())
        );
        assert_eq!(
            said(board(500, "oops")),
            Err("the daemon answered 500".into())
        );
        assert_eq!(said(board(204, "")), Ok(Value::Null));
    }
}
