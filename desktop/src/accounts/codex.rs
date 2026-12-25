//! The Codex accounts card's actions: what each button asks the box and what the answer changes. Every
//! account route answers the accounts body, so an answer replaces the account list, as the Claude
//! actions do (see [`super::flow`]). The cap boxes keep their own state: typed by hand, sent after a
//! rest, and filled from the box when it holds other values, as Claude's are.

use gpui::{AppContext as _, Context, Entity, Subscription, Window};
use gpui_component::input::{InputEvent, InputState};

use super::codex_model::{self, CodexAccount, CodexDoc};
use super::flow::CAP_DEBOUNCE;
use super::model;
use super::source::Source;
use super::view::cap_text;
use super::{api, two_digits, AccountsOverlay, CapRow, CapStatus, Load};

/// What a cap box shows as its placeholder: the effective cap, or `default`.
fn placeholder(cap: Option<u8>) -> String {
    cap.map_or_else(|| "default".to_owned(), |c| c.to_string())
}

/// The key a row's placeholders were set for.
fn hint_key(a: &CodexAccount) -> String {
    format!(
        "{}/{}",
        placeholder(a.caps.five_hour),
        placeholder(a.caps.weekly)
    )
}

/// Tells the card when one of Codex account `number`'s cap boxes changes or gets Enter.
fn watch(
    number: u32,
    state: &Entity<InputState>,
    window: &mut Window,
    cx: &mut Context<AccountsOverlay>,
) -> Subscription {
    cx.subscribe_in(
        state,
        window,
        move |t, _, ev: &InputEvent, _, cx| match ev {
            InputEvent::Change => t.codex_cap_edited(number, cx),
            InputEvent::PressEnter { .. } => t.codex_cap_commit(number, cx),
            _ => {}
        },
    )
}

impl AccountsOverlay {
    /// The Codex part of the accounts the card holds; `None` until they are read, and for a daemon
    /// that does not serve Codex accounts.
    pub(super) fn codex_doc(&self) -> Option<&CodexDoc> {
        match &self.accounts {
            Load::Ready(doc) => doc.codex.as_ref(),
            _ => None,
        }
    }

