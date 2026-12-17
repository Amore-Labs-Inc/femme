//! The session row's menu, on a right click: `rename`, `fork` (any agent's chat) and `close`. It
//! replaced the `×` every row carried, which was too easy to hit by accident. Close ends the
//! session for real (the daemon stops its holder and the agent with it); rename sets the row's
//! label; fork makes a new headless chat that starts as a copy of this one's conversation, dimmed
//! until there is a conversation to copy.
//!
//! While `femmed local` is connected and the box has an ssh alias, `fork` on a Claude chat asks a
//! second question the way the `+` menu asks for the box: `femme` or `this laptop`. The machine
//! the chat is not on gets the conversation copied to it first (`carry.rs`). The other engines
//! keep their conversations where no file can be carried from: their chats fork on their own
//! machine.

use femme_proto::rpc::Req;
use femme_proto::Sid;
use gpui::{
    deferred, div, px, AnyElement, AppContext as _, Context, Entity, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Styled as _, Subscription, Window,
};
use gpui_component::input::{Input, InputEvent, InputState};

use super::{carry, Sidebar};
use crate::net::BoxId;
use crate::session;
use crate::ui::ctx::{card, Item, WIDTH};
use crate::ui::menu;

/// How wide the menu is while it asks where to fork: its rows are longer than `rename`.
const FORK_WIDTH: gpui::Pixels = px(190.);

/// The menu open on one row.
pub(super) struct Menu {
    pub sid: Sid,
    /// The name box, once `rename` was picked; Enter sends, Esc leaves.
    rename: Option<(Entity<InputState>, Subscription)>,
    /// `fork` was picked and the menu now asks where: `femme` or `this laptop`.
    fork_where: bool,
}

impl Sidebar {
    /// Opens the menu on `sid`'s row (any other closes).
    pub(super) fn open_menu(&mut self, sid: Sid, cx: &mut Context<Self>) {
        self.menu = Some(Menu {
            sid,
            rename: None,
            fork_where: false,
        });
        cx.notify();
    }

