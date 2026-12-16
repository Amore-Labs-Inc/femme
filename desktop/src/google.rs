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

pub mod signin;
