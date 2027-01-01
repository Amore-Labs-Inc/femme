//! An offer to move answered in the user's own words: in an app without the card the user sees only
//! what the agent says, and writes back `go` or `stay`.

use femme_proto::state::{Item, ItemKind, ItemStatus};
use femme_proto::{OpId, Sid};
use femme_store::items;
use serde_json::{json, Value};

use super::filing;
use super::Offer;
use crate::core::CoreError;
use crate::daemon::Daemon;
use crate::sent::{is_ours, our_id};

/// What a message says to an offer: go, stay, or nothing of the kind.
pub(super) fn reads(text: &str) -> Option<bool> {
    let word = text.trim().trim_end_matches(['.', '!']).trim_end();
    // a Turkish capital: `İ` becomes an `i` and a dot of its own
    match &*word.to_lowercase().replace('\u{307}', "") {
        "go" | "git" => Some(true),
        "stay" | "kal" => Some(false),
        _ => None,
    }
}

/// The offer the user's next message in `sid` may answer: one its agent told them of, with nothing
/// from them since. A later `go` is the answer to something else.
pub(crate) fn open(d: &Daemon, sid: Sid) -> Option<Offer> {
    let open = |o: &&Offer| o.from == sid && o.asked && !o.passed;
    let o = d.org.read(|st| st.offers.iter().find(open).cloned())?;
    // what it read after the offer is answered by now
    let answered = |last| last_end(d, sid).is_some_and(|i| i.seq != last);
    (!o.late.is_some_and(answered)).then_some(o)
}

/// How the last turn of chat `sid` ended.
fn last_end(d: &Daemon, sid: Sid) -> Option<Item> {
    let newest = |c: &rusqlite::Connection| items::newest_of(c, sid, &[ItemKind::TurnEnd], 1);
    d.store.read(newest).unwrap_or_default().pop()
}

/// Whether `text` is something a later `go` of the user's could answer.
fn is_theirs(text: &str) -> bool {
    // an effort is no question that a `go` could answer: the app sets it back behind a message
    let sets = crate::headless::effort_switch(text).is_some();
    !sets && !text.starts_with("(FEMME:") && !super::waiting::from_chat(text)
}

/// The agent of chat `sid` read `text`, which the user may have sent before the offer it made since.
/// Read in the turn of the offer, it is behind what that turn ends with, and that asks go or stay.
/// Read later, it begins a turn of its own, and once that is over a `go` is for its answer.
pub(crate) fn heard(d: &Daemon, sid: Sid, text: &str) {
    if !is_theirs(text) {
        return;
    }
    let waits = |o: &&Offer| o.from == sid && o.asked && !o.passed && o.late.is_none();
    let Some(o) = d.org.read(|st| st.offers.iter().find(waits).cloned()) else {
        return;
    };
    if let Some(end) = last_end(d, sid).filter(|i| i.ts >= o.at) {
        d.org.note(|st| {
            if let Some(o) = st.offers.iter_mut().find(|x| x.id == o.id) {
                o.late = Some(end.seq);
            }
        });
    }
}

/// The user wrote `text` in chat `sid`: from here on a `go` answers that, and no offer made before.
pub(crate) fn wrote(d: &Daemon, sid: Sid, text: &str) {
    if !is_theirs(text) {
        return;
    }
    d.org.change_if(|st| {
        let mut of = st.offers.iter_mut().filter(|o| o.from == sid && !o.passed);
        of.next().is_some_and(|o| {
            o.passed = true;
            true
        })
    });
}

/// Whether `op` is a message that an offer moves.
pub(crate) fn moves(d: &Daemon, op: Option<OpId>) -> bool {
    let Some(op) = op.map(|op| op.to_string()) else {
        return false;
    };
    let is_it = |o: &Offer| o.kept.as_ref().is_some_and(|k| k.op == op);
    d.org.read(|st| st.offers.iter().any(is_it))
}

