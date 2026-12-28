//! A message to an ordinary chat that no answer came to in time, and what a second press does.

use std::sync::Arc;

use femme_client::{Client, Config, RequestError};
use femme_proto::state::{Attention, Item, ItemStatus, Mode, Session};
use gpui::{AppContext as _, TestAppContext, VisualTestContext};
use gpui_component::input::InputEvent;

use super::*;
use crate::net::BoxId;

fn chat(sid: Sid) -> Session {
    Session {
        id: sid,
        handle: "h".into(),
        rev: 1,
        name: None,
        owner: "board".into(),
        agent: Agent::Claude,
        mode: Mode::Headless,
        cwd: "/home/u/work".into(),
        label: None,
        agent_sid: None,
        model: None,
        status: SessionStatus::Idle,
        attention: Attention::None,
        created: 1,
        closed: None,
        permission: None,
        context: None,
        effort: None,
        goal: None,
        bg_tasks: Vec::new(),
        parent: None,
    }
}

pub(super) struct Rig<'a> {
    pub(super) net: Entity<Net>,
    pub(super) composer: Entity<Composer>,
    sid: Sid,
    _rt: tokio::runtime::Runtime,
    pub(super) cx: &'a mut VisualTestContext,
}

impl<'a> Rig<'a> {
    /// A chat on show, over a link that never comes up.
    pub(super) fn new(cx: &'a mut TestAppContext) -> Self {
        cx.update(gpui_component::init);
        let cx = cx.add_empty_window();
        // nobody turns it: no answer comes but the test's
        let mut rt = tokio::runtime::Builder::new_current_thread();
        let rt = rt.enable_all().build().unwrap();
        let client = {
            let _in = rt.enter();
            let device = femme_transport::DeviceIdentity::generate("test");
            Arc::new(Client::start(Config::new(device, ulid::Ulid::generate())))
        };
        let sid = Sid::new();
        let at = rt.handle().clone();
        let (net, composer) = cx.update(|window, cx| {
            let net = cx.new(|cx| Net::new(client, None, at, String::new(), cx));
            net.update(cx, |net, _| net.model.sessions.insert(sid, chat(sid)));
            let composer = cx.new(|cx| Composer::new(Some(net.clone()), cx));
            composer.update(cx, |c, cx| {
                c.disk = None;
                c.set_session(Some(sid), cx);
                // as the first drawing does
                let input = c.ensure_input(window, cx);
                c.sync_input(&input, window, cx);
            });
            (net, composer)
        });
        cx.run_until_parked();
        Rig {
            net,
            composer,
            sid,
            _rt: rt,
            cx,
        }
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

    /// The user presses Enter; the id the message goes under.
    fn send(&mut self, how: PromptHow) -> OpId {
        let composer = self.composer.clone();
        self.cx
            .update(|window, cx| composer.update(cx, |c, cx| c.send(how, window, cx)));
        self.cx.run_until_parked();
        self.went().shown
    }

    /// What went out last.
    fn went(&mut self) -> Pending {
        let went = |c: &Composer| c.went.last().expect("a message on its way").clone();
        self.composer.read_with(self.cx, |c, _| went(c))
    }

    /// The faded messages under the chat.
    fn faded(&mut self) -> usize {
        let sid = self.sid;
        let shown = |net: &Net| net.model.outbox.shown(sid, Instant::now()).count();
        self.net.read_with(self.cx, |net, _| shown(net))
    }

    /// The answer to what went out last.
    fn answer(&mut self, result: Result<Resp, String>) {
        let (pending, composer) = (self.went(), self.composer.clone());
        self.cx.update(|window, cx| {
            composer.update(cx, |c, cx| c.prompt_answered(pending, result, window, cx))
        });
        self.cx.run_until_parked();
    }

    fn times_out(&mut self) {
        self.answer(Err(RequestError::Timeout.to_string()));
    }

    /// The message under `op` is in the chat; a long one's row has the start of its words alone.
    fn shows(&mut self, op: OpId, text: &str) {
        let long = text.len() > 4096;
        let body = serde_json::json!({ "text": text, "op": op.to_string() });
        let row = Row::Item(Item {
            sid: self.sid,
            item_id: op.to_string(),
            seq: 1,
            rev: 1,
            kind: ItemKind::UserMessage,
            status: ItemStatus::Pending,
            preview: text.chars().take(512).collect(),
            body: (!long).then(|| body.to_string()),
            blob_hash: long.then_some([7; 32]),
            parent: None,
            ts: 1_000,
        });
        let ev = Event::Changes {
            scope: Scope::Session(self.sid),
            rev: 1,
            rows: vec![row],
        };
        self.net.update(self.cx, |net, cx| {
            net.model.apply(&ev);
            cx.emit(ClientEvent(ev, BoxId::Remote));
        });
        self.cx.run_until_parked();
    }

    /// The input and the line under it.
    fn holds(&mut self) -> (String, Option<String>) {
        self.composer.read_with(self.cx, |c, cx| {
            let text = c.input.as_ref().unwrap().read(cx).value().to_string();
            (text, c.drafts.get(self.sid).and_then(|d| d.line()))
        })
    }
}

#[gpui::test]
fn an_unanswered_message_sent_again_as_it_stands_is_one_message(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.write("yes");
    let first = r.send(PromptHow::Queue);
    r.times_out();
    let line = format!("{UNANSWERED} Send it again as it is: it will not arrive twice.");
    assert_eq!(r.holds(), ("yes".into(), Some(line.clone())));
    // it did arrive and the chat works: Enter would steer now, which is another request
    assert_eq!(r.send(PromptHow::Steer), first);
    r.times_out();
    assert_eq!(r.holds(), ("yes".into(), Some(line)));
    let queued = |r: &Req| matches!(r, Req::Prompt { how, .. } if *how == PromptHow::Queue);
    assert!(r.went().req.is_some_and(|req| queued(&req)));
    assert_eq!(r.send(PromptHow::Queue), first);
    r.answer(Ok(Resp::Ok));
    assert_eq!(r.holds(), (String::new(), None));
    assert_eq!(r.faded(), 0, "it is in the chat already");
    // the same word to the next question
    r.write("yes");
    assert_ne!(r.send(PromptHow::Queue), first);
}

#[gpui::test]
fn changed_words_or_files_are_a_new_message(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.write("yes");
    let first = r.send(PromptHow::Queue);
    r.times_out();
    // there and back: somebody wrote it anew
    r.write("yes!");
    r.write("yes");
    assert_eq!(r.holds().1, Some(UNANSWERED.into()));
    let second = r.send(PromptHow::Queue);
    assert_ne!(second, first);
    r.times_out();
    let sid = r.sid;
    r.composer.update(r.cx, |c, _| {
        let draft = c.drafts.get_mut(sid).unwrap();
        draft.add(7, "plan.txt", vec![1]).unwrap();
        assert!(draft.uploaded(7, [1; 32]));
    });
    assert_eq!(r.holds().1, Some(UNANSWERED.into()));
    assert_ne!(r.send(PromptHow::Queue), second);
}

#[gpui::test]
fn a_refused_message_is_a_new_one_next_time(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.write("yes");
    let first = r.send(PromptHow::Queue);
    r.answer(Err("this chat is closed".into()));
    assert_eq!(r.holds().1, Some("this chat is closed".into()));
    // the daemon would give the same refusal to the same id
    assert_ne!(r.send(PromptHow::Queue), first);
}

#[gpui::test]
fn a_message_that_is_in_the_chat_leaves_nothing_to_press(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    // only its answer got lost
    r.write("yes");
    let first = r.send(PromptHow::Queue);
    r.shows(first, "yes");
    r.times_out();
    assert_eq!(r.holds(), (String::new(), None));
    // it comes late
    r.write("ok");
    let second = r.send(PromptHow::Queue);
    r.times_out();
    r.shows(OpId::new(), "ok");
    assert_eq!(r.holds().0, "ok", "another device's");
    r.shows(second, "ok");
    assert_eq!(r.holds(), (String::new(), None));
    // it comes when the user writes something else by now
    r.write("go on");
    let third = r.send(PromptHow::Queue);
    r.times_out();
    r.write("go on with the roof");
    r.shows(third, "go on");
    assert_eq!(r.holds(), ("go on with the roof".into(), None));
}

#[gpui::test]
fn a_message_taken_back_is_a_new_one(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.write("yes");
    let first = r.send(PromptHow::Queue);
    r.times_out();
    // Esc takes back what the chat shows
    r.shows(first, "yes");
    assert_eq!(r.holds(), (String::new(), None));
    let (sid, composer) = (r.sid, r.composer.clone());
    r.cx.update(|window, cx| composer.update(cx, |c, cx| c.take_back(sid, "yes", window, cx)));
    assert_eq!(r.holds(), ("yes".into(), None));
    assert_ne!(r.send(PromptHow::Queue), first);
}

/// A long message's row does not say which one it is: another that starts the same empties no box.
#[gpui::test]
fn a_long_message_is_not_taken_for_another_that_starts_the_same(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    let long = "and so on. ".repeat(600);
    let mended = format!("{long}and so forth.");
    for early in [true, false] {
        r.write(&mended);
        let op = r.send(PromptHow::Queue);
        if early {
            r.shows(OpId::new(), &long);
            assert_eq!(r.faded(), 0);
        }
        r.times_out();
        if !early {
            r.shows(OpId::new(), &long);
        }
        assert_eq!(r.holds().0, mended, "{early}");
        assert!(r.holds().1.unwrap().contains("not arrive twice"));
        // the daemon says what became of it
        assert_eq!(r.send(PromptHow::Queue), op);
        r.answer(Ok(Resp::Ok));
        assert_eq!(r.holds(), (String::new(), None));
        assert_eq!(r.faded(), 0);
    }
}

#[gpui::test]
fn after_a_day_the_daemon_does_not_know_it_again(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.write("yes");
    let first = r.send(PromptHow::Queue);
    r.times_out();
    let sid = r.sid;
    r.composer.update(r.cx, |c, _| {
        let lost = c.drafts.get_mut(sid).unwrap().lost.as_mut().unwrap();
        lost.at -= draft::KNOWN;
    });
    assert_eq!(r.holds().1, Some(UNANSWERED.into()));
    assert_ne!(r.send(PromptHow::Queue), first);
}

/// The daemon counts its day from the first try, so a second one that gets no answer either does
/// not make the promise last longer.
#[gpui::test]
fn a_second_try_does_not_make_the_day_longer(cx: &mut TestAppContext) {
    let mut r = Rig::new(cx);
    r.write("yes");
    let first = r.send(PromptHow::Queue);
    r.times_out();
    let sid = r.sid;
    let half = draft::KNOWN / 2 + std::time::Duration::from_secs(1);
    let older = |r: &mut Rig| {
        r.composer.update(r.cx, |c, _| {
            let lost = c.drafts.get_mut(sid).unwrap().lost.as_mut().unwrap();
            lost.at -= half;
        });
    };
    older(&mut r);
    assert_eq!(r.send(PromptHow::Queue), first);
    r.times_out();
    assert_ne!(r.holds().1, Some(UNANSWERED.into()), "still the same one");
    older(&mut r);
    assert_eq!(r.holds().1, Some(UNANSWERED.into()));
    assert_ne!(r.send(PromptHow::Queue), first);
}
