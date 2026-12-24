//! A Claude chat's MCP servers. `claude -p` has no `/mcp`, so a connector whose sign-in lapsed
//! could not be fixed from a chat. Two places offer it: the row the daemon puts under a failed call
//! or Claude's reply (an `Event` whose body names the server in `sign_in`), and the panel `/mcp`
//! opens above the composer with every server. Both walk the same steps: Sign in opens the
//! claude.ai page that authorizes the connector (`Req::McpSignIn`), Reconnect has the chat's
//! `claude` connect again (`Req::McpReconnect`) and says whether it worked.
//!
//! The steps are pure and tested here; the gpui part only draws them and sends the requests.

use std::collections::HashMap;

use femme_proto::rpc::{Req, Resp};
use femme_proto::state::McpServer;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, AnyElement, Context, Div, ElementId, InteractiveElement as _, ParentElement as _,
    Rgba, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
};

use super::live::Transcript;
use super::rows::column;
use super::select::{Sel, Selectable};
use crate::theme::{accent_soft, bad, ink, muted, panel, paper, FONT_MONO};
use crate::ui::ruled;

/// The most the `/mcp` panel grows before it scrolls.
const PANEL_H: f32 = 470.;

/// Where the sign-in of one server stands, in this view of the chat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Step {
    /// Nothing done yet.
    #[default]
    Idle,
    /// The link was asked for.
    Linking,
    /// The claude.ai page was opened: authorize there, then reconnect.
    Linked,
    /// Not a claude.ai connector: the command to run in a terminal.
    Manual(String),
    /// The reconnect was asked for.
    Reconnecting,
    /// The reconnect worked.
    Connected,
    /// The reconnect was done and the server still needs sign-in.
    Still,
    /// A request failed, or the reconnect left the server in another state: why.
    Failed(String),
}

/// What a button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// `Req::McpSignIn`, then the page opens.
    SignIn,
    /// `Req::McpReconnect`.
    Reconnect,
    /// `Req::McpRestart`: the chat's `claude` starts again and reads its connectors anew.
    Restart,
}

impl Act {
    fn label(self) -> &'static str {
        match self {
            Act::SignIn => "Sign in",
            Act::Reconnect => "Reconnect",
            Act::Restart => "Restart chat",
        }
    }
}

/// The line of a server that needed sign-in, and whether it is good news (drawn in the normal
/// colour rather than muted).
pub fn line(server: &str, step: &Step) -> (String, bool) {
    let needs = format!("{server} needs sign-in");
    match step {
        Step::Idle => (needs, false),
        Step::Linking => (format!("{needs} · getting the link…"), false),
        Step::Linked => (
            format!("{needs} · claude.ai opened in the browser: authorize it there"),
            false,
        ),
        Step::Manual(cmd) => (format!("{needs} · in a terminal run: {cmd}"), false),
        Step::Reconnecting => (format!("{needs} · reconnecting…"), false),
        Step::Connected => (format!("{server} connected"), true),
        Step::Still => (format!("{server} still needs sign-in"), false),
        Step::Failed(why) => (format!("{needs} · {why}"), false),
    }
}

/// The buttons next to that line.
pub fn acts(step: &Step) -> &'static [Act] {
    match step {
        Step::Idle => &[Act::SignIn],
        Step::Linked | Step::Manual(_) => &[Act::Reconnect],
        Step::Linking | Step::Reconnecting | Step::Connected => &[],
        // the fallback: a new process always reads the connectors again
        Step::Still => &[Act::SignIn, Act::Reconnect, Act::Restart],
        Step::Failed(_) => &[Act::SignIn, Act::Reconnect],
    }
}

/// The step a reconnect of `server` ends in, given the list after it.
pub fn reconnected(server: &str, servers: &[McpServer]) -> Step {
    match servers.iter().find(|s| s.name == server) {
        Some(s) if s.status == "connected" => Step::Connected,
        Some(s) if s.status == "needs-auth" => Step::Still,
        Some(s) => Step::Failed(format!("now {}", s.status)),
        None => Step::Failed("claude has no such server".into()),
    }
}

