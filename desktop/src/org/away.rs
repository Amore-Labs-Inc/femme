//! Which chats the daemons put in the archive (docs/org.md): the lists show those apart. The box's
//! daemon says it with the org ([`super::model::Org::archive`]); the one of this machine, whose org
//! the app does not show, is asked for it here. A daemon older than the archive says nothing, and
//! then no chat is away.

use std::collections::HashSet;
use std::time::Duration;

use femme_proto::rpc::{Req, Resp};
use femme_proto::Sid;
use gpui::{Context, Task};
use serde::Deserialize;

use super::source::{Source, WAIT};
use super::watched::Watches;
use super::{Org, LOOK_AGAIN, PAUSE, RETRY};
use crate::net::BoxId;

/// What the archive and the watches ([`super::watched`]) need of `GET /api/org/small`.
#[derive(Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Small {
    rev: u64,
    archive: HashSet<String>,
    watch: Watches,
}

/// What an answer came to, and how long to wait before the next question.
fn read(answer: Result<Resp, String>) -> (Option<Small>, Duration) {
    match answer {
        Ok(Resp::BoardApi { status: 200, body }) => match serde_json::from_str(&body) {
            Ok(small) => (Some(small), PAUSE),
            Err(_) => (None, LOOK_AGAIN),
        },
        // it is older than the org
        Ok(_) => (Some(Small::default()), LOOK_AGAIN),
        // there is none on this machine, or it is not up: what was away stays
        Err(_) => (None, RETRY),
    }
}

impl Org {
    /// Whether chat `sid` is in the archive, as its daemon last said.
    pub fn is_away(&self, sid: Sid) -> bool {
        let sid = sid.to_string();
        let org = self.for_the_list();
        org.is_some_and(|d| d.archive.contains(&sid)) || self.away_here.contains(&sid)
    }

    /// Asks the daemon of this machine for as long as the app lives.
    pub(super) fn ask_here(source: &Source, cx: &mut Context<Self>) -> Task<()> {
        let Source::Daemon(net) = source else {
            return Task::ready(());
        };
        let net = net.clone();
        cx.spawn(async move |this, cx| {
            let mut since = None;
            loop {
                let path = match since {
                    Some(rev) => format!("/api/org/small?since={rev}&wait={WAIT}"),
                    None => "/api/org/small".to_owned(),
                };
                let req = Req::BoardApi {
                    method: "GET".into(),
                    path,
                    body: String::new(),
                };
                let sent = net.update(cx, |n, cx| n.try_run_on(BoxId::Local, req, cx));
                let (small, wait) = read(sent.await);
                // one that comes back may be another one
                since = small.as_ref().map(|s| s.rev);
                let taken = this.update(cx, |t, cx| {
                    let Some(small) = small else { return };
                    if t.watch_here != small.watch {
                        t.watch_here = small.watch;
                        cx.notify();
                    }
                    if t.away_here != small.archive {
                        t.away_here = small.archive;
                        t.keep_list();
                        cx.notify();
                    }
                });
                if taken.is_err() {
                    return;
                }
                cx.background_executor().timer(wait).await;
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_daemon_says_who_is_away_or_nothing() {
        let said = |status, body: &str| {
            let body = body.to_owned();
            read(Ok(Resp::BoardApi { status, body }))
        };
        let (small, _) = said(
            200,
            r#"{"rev": 4, "people": [], "archive": ["01A", "01B"]}"#,
        );
        let small = small.unwrap();
        assert_eq!((small.rev, small.archive.len()), (4, 2));
        // one from before the archive, and one from before the org
        let (small, _) = said(200, r#"{"rev": 4, "people": []}"#);
        assert!(small.unwrap().archive.is_empty());
        assert_eq!(said(404, "").0, Some(Small::default()));
        // none there, or not now: what was known stays
        assert_eq!(read(Err("this laptop has no local daemon".into())).0, None);
    }
}
