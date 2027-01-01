//! The org chart (docs/org.md): a few people the user talks with instead of forty chats.
//!
//! [`Org`] keeps the daemon's answer and carries out what the views ask; the views draw it:
//! [`view::OrgView`] is the centre's select screen and the versus screen of a pair of co-leads,
//! [`corner`] the head in the corner of a chat, [`offer`] the card that offers to move. With no org
//! on the daemon (it is older than the app) there is nothing to show and the app looks as it did.

mod away;
pub mod corner;
pub mod fixture;
pub mod head;
mod kept;
pub mod model;
pub mod offer;
pub mod portrait;
mod reset;
pub mod scene;
pub mod source;
mod turned;
pub(crate) mod unsure;
pub mod view;
pub mod watched;

use std::collections::HashSet;
use std::time::Duration;

use femme_proto::Sid;
use gpui::{Context, Entity, Task};
use serde_json::{json, Value};

use crate::net::Net;
use model::LineId;
use source::{Fetched, Source};
use unsure::NotSent;

/// How long to leave a daemon that has no org alone: it may be deployed anew meanwhile.
const LOOK_AGAIN: Duration = Duration::from_secs(60);
/// How long after an answer that failed the next question goes out.
const RETRY: Duration = Duration::from_secs(5);
/// The least time between two answers that say the same: a daemon that does not hold the request
/// must not be asked in a circle.
const PAUSE: Duration = Duration::from_millis(500);

/// The org as the daemon last said it.
pub struct Org {
    source: Source,
    data: Option<model::Org>,
    /// The org as it was when the app ran last, until the daemon has answered: for the list of chats
    /// alone ([`kept`]).
    early: Option<model::Org>,
    /// What of it is on the disk.
    kept: kept::Kept,
    /// What the last action failed with, in words for the user; the next one that works clears it.
    trouble: Option<String>,
    /// Why the last question failed, for the log: said once, not every few seconds.
    failed: String,
    /// The switches the user has moved and the answers do not show yet.
    turned: turned::Turned,
    unsure: unsure::Unsure,
    /// The chats the daemon of this machine puts away ([`away`]).
    away_here: HashSet<String>,
    /// What the chats of this machine keep an eye on.
    watch_here: watched::Watches,
    _poll: Task<()>,
    _here: Task<()>,
}

impl Org {
    /// Starts asking `net`'s daemon (or the fixture) and goes on for as long as it lives.
    pub fn new(net: Option<Entity<Net>>, cx: &mut Context<Self>) -> Self {
        Self::over(Source::pick(net), cx)
    }

    fn over(source: Source, cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn(async move |this, cx| loop {
            let Ok(asked) = this.update(cx, |t, cx| {
                let since = t.data.as_ref().map(|d| d.rev);
                t.source.ask(since, cx)
            }) else {
                break;
            };
            let answer = asked.await;
            let Ok(wait) = this.update(cx, |t, cx| t.take(answer, cx)) else {
                break;
            };
            cx.background_executor().timer(wait).await;
        });
        let here = Self::ask_here(&source, cx);
        let mut org = Org {
            source,
            data: None,
            early: None,
            kept: Default::default(),
            trouble: None,
            failed: String::new(),
            turned: Default::default(),
            unsure: Default::default(),
            away_here: Default::default(),
            watch_here: Default::default(),
            _poll: poll,
            _here: here,
        };
        org.start_with_kept();
        org
    }

    /// Takes an answer in; how long to wait before the next question.
    fn take(&mut self, answer: Fetched, cx: &mut Context<Self>) -> Duration {
        match answer {
            Fetched::Data(org) => {
                let mut org = *org;
                reset::on_our_clock(&mut org);
                self.turned
                    .show(&mut org, self.data.as_ref().map_or(0, |d| d.rev));
                self.unsure.look(&org);
                let same = self.data.as_ref().is_some_and(|d| *d == org);
                if same {
                    return match self.source {
                        Source::Fixture(..) => Duration::ZERO,
                        _ => PAUSE,
                    };
                }
                self.data = Some(org);
                self.early = None;
                self.keep_list();
                cx.notify();
                Duration::ZERO
            }
            Fetched::Missing => {
                if self.data.take().or(self.early.take()).is_some() {
                    self.keep_list();
                    cx.notify();
                }
                LOOK_AGAIN
            }
            // The daemon is away or restarting: the org on show stays.
            Fetched::Failed(why) => {
                if why != self.failed {
                    eprintln!("femme-desktop: org: {why}");
                    self.failed = why;
                }
                RETRY
            }
        }
    }

    /// The org, when the daemon has one.
    pub fn data(&self) -> Option<&model::Org> {
        self.data.as_ref().filter(|d| !d.people.is_empty())
    }

    /// Why the last action did not work.
    pub fn trouble(&self) -> Option<&str> {
        self.trouble.as_deref()
    }