/// The panel's rows: connected servers first, then the ones the chat wanted that need sign-in,
/// the failed, the rest, and last (`true`: dimmed) the connectors that need sign-in and that this
/// chat never tried to use. By name within each.
pub fn ordered(servers: &[McpServer]) -> Vec<(&McpServer, bool)> {
    let rank = |s: &McpServer| match (s.status.as_str(), s.wanted) {
        ("connected", _) => 0,
        ("needs-auth", true) => 1,
        ("failed", _) => 2,
        ("needs-auth", false) => 4,
        _ => 3,
    };
    let mut rows: Vec<&McpServer> = servers.iter().collect();
    rows.sort_by(|a, b| (rank(a), &a.name).cmp(&(rank(b), &b.name)));
    rows.into_iter().map(|s| (s, rank(s) == 4)).collect()
}

/// A panel row's text and buttons.
pub fn panel_row(s: &McpServer, step: &Step) -> (String, &'static [Act]) {
    let busy = *step == Step::Reconnecting;
    match s.status.as_str() {
        "connected" => (format!("✓ {}", s.name), &[]),
        "needs-auth" => (format!("! {}", line(&s.name, step).0), acts(step)),
        "failed" if busy => (format!("✗ {} · reconnecting…", s.name), &[]),
        "failed" => (format!("✗ {} failed", s.name), &[Act::Reconnect]),
        "pending" => (format!("… {} connecting", s.name), &[]),
        other => (format!("– {} {other}", s.name), &[]),
    }
}

/// The MCP state of the chat on show.
#[derive(Default)]
pub struct Mcp {
    /// Where each server's sign-in stands; a server not in here is [`Step::Idle`].
    steps: HashMap<String, Step>,
    /// The `/mcp` panel is on show.
    open: bool,
    /// Its servers once the daemon answered, or why it could not.
    list: Option<Result<Vec<McpServer>, String>>,
}

impl Mcp {
    fn step(&self, server: &str) -> Step {
        self.steps.get(server).cloned().unwrap_or_default()
    }
}

/// The server an `Event` says needs sign-in (its body's `sign_in`), when it is such a row.
pub(super) fn sign_in_of(item: &femme_proto::state::Item) -> Option<String> {
    let b: serde_json::Value = serde_json::from_str(item.body.as_deref()?).ok()?;
    b.get("sign_in")?.as_str().map(str::to_owned)
}

/// A small button of a row.
pub(super) fn act_button(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    ruled(
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .h(px(18.))
            .px(px(6.))
            .bg(paper())
            .text_color(ink())
            .cursor_pointer()
            .hover(|s| s.bg(accent_soft()))
            .child(label),
    )
}

impl Transcript {
    /// Forgets the MCP state: another session is on show.
    pub(super) fn mcp_reset(&mut self) {
        self.mcp = Mcp::default();
    }

    fn mcp_step(&mut self, server: &str, step: Step, cx: &mut Context<Self>) {
        self.mcp.steps.insert(server.to_owned(), step);
        cx.notify();
    }

    /// `/mcp`: shows the chat's servers above the composer, or hides them again.
    pub fn mcp_toggle(&mut self, cx: &mut Context<Self>) {
        self.mcp.open = !self.mcp.open;
        if self.mcp.open {
            self.mcp.list = None;
            self.mcp_list(cx);
        }
        cx.notify();
    }

    /// Asks the daemon for the servers as the chat's `claude` has them now.
    fn mcp_list(&mut self, cx: &mut Context<Self>) {
        let Some(sid) = self.items.sid() else {
            return;
        };
        self.request(Req::McpStatus { sid }, cx, |this, res, cx| {
            this.mcp.list = Some(match res {
                Ok(Resp::Mcp { servers }) => Ok(servers),
                Ok(_) => return,
                Err(e) => Err(e.to_string()),
            });
            cx.notify();
        });
    }

