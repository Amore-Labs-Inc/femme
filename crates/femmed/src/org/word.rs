//! An offer to move answered in the user's own words: an app without the card (the phone) shows only
//! what the agent says, and the user writes back `go` or `stay`.

use femme_proto::state::{Item, ItemKind, ItemStatus};
use femme_proto::{OpId, Sid};
use serde_json::json;

use super::filing;
use super::turns::text_of;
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
pub(super) fn open(d: &Daemon, sid: Sid) -> Option<Offer> {
    let o = d
        .org
        .read(|st| st.offers.iter().find(|o| o.from == sid && o.asked).cloned())?;
    let items = d
        .store
        .read(|c| femme_store::items::page_items(c, sid, None, 1000))
        .ok()?;
    let theirs = |i: &Item| {
        i.kind == ItemKind::UserMessage
            && i.parent.is_none()
            && i.ts > o.at
            && !is_ours(&i.item_id)
            && !super::waiting::from_chat(&text_of(d, i))
    };
    (!items.iter().any(theirs)).then_some(o)
}

/// Answers the open offer of chat `sid` when `text`, a message of the user's, does, exactly as the
/// card's buttons. `None`: it is a message like any other. The agent does not read the word; it
/// stands in the chat under `op`, where the app that sent it looks for it.
pub(crate) async fn answer(
    d: &Daemon,
    sid: Sid,
    text: &str,
    op: OpId,
) -> Option<Result<(), CoreError>> {
    let go = reads(text)?;
    let o = open(d, sid)?;
    let id = our_id();
    let saved = d.write_items(|tx, now, out| {
        let body = json!({ "text": text, "op": op.to_string(), "read_at": now });
        out.push(tx.put_item(&Item {
            sid,
            item_id: id.clone(),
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
        Ok(())
    });
    if let Err(e) = saved {
        return Some(Err(e));
    }
    if let Err((_, why)) = filing::answer(d, &o.id, go).await {
        d.unsave_answer(sid, &id);
        return Some(Err(CoreError::Internal(why)));
    }
    if go {
        let to = d.org.read(|st| st.person(&o.to).map(|p| p.title.clone()));
        let note = format!(
            "moved to {}: your message is in their chat",
            to.unwrap_or(o.to)
        );
        let put = d.write_items(|tx, now, out| {
            let note = crate::headless::event_item(sid, our_id(), &note, now);
            out.push(tx.put_item(&note)?);
            Ok(())
        });
        if let Err(e) = put {
            tracing::warn!(%sid, %e, "where the user's message went is not said");
        }
    }
    Some(Ok(()))
}
