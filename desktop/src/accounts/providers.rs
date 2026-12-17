//! The accounts card's `model providers` section: each provider FEMME's chats run on (OpenAI for
//! Codex, Google Antigravity, OpenGateway, the opencode keys, TypeSafe), whether the box is signed
//! in to it, and the way to sign in: a browser sign-in started on the box (Codex shows a link and a
//! code to enter there; Antigravity a link, then the code Google shows is pasted back) or an API
//! key pasted here. The daemon's `/api/providers` routes (`crates/femmed/src/providers.rs`), asked
//! with `Req::BoardApi`; a daemon without them answers 404 and the section says it is too old.

use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, App, AppContext as _, Context, Div, Entity, EventEmitter, FontWeight, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Task, Window,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::Sizable as _;
use serde_json::{json, Value};

use super::api::board;
use super::clock;
use super::flow::board_body;
use super::model::Usage;
use super::source::Source;
use super::view::bar_row;
use crate::theme::{bad, paper, FONT_MONO};
use crate::ui::{button, card, meta, ruled};

/// One provider, as the daemon lists it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Provider {
    id: String,
    name: String,
    used_for: String,
    /// Signs in in the browser (else with a pasted key).
    browser: bool,
    signed_in: bool,
    who: Option<String>,
    login: Option<Login>,
    /// Codex's plan (`plus`, `pro`, ..), when its usage was read.
    plan: Option<String>,
    /// Codex's usage windows: their label (`5h`, `7d`) and reading.
    usage: Vec<(String, Usage)>,
}

/// A browser sign-in started from the card.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Login {
    url: String,
    code: Option<String>,
    /// `waiting`, `done` or `failed`.
    state: String,
    message: String,
}

/// The daemon's `GET /api/providers` answer.
pub fn parse(body: &str) -> Result<Vec<Provider>, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("bad providers list: {e}"))?;
    let s = |x: &Value| x.as_str().unwrap_or("").to_owned();
    Ok(v["providers"]
        .as_array()
        .ok_or("no providers in the answer")?
        .iter()
        .map(|p| Provider {
            id: s(&p["id"]),
            name: s(&p["name"]),
            used_for: s(&p["used_for"]),
            browser: p["how"] == "browser",
            signed_in: p["signed_in"].as_bool().unwrap_or(false),
            who: p["who"].as_str().map(str::to_owned),
            login: p["login"].is_object().then(|| Login {
                url: s(&p["login"]["url"]),
                code: p["login"]["code"].as_str().map(str::to_owned),
                state: s(&p["login"]["state"]),
                message: s(&p["login"]["message"]),
            }),
            plan: p["usage"]["plan"].as_str().map(str::to_owned),
            usage: windows(&p["usage"]["windows"]),
        })
        .collect())
}

/// The usage windows the daemon read for Codex; a window without a percent is left out.
fn windows(v: &Value) -> Vec<(String, Usage)> {
    let Some(list) = v.as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|w| {
            Some((
                w["label"].as_str().unwrap_or("").to_owned(),
                Usage {
                    pct: w["used_percent"].as_f64()?,
                    resets_at: w["resets_at"].as_i64(),
                    countdown: None,
                },
            ))
        })
        .collect()
}

/// What the status line of a provider says, with Codex's plan when it is known.
pub fn status(p: &Provider) -> String {
    let line = signed(p);
    match &p.plan {
        Some(plan) if p.signed_in => format!("{line} · {plan} plan"),
        _ => line,
    }
}

fn signed(p: &Provider) -> String {
    match (p.signed_in, &p.who, p.browser) {
        (true, Some(w), _) => format!("signed in as {w}"),
        (true, None, true) => "signed in".into(),
        (true, None, false) => "key set".into(),
        (false, _, true) => "not signed in".into(),
        (false, _, false) => "no key".into(),
    }
}

/// The OpenAI row's `manage accounts`: the card scrolls to its Codex accounts.
pub struct ManageCodex;

impl EventEmitter<ManageCodex> for Providers {}

/// The section.
pub struct Providers {
    source: Source,
    list: Option<Result<Vec<Provider>, String>>,
    /// The provider whose key box is open.
    editing: Option<String>,
    key: Option<Entity<InputState>>,
    /// The box for the code Google shows after an Antigravity sign-in.
    code: Option<Entity<InputState>>,
    busy: bool,
    note: Option<(String, bool)>,
    poll: Option<Task<()>>,
    _subs: Vec<gpui::Subscription>,
}

impl Providers {
    /// A section that asks `source`; empty until [`Self::refresh`].
    pub fn new(source: Source) -> Self {
        Self {
            source,
            list: None,
            editing: None,
            key: None,
            code: None,
            busy: false,
            note: None,
            poll: None,
            _subs: Vec::new(),
        }
    }

