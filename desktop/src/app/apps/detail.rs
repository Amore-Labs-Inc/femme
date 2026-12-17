//! One app opened in place of the list: its title and status, its domains, its action buttons
//! (`stop` asks on a second click), its admin command line, its environment (`env.rs`), notes
//! (editable: agents read them), events and logs, and at the bottom, apart, `delete…`
//! (`delete.rs`).

use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, AppContext as _, Context, Div, InteractiveElement as _, IntoElement,
    ParentElement as _, Stateful, StatefulInteractiveElement as _, Styled as _, Window,
};
use gpui_component::input::{Textarea, TextareaState};

use super::env::{EnvView, VarEdit};
use super::model::{self, Detail, Event};
use super::{
    delete, domains, meta, muted_chip, sel, small_button, small_off, status_mark, Apps, Note,
};
use crate::accounts::clock;
use crate::theme::{accent_text, bad, muted, BODY_SIZE, FONT_MONO, META_SIZE};
use crate::ui;

/// How many domains the line under the status shows before `+N`.
const DOMAINS_SHOWN: usize = 2;

/// The app shown in place of the list, and what has been asked of it.
pub(super) struct Opened {
    pub id: String,
    pub detail: Option<Result<Detail, String>>,
    pub env: EnvView,
    /// A variable being written (or added), with its fields.
    pub edit: Option<VarEdit>,
    pub events: Option<Result<Vec<Event>, String>>,
    /// The logs, once asked; shown while `logs_shown`.
    pub logs: Option<Result<String, String>>,
    pub logs_shown: bool,
    /// The notes box while the notes are being written.
    pub notes: Option<gpui::Entity<TextareaState>>,
    pub delete: Option<delete::Sheet>,
    /// An action on its way, by name.
    pub busy: Option<String>,
    /// A domain being added (Dokploy apps only).
    pub domain_add: Option<domains::DomainAdd>,
}

impl Opened {
    fn new(id: String) -> Self {
        Opened {
            id,
            detail: None,
            env: EnvView::Asking,
            edit: None,
            events: None,
            logs: None,
            logs_shown: false,
            notes: None,
            delete: None,
            busy: None,
            domain_add: None,
        }
    }

    /// Drops every field being typed in: a value typed for a secret leaves memory with its field.
    pub(super) fn forget(&mut self) {
        self.edit = None;
        self.delete = None;
        self.domain_add = None;
        self.notes = None;
    }
}

/// Asks the shell to show this app's own screen in the centre ([`crate::appscreen`]).
pub(crate) struct OpenScreen(pub String);

impl gpui::EventEmitter<OpenScreen> for Apps {}

impl Apps {
    /// `open screen`: the shell shows app `id`'s screen, and the card gets out of its way.
    pub(super) fn open_screen(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(OpenScreen(id));
        self.close(window, cx);
    }

    /// Opens the card on app `id`: what an app's screen asks for with its "open app" intent.
    pub(crate) fn show(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            self.open(window, cx);
        }
        self.show_app(id, window, cx);
    }
}

impl Apps {
    /// The opened app, if it is still `id`.
    pub(super) fn opened_as(&mut self, id: &str) -> Option<&mut Opened> {
        self.opened.as_mut().filter(|o| o.id == id)
    }

    /// Opens app `id` in place of the list and asks for all of it.
    pub(super) fn show_app(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.armed = None;
        self.opened = Some(Opened::new(id.clone()));
        self.load_app(&id, window, cx);
        cx.notify();
    }

    /// Back to the list: the app's values on show go with it.
    pub(super) fn back(&mut self, cx: &mut Context<Self>) {
        if let Some(mut o) = self.opened.take() {
            o.forget();
            self.reveals.hide_app(&o.id);
        }
        self.armed = None;
        cx.notify();
    }

