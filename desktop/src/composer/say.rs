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
use crate::org::unsure::NotSent;

/// Takes a message, its text and its uploaded files, and answers once it has been handed over, or
/// with why nobody said yes to it.
pub(crate) type Say = Rc<dyn Fn(String, Vec<Attachment>, &mut App) -> Task<Result<(), NotSent>>>;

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
    /// refusal shows under it. One that got there after all is cleared then: words left under an
    /// error would be sent twice.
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
            if let Err(NotSent { why, came }) = answer.await {
                let pending = pending.clone();
                this.update_in(cx, |this, window, cx| {
                    this.prompt_answered(pending, Err(why), window, cx)
                })
                .ok();
                if came.await.is_err() {
                    return;
                }
            }
            this.update_in(cx, |this, window, cx| {
                this.prompt_answered(pending, Ok(Resp::Ok), window, cx)
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{AppContext as _, TestAppContext};
    use tokio::sync::oneshot;

    use super::*;

    /// Sends "go on" to somebody who does not answer, writes `then` into the box, and has the
    /// message show after all; what the box holds under the error and at the end.
    fn shows_late(then: Option<&str>, cx: &mut TestAppContext) -> [(String, Option<String>); 2] {
        let cx = cx.add_empty_window();
        let sid = Sid::new();
        let (tell, came) = oneshot::channel();
        let lost = RefCell::new(Some(NotSent {
            why: "no answer".into(),
            came,
        }));
        let say: Say = Rc::new(move |_, _, _| Task::ready(Err(lost.take().unwrap())));
        let composer = cx.update(|_, cx| cx.new(|cx| Composer::new(None, cx)));
        let holds = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            composer.read_with(cx, |c, _| {
                let d = c.drafts.get(sid).unwrap();
                assert!(!d.sending);
                (d.text.clone(), d.notice.clone())
            })
        };
        cx.update(|window, cx| {
            composer.update(cx, |c, cx| {
                c.say = Some(say);
                c.drafts.entry(sid).text = "go on ".into();
                let out = Outgoing {
                    text: "go on".into(),
                    attachments: Vec::new(),
                    ids: Vec::new(),
                };
                c.send_said(sid, "go on ".into(), out, window, cx);
            })
        });
        let failed = holds(cx);
        if let Some(then) = then {
            cx.update(|_, cx| {
                composer.update(cx, |c, _| c.drafts.entry(sid).text = then.to_owned())
            });
        }
        tell.send(()).unwrap();
        [failed, holds(cx)]
    }

    #[gpui::test]
    fn a_message_that_shows_after_its_error_leaves_the_box(cx: &mut TestAppContext) {
        let [failed, end] = shows_late(None, cx);
        assert_eq!(failed, ("go on ".into(), Some("no answer".into())));
        assert_eq!(end, (String::new(), None));
    }

    #[gpui::test]
    fn words_written_since_the_error_stay(cx: &mut TestAppContext) {
        let [_, end] = shows_late(Some("go on with the roof"), cx);
        assert_eq!(end, ("go on with the roof".into(), None));
    }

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