    /// Makes the rows of the Codex accounts the box holds (their cap boxes, filled from the box and
    /// with the effective caps as placeholders), and scrolls to the card when the model providers
    /// section asked for it. Called on every frame the card is open, as [`Self::sync`] is.
    pub(super) fn sync_codex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.todo.scroll_codex) {
            self.codex_anchor.scroll_to(window, cx);
        }
        let Some(accounts) = self.codex_doc().map(|d| d.accounts.clone()) else {
            return;
        };
        for a in accounts {
            let hint = hint_key(&a);
            if !self.codex_rows.contains_key(&a.number) {
                let row = self.codex_row(a.number, &a, window, cx);
                self.codex_rows.insert(a.number, row);
            }
            let Some(row) = self.codex_rows.get_mut(&a.number) else {
                continue;
            };
            if row.hint != hint {
                let (five, week) = (placeholder(a.caps.five_hour), placeholder(a.caps.weekly));
                row.five
                    .update(cx, |s, cx| s.set_placeholder(five, window, cx));
                row.week
                    .update(cx, |s, cx| s.set_placeholder(week, window, cx));
                row.hint = hint;
            }
            // What the box holds fills the boxes, unless the user is in the middle of an edit.
            if row.seen != Some(a.cap_set) && row.debounce.is_none() && !row.saving {
                row.five.update(cx, |s, cx| {
                    s.set_value(cap_text(a.cap_set.five_hour), window, cx)
                });
                row.week.update(cx, |s, cx| {
                    s.set_value(cap_text(a.cap_set.weekly), window, cx)
                });
                row.seen = Some(a.cap_set);
            }
        }
    }

    fn codex_row(
        &self,
        number: u32,
        a: &CodexAccount,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> CapRow {
        let (five_hint, week_hint) = (placeholder(a.caps.five_hour), placeholder(a.caps.weekly));
        let five = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(five_hint)
                .validate(two_digits)
        });
        let week = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(week_hint)
                .validate(two_digits)
        });
        let subs = [
            watch(number, &five, window, cx),
            watch(number, &week, window, cx),
        ];
        CapRow {
            five,
            week,
            seen: None,
            hint: hint_key(a),
            status: CapStatus::Idle,
            debounce: None,
            saving: false,
            _subs: subs,
        }
    }

    /// A cap box changed: its value is sent once the boxes have rested for [`CAP_DEBOUNCE`].
    pub(super) fn codex_cap_edited(&mut self, number: u32, cx: &mut Context<Self>) {
        let Some(row) = self.codex_rows.get_mut(&number) else {
            return;
        };
        row.status = CapStatus::Idle;
        row.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CAP_DEBOUNCE).await;
            this.update(cx, |t, cx| t.codex_cap_commit(number, cx)).ok();
        }));
        cx.notify();
    }

    /// Sends both cap boxes of account `number` (empty is the default) and takes the accounts back. A
    /// value out of range is not sent: the box says so instead.
    pub(super) fn codex_cap_commit(&mut self, number: u32, cx: &mut Context<Self>) {
        let Some(row) = self.codex_rows.get_mut(&number) else {
            return;
        };
        row.debounce = None;
        if row.saving {
            // The last one is still out: the answers could cross.
            self.codex_cap_edited(number, cx);
            return;
        }
        let (five, week) = (row.five.read(cx).value(), row.week.read(cx).value());
        let (five, week) = match codex_model::read_caps(&five, &week) {
            Ok(caps) => caps,
            Err(why) => {
                row.status = CapStatus::Bad(why);
                cx.notify();
                return;
            }
        };
        row.saving = true;
        row.status = CapStatus::Saving;
        cx.notify();
        self.board(
            api::codex_caps(number, five, week),
            cx,
            move |t, body, cx| {
                let stored = body.and_then(|b| model::parse_accounts(&b));
                let status = match stored {
                    Ok(doc) => {
                        t.accounts = Load::Ready(doc);
                        CapStatus::Saved
                    }
                    Err(why) => CapStatus::Bad(why),
                };
                if let Some(row) = t.codex_rows.get_mut(&number) {
                    row.saving = false;
                    row.status = status;
                }
                cx.notify();
            },
        );
    }

    /// `release`: the held Codex account goes back to the rotation.
    pub(super) fn codex_release(&mut self, cx: &mut Context<Self>) {
        if self.begin(cx) {
            self.board(api::codex_release(), cx, |t, body, cx| t.acted(body, cx));
        }
    }

    /// `switch`: the box moves to Codex account `number`.
    pub(super) fn codex_switch(&mut self, number: u32, cx: &mut Context<Self>) {
        if self.begin(cx) {
            self.board(api::codex_switch(number), cx, |t, body, cx| {
                t.acted(body, cx)
            });
        }
    }

    /// `disable` / `enable`: holds the account out of rotation, or puts it back.
    pub(super) fn codex_disable(&mut self, number: u32, disabled: bool, cx: &mut Context<Self>) {
        if self.begin(cx) {
            self.board(api::codex_disable(number, disabled), cx, |t, body, cx| {
                t.acted(body, cx)
            });
        }
    }

    /// The rotation switch: whether the box moves off an account at its caps.
    pub(super) fn codex_rotate(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.begin(cx) {
            self.board(api::codex_rotate(on), cx, |t, body, cx| t.acted(body, cx));
        }
    }

    /// `remove`, first click: asks for a second one, as a key's revoke does.
    pub(super) fn codex_ask_remove(&mut self, number: u32, cx: &mut Context<Self>) {
        self.codex_removing = Some(number);
        cx.notify();
    }

    /// `keep`: takes the question back.
    pub(super) fn codex_keep(&mut self, cx: &mut Context<Self>) {
        self.codex_removing = None;
        cx.notify();
    }

    /// `remove`, second click: the stored account goes (the daemon refuses the one in use).
    pub(super) fn codex_remove(&mut self, number: u32, cx: &mut Context<Self>) {
        self.codex_removing = None;
        if self.begin(cx) {
            self.board(api::codex_remove(number), cx, |t, body, cx| {
                t.acted(body, cx)
            });
        }
    }

    /// `+ add`: starts a device sign-in for Codex and opens its page (a daemon's, not a fixture's).
    /// The card's own reads carry the sign-in's state from then on.
    pub(super) fn codex_login_start(&mut self, cx: &mut Context<Self>) {
        if !self.begin(cx) {
            return;
        }
        self.board(api::codex_login_start(), cx, |t, body, cx| {
            t.acted(body, cx);
            let link = t
                .codex_doc()
                .and_then(|d| d.login.as_ref())
                .map(|l| l.url.clone())
                .filter(|u| !u.is_empty());
            if let Some(url) = link {
                if matches!(t.source, Source::Daemon(_)) {
                    cx.open_url(&url);
                }
            }
        });
    }

    /// `cancel` (while the code waits) or `close` (once the outcome is shown): drops the sign-in.
    pub(super) fn codex_login_close(&mut self, cx: &mut Context<Self>) {
        if self.begin(cx) {
            self.board(api::codex_login_cancel(), cx, |t, body, cx| {
                t.acted(body, cx)
            });
        }
    }
}
