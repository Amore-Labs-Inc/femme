//! The composer of the org's versus screen (docs/org.md): the same input, chips, history and
//! dictation, but its message goes to a pair of co-leads and not to a session. The shell hands it a
//! [`Say`]; the "session" it then has is only the name its draft is kept under.

use std::rc::Rc;

use femme_proto::rpc::{Attachment, Req, Resp};
use femme_proto::{OpId, Sid};
use gpui::{App, Context, Entity, Task, Window};

use super::draft::Outgoing;
use super::{Composer, Pending};
use crate::net::{BoxId, Net};

/// Takes a message, its text and its uploaded files, and answers once it has been handed over.
pub(crate) type Say = Rc<dyn Fn(String, Vec<Attachment>, &mut App) -> Task<Result<(), String>>>;

/// `{"name", "blob"}` as the org's API takes a file: the blob is the hash of its upload, in hex.
pub(crate) fn file_json(file: &Attachment) -> serde_json::Value {
    let hex: String = file.blob.iter().map(|b| format!("{b:02x}")).collect();
    serde_json::json!({ "name": file.name, "blob": hex })
}

/// `Req::BlobPut` to the box the org lives on, whichever session is on show.
pub(super) fn upload(
    net: &Entity<Net>,
    put: Req,
    cx: &mut Context<Composer>,
) -> Task<Result<Resp, String>> {
    net.update(cx, |n, cx| n.try_run_on(BoxId::Remote, put, cx))
}

impl Composer {
    /// Sends every message to `say` from now on; the draft is kept under `draft`.
    pub(crate) fn set_say(&mut self, draft: Sid, say: Say, cx: &mut Context<Self>) {
        self.say = Some(say);
        self.set_session(Some(draft), cx);
        cx.notify();
    }

    /// What the empty input says: who hears the next message.
    pub(crate) fn set_say_hint(&mut self, hint: String, cx: &mut Context<Self>) {
        if self.say_hint.as_ref() != Some(&hint) {
            self.say_hint = Some(hint);
            cx.notify();
        }
    }

    /// Hands a message that may go out to the [`Say`]; the input is cleared once it is taken, and a
    /// refusal shows under it.
    pub(super) fn send_said(
        &mut self,
        sid: Sid,
        text: String,
        out: Outgoing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(say) = self.say.clone() else { return };
        self.browse.end();
        self.history.entry(sid).or_default().sent(&text);
        let draft = self.drafts.entry(sid);
        draft.sending = true;
        draft.notice = None;
        let answer = say(out.text.clone(), out.attachments, cx);
        let pending = Pending {
            sid,
            body: out.text,
            text,
            ids: out.ids,
            shown: OpId::new(),
            working: false,
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = answer.await.map(|()| Resp::Ok);
            this.update_in(cx, |this, window, cx| {
                this.prompt_answered(pending, result, window, cx)
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_goes_by_its_name_and_the_hash_of_its_upload() {
        let mut blob = [0u8; 32];
        (blob[0], blob[31]) = (0xab, 0x01);
        let name = "plan.png".to_owned();
        let json = file_json(&Attachment { name, blob });
        assert_eq!(json["name"], "plan.png");
        let hex = json["blob"].as_str().unwrap();
        assert_eq!((hex.len(), &hex[..4], &hex[60..]), (64, "ab00", "0001"));
    }
}
