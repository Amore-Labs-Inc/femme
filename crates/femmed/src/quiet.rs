//! What the apps need to show a message that the user did not write as a quiet row (docs/desktop-ui.md,
//! "Quiet rows"): another chat's (`[from FEMME chat …]`) and FEMME's own (`(FEMME: …)`). They know
//! both by how the text starts. Two things it cannot tell them stand in the message's body:
//! `short`, what the row says when the text is worded for the agent, with `at`, when that happened, and `pasted`, for such a text
//! that came from an app of the user's: that one is the user's.

use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};

use femme_proto::rpc::Req;
use femme_proto::state::Item;
use femme_proto::{OpId, Sid};
use serde_json::{json, Value};

use crate::daemon::Daemon;

/// The messages on their way that a user's app sent, though they read as somebody else's.
#[derive(Debug, Default)]
pub(crate) struct Pasted(Mutex<BTreeSet<OpId>>);

impl Pasted {
    /// Remembers such a message of the request `req`, sent under `op` by an enrolled app, until the
    /// request is done.
    pub(crate) fn of(&self, op: OpId, req: &Req) -> Option<Sending<'_>> {
        let (op, text) = match req {
            Req::Prompt { text, .. } => (op, text.clone()),
            Req::SessionCreate { prompt, .. } => (op, prompt.clone()?),
            Req::BoardApi { path, body, .. } if path == "/api/org/say" => {
                let v: Value = serde_json::from_str(body).ok()?;
                (v["id"].as_str()?.parse().ok()?, v["text"].as_str()?.into())
            }
            _ => return None,
        };
        self.text(op, &text)
    }

    /// The same for the message `text` alone: what the phone shares into a chat is no request.
    pub(crate) fn text(&self, op: OpId, text: &str) -> Option<Sending<'_>> {
        (!crate::org::waiting::users(text.trim())).then(|| {
            self.all().insert(op);
            Sending { of: self, op }
        })
    }

    fn all(&self) -> std::sync::MutexGuard<'_, BTreeSet<OpId>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// While it stands, the message is known as pasted.
pub(crate) struct Sending<'a> {
    of: &'a Pasted,
    op: OpId,
}

impl Drop for Sending<'_> {
    fn drop(&mut self) {
        self.of.all().remove(&self.op);
    }
}

/// A note of FEMME's that is always the same, in words for the user.
fn known(text: &str) -> Option<&'static str> {
    if text.starts_with(crate::org::filing::STAYS) {
        return Some("you stay here");
    }
    (text == crate::scheduler::RESUME_PROMPT).then_some("there are tokens again: it goes on")
}

/// Puts into the body of `item`, a message to `sid` sent under `op`, what the apps cannot see in
/// its text.
pub(crate) fn mark(d: &Daemon, sid: Sid, op: Option<OpId>, item: &mut Item) {
    let said = op.and_then(|op| crate::org::watch::short(d, sid, op));
    let pasted = op.is_some_and(|op| d.pasted.all().contains(&op));
    let known = known(&item.preview).filter(|_| said.is_none() && !pasted);
    if said.is_none() && !pasted && known.is_none() {
        return;
    }
    let body = item.body.as_deref().unwrap_or("{}");
    let Ok(mut b) = serde_json::from_str::<Value>(body) else {
        return;
    };
    if let Some((short, at)) = said {
        (b["short"], b["at"]) = (json!(short), json!(at));
    }
    if let Some(short) = known {
        b["short"] = json!(short);
    }
    if pasted {
        b["pasted"] = json!(true);
    }
    item.body = Some(b.to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notes_that_are_always_the_same_have_words_for_the_user() {
        let stays = format!(
            "{}. Answer their last message yourself.)",
            crate::org::filing::STAYS
        );
        assert_eq!(known(&stays), Some("you stay here"));
        assert!(known(crate::scheduler::RESUME_PROMPT).is_some());
        assert_eq!(known("(FEMME: your worker Tide could not go on)"), None);
    }
}