    fn mcp_act(&mut self, server: String, act: Act, cx: &mut Context<Self>) {
        let Some(sid) = self.items.sid() else {
            return;
        };
        match act {
            Act::SignIn => {
                self.mcp_step(&server, Step::Linking, cx);
                let req = Req::McpSignIn {
                    sid,
                    server: server.clone(),
                };
                self.request(req, cx, move |this, res, cx| {
                    let step = match res {
                        Ok(Resp::McpSignIn { url: Some(url), .. }) => {
                            cx.open_url(&url);
                            Step::Linked
                        }
                        Ok(Resp::McpSignIn {
                            command: Some(cmd), ..
                        }) => Step::Manual(cmd),
                        Ok(_) => Step::Failed("the daemon gave no link".into()),
                        Err(e) => Step::Failed(e.to_string()),
                    };
                    this.mcp_step(&server, step, cx);
                });
            }
            Act::Reconnect => {
                self.mcp_step(&server, Step::Reconnecting, cx);
                let req = Req::McpReconnect {
                    sid,
                    server: server.clone(),
                };
                self.request(req, cx, move |this, res, cx| {
                    let step = match res {
                        Ok(Resp::Mcp { servers }) => {
                            let step = reconnected(&server, &servers);
                            if this.mcp.open {
                                this.mcp.list = Some(Ok(servers));
                            }
                            step
                        }
                        Ok(_) => return,
                        Err(e) => Step::Failed(e.to_string()),
                    };
                    this.mcp_step(&server, step, cx);
                });
            }
            Act::Restart => {
                self.request(Req::McpRestart { sid }, cx, move |this, res, cx| {
                    match res {
                        // the new process reads the connectors by itself: Reconnect then says
                        Ok(_) => this.mcp_step(&server, Step::Linked, cx),
                        Err(e) => {
                            this.note = Some(format!("not restarted: {e}"));
                            cx.notify();
                        }
                    }
                });
            }
        }
    }

    /// The buttons of `server`'s row; `at` tells the rows of one server apart.
    fn mcp_buttons(
        &self,
        at: usize,
        server: &str,
        acts: &'static [Act],
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let buttons = acts.iter().enumerate().map(|(i, act)| {
            let (server, act) = (server.to_owned(), *act);
            let id = SharedString::from(format!("mcp-{at}-{i}"));
            act_button(id, act.label()).on_click(cx.listener(move |this, _, _, cx| {
                this.mcp_act(server.clone(), act, cx);
            }))
        });
        buttons.collect()
    }

