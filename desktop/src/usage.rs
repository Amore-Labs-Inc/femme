//! The uses only this app knows of (a switch in the menu, a panel opened, a picture looked at),
//! told to the box's daemon for its usage log (`femmed usage`, `docs/usage.md`). What the daemon
//! sees for itself as a request (a message, a model switch, a pull request merged) is not told
//! again: it would be counted twice.
//!
//! [`used`] is one line wherever the person does such a thing on purpose. It never waits and
//! never fails: with no connection, or a daemon too old to know the path, nothing happens. No
//! name carries anything the person wrote or opened: a feature's name only.

use gpui::{App, Entity, Global};

use crate::net::Net;

struct Reporter(Entity<Net>);

impl Global for Reporter {}

/// Reports go through `net` from now on.
pub fn install(net: &Entity<Net>, cx: &mut App) {
    cx.set_global(Reporter(net.clone()));
}

/// The person used `feature`: a few plain lowercase words (`files panel`), and for a switch the
/// state it was put in ([`switched`]).
pub fn used(feature: &'static str, cx: &mut App) {
    let Some(net) = cx.try_global::<Reporter>().map(|r| r.0.clone()) else {
        return;
    };
    // After whatever runs now: the caller may be inside an update of the connection itself.
    cx.defer(move |cx| net.update(cx, |n, cx| n.used(feature, cx)));
}

/// [`used`] for a switch: `on` when it was turned on, `off` when it was turned off.
pub fn switched(on: bool, turned_on: &'static str, turned_off: &'static str, cx: &mut App) {
    used(if on { turned_on } else { turned_off }, cx);
}
