//! The user's Google mail and calendar, through the daemon's own Google sign-in (`Req::Google`,
//! `docs/google.md`). The panels on the right rail (`app/mail.rs`, `app/calendar.rs`) talk to a
//! [`Source`]: the daemon, or a fake over built-in sample data for screenshots and try-outs.
//!
//! # `FEMME_GOOGLE_FIXTURE=in|out|unset`
//!
//! With this variable set the panels answer from [`fixture::Fixture`] instead of the daemon:
//! `in` starts with three accounts signed in, `out` with none (the app is set up), `unset` as if
//! the Google app were not set up. Nothing is sent anywhere; the fake's sign-in page is the
//! redirect itself, so the whole loopback flow can be tried with no Google account.

pub mod fixture;
pub mod signin;
pub mod when;

use std::cell::RefCell;
use std::rc::Rc;

use femme_proto::rpc::{GoogleOp, GoogleResp, KeyOp, Req, Resp};
use gpui::{Context, Entity, Task};

use crate::net::Net;
use fixture::Fixture;

/// The environment variable that puts the panels on the fake.
pub const FIXTURE_ENV: &str = "FEMME_GOOGLE_FIXTURE";

/// Who answers the panels' requests. Cloned into each panel: a fixture is shared, so an account
/// signed in from the mail panel is signed in for the calendar too.
#[derive(Clone)]
pub enum Source {
    /// No daemon connection.
    Detached,
    /// The daemon.
    Daemon(Entity<Net>),
    /// The fake over sample data.
    Fixture(Rc<RefCell<Fixture>>),
}

impl Source {
    /// The fake named by [`FIXTURE_ENV`], else the daemon `net` talks to, else nobody.
    pub fn pick(net: Option<Entity<Net>>) -> Self {
        match std::env::var(FIXTURE_ENV).ok().filter(|v| !v.is_empty()) {
            Some(mode) => Self::Fixture(Rc::new(RefCell::new(Fixture::new(&mode)))),
            None => net.map_or(Self::Detached, Self::Daemon),
        }
    }

    /// Sends `op`; the answer, or why there is none, in words for the panel.
    pub fn send<T: 'static>(
        &self,
        op: GoogleOp,
        cx: &mut Context<T>,
    ) -> Task<Result<GoogleResp, String>> {
        match self {
            Self::Daemon(net) => {
                let sent = net.update(cx, |n, cx| n.try_run(Req::Google(op), cx));
                cx.spawn(async move |_, _| answer(sent.await))
            }
            Self::Fixture(f) => Task::ready(f.borrow_mut().answer(op)),
            Self::Detached => Task::ready(Err("no daemon connection".into())),
        }
    }
}

impl Source {
    /// Stores the Google app's client id and secret in the daemon's key vault (`Req::Keys`), where
    /// its Google client reads them.
    pub fn save_app<T: 'static>(
        &self,
        id: String,
        secret: String,
        cx: &mut Context<T>,
    ) -> Task<Result<(), String>> {
        let put = |name: &str, value: String| {
            Req::Keys(KeyOp::Put {
                name: name.into(),
                about: "FEMME's Google app (mail and calendar panels)".into(),
                value,
            })
        };
        match self {
            Self::Daemon(net) => {
                let a = net.update(cx, |n, cx| n.try_run(put("GOOGLE_CLIENT_ID", id), cx));
                let b = net.update(cx, |n, cx| {
                    n.try_run(put("GOOGLE_CLIENT_SECRET", secret), cx)
                });
                cx.spawn(async move |_, _| {
                    a.await.map_err(|e| tidy(&e))?;
                    b.await.map_err(|e| tidy(&e))?;
                    Ok(())
                })
            }
            Self::Fixture(f) => {
                f.borrow_mut().configure();
                Task::ready(Ok(()))
            }
            Self::Detached => Task::ready(Err("no daemon connection".into())),
        }
    }
}

/// The daemon's answer to a Google request, or what went wrong in words.
pub fn answer(resp: Result<Resp, String>) -> Result<GoogleResp, String> {
    match resp {
        Ok(Resp::Google(g)) => Ok(g),
        Ok(_) => Err("the daemon answered something else than Google".into()),
        Err(e) => Err(tidy(&e)),
    }
}

/// A client error reads `Bad: Google is not wired yet`: the code is for programs, the panel shows
/// the daemon's words.
pub fn tidy(e: &str) -> String {
    match e.split_once(": ") {
        Some((code, msg)) if !code.is_empty() && code.chars().all(|c| c.is_ascii_alphabetic()) => {
            msg.to_owned()
        }
        _ => e.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_error_code_is_left_out_of_the_words() {
        assert_eq!(
            tidy("Bad: Google is not wired yet"),
            "Google is not wired yet"
        );
        assert_eq!(
            tidy("no answer within the deadline"),
            "no answer within the deadline"
        );
        assert_eq!(tidy("a b: c"), "a b: c");
        assert_eq!(
            answer(Err("Bad: Google is not wired yet".into())),
            Err("Google is not wired yet".into())
        );
        assert_eq!(
            answer(Ok(Resp::Google(GoogleResp::Done))),
            Ok(GoogleResp::Done)
        );
    }
}
