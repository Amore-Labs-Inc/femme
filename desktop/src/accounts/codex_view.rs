//! The Codex accounts card, drawn like the Claude one: numbered rows with the active mark, dimmed
//! disabled ones, 5 h and 7 d bars, the two caps (`rotate at`), and the buttons (switch, disable,
//! remove), then `+ add` with the device sign-in's link and code, and the rotation switch. The
//! buttons call back into [`super::codex`]; the card itself only reads the overlay.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, Context, Div, FontWeight, InteractiveElement as _, ParentElement as _, Stateful,
    StatefulInteractiveElement as _, Styled as _,
};

use super::codex_model::{CodexAccount, CodexLogin, LoginState};
use super::view::{active_bar, bar_row, cap_boxes, hold_row, small};
use super::{AccountsOverlay, Load};
use crate::theme::{bad, ink, muted, pause, work, FONT_MONO};
use crate::ui::{card, dot, meta, ruled, st};

impl AccountsOverlay {
    /// The Codex card: its header (`+ add`, the rotation switch), the sign-in in progress, and a row
    /// per account. Not there until the accounts are read, nor for a daemon without Codex accounts.
    pub(super) fn codex_card(&self, now: i64, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let doc = self.codex_doc()?;
        let waiting = doc
            .login
            .as_ref()
            .is_some_and(|l| l.state == LoginState::Waiting);
        let rows = if doc.accounts.is_empty() {
            div().child(meta("no Codex accounts yet: + add"))
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .children(doc.accounts.iter().map(|a| self.codex_account(a, now, cx)))
        };
        Some(
            card()
                .id("codex-card")
                .flex()
                .flex_col()
                .gap(px(6.))
                .anchor_scroll(Some(self.codex_anchor.clone()))
                .child(self.codex_header(doc.rotate, waiting, cx))
                .children(doc.login.as_ref().map(|l| self.codex_login(l, cx)))
                .child(rows),
        )
    }

    /// `Codex accounts  ·  rotate at caps  [+ add]`: the title, the rotation switch, the add button.
    fn codex_header(&self, rotate: bool, waiting: bool, cx: &mut Context<Self>) -> Div {
        let check = ruled(
            div()
                .flex_none()
                .size(px(12.))
                .when(rotate, |d| d.bg(ink())),
        );
        let off = self.busy || waiting;
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(div().text_size(px(16.)).child("Codex accounts"))
            .child(meta("ChatGPT accounts for Codex chats"))
            .child(
                div()
                    .id("codex-rotate")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .child(check)
                    .child("move off an account at its caps")
                    .on_click(cx.listener(move |t, _, _, cx| t.codex_rotate(!rotate, cx))),
            )
            .child(
                div()
                    .ml_auto()
                    .child(small("codex-add", "+ add", off).on_click(cx.listener(
                        move |t, _, _, cx| {
                            if !off {
                                t.codex_login_start(cx);
                            }
                        },
                    ))),
            )
    }