    /// Reads the list again; while a sign-in waits, again every 3 s.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let read = self.source.send(board("GET", "/api/providers", None), cx);
        cx.spawn(async move |this, cx| {
            let got = board_body(read.await).and_then(|b| parse(&b));
            this.update(cx, |t, cx| {
                let waiting = got.as_ref().is_ok_and(|v| {
                    v.iter()
                        .any(|p| p.login.as_ref().is_some_and(|l| l.state == "waiting"))
                });
                t.list = Some(got.map_err(|e| {
                    if e.contains("404") || e.contains("no such") {
                        "the daemon is too old for model providers".to_owned()
                    } else {
                        e
                    }
                }));
                if waiting && t.poll.is_none() {
                    t.poll = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_secs(3)).await;
                        this.update(cx, |t, cx| {
                            t.poll = None;
                            t.refresh(cx);
                        })
                        .ok();
                    }));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Sends a POST to one provider's route; then reads the list again.
    fn post(
        &mut self,
        id: &str,
        action: &str,
        body: Value,
        done: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.note = None;
        let req = board("POST", format!("/api/providers/{id}/{action}"), Some(body));
        let sent = self.source.send(req, cx);
        cx.spawn(async move |this, cx| {
            let r = board_body(sent.await);
            this.update(cx, |t, cx| {
                t.busy = false;
                t.note = Some(match r {
                    Ok(_) => (done.to_owned(), false),
                    Err(e) => (e, true),
                });
                t.refresh(cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn save_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(id), Some(field)) = (self.editing.clone(), self.key.clone()) else {
            return;
        };
        let key = field.read(cx).value().trim().to_owned();
        if key.is_empty() {
            return;
        }
        field.update(cx, |s, cx| s.set_value("", window, cx));
        self.editing = None;
        self.post(&id, "key", json!({ "key": key }), "key saved", cx);
    }

    fn send_code(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.code.clone() else {
            return;
        };
        let code = field.read(cx).value().trim().to_owned();
        if code.is_empty() {
            return;
        }
        field.update(cx, |s, cx| s.set_value("", window, cx));
        self.post(id, "code", json!({ "code": code }), "code sent", cx);
    }

    /// The text boxes, made on the first frame (they need the window).
    fn fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.key.is_some() {
            return;
        }
        let key = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("paste the API key")
                .masked(true)
        });
        let code = cx.new(|cx| {
            InputState::new(window, cx).placeholder("paste the code Google shows after signing in")
        });
        self._subs = vec![
            cx.subscribe_in(&key, window, |t, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    t.save_key(window, cx);
                }
            }),
            cx.subscribe_in(&code, window, |t, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    t.send_code("antigravity", window, cx);
                }
            }),
        ];
        self.key = Some(key);
        self.code = Some(code);
    }

    fn row(&self, p: &Provider, cx: &mut Context<Self>) -> Div {
        let id = p.id.clone();
        let action =
            if p.browser {
                let label = if p.signed_in {
                    "sign in again"
                } else {
                    "sign in"
                };
                let i = id.clone();
                small(format!("prov-login-{id}"), label, self.busy).on_click(cx.listener(
                    move |t, _, _, cx| t.post(&i, "login", json!({}), "sign-in started", cx),
                ))
            } else {
                let label = if p.signed_in { "change key" } else { "add key" };
                let i = id.clone();
                small(format!("prov-key-{id}"), label, false).on_click(cx.listener(
                    move |t, _, _, cx| {
                        t.editing = (t.editing.as_deref() != Some(i.as_str())).then(|| i.clone());
                        cx.notify();
                    },
                ))
            };
        // The OpenAI row's Codex accounts are managed on the accounts card: this scrolls there.
        let manage = (p.id == "codex").then(|| {
            small(format!("prov-manage-{id}"), "manage accounts", false)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(ManageCodex)))
        });
        let mut row = div().flex().flex_col().gap(px(4.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_none().child(p.name.clone()))
                .child(meta(p.used_for.clone()).flex_1().min_w_0().truncate())
                .child(meta(status(p)).when(!p.signed_in, |m| m.text_color(bad())))
                .child(action)
                .children(manage),
        );
        if p.signed_in && !p.usage.is_empty() {
            let now = clock::now();
            row = row.children(
                p.usage
                    .iter()
                    .map(|(label, u)| bar_row(label, u, now, None).text_size(px(16.))),
            );
        }
        if self.editing.as_deref() == Some(p.id.as_str()) {
            if let Some(key) = &self.key {
                row = row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(field(key).flex_1())
                        .child(
                            small(format!("prov-save-{id}"), "save", self.busy)
                                .on_click(cx.listener(|t, _, window, cx| t.save_key(window, cx))),
                        ),
                );
            }
        }
        if let Some(l) = &p.login {
            row = row.child(self.login_line(p, l, cx));
        }
        row
    }

    /// A sign-in in progress: the link to open and Codex's code, or the box for Google's code;
    /// its end in a line.
    fn login_line(&self, p: &Provider, l: &Login, cx: &mut Context<Self>) -> Div {
        let line = div().flex().flex_wrap().items_center().gap(px(6.));
        if l.state != "waiting" {
            let failed = l.state == "failed";
            return line.child(meta(l.message.clone()).when(failed, |m| m.text_color(bad())));
        }
        let url = l.url.clone();
        let open = small(
            format!("prov-open-{}", p.id),
            "open the sign-in page",
            false,
        )
        .on_click(move |_, _, cx| cx.open_url(&url));
        match &l.code {
            Some(code) => line
                .child(open)
                .child("then enter")
                .child(
                    div()
                        .font_family(FONT_MONO)
                        .font_weight(FontWeight::BOLD)
                        .child(code.clone()),
                )
                .child(meta("(15 minutes)")),
            None => {
                let id = p.id.clone();
                line.child(open).children(self.code.as_ref().map(|c| {
                    div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .gap(px(6.))
                        .child(field(c).flex_1())
                        .child(
                            small(format!("prov-code-{id}"), "send", self.busy).on_click(
                                cx.listener(move |t, _, window, cx| t.send_code(&id, window, cx)),
                            ),
                        )
                }))
            }
        }
    }
}

