//! The DOMAINS section of an opened app: each domain as a link that opens in the browser, and for
//! a Dokploy app `remove` (on a second click: `DELETE …/domains/<host>`) and `+ add domain` (host,
//! optional port: `POST …/domains`). A compose app's daemon answers 400 "which service gets it? one
//! of: …": the services then show as choices, and the domain goes again with the one picked. Both
//! routes answer the app's page, which replaces the one shown.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window,
};
use gpui_component::input::{Input, InputState};

use super::detail::Opened;
use super::model::{self, Detail, Failure};
use super::{meta, small_button, small_off, Apps, Note};
use crate::theme::{accent_deep, bad, ink, paper, BODY_SIZE};
use crate::ui;

/// A domain being added.
pub(super) struct DomainAdd {
    host: Entity<InputState>,
    port: Entity<InputState>,
    /// The services the daemon asked to pick from, once it has asked.
    services: Option<Vec<String>>,
    service: Option<String>,
    sending: bool,
}

impl Apps {
    fn open_domain_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host =
            cx.new(|cx| InputState::new(window, cx).placeholder("host, like app.example.org"));
        let port = cx.new(|cx| InputState::new(window, cx).placeholder("port (optional)"));
        host.update(cx, |h, cx| h.focus(window, cx));
        self.armed = None;
        if let Some(o) = self.opened.as_mut() {
            o.domain_add = Some(DomainAdd {
                host,
                port,
                services: None,
                service: None,
                sending: false,
            });
        }
        cx.notify();
    }

    /// Takes the app page a domain route answers with, or says why there is none.
    fn domain_answer(&mut self, id: &str, answer: Result<String, Failure>, done: String) -> bool {
        match answer
            .map_err(|f| f.why)
            .and_then(|b| model::parse_detail(&b))
        {
            Ok(d) => {
                if let Some(o) = self.opened_as(id) {
                    o.detail = Some(Ok(d));
                }
                self.note = Some(Note::Said(done));
                true
            }
            Err(why) => {
                self.note = Some(Note::Failed(why));
                false
            }
        }
    }

    fn send_domain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(o) = self.opened.as_mut() else {
            return;
        };
        let Some(add) = o.domain_add.as_mut() else {
            return;
        };
        if add.sending {
            return;
        }
        let host = add.host.read(cx).value().trim().to_lowercase();
        if !model::valid_host(&host) {
            self.note = Some(Note::Failed(format!("{host:?} is not a host name")));
            cx.notify();
            return;
        }
        let port = match model::parse_port(&add.port.read(cx).value()) {
            Ok(p) => p,
            Err(why) => {
                self.note = Some(Note::Failed(why));
                cx.notify();
                return;
            }
        };
        if add.services.is_some() && add.service.is_none() {
            self.note = Some(Note::Failed("pick the service that gets it".into()));
            cx.notify();
            return;
        }
        add.sending = true;
        let body = model::domain_body(&host, port, add.service.as_deref());
        let id = o.id.clone();
        self.call(
            "POST",
            model::app_path(&id, "/domains"),
            body,
            window,
            cx,
            move |this, answer, window, cx| {
                // A compose app asks which service: the choices show, nothing else changes.
                if let Err(f) = &answer {
                    if let Some(names) = model::services_asked(&f.why) {
                        if let Some(add) = this.opened_as(&id).and_then(|o| o.domain_add.as_mut()) {
                            add.sending = false;
                            add.services = Some(names);
                        }
                        this.note = Some(Note::Failed(f.why.clone()));
                        return;
                    }
                }
                if this.domain_answer(&id, answer, format!("{host}: added")) {
                    if let Some(o) = this.opened_as(&id) {
                        o.domain_add = None;
                    }
                    this.load_list(false, window, cx);
                } else if let Some(add) = this.opened_as(&id).and_then(|o| o.domain_add.as_mut()) {
                    add.sending = false;
                }
            },
        );
        cx.notify();
    }

    /// Removes `host` from the opened app, on the second click.
    fn remove_domain(&mut self, host: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.opened.as_ref().map(|o| o.id.clone()) else {
            return;
        };
        if !self.second_click(&format!("rm-dom:{id}:{host}")) {
            cx.notify();
            return;
        }
        let path = model::app_path(&id, &format!("/domains/{}", model::seg(&host)));
        self.call(
            "DELETE",
            path,
            String::new(),
            window,
            cx,
            move |this, answer, window, cx| {
                if this.domain_answer(&id, answer, format!("{host}: removed")) {
                    this.load_list(false, window, cx);
                }
            },
        );
        cx.notify();
    }

    /// The form of a domain being added.
    fn domain_form(&self, add: &DomainAdd, cx: &mut Context<Self>) -> AnyElement {
        let field = |state: &Entity<InputState>| {
            ui::ruled(div())
                .flex_1()
                .min_w_0()
                .px(px(4.))
                .border_color(ink())
                .child(
                    Input::new(state)
                        .appearance(false)
                        .bordered(false)
                        .text_size(BODY_SIZE),
                )
        };
        let services = add.services.as_ref().map(|names| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.))
                .child(meta("service:"))
                .children(names.iter().map(|n| {
                    let on = add.service.as_deref() == Some(n.as_str());
                    let pick = n.clone();
                    small_button(format!("dom-svc-{n}"), n.clone())
                        .when(on, |b| b.bg(accent_deep()).text_color(paper()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(a) =
                                this.opened.as_mut().and_then(|o| o.domain_add.as_mut())
                            {
                                a.service = Some(pick.clone());
                            }
                            cx.notify();
                        }))
                }))
        });
        let buttons = if add.sending {
            div().flex().child(small_off("dom-sending", "adding…"))
        } else {
            div()
                .flex()
                .gap(px(4.))
                .child(
                    small_button("dom-add-go", "add")
                        .on_click(cx.listener(|this, _, window, cx| this.send_domain(window, cx))),
                )
                .child(
                    small_button("dom-add-cancel", "cancel").on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Some(o) = this.opened.as_mut() {
                                o.domain_add = None;
                            }
                            cx.notify();
                        },
                    )),
                )
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .mx(px(6.))
            .my(px(4.))
            .p(px(6.))
            .bg(crate::theme::panel())
            .child(
                div()
                    .flex()
                    .gap(px(4.))
                    .child(field(&add.host))
                    .child(div().w(px(120.)).flex().child(field(&add.port))),
            )
            .children(services)
            .child(buttons)
            .into_any_element()
    }

    /// The DOMAINS heading and its rows; controls for a Dokploy app only.
    pub(super) fn domains_part(
        &self,
        o: &Opened,
        d: &Detail,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let a = &d.app;
        let dokploy = a.source == "dokploy";
        let mut out =
            vec![Self::heading(format!("domains {}", a.domains.len()), None).into_any_element()];
        if a.domains.is_empty() {
            out.push(div().px(px(6.)).child(meta("none")).into_any_element());
        }
        for (i, dn) in a.domains.iter().enumerate() {
            let mut row = div()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(6.))
                .min_h(px(22.))
                .child(Self::domain_link(format!("app-dom-{i}"), dn))
                .child(div().flex_1());
            if dokploy {
                let armed = self.armed.as_deref() == Some(format!("rm-dom:{}:{dn}", o.id).as_str());
                let host = dn.clone();
                row = row.child(
                    small_button(
                        format!("app-dom-rm-{i}"),
                        if armed {
                            "remove? click again"
                        } else {
                            "remove"
                        },
                    )
                    .when(armed, |b| b.text_color(bad()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.remove_domain(host.clone(), window, cx)
                    })),
                );
            }
            out.push(row.into_any_element());
        }
        if dokploy {
            match &o.domain_add {
                Some(add) => out.push(self.domain_form(add, cx)),
                None => out.push(
                    div()
                        .flex()
                        .px(px(6.))
                        .pt(px(4.))
                        .child(small_button("dom-add", "+ add domain").on_click(
                            cx.listener(|this, _, window, cx| this.open_domain_add(window, cx)),
                        ))
                        .into_any_element(),
                ),
            }
        }
        out
    }
}
