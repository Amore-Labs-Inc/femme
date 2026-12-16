//! `mail`: the user's Gmail inboxes through the daemon (`Req::Google`). The button sits under the
//! team board's in the right strip; the panel grows out of the strip like the board's. A row of
//! pills picks the account (more are added with the same sign-in), a search line takes a Gmail
//! query, a click on a mail opens it, and a form writes a new mail or a reply. The list is asked
//! for again every minute while the panel is open.
//!
//! What it draws is in `mail/view.rs`; the shared chrome and the sign-in in `gpanel.rs`.

mod model;
mod view;

use std::time::Duration;

use femme_proto::rpc::{GoogleOp, GoogleResp, MailAct, MailHead};
use gpui::{AppContext as _, Context, Entity, IntoElement, Render, Subscription, Window};
use gpui_component::input::{InputEvent, InputState, TextareaState};

use super::gpanel::{self, Paned, Shell};
use crate::google::Source;
use crate::ui::Glyph;

/// A mail opened in the panel.
pub(crate) struct Reading {
    /// The account it was read from: a reply goes out from it.
    account: String,
    head: MailHead,
    to: String,
    cc: String,
    /// The text; `None` while it loads.
    text: Option<String>,
}

/// The compose form.
pub(crate) struct Compose {
    /// Who it goes out as.
    account: String,
    /// The mail it answers.
    reply_to: Option<String>,
    sending: bool,
}

/// The inputs, made when the panel first opens (an input needs a `Window`).
struct Inputs {
    search: Entity<InputState>,
    to: Entity<InputState>,
    subject: Entity<InputState>,
    body: Entity<TextareaState>,
}

/// The mail button and its panel.
pub(crate) struct Mail {
    shell: Shell,
    source: Source,
    /// The account shown.
    account: Option<String>,
    /// The accounts the daemon said last: one new among them was just signed in, and is shown.
    known: Vec<String>,
    /// The list and what it was asked with, (account, query).
    mails: Vec<MailHead>,
    listed: Option<(String, String)>,
    next: Option<String>,
    /// The search the list shows.
    query: String,
    loading: bool,
    more_loading: bool,
    reading: Option<Reading>,
    compose: Option<Compose>,
    inputs: Option<Inputs>,
    _subs: Vec<Subscription>,
}

impl Paned for Mail {
    const EVERY: Duration = Duration::from_secs(60);

    fn shell(&mut self) -> &mut Shell {
        &mut self.shell
    }

    fn shell_ref(&self) -> &Shell {
        &self.shell
    }

    fn source(&self) -> &Source {
        &self.source
    }

    fn shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let search = self.ensure_inputs(window, cx).search.clone();
        if self.compose.is_none() && self.reading.is_none() {
            search.update(cx, |input, cx| input.focus(window, cx));
        }
        if !self.shell.accounts().is_empty() {
            self.reload(window, cx);
        }
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_account();
        self.load(window, cx);
    }
}

impl Mail {
    /// A closed panel over `source`.
    pub(crate) fn new(source: Source, cx: &mut Context<Self>) -> Self {
        Mail {
            shell: Shell::new(cx),
            source,
            account: None,
            known: Vec::new(),
            mails: Vec::new(),
            listed: None,
            next: None,
            query: String::new(),
            loading: false,
            more_loading: false,
            reading: None,
            compose: None,
            inputs: None,
            _subs: Vec::new(),
        }
    }