impl Render for Providers {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fields(window, cx);
        let body = div().flex().flex_col().gap(px(8.));
        let body = match self.list.clone() {
            None => body.child(meta("loading providers")),
            Some(Err(why)) => body.child(meta(why).text_color(bad())),
            Some(Ok(list)) => body.children(list.iter().map(|p| self.row(p, cx))),
        };
        card()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_size(px(16.)).child("model providers"))
                    .child(meta("the sign-ins and keys the box's chats run on")),
            )
            .child(body)
            .children(
                self.note
                    .clone()
                    .map(|(t, err)| meta(t).when(err, |m| m.text_color(bad()))),
            )
    }
}

/// A short row button, dimmed while `off`.
fn small(id: impl Into<gpui::ElementId>, label: &str, off: bool) -> gpui::Stateful<Div> {
    button(id, label.to_owned())
        .h(px(26.))
        .when(off, |b| b.opacity(0.5))
}

/// A text box in a ruled paper frame.
fn field(state: &Entity<InputState>) -> Div {
    ruled(
        div()
            .h(px(30.))
            .flex()
            .items_center()
            .bg(paper())
            .child(Input::new(state).appearance(false).small()),
    )
}

/// The section of a card made in `cx`.
pub fn make(source: Source, cx: &mut App) -> Entity<Providers> {
    cx.new(|_| Providers::new(source))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_reads_status_and_a_sign_in_in_progress() {
        let body = r#"{"providers":[
            {"id":"codex","name":"OpenAI (ChatGPT)","used_for":"codex chats","how":"browser",
             "signed_in":true,"who":"me@x.com","login":null,
             "usage":{"plan":"plus","windows":[
               {"label":"5h","used_percent":24,"window_minutes":300,"resets_at":1797530628},
               {"label":"7d","used_percent":11.0,"window_minutes":10080,"resets_at":null},
               {"label":"x","used_percent":null}]}},
            {"id":"antigravity","name":"Google Antigravity","used_for":"a","how":"browser",
             "signed_in":false,"who":null,
             "login":{"url":"https://g","code":null,"state":"waiting","message":""}},
            {"id":"subq","name":"Subquadratic","used_for":"s","how":"key","signed_in":true,"who":null}
        ]}"#;
        let v = parse(body).unwrap();
        assert_eq!(v.len(), 3);
        assert_eq!(status(&v[0]), "signed in as me@x.com · plus plan");
        let u = &v[0].usage;
        assert_eq!((u.len(), u[0].0.as_str(), u[1].0.as_str()), (2, "5h", "7d"));
        assert_eq!(u[0].1.text(1797530628 - 3 * 3600), "24% · 3h 0m");
        assert_eq!(u[1].1.text(0), "11%");
        assert!(v[1].usage.is_empty() && v[1].plan.is_none());
        assert_eq!(status(&v[1]), "not signed in");
        assert_eq!(v[1].login.as_ref().unwrap().state, "waiting");
        assert_eq!(status(&v[2]), "key set");
        assert!(parse("{}").is_err());
    }
}