/// Whether the item is such a word: it was no message to the agent, and began no turn.
pub(super) fn is_answer(i: &Item) -> bool {
    let body = || serde_json::from_str::<Value>(i.body.as_deref()?).ok();
    is_ours(&i.item_id) && body().is_some_and(|b| !b["offer"].is_null())
}

/// Answers the open offer of chat `sid` when `text`, a message of the user's, does, exactly as the
/// card's buttons. `None`: it is a message like any other. The agent does not read the word; it
/// stands in the chat under `op`, where the app that sent it looks for it, and only once the answer
/// worked: an app that finds it there empties its box, and a go can take a minute to fail.
pub(crate) async fn answer(
    d: &Daemon,
    sid: Sid,
    text: &str,
    op: OpId,
) -> Option<Result<(), CoreError>> {
    let go = reads(text)?;
    let o = open(d, sid)?;
    let done = filing::answer(d, &o.id, go).await;
    if let Err((status, why)) = &done {
        // not while another answer is on its way, nor when the offer went meanwhile
        if *status != 409 && open(d, sid).is_some() {
            let (what, word) = match go {
                true => ("Not moved", "go"),
                false => ("Not passed on that you stay", "stay"),
            };
            let why = why.trim_end_matches('.');
            say(
                d,
                sid,
                &format!("{what}: {why}. The offer is still open, answer {word} to try again."),
            );
        }
        return Some(Err(CoreError::Internal(why.clone())));
    }
    let stays = done
        .ok()
        .and_then(|v| Some(v["stays"].as_str()?.to_owned()));
    let note = stays.unwrap_or_else(|| moved(d, &o));
    let put = d.write_items(|tx, now, out| {
        let body = json!({ "text": text, "op": op.to_string(), "read_at": now, "offer": o.id });
        out.push(tx.put_item(&Item {
            sid,
            item_id: our_id(),
            seq: 0,
            rev: 0,
            kind: ItemKind::UserMessage,
            status: ItemStatus::Completed,
            preview: text.to_owned(),
            body: Some(body.to_string()),
            blob_hash: None,
            ts: now,
            parent: None,
        })?);
        if go {
            let note = crate::headless::event_item(sid, our_id(), &note, now);
            out.push(tx.put_item(&note)?);
        }
        Ok(())
    });
    if let Err(e) = put {
        tracing::warn!(%sid, %e, "the user's answer to an offer is not in the chat");
    }
    Some(Ok(()))
}

/// Go or Stay on the card. After a Go the chat says where the message went, as after a typed one: an
/// app that slept meanwhile did not hear the answer. An error when the message stays, and why: the
/// app does not go there.
pub(super) async fn press(d: &Daemon, id: &str, go: bool) -> super::Said {
    let o = d
        .org
        .read(|st| st.offers.iter().find(|o| o.id == id).cloned());
    let went = filing::answer(d, id, go).await?;
    if let (Some(why), Some(o)) = (went["stays"].as_str(), &o) {
        say(d, o.from, why);
        return Err((409, why.to_owned()));
    }
    if let Some(o) = o.filter(|_| go) {
        say(d, o.from, &moved(d, &o));
    }
    Ok(went)
}

fn moved(d: &Daemon, o: &Offer) -> String {
    let to = d.org.read(|st| st.person(&o.to).map(|p| p.title.clone()));
    let to = to.as_deref().unwrap_or(&o.to);
    format!("moved to {to}: your message is in their chat")
}

/// A line of FEMME's own in the chat: an app that waits no longer shows it too.
fn say(d: &Daemon, sid: Sid, text: &str) {
    let put = d.write_items(|tx, now, out| {
        let line = crate::headless::event_item(sid, our_id(), text, now);
        out.push(tx.put_item(&line)?);
        Ok(())
    });
    if let Err(e) = put {
        tracing::warn!(%sid, %e, "what became of an offer is not said");
    }
}