    /// One account: its title line with the tags and `switch`, a bar per window, the note, the red
    /// line for a sign-in that does not work, the two caps, and `disable` and `remove`.
    fn codex_account(&self, a: &CodexAccount, now: i64, cx: &mut Context<Self>) -> Div {
        let n = a.number;
        let hold = match &self.accounts {
            Load::Ready(doc) => doc.codex.as_ref().and_then(|c| c.hold.as_ref()),
            _ => None,
        }
        .and_then(|h| h.line(n, now, super::clock::local_offset(now)));
        let hold = hold_row(hold, a.active, |stands| {
            if stands {
                small(("codex-release", n), "release", self.busy)
                    .on_click(cx.listener(|t, _, _, cx| t.codex_release(cx)))
            } else {
                small(("codex-hold", n), "hold 2 h", self.busy)
                    .on_click(cx.listener(move |t, _, _, cx| t.codex_switch(n, cx)))
            }
        });
        let switch = a.can_switch().then(|| {
            small(("codex-switch", n), "switch", self.busy)
                .on_click(cx.listener(move |t, _, _, cx| t.codex_switch(n, cx)))
        });
        let head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(format!("{n} · {}", a.title()))
            .when(a.active, |d| d.child(st("active", work())))
            .when(a.disabled, |d| d.child(st("disabled", muted())))
            .when(a.limited, |d| d.child(st("limited", pause())))
            .children(a.plan.as_ref().map(|p| st(p.clone(), ink())))
            .children(switch.map(|s| div().ml_auto().child(s)));
        let bars = a.bars().into_iter().map(|(label, usage)| {
            let cap = match label {
                "5h" => a.caps.five_hour,
                "7d" => a.caps.weekly,
                _ => None,
            };
            bar_row(label, usage, now, cap)
        });
        let problem = a.sign_in_problem().map(|why| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(dot(bad()))
                .child(meta(why).text_color(bad()))
        });
        card()
            .relative()
            .flex()
            .flex_col()
            .gap(px(6.))
            .text_size(px(16.))
            .when(a.active, |d| d.pl(px(16.)).child(active_bar()))
            .when(a.dimmed(), |d| d.opacity(0.6))
            .child(head)
            .children(hold)
            .children(bars)
            .children(a.note(now).map(meta))
            .children(problem)
            .children(self.codex_caps_row(n))
            .child(self.codex_actions(a, cx))
    }

    /// `rotate at  5h [__] %  7d [__] %`, the boxes of account `n`.
    fn codex_caps_row(&self, n: u32) -> Option<Div> {
        self.codex_rows.get(&n).map(cap_boxes)
    }

    /// `disable` or `enable`, and `remove`, which asks first and says what happens to the box.
    fn codex_actions(&self, a: &CodexAccount, cx: &mut Context<Self>) -> Div {
        let n = a.number;
        let disabled = a.disabled;
        let toggle = small(
            ("codex-disable", n),
            if disabled { "enable" } else { "disable" },
            self.busy,
        )
        .on_click(cx.listener(move |t, _, _, cx| t.codex_disable(n, !disabled, cx)));
        let row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(toggle);
        if self.codex_removing == Some(n) {
            let others = match &self.accounts {
                Load::Ready(doc) => doc.codex.as_ref().is_some_and(|c| c.accounts.len() > 1),
                _ => true,
            };
            return row
                .child(meta(a.removing(others)))
                .child(
                    small(("codex-remove-yes", n), "remove", self.busy)
                        .on_click(cx.listener(move |t, _, _, cx| t.codex_remove(n, cx))),
                )
                .child(
                    small(("codex-remove-no", n), "keep", false)
                        .on_click(cx.listener(|t, _, _, cx| t.codex_keep(cx))),
                );
        }
        row.child(
            small(("codex-remove", n), "remove", self.busy)
                .on_click(cx.listener(move |t, _, _, cx| t.codex_ask_remove(n, cx))),
        )
    }

    /// The sign-in in progress: `1. Sign in with the Codex account` (the link), `2. enter the code`
    /// with the one-time code, and `cancel`; once it has ended, its outcome and `close`.
    fn codex_login(&self, l: &CodexLogin, cx: &mut Context<Self>) -> Div {
        let line = div().flex().flex_wrap().items_center().gap(px(6.));
        match l.state {
            LoginState::Waiting => {
                let url = l.url.clone();
                let link = div()
                    .id("codex-login-link")
                    .underline()
                    .cursor_pointer()
                    .child("1. Sign in with the Codex account")
                    .when(!url.is_empty(), |d| {
                        d.on_click(move |_, _, cx| cx.open_url(&url))
                    });
                let code = match &l.code {
                    Some(code) => div()
                        .font_family(FONT_MONO)
                        .font_weight(FontWeight::BOLD)
                        .child(code.clone()),
                    None => meta("the code is on its way"),
                };
                card().flex().flex_col().gap(px(8.)).child(
                    line.child(link)
                        .child("2. enter the code")
                        .child(code)
                        .child(
                            div().ml_auto().child(
                                small("codex-login-x", "cancel", self.busy)
                                    .on_click(cx.listener(|t, _, _, cx| t.codex_login_close(cx))),
                            ),
                        ),
                )
            }
            LoginState::Done | LoginState::Failed => {
                let failed = l.state == LoginState::Failed;
                let said = if l.message.is_empty() {
                    if failed {
                        "the sign-in failed"
                    } else {
                        "the account is stored"
                    }
                } else {
                    l.message.as_str()
                };
                card().flex().flex_col().gap(px(8.)).child(
                    line.child(
                        meta(said)
                            .when(failed, |m| m.text_color(bad()))
                            .when(!failed, |m| m.text_color(work())),
                    )
                    .child(
                        div().ml_auto().child(
                            small("codex-login-close", "close", self.busy)
                                .on_click(cx.listener(|t, _, _, cx| t.codex_login_close(cx))),
                        ),
                    ),
                )
            }
        }
    }
}