    fn ensure_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> &Inputs {
        if self.inputs.is_none() {
            let search =
                cx.new(|cx| InputState::new(window, cx).placeholder("search (a Gmail query)…"));
            let to = cx.new(|cx| InputState::new(window, cx).placeholder("to"));
            let subject = cx.new(|cx| InputState::new(window, cx).placeholder("subject"));
            let body = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(8, 18)
                    .placeholder("write…")
            });
            self._subs
                .push(cx.subscribe_in(&search, window, Self::on_search));
            self.inputs = Some(Inputs {
                search,
                to,
                subject,
                body,
            });
        }
        self.inputs.as_ref().expect("made above")
    }

    fn on_search(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let InputEvent::PressEnter { .. } = event {
            self.query = input.read(cx).value().trim().to_owned();
            self.reading = None;
            self.load(window, cx);
        }
    }

    /// Keeps the account shown one that is signed in; one just signed in is shown.
    fn sync_account(&mut self) {
        let accounts = self.shell.accounts().to_vec();
        let new = accounts.iter().find(|a| !self.known.contains(a)).cloned();
        let had_some = !self.known.is_empty();
        self.known = accounts.clone();
        match (&self.account, new) {
            (_, Some(new)) if had_some => self.account = Some(new),
            (Some(a), _) if accounts.contains(a) => {}
            _ => self.account = accounts.first().cloned(),
        }
    }

    /// Shows `account`'s mail.
    fn pick(&mut self, account: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.account.as_ref() == Some(&account) {
            return;
        }
        self.account = Some(account);
        self.reading = None;
        self.load(window, cx);
    }

    /// Asks for the first page of the list. A refresh of the same list keeps the pages past it.
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(account) = self.account.clone() else {
            return;
        };
        let key = (account.clone(), self.query.clone());
        if self.listed.as_ref() != Some(&key) {
            self.mails.clear();
            self.next = None;
        }
        self.loading = true;
        let op = GoogleOp::Mails {
            account,
            query: self.query.clone(),
            page: None,
        };
        gpanel::call(self, op, window, cx, move |this, answer, _, _| {
            // An answer for a list no longer shown is dropped.
            if (this.account.clone(), this.query.clone()) != (Some(key.0.clone()), key.1.clone()) {
                return;
            }
            this.loading = false;
            match answer {
                Ok(GoogleResp::Mails { mails, next }) => {
                    let same = this.listed.as_ref() == Some(&key);
                    let more_pages = same && this.mails.len() > mails.len();
                    this.mails = if same {
                        model::merge(&this.mails, mails)
                    } else {
                        mails
                    };
                    if !more_pages {
                        this.next = next;
                    }
                    this.listed = Some(key);
                    this.shell.notice = None;
                }
                Ok(_) => this.shell.notice = Some("the daemon answered something else".into()),
                Err(why) => this.shell.notice = Some(why),
            }
        });
        cx.notify();
    }

    /// The next page.
    fn more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some((account, query)), Some(page)) = (self.listed.clone(), self.next.clone()) else {
            return;
        };
        if self.more_loading {
            return;
        }
        self.more_loading = true;
        let op = GoogleOp::Mails {
            account: account.clone(),
            query: query.clone(),
            page: Some(page),
        };
        gpanel::call(self, op, window, cx, move |this, answer, _, _| {
            this.more_loading = false;
            if this.listed.as_ref() != Some(&(account, query)) {
                return;
            }
            match answer {
                Ok(GoogleResp::Mails { mails, next }) => {
                    for m in mails {
                        if !this.mails.iter().any(|h| h.id == m.id) {
                            this.mails.push(m);
                        }
                    }
                    this.next = next;
                }
                Ok(_) => {}
                Err(why) => this.shell.notice = Some(why),
            }
        });
        cx.notify();
    }

    /// Opens mail `id`, and marks it read.
    fn read(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(account), Some(head)) = (
            self.account.clone(),
            self.mails.iter().find(|m| m.id == id).cloned(),
        ) else {
            return;
        };
        let unread = head.unread;
        self.reading = Some(Reading {
            account: account.clone(),
            head,
            to: String::new(),
            cc: String::new(),
            text: None,
        });
        let op = GoogleOp::Mail {
            account,
            id: id.clone(),
        };
        gpanel::call(self, op, window, cx, move |this, answer, _, _| {
            let Some(r) = this.reading.as_mut().filter(|r| r.head.id == id) else {
                return;
            };
            match answer {
                Ok(GoogleResp::Mail { head, to, cc, text }) => {
                    r.head = MailHead {
                        unread: r.head.unread,
                        starred: r.head.starred,
                        ..head
                    };
                    r.to = to;
                    r.cc = cc;
                    r.text = Some(text);
                }
                Ok(_) => r.text = Some(String::new()),
                Err(why) => {
                    r.text = Some(String::new());
                    this.shell.notice = Some(why);
                }
            }
        });
        if unread {
            self.act(
                self.reading_id().unwrap_or_default(),
                MailAct::Read,
                window,
                cx,
            );
        }
        cx.notify();
    }

    fn reading_id(&self) -> Option<String> {
        self.reading.as_ref().map(|r| r.head.id.clone())
    }

    /// Archives, trashes, stars or marks mail `id`: shown at once, put back by a reload when the
    /// daemon refuses.
    fn act(&mut self, id: String, act: MailAct, window: &mut Window, cx: &mut Context<Self>) {
        let account = match &self.reading {
            Some(r) if r.head.id == id => r.account.clone(),
            _ => match &self.account {
                Some(a) => a.clone(),
                None => return,
            },
        };
        let gone = model::apply(&mut self.mails, &id, act);
        if let Some(r) = self.reading.as_mut().filter(|r| r.head.id == id) {
            model::flag(&mut r.head, act);
        }
        if (gone || matches!(act, MailAct::Archive | MailAct::Trash))
            && self.reading_id().as_ref() == Some(&id)
        {
            self.reading = None;
        }
        let op = GoogleOp::MailAct { account, id, act };
        gpanel::call(self, op, window, cx, |this, answer, window, cx| {
            if let Err(why) = answer {
                this.shell.notice = Some(why);
                this.load(window, cx);
            }
        });
        cx.notify();
    }

    /// Opens the form: a new mail from the account shown, or a reply to the mail open, from the
    /// account it came to.
    fn compose(&mut self, reply: bool, window: &mut Window, cx: &mut Context<Self>) {
        let reply = if reply { self.reading.as_ref() } else { None };
        let (account, reply_to, to, subject) = match reply {
            Some(r) => (
                r.account.clone(),
                Some(r.head.id.clone()),
                model::address(&r.head.from).to_owned(),
                model::reply_subject(&r.head.subject),
            ),
            None => match &self.account {
                Some(a) => (a.clone(), None, String::new(), String::new()),
                None => return,
            },
        };
        let inputs = self.ensure_inputs(window, cx);
        let (to_in, subject_in, body_in) = (
            inputs.to.clone(),
            inputs.subject.clone(),
            inputs.body.clone(),
        );
        to_in.update(cx, |i, cx| i.set_value(to.clone(), window, cx));
        subject_in.update(cx, |i, cx| i.set_value(subject, window, cx));
        body_in.update(cx, |i, cx| i.set_value("", window, cx));
        if to.is_empty() {
            to_in.update(cx, |i, cx| i.focus(window, cx));
        } else {
            body_in.update(cx, |i, cx| i.focus(window, cx));
        }
        self.compose = Some(Compose {
            account,
            reply_to,
            sending: false,
        });
        cx.notify();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(c), Some(inputs)) = (self.compose.as_mut(), self.inputs.as_ref()) else {
            return;
        };
        if c.sending {
            return;
        }
        let to = inputs.to.read(cx).value().trim().to_owned();
        let subject = inputs.subject.read(cx).value().trim().to_owned();
        let body = inputs.body.read(cx).value().to_string();
        if to.is_empty() {
            self.shell.notice = Some("who is it to?".into());
            cx.notify();
            return;
        }
        c.sending = true;
        let op = GoogleOp::Send {
            account: c.account.clone(),
            to,
            subject,
            body,
            reply_to: c.reply_to.clone(),
        };
        gpanel::call(self, op, window, cx, |this, answer, _, _| {
            if let Some(c) = this.compose.as_mut() {
                c.sending = false;
            }
            match answer {
                Ok(_) => {
                    this.compose = None;
                    this.shell.notice = None;
                }
                Err(why) => this.shell.notice = Some(why),
            }
        });
        cx.notify();
    }
}

impl Render for Mail {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let button = gpanel::button(self, "mail", Glyph::Mail, "mail", cx);
        let unread = self.mails.iter().filter(|m| m.unread).count();
        let title = match &self.account {
            Some(_) if unread > 0 => format!("mail · {unread} unread"),
            _ => "mail".to_owned(),
        };
        gpanel::render(
            self,
            "mail",
            button,
            title,
            |this, cx| (Vec::new(), this.body(cx)),
            window,
            cx,
        )
    }
}