    /// The row that says a server the chat wanted needs sign-in: `<server> needs sign-in [Sign in]`,
    /// then `[Reconnect]`, then `<server> connected` or `<server> still needs sign-in`.
    pub(super) fn mcp_row(
        &self,
        seq: u64,
        server: &str,
        sel: &Sel,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let step = self.mcp.step(server);
        let (text, good) = line(server, &step);
        column(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(8.))
                .font_family(FONT_MONO)
                .text_size(px(12.))
                .text_color(if good { ink() } else { muted() })
                .child(Selectable::new(sel.slot(), text))
                .children(self.mcp_buttons(seq as usize, server, acts(&step), cx)),
        )
    }

    /// The `/mcp` panel above the composer: every server of the chat with its state and what can
    /// be done about it. `None` while it is closed.
    pub(super) fn mcp_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.mcp.open {
            return None;
        }
        let head = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(24.))
            .px(px(6.))
            .child("MCP servers")
            .child(
                div()
                    .id("mcp-close")
                    .px(px(4.))
                    .cursor_pointer()
                    .text_color(ink())
                    .hover(|s| s.bg(panel()).text_color(bad()))
                    .on_click(cx.listener(|this, _, _, cx| this.mcp_toggle(cx)))
                    .child("✕"),
            );
        let row = |text: String| div().px(px(12.)).py(px(3.)).child(text);
        let rows: Vec<Div> = match &self.mcp.list {
            None => vec![row("asking claude…".into())],
            Some(Err(why)) => vec![row(format!("no list: {why}")).text_color(bad())],
            Some(Ok(servers)) if servers.is_empty() => vec![row("no MCP servers".into())],
            Some(Ok(servers)) => ordered(servers)
                .into_iter()
                .enumerate()
                .map(|(ix, (s, dim))| {
                    let (text, acts) = panel_row(s, &self.mcp.step(&s.name));
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .min_h(px(20.))
                        .px(px(12.))
                        .text_color(if dim { muted() } else { ink() })
                        .when(dim, |d| d.opacity(0.6))
                        .child(div().min_w_0().truncate().child(text))
                        // far from any transcript row's `seq`
                        .children(self.mcp_buttons(1_000_000 + ix, &s.name, acts, cx))
                })
                .collect(),
        };
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(Rgba { a: 0.16, ..ink() })
                .bg(paper())
                .font_family(FONT_MONO)
                .text_size(px(11.))
                .text_color(muted())
                .child(head)
                .child(
                    div()
                        .id("mcp-rows")
                        .flex()
                        .flex_col()
                        .max_h(px(PANEL_H))
                        .pb(px(6.))
                        .overflow_y_scroll()
                        .children(rows),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str, status: &str, wanted: bool) -> McpServer {
        McpServer {
            name: name.into(),
            status: status.into(),
            wanted,
        }
    }

    #[test]
    fn the_steps_read_as_the_notice_says() {
        let s = "claude.ai Notion";
        assert_eq!(
            line(s, &Step::Idle),
            ("claude.ai Notion needs sign-in".into(), false)
        );
        assert_eq!(acts(&Step::Idle), [Act::SignIn]);
        // the link is open: the button is Reconnect
        assert_eq!(acts(&Step::Linked), [Act::Reconnect]);
        assert!(line(s, &Step::Linked)
            .0
            .starts_with("claude.ai Notion needs sign-in"));
        assert_eq!(
            line(s, &Step::Connected),
            ("claude.ai Notion connected".into(), true)
        );
        assert!(acts(&Step::Connected).is_empty());
        assert_eq!(
            line(s, &Step::Still),
            ("claude.ai Notion still needs sign-in".into(), false)
        );
        // still not in: the restart is offered too
        assert!(acts(&Step::Still).contains(&Act::Restart));
        assert_eq!(
            line(
                "context7",
                &Step::Manual("claude mcp login context7".into())
            )
            .0,
            "context7 needs sign-in · in a terminal run: claude mcp login context7"
        );
        // nothing to press while a request is out
        assert!(acts(&Step::Linking).is_empty() && acts(&Step::Reconnecting).is_empty());
    }

    #[test]
    fn a_reconnect_ends_as_the_list_says() {
        let list = [
            server("a", "connected", true),
            server("b", "needs-auth", true),
            server("c", "failed", false),
        ];
        assert_eq!(reconnected("a", &list), Step::Connected);
        assert_eq!(reconnected("b", &list), Step::Still);
        assert_eq!(reconnected("c", &list), Step::Failed("now failed".into()));
        assert!(matches!(reconnected("d", &list), Step::Failed(_)));
    }

    #[test]
    fn the_panel_puts_unused_connectors_last_and_dims_them() {
        let list = [
            server("claude.ai Slack", "needs-auth", false),
            server("claude.ai Notion", "needs-auth", true),
            server("plugin:x:y", "failed", false),
            server("claude.ai Google Drive", "connected", false),
            server("claude.ai Asana", "needs-auth", false),
            server("slow", "pending", false),
            server("claude.ai Gmail", "connected", false),
        ];
        let rows: Vec<(&str, bool)> = ordered(&list)
            .into_iter()
            .map(|(s, dim)| (s.name.as_str(), dim))
            .collect();
        assert_eq!(
            rows,
            [
                ("claude.ai Gmail", false),
                ("claude.ai Google Drive", false),
                ("claude.ai Notion", false),
                ("plugin:x:y", false),
                ("slow", false),
                ("claude.ai Asana", true),
                ("claude.ai Slack", true),
            ]
        );
    }

    #[test]
    fn a_panel_row_offers_what_its_state_allows() {
        let idle = Step::Idle;
        assert_eq!(
            panel_row(&server("claude.ai Gmail", "connected", false), &idle),
            ("✓ claude.ai Gmail".into(), &[][..])
        );
        assert_eq!(
            panel_row(&server("claude.ai Notion", "needs-auth", false), &idle),
            (
                "! claude.ai Notion needs sign-in".into(),
                &[Act::SignIn][..]
            )
        );
        assert_eq!(
            panel_row(&server("x", "failed", false), &idle),
            ("✗ x failed".into(), &[Act::Reconnect][..])
        );
        assert!(
            panel_row(&server("x", "failed", false), &Step::Reconnecting)
                .1
                .is_empty()
        );
        assert_eq!(
            panel_row(&server("x", "disabled", false), &idle).0,
            "– x disabled"
        );
    }

    #[test]
    fn an_event_that_names_a_server_is_a_sign_in_row() {
        let item = |body: &str| femme_proto::state::Item {
            sid: femme_proto::Id(1),
            item_id: "t1:mcp".into(),
            seq: 1,
            rev: 1,
            kind: femme_proto::state::ItemKind::Event,
            status: femme_proto::state::ItemStatus::Completed,
            preview: String::new(),
            body: Some(body.into()),
            blob_hash: None,
            ts: 0,
            parent: None,
        };
        assert_eq!(
            sign_in_of(&item(
                r#"{"text":"claude.ai Notion needs sign-in","sign_in":"claude.ai Notion"}"#
            )),
            Some("claude.ai Notion".to_owned())
        );
        assert_eq!(
            sign_in_of(&item(r#"{"text":"Conversation compacted"}"#)),
            None
        );
    }
}
