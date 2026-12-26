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
/// with why nobody said yes to it. The flag is set for a second try: the message that failed, left
/// in the input as it was.
pub(crate) type Say =
    Rc<dyn Fn(String, Vec<Attachment>, bool, &mut App) -> Task<Result<(), NotSent>>>;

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
            // to somebody else it is another message
            if let Some(draft) = self.session.and_then(|sid| self.drafts.get_mut(sid)) {
                draft.same = None;
            }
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
        let again = draft.tried.replace(text.clone()).as_ref() == Some(&text);
        draft.same = Some(out.ids.clone());
        let answer = say(out.text.clone(), out.attachments, again, cx);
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

    use gpui::{AppContext as _, TestAppContext, VisualTestContext};
    use gpui_component::input::InputEvent;
    use serde_json::json;

    use super::*;
    use crate::org::model;
    use crate::org::unsure::{Unsure, UNANSWERED};

    /// A daemon that takes a message once under its id, and the app's look at it.
    #[derive(Default)]
    struct Far {
        unsure: Unsure,
        shown: model::Org,
        /// Ids and words, as the lead got them.
        got: Vec<(String, String)>,
        /// Its answers get lost on the way.
        mute: bool,
    }

    impl Far {
        fn say(&mut self, text: String, again: bool) -> Result<(), NotSent> {
            let body = json!({ "person": "femme", "to": "opus", "text": text });
            let sent = self.unsure.send(body, again, Some(&self.shown));
            let known = self.got.iter().position(|(id, _)| *id == sent.id);
            let at = known.unwrap_or_else(|| {
                self.got.push((sent.id.clone(), text));
                self.got.len() - 1
            });
            if self.mute {
                let lost = self.unsure.no(sent, "no answer".into(), Some(&self.shown));
                return lost.map_or(Ok(()), Err);
            }
            self.unsure.yes(&json!({ "talk": format!("t{at}") }));
            Ok(())
        }

        /// The app hears what the daemon has.
        fn poll(&mut self) {
            let talk = |(i, (_, text)): (usize, &(String, String))| json!({ "id": format!("t{i}"), "seat": "opus", "text": text });
            let talks: Vec<_> = self.got.iter().enumerate().map(talk).collect();
            let seats = json!([{ "key": "opus" }, { "key": "astra" }]);
            self.shown = serde_json::from_value(json!({
                "people": [{ "id": "femme", "seats": seats }],
                "talks": { "femme": talks },
            }))
            .unwrap();
            self.unsure.look(&self.shown);
        }
    }

    struct Rig<'a> {
        far: Rc<RefCell<Far>>,
        composer: Entity<Composer>,
        sid: Sid,
        cx: &'a mut VisualTestContext,
    }

    impl<'a> Rig<'a> {
        fn new(cx: &'a mut TestAppContext) -> Self {
            cx.update(gpui_component::init);
            let cx = cx.add_empty_window();
            let far = Rc::new(RefCell::new(Far::default()));
            far.borrow_mut().poll();
            let (to, sid) = (far.clone(), Sid::new());
            let say: Say =
                Rc::new(move |text, _, again, _| Task::ready(to.borrow_mut().say(text, again)));
            let composer = cx.update(|window, cx| {
                let composer = cx.new(|cx| Composer::new(None, cx));
                composer.update(cx, |c, cx| {
                    c.disk = None;
                    c.set_say(sid, say, cx);
                    // as the first drawing does
                    let input = c.ensure_input(window, cx);
                    c.sync_input(&input, window, cx);
                });
                composer
            });
            let rig = Rig {
                far,
                composer,
                sid,
                cx,
            };
            rig.cx.run_until_parked();
            rig
        }

        /// The user changes the input to `text`.
        fn write(&mut self, text: &str) {
            let input = self.composer.read_with(self.cx, |c, _| c.input.clone());
            self.cx.update(|window, cx| {
                input.unwrap().update(cx, |i, cx| {
                    i.set_value(text.to_owned(), window, cx);
                    cx.emit(InputEvent::Change);
                })
            });
            self.cx.run_until_parked();
        }

        /// The user moves the switch.
        fn turn_to(&mut self, who: &str) {
            let hint = format!("say it to {who} only");
            self.composer
                .update(self.cx, |c, cx| c.set_say_hint(hint, cx));
        }

        /// The line after a send nobody answers, `meanwhile` done before the wait is over (`true`)
        /// or after.
        fn line_after(&mut self, early: bool, meanwhile: impl FnOnce(&mut Self)) -> Option<String> {
            let (tell, told) = tokio::sync::oneshot::channel::<()>();
            let mut told = Some(told);
            let say: Say = {
                let told = RefCell::new(told.take());
                Rc::new(move |_, _, _, cx| {
                    let told = told.borrow_mut().take().unwrap();
                    cx.spawn(async move |_| {
                        told.await.ok();
                        let why = UNANSWERED.to_owned();
                        let (_, came) = tokio::sync::oneshot::channel();
                        Err(NotSent { why, came })
                    })
                })
            };
            let sid = self.sid;
            self.composer
                .update(self.cx, |c, cx| c.set_say(sid, say, cx));
            self.turn_to("Opus");
            self.write("yes");
            self.send();
            let mut meanwhile = Some(meanwhile);
            if early {
                meanwhile.take().unwrap()(self);
            }
            tell.send(()).ok();
            self.cx.run_until_parked();
            if let Some(f) = meanwhile {
                let line = self.holds().1.unwrap();
                assert!(line.contains("not arrive twice"), "{line}");
                f(self);
            }
            self.holds().1
        }

        /// The user goes to the draft of `sid`.
        fn go(&mut self, sid: Sid) {
            let composer = self.composer.clone();
            self.cx.update(|window, cx| {
                composer.update(cx, |c, cx| {
                    c.set_session(Some(sid), cx);
                    let input = c.input.clone().unwrap();
                    c.sync_input(&input, window, cx);
                })
            });
            self.cx.run_until_parked();
        }

        /// The user presses Enter.
        fn send(&mut self) {
            let (sid, composer) = (self.sid, self.composer.clone());
            self.cx.update(|window, cx| {
                composer.update(cx, |c, cx| {
                    let text = c.input.as_ref().unwrap().read(cx).value().to_string();
                    let out = Outgoing {
                        text: text.trim().to_owned(),
                        attachments: Vec::new(),
                        ids: Vec::new(),
                    };
                    c.send_said(sid, text, out, window, cx);
                })
            });
            self.cx.run_until_parked();
        }

        fn poll(&mut self) {
            self.far.borrow_mut().poll();
            self.cx.run_until_parked();
        }

        /// The input and the line under it.
        fn holds(&mut self) -> (String, Option<String>) {
            self.composer.read_with(self.cx, |c, cx| {
                let text = c.input.as_ref().unwrap().read(cx).value().to_string();
                let notice = c.drafts.get(self.sid).and_then(|d| d.line());
                (text, notice)
            })
        }

        /// What the lead got.
        fn got(&self) -> Vec<String> {
            let far = self.far.borrow();
            far.got.iter().map(|(_, text)| text.clone()).collect()
        }
    }

    #[gpui::test]
    fn a_message_that_shows_after_its_error_leaves_nothing_to_press(cx: &mut TestAppContext) {
        let mut r = Rig::new(cx);
        r.far.borrow_mut().mute = true;
        r.write("go on ");
        r.send();
        assert_eq!(r.holds(), ("go on ".into(), Some("no answer".into())));
        r.poll();
        assert_eq!(r.holds(), (String::new(), None));
        assert_eq!(r.got(), ["go on"]);
    }

    #[gpui::test]
    fn a_failed_message_sent_again_as_it_stands_is_one_message(cx: &mut TestAppContext) {
        let mut r = Rig::new(cx);
        r.far.borrow_mut().mute = true;
        r.write("yes");
        r.send();
        r.send();
        r.far.borrow_mut().mute = false;
        r.send();
        assert_eq!(r.holds(), (String::new(), None));
        assert_eq!(r.got(), ["yes"]);
    }

    #[gpui::test]
    fn it_will_not_arrive_twice_is_said_only_while_that_is_so(cx: &mut TestAppContext) {
        let mut r = Rig::new(cx);
        let whole = format!("{UNANSWERED} Send it again as it is: it will not arrive twice.");
        assert_eq!(r.line_after(true, |_| ()), Some(whole.clone()));
        r.write("");
        for early in [true, false] {
            // a letter typed and taken away
            let edits = |r: &mut Rig| {
                r.write("yes!");
                r.write("yes");
            };
            assert_eq!(
                r.line_after(early, edits),
                Some(UNANSWERED.into()),
                "{early}"
            );
            let moves = |r: &mut Rig| r.turn_to("Astra");
            assert_eq!(
                r.line_after(early, moves),
                Some(UNANSWERED.into()),
                "{early}"
            );
            // there and back
            let back = |r: &mut Rig| {
                r.turn_to("Astra");
                r.turn_to("Opus");
            };
            assert_eq!(
                r.line_after(early, back),
                Some(UNANSWERED.into()),
                "{early}"
            );
            let file = |r: &mut Rig| {
                let sid = r.sid;
                r.composer.update(r.cx, |c, _| {
                    let draft = c.drafts.get_mut(sid).unwrap();
                    draft.add(7, "plan.txt", vec![1]).unwrap();
                });
            };
            assert_eq!(
                r.line_after(early, file),
                Some(UNANSWERED.into()),
                "{early}"
            );
            r.composer.update(r.cx, |c, _| {
                c.drafts.get_mut(r.sid).unwrap().remove(7).unwrap();
            });
        }
        // emptied: nothing left to say it of
        let empties = |r: &mut Rig| r.write("");
        assert_eq!(r.line_after(false, empties), None);
    }

    #[gpui::test]
    fn a_look_into_another_chat_does_not_make_it_a_new_message(cx: &mut TestAppContext) {
        let mut r = Rig::new(cx);
        r.far.borrow_mut().mute = true;
        r.write("yes");
        r.send();
        r.go(Sid::new());
        assert_eq!(r.holds().0, "");
        r.go(r.sid);
        assert_eq!(r.holds().0, "yes");
        r.far.borrow_mut().mute = false;
        r.send();
        assert_eq!(r.got(), ["yes"]);
    }

    #[gpui::test]
    fn a_message_that_shows_while_another_chat_is_open_is_gone_on_return(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("femme-say-{}", Sid::new()));
        let mut r = Rig::new(cx);
        r.composer.update(r.cx, |c, _| c.disk = Some(dir.clone()));
        r.far.borrow_mut().mute = true;
        r.write("yes");
        r.send();
        r.go(Sid::new());
        r.poll();
        r.go(r.sid);
        let held = r.holds();
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(held, (String::new(), None));
    }

    #[gpui::test]
    fn the_same_word_to_the_next_question_arrives(cx: &mut TestAppContext) {
        let mut r = Rig::new(cx);
        r.far.borrow_mut().mute = true;
        r.write("yes");
        r.send();
        r.poll();
        r.far.borrow_mut().mute = false;
        r.write("yes");
        r.send();
        assert_eq!(r.got(), ["yes", "yes"]);

        // also when the first one never showed and the box was emptied by hand
        r.poll();
        r.far.borrow_mut().mute = true;
        r.write("ok");
        r.send();
        r.write("");
        r.write("ok");
        r.far.borrow_mut().mute = false;
        r.send();
        assert_eq!(r.got(), ["yes", "yes", "ok", "ok"]);
        assert_eq!(r.holds(), (String::new(), None));
    }

    #[gpui::test]
    fn words_written_since_the_error_stay(cx: &mut TestAppContext) {
        let mut r = Rig::new(cx);
        r.far.borrow_mut().mute = true;
        r.write("go on");
        r.send();
        r.write("go on with the roof");
        r.poll();
        assert_eq!(r.holds(), ("go on with the roof".into(), None));
        r.far.borrow_mut().mute = false;
        r.send();
        assert_eq!(r.got(), ["go on", "go on with the roof"]);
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