    /// Asks again for the app, its environment, its events, and its logs when they show.
    pub(super) fn load_app(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let owned = id.to_owned();
        self.call(
            "GET",
            model::app_path(id, ""),
            String::new(),
            window,
            cx,
            move |this, answer, _, _| {
                if let Some(o) = this.opened_as(&owned) {
                    let got = answer
                        .map_err(|f| f.why)
                        .and_then(|b| model::parse_detail(&b));
                    // A reload that fails keeps what was shown.
                    match (&o.detail, got) {
                        (Some(Ok(_)), Err(why)) => this.note = Some(Note::Failed(why)),
                        (_, got) => o.detail = Some(got),
                    }
                }
            },
        );
        self.load_env(id, window, cx);
        let owned = id.to_owned();
        self.call(
            "GET",
            model::events_path(id),
            String::new(),
            window,
            cx,
            move |this, answer, _, _| {
                if let Some(o) = this.opened_as(&owned) {
                    o.events = Some(
                        answer
                            .map_err(|f| f.why)
                            .and_then(|b| model::parse_events(&b)),
                    );
                }
            },
        );
        if self.opened.as_ref().is_some_and(|o| o.logs_shown) {
            self.load_logs(id, window, cx);
        }
    }

    fn load_logs(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let owned = id.to_owned();
        self.call(
            "GET",
            model::app_path(id, "/logs?tail=200"),
            String::new(),
            window,
            cx,
            move |this, answer, _, _| {
                if let Some(o) = this.opened_as(&owned) {
                    o.logs = Some(
                        answer
                            .map_err(|f| f.why)
                            .and_then(|b| model::parse_logs(&b)),
                    );
                }
            },
        );
    }

