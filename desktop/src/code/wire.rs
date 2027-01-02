//! The panel's way to the box: one `Req::BoardApi` call, or a stand-in in tests.

use std::time::Duration;

use femme_proto::rpc::{Req, Resp};
use femme_proto::Sid;
use gpui::{App, Entity, Task};

use crate::net::{BoxId, Net};

/// How long a file may take to come.
const READ_LIMIT: Duration = Duration::from_secs(120);

/// How long a call may take; a `watch` is answered after 10 s at the latest.
const LIMIT: Duration = Duration::from_secs(40);

#[cfg(test)]
pub(crate) type Said = std::rc::Rc<dyn Fn(&str, &str) -> (u16, String)>;

/// The chat that runs on this machine, in tests.
#[cfg(test)]
pub(crate) const LOCAL: Sid = femme_proto::Id(77_000);

#[derive(Clone)]
pub(crate) enum Wire {
    /// No daemon: every call fails.
    Nobody,
    Net(Entity<Net>),
    /// Answers `(path, body)`. A `watch` that it answers with 0 never comes back, a call that it
    /// answers with 1 fails on the way.
    #[cfg(test)]
    Fake(Said),
}

impl Wire {
    /// The box the chat `sid` runs on.
    pub(crate) fn box_of(&self, sid: Sid, cx: &App) -> BoxId {
        match self {
            Wire::Nobody => BoxId::default(),
            Wire::Net(net) => net.read(cx).model.box_of(sid),
            #[cfg(test)]
            Wire::Fake(_) if sid == LOCAL => BoxId::Local,
            #[cfg(test)]
            Wire::Fake(_) => BoxId::default(),
        }
    }

    /// Asks the box the chat `sid` runs on.
    pub(crate) fn ask(
        &self,
        sid: Sid,
        method: &str,
        path: String,
        body: String,
        cx: &mut App,
    ) -> Task<Result<Resp, String>> {
        match self {
            Wire::Nobody => Task::ready(Err("not connected to the box".to_owned())),
            Wire::Net(net) => net.update(cx, |net, cx| {
                let on = net.model.box_of(sid);
                let req = Req::BoardApi {
                    method: method.to_owned(),
                    path,
                    body,
                };
                net.try_run_for(on, req, LIMIT, cx)
            }),
            #[cfg(test)]
            Wire::Fake(said) => {
                let (status, body) = said(&path, &body);
                if status == 0 {
                    return cx.spawn(async move |_| std::future::pending().await);
                }
                if status == 1 {
                    return Task::ready(Err("no answer in 40 s".to_owned()));
                }
                Task::ready(Ok(Resp::BoardApi { status, body }))
            }
        }
    }

    /// The file at `path` on the box the chat `sid` runs on.
    pub(crate) fn read(
        &self,
        sid: Sid,
        path: String,
        cx: &mut App,
    ) -> Task<Result<Vec<u8>, String>> {
        let said = match self {
            Wire::Net(net) => net.update(cx, |net, cx| {
                let on = net.model.box_of(sid);
                net.try_run_for(on, Req::FsRead { sid, path }, READ_LIMIT, cx)
            }),
            // Tests: what a call of `read:` and the path answers.
            _ => self.ask(sid, "GET", format!("read:{path}"), String::new(), cx),
        };
        cx.spawn(async move |_| match said.await? {
            Resp::FsData(data) => Ok(data),
            Resp::BoardApi { status: 200, body } => Ok(body.into_bytes()),
            Resp::BoardApi { body, .. } => Err(body),
            _ => Err("the box answered something else".to_owned()),
        })
    }

    pub(crate) fn get(&self, sid: Sid, path: String, cx: &mut App) -> Task<Result<Resp, String>> {
        self.ask(sid, "GET", path, String::new(), cx)
    }
}