    /// Another screen opened, or a message went out: what went wrong before is old news.
    fn calm(&mut self, cx: &mut Context<Self>) {
        if self.trouble.take().is_some() {
            cx.notify();
        }
    }

    /// Sends an action; its failure is kept for [`Self::trouble`].
    pub fn post(
        &mut self,
        what: &'static str,
        body: Value,
        cx: &mut Context<Self>,
    ) -> Task<Result<Value, String>> {
        let sent = self.source.post(what, body, cx);
        cx.spawn(async move |this, cx| {
            let answer = sent.await;
            this.update(cx, |t, cx| {
                let trouble = answer.as_ref().err().cloned();
                if t.trouble != trouble {
                    t.trouble = trouble;
                    cx.notify();
                }
            })
            .ok();
            answer
        })
    }

    /// Sends a message, under an id the daemon takes it once by ([`unsure`]). `again`: it is the
    /// one that failed, left in its box as it was. What goes wrong is said under that box, and not
    /// in [`Self::trouble`] too.
    pub fn say(
        &mut self,
        body: Value,
        again: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), NotSent>> {
        let sent = self.unsure.send(body, again, self.data.as_ref());
        let mut whole = sent.body.clone();
        whole["id"] = json!(sent.id);
        let asked = self.source.post("say", whole, cx);
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let taken = this.update(cx, |t, cx| match answer {
                Ok(v) => {
                    t.unsure.yes(&v);
                    t.calm(cx);
                    Ok(())
                }
                Err(why) => {
                    // none: the answer got lost, not the message, which stands among what was said
                    let lost = t.unsure.no(sent, why, t.data.as_ref());
                    lost.map_or(Ok(()), Err)
                }
            });
            taken.unwrap_or(Ok(())) // else the app is closing
        })
    }

    /// Puts a line of round `round` into the plan, or takes it out. It shows at once; the daemon's
    /// next answer has the last word.
    pub fn keep(&mut self, round: &str, line: &LineId, on: bool, cx: &mut Context<Self>) {
        let id = line.to_string();
        if let Some(r) = self.data.as_mut().and_then(|d| d.round_mut(round)) {
            r.kept.retain(|k| *k != id);
            if on {
                r.kept.push(id.clone());
            }
            cx.notify();
        }
        let sent = self.post("keep", json!({"round": round, "line": id, "on": on}), cx);
        let (round, line) = (round.to_owned(), line.clone());
        cx.spawn(async move |this, cx| {
            if sent.await.is_err() {
                // Refused: what showed at once is taken back.
                this.update(cx, |t, cx| {
                    let id = line.to_string();
                    if let Some(r) = t.data.as_mut().and_then(|d| d.round_mut(&round)) {
                        r.kept.retain(|k| *k != id);
                        if !on {
                            r.kept.push(id);
                        }
                        cx.notify();
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    /// Moves a pair's switch. It shows at once; a refusal takes it back.
    pub fn talk_to(&mut self, person: &str, to: &str, cx: &mut Context<Self>) {
        let Some(p) = self.data.as_mut().and_then(|d| d.person_mut(person)) else {
            return;
        };
        let was = std::mem::replace(&mut p.to, to.to_owned());
        if was == to {
            return;
        }
        crate::usage::used("org: switch", cx);
        cx.notify();
        let click = self.turned.moved(person, to);
        let sent = self.post("talk", json!({"person": person, "to": to}), cx);
        let person = person.to_owned();
        cx.spawn(async move |this, cx| {
            let answer = sent.await;
            if let Ok(v) = &answer {
                let rev = v["rev"].as_u64();
                this.update(cx, |t, _| t.turned.taken(&person, click, rev))
                    .ok();
            }
            if answer.is_err() {
                this.update(cx, |t, cx| {
                    if !t.turned.refused(&person, click) {
                        return;
                    }
                    let p = t.data.as_mut().and_then(|d| d.person_mut(&person));
                    if let Some(p) = p {
                        p.to = was;
                        cx.notify();
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    /// Files a chat under a person, or nowhere.
    pub fn file(&mut self, sid: Sid, person: Option<&str>, cx: &mut Context<Self>) {
        crate::usage::used("org: file a chat", cx);
        self.post(
            "file",
            json!({"sid": sid.to_string(), "person": person}),
            cx,
        )
        .detach();
    }

    /// Makes sure `person`'s seats have chats; their sids.
    pub fn open(&mut self, person: &str, cx: &mut Context<Self>) -> Task<Result<Vec<Sid>, String>> {
        let sent = self.post("open", json!({"person": person}), cx);
        cx.spawn(async move |_, _| {
            let answer = sent.await?;
            let sids = answer.get("sids").and_then(Value::as_array);
            Ok(sids
                .into_iter()
                .flatten()
                .filter_map(|s| s.as_str()?.parse().ok())
                .collect())
        })
    }
}