    fn toggle_logs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(o) = self.opened.as_mut() else {
            return;
        };
        o.logs_shown = !o.logs_shown;
        if o.logs_shown {
            let id = o.id.clone();
            self.load_logs(&id, window, cx);
        }
        cx.notify();
    }

    /// Runs `action` on the opened app; `stop` only on its second click.
    fn act(&mut self, action: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(o) = self.opened.as_ref() else {
            return;
        };
        let id = o.id.clone();
        if action == "stop" {
            if !self.second_click(&format!("stop:{id}")) {
                cx.notify();
                return;
            }
        } else {
            self.armed = None;
        }
        if let Some(o) = self.opened.as_mut() {
            o.busy = Some(action.clone());
        }
        self.call(
            "POST",
            model::app_path(&id, "/action"),
            model::action_body(&action),
            window,
            cx,
            move |this, answer, window, cx| {
                if let Some(o) = this.opened_as(&id) {
                    o.busy = None;
                }
                match answer {
                    Ok(body) => {
                        this.note = Some(Note::Said(model::parse_done(&body)));
                        this.load_list(false, window, cx);
                        if this.opened.as_ref().is_some_and(|o| o.id == id) {
                            this.load_app(&id, window, cx);
                        }
                    }
                    Err(f) => this.note = Some(Note::Failed(format!("{action}: {}", f.why))),
                }
            },
        );
        cx.notify();
    }

    fn edit_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(o) = self.opened.as_mut() else {
            return;
        };
        let now = match &o.detail {
            Some(Ok(d)) => d.notes.clone(),
            _ => return,
        };
        let notes = cx.new(|cx| {
            let mut s = TextareaState::new(window, cx)
                .auto_grow(3, 14)
                .placeholder("what an agent should know about this app…");
            s.set_value(now, window, cx);
            s
        });
        notes.update(cx, |n, cx| n.focus(window, cx));
        o.notes = Some(notes);
        cx.notify();
    }

    fn save_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(o) = self.opened.as_mut() else {
            return;
        };
        let Some(notes) = o.notes.take() else { return };
        let text = notes.read(cx).value().to_string();
        let id = o.id.clone();
        if let Some(Ok(d)) = o.detail.as_mut() {
            d.notes = text.clone();
        }
        self.call(
            "PATCH",
            model::app_path(&id, ""),
            model::notes_body(&text),
            window,
            cx,
            move |this, answer, _, _| {
                let got = answer
                    .map_err(|f| f.why)
                    .and_then(|b| model::parse_detail(&b));
                match got {
                    Ok(d) => {
                        if let Some(o) = this.opened_as(&id) {
                            o.detail = Some(Ok(d));
                        }
                        this.note = Some(Note::Said("notes saved".into()));
                    }
                    Err(why) => this.note = Some(Note::Failed(format!("notes not saved: {why}"))),
                }
            },
        );
        cx.notify();
    }

    /// The domains as links that open in the browser: `acme.example ↗`.
    pub(super) fn domain_link(id: String, domain: &str) -> Stateful<Div> {
        let url = format!("https://{domain}");
        div()
            .id(gpui::ElementId::Name(id.into()))
            .flex_none()
            .font_family(FONT_MONO)
            .text_size(META_SIZE)
            .text_color(accent_text())
            .cursor_pointer()
            .hover(|s| s.underline())
            .child(format!("{domain} ↗"))
            .on_click(move |_, _, cx| cx.open_url(&url))
    }

    /// The buttons of the opened app: its actions, `logs`, `open screen`.
    fn action_row(&self, o: &Opened, d: &Detail, cx: &mut Context<Self>) -> Div {
        let mut row = div().flex().flex_wrap().gap(px(4.)).px(px(6.)).pt(px(8.));
        for action in &d.actions {
            let bid = format!("app-act-{action}");
            let b = if o.busy.as_deref() == Some(action.as_str()) {
                small_off(bid, format!("{action}…"))
            } else if o.busy.is_some() {
                small_off(bid, action.clone())
            } else {
                let armed = action == "stop"
                    && self.armed.as_deref() == Some(format!("stop:{}", o.id).as_str());
                let label = if armed {
                    "stop? click again".to_owned()
                } else {
                    action.clone()
                };
                let a = action.clone();
                small_button(bid, label)
                    .when(armed, |b| b.text_color(bad()))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.act(a.clone(), window, cx)),
                    )
            };
            row = row.child(b);
        }
        let logs = if o.logs_shown { "hide logs" } else { "logs" };
        row = row.child(
            small_button("app-logs", logs)
                .on_click(cx.listener(|this, _, window, cx| this.toggle_logs(window, cx))),
        );
        if d.app.has_screen {
            let id = o.id.clone();
            row = row.child(small_button("app-open-screen", "open screen").on_click(
                cx.listener(move |this, _, window, cx| this.open_screen(id.clone(), window, cx)),
            ));
        }
        row
    }

    /// The notes: the text, or the box while it is written.
    fn notes_part(&self, o: &Opened, d: &Detail, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let mut out = Vec::new();
        let editing = o.notes.is_some();
        let edit = (!editing).then(|| {
            small_button("app-notes-edit", "edit")
                .on_click(cx.listener(|this, _, window, cx| this.edit_notes(window, cx)))
                .into_any_element()
        });
        out.push(Self::heading("notes (agents read this)".into(), edit).into_any_element());
        match &o.notes {
            Some(box_) => {
                out.push(
                    ui::ruled(div())
                        .mx(px(6.))
                        .px(px(6.))
                        .py(px(4.))
                        .border_color(muted())
                        .child(
                            Textarea::new(box_)
                                .appearance(false)
                                .bordered(false)
                                .text_size(BODY_SIZE),
                        )
                        .into_any_element(),
                );
                out.push(
                    div()
                        .flex()
                        .gap(px(4.))
                        .px(px(6.))
                        .pt(px(4.))
                        .child(small_button("app-notes-save", "save").on_click(
                            cx.listener(|this, _, window, cx| this.save_notes(window, cx)),
                        ))
                        .child(
                            small_button("app-notes-cancel", "cancel").on_click(cx.listener(
                                |this, _, _, cx| {
                                    if let Some(o) = this.opened.as_mut() {
                                        o.notes = None;
                                    }
                                    cx.notify();
                                },
                            )),
                        )
                        .into_any_element(),
                );
            }
            None if d.notes.trim().is_empty() => {
                out.push(div().px(px(6.)).child(meta("none yet")).into_any_element())
            }
            None => out.push(
                div()
                    .px(px(6.))
                    .child(sel("app-notes", d.notes.clone()))
                    .into_any_element(),
            ),
        }
        out
    }

    /// The opened app.
    pub(super) fn detail_view(&self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let body = div()
            .id("app-detail")
            .flex()
            .flex_col()
            .px(px(4.))
            .pb(px(12.));
        let Some(o) = self.opened.as_ref() else {
            return body;
        };
        let back = small_button("app-back", "‹ apps")
            .on_click(cx.listener(|this, _, _, cx| this.back(cx)));
        let body = body.child(div().flex().px(px(6.)).pt(px(6.)).child(back));
        let d = match &o.detail {
            None => return body.child(div().p(px(8.)).child(meta("asking the daemon…"))),
            Some(Err(why)) => {
                return body.child(
                    div()
                        .p(px(8.))
                        .text_color(bad())
                        .child(sel("app-failed", why.clone())),
                )
            }
            Some(Ok(d)) => d,
        };
        let a = &d.app;
        let now = clock::now();
        let title = if a.title.is_empty() { &a.id } else { &a.title };
        let mut body = body
            .child(
                div()
                    .px(px(6.))
                    .pt(px(6.))
                    .text_size(px(15.))
                    .child(sel("app-title", title.clone())),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(6.))
                    .child(status_mark(&model::mark_of(a)))
                    .child(
                        div()
                            .min_w_0()
                            .font_family(FONT_MONO)
                            .text_size(META_SIZE)
                            .text_color(muted())
                            .child(sel(
                                "app-status",
                                model::status_line(a, now)
                                    .split_once(" · ")
                                    .map(|(_, rest)| format!("· {rest}"))
                                    .unwrap_or_default(),
                            )),
                    ),
            )
            .child(
                div()
                    .px(px(6.))
                    .font_family(FONT_MONO)
                    .text_size(META_SIZE)
                    .text_color(muted())
                    .child(sel(
                        "app-name",
                        [a.id.as_str(), a.name.as_str(), d.repo.as_str()]
                            .into_iter()
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join(" · "),
                    )),
            );
        if !a.domains.is_empty() {
            let more = a.domains.len().saturating_sub(DOMAINS_SHOWN);
            body = body.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(10.))
                    .px(px(6.))
                    .pt(px(2.))
                    .children(
                        a.domains
                            .iter()
                            .take(DOMAINS_SHOWN)
                            .enumerate()
                            .map(|(i, dn)| Self::domain_link(format!("app-dom-top-{i}"), dn)),
                    )
                    .when(more > 0, |d| d.child(meta(format!("+{more}")))),
            );
        }
        body = body.child(self.action_row(o, d, cx)).child(
            div()
                .flex()
                .px(px(6.))
                .pt(px(6.))
                .child(match model::admin_line(d) {
                    Some(line) => div()
                        .font_family(FONT_MONO)
                        .text_size(META_SIZE)
                        .child(sel("app-admin", line)),
                    None => muted_chip("no admin CLI"),
                }),
        );
        body = body.children(self.env_section(o, window, cx));
        body = body.children(self.domains_part(o, d, cx));
        body = body.children(self.notes_part(o, d, cx));
        body = body.child(Self::heading("events".into(), None));
        let offset = clock::local_offset(now);
        body = match &o.events {
            None => body.child(div().px(px(6.)).child(meta("asking…"))),
            Some(Err(why)) => body.child(div().px(px(6.)).text_color(bad()).child(why.clone())),
            Some(Ok(ev)) if ev.is_empty() => body.child(div().px(px(6.)).child(meta("none yet"))),
            Some(Ok(ev)) => body.child(
                div()
                    .px(px(6.))
                    .font_family(FONT_MONO)
                    .text_size(META_SIZE)
                    .child(sel(
                        "app-events",
                        ev.iter()
                            .map(|e| model::event_line(e, offset))
                            .collect::<Vec<_>>()
                            .join("\n"),
                    )),
            ),
        };
        if o.logs_shown {
            let reload = small_button("app-logs-reload", "reload").on_click(cx.listener(
                |this, _, window, cx| {
                    if let Some(id) = this.opened.as_ref().map(|o| o.id.clone()) {
                        this.load_logs(&id, window, cx);
                    }
                },
            ));
            body = body.child(Self::heading(
                "logs · last 200 lines".into(),
                Some(reload.into_any_element()),
            ));
            body = body.child(match &o.logs {
                None => div().px(px(6.)).child(meta("asking…")),
                Some(Err(why)) => div().px(px(6.)).text_color(bad()).child(why.clone()),
                Some(Ok(lines)) => div().px(px(6.)).child(
                    ui::ruled(div())
                        .id("app-logs-block")
                        .max_h(px(280.))
                        .overflow_y_scroll()
                        .p(px(6.))
                        .border_color(muted())
                        .font_family(FONT_MONO)
                        .text_size(px(11.))
                        .child(sel("app-logs-text", lines.clone())),
                ),
            });
        }
        body.children(self.delete_part(o, d, cx))
    }
}