    /// Closes the menu; false when none was open.
    pub(super) fn close_menu(&mut self, cx: &mut Context<Self>) -> bool {
        if self.menu.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    /// `rename`: the menu becomes a name box holding the row's title, selected, with the keyboard.
    fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sid) = self.menu.as_ref().map(|m| m.sid) else {
            return;
        };
        let title = self
            .shown
            .rows
            .iter()
            .find(|r| r.sid == sid)
            .map(|r| r.title.clone())
            .unwrap_or_default();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("name"));
        input.update(cx, |input, cx| {
            input.set_value(title.clone(), window, cx);
            input.set_selected_range(0..title.len(), cx);
            input.focus(window, cx);
        });
        let enter = cx.subscribe_in(
            &input,
            window,
            move |this, input, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    let name = input.read(cx).value().trim().to_owned();
                    this.rename(sid, name, cx);
                    this.close_menu(cx);
                }
            },
        );
        if let Some(m) = &mut self.menu {
            m.rename = Some((input, enter));
        }
        cx.notify();
    }

    /// Sets the session's label (an empty name clears it: the row falls back to its folder).
    fn rename(&mut self, sid: Sid, name: String, cx: &mut Context<Self>) {
        let Some(net) = self.net.clone() else { return };
        let label = Some(name).filter(|n| !n.is_empty());
        net.update(cx, |n, cx| n.run(Req::SessionLabel { sid, label }, cx))
            .detach();
    }

    /// The ssh alias a conversation is copied over, when a fork can be made on either machine:
    /// `femmed local` is connected and the box has an alias.
    fn fork_anywhere(&self, cx: &Context<Self>) -> Option<String> {
        let ssh = self.net.as_ref()?.read(cx).ssh.clone()?;
        self.can_create_local().then_some(ssh)
    }

    /// `fork`: asks where when there is a choice (a Claude chat, with both machines there), else
    /// forks on the row's own box.
    fn pick_fork(&mut self, sid: Sid, cx: &mut Context<Self>) {
        let carries = self.shown.rows.iter().any(|r| r.sid == sid && r.claude);
        if !carries || self.fork_anywhere(cx).is_none() {
            self.close_menu(cx);
            let own = self.shown.rows.iter().find(|r| r.sid == sid);
            let on = match own {
                Some(r) if r.local => BoxId::Local,
                _ => BoxId::Remote,
            };
            return self.fork(sid, on, cx);
        }
        if let Some(m) = &mut self.menu {
            m.fork_where = true;
        }
        cx.notify();
    }

    /// A copy of the row's conversation as a new chat on `on`, which becomes the current session.
    /// On the row's own box the daemon copies it, in the row's folder. On the other machine the
    /// conversation is carried there first (the status line says so while it runs: a long chat is
    /// hundreds of MB), into the same folder if that machine has it, else its home. A row with no
    /// conversation yet does nothing.
    fn fork(&mut self, sid: Sid, on: BoxId, cx: &mut Context<Self>) {
        let Some(r) = self.shown.rows.iter().find(|r| r.sid == sid) else {
            return;
        };
        let Some(agent_sid) = r.agent_sid.clone() else {
            return;
        };
        let own = if r.local { BoxId::Local } else { BoxId::Remote };
        if on == own {
            return self.start(on, session::fork_of(&r.cwd, r.kind, &agent_sid), cx);
        }
        if !r.claude {
            return;
        }
        let (Some(net), Some(ssh)) = (self.net.clone(), self.fork_anywhere(cx)) else {
            return;
        };
        if self.creating {
            return;
        }
        self.creating = true;
        let (cwd, title) = (r.cwd.clone(), r.title.clone());
        let to = match on {
            BoxId::Local => "this laptop",
            BoxId::Remote => "femme",
        };
        let waiting = Some(format!("copying the conversation to {to}…"));
        net.update(cx, |n, cx| n.set_starting(waiting, cx));
        cx.notify();
        let carried = cx.background_spawn(async move {
            carry::carry(&ssh, &agent_sid, on, &cwd).map(|d| (d, agent_sid))
        });
        cx.spawn(async move |this, cx| {
            let carried = carried.await;
            this.update(cx, |this, cx| {
                this.creating = false;
                net.update(cx, |n, cx| {
                    n.set_starting(None, cx);
                    if let Err(why) = &carried {
                        n.error = Some(why.clone());
                        cx.notify();
                    }
                });
                if let Ok((run_in, agent_sid)) = carried {
                    this.start(on, session::fork_carried(&run_in, &agent_sid, &title), cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The menu under `sid`'s row, when it is open there: drawn after the list so it lies over
    /// the rows below. A press inside stays inside (the sidebar's own press closes the menu).
    pub(super) fn menu_for(&self, sid: Sid, cx: &Context<Self>) -> Option<AnyElement> {
        let m = self.menu.as_ref().filter(|m| m.sid == sid)?;
        let row = self.shown.rows.iter().find(|r| r.sid == sid);
        let fork = row.filter(|r| r.forks()).map(|r| {
            Item::new(
                "fork",
                cx.listener(move |this, _, _, cx| this.pick_fork(sid, cx)),
            )
            .disabled(r.agent_sid.is_none())
        });
        let fork_on = |label: &'static str, on: BoxId| {
            Item::new(
                label,
                cx.listener(move |this, _, _, cx| {
                    this.close_menu(cx);
                    this.fork(sid, on, cx);
                }),
            )
        };
        let body = match &m.rename {
            // The `+` menu's words for the two machines, the chat's own first.
            _ if m.fork_where => {
                let (femme, laptop) = (
                    fork_on("fork on femme", BoxId::Remote),
                    fork_on("fork on this laptop", BoxId::Local),
                );
                let local = row.is_some_and(|r| r.local);
                card(
                    &format!("sb-fork-{sid}"),
                    FORK_WIDTH,
                    if local {
                        [laptop, femme]
                    } else {
                        [femme, laptop]
                    },
                )
            }
            Some((input, _)) => menu().w(px(200.)).child(
                div()
                    .id("sb-rename")
                    .px(px(4.))
                    .py(px(2.))
                    .child(Input::new(input)),
            ),
            None => card(
                &format!("sb-ctx-{sid}"),
                WIDTH,
                [Item::new(
                    "rename",
                    cx.listener(|this, _, window, cx| this.start_rename(window, cx)),
                )]
                .into_iter()
                .chain(fork)
                .chain([Item::new(
                    "close",
                    cx.listener(move |this, _, _, cx| {
                        this.close_menu(cx);
                        this.close(sid, cx);
                    }),
                )
                .danger()]),
            ),
        };
        Some(
            deferred(
                div()
                    .absolute()
                    .top(px(super::ROW_H - 6.))
                    .left(px(13.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(body),
            )
            .into_any_element(),
        )
    }
}
