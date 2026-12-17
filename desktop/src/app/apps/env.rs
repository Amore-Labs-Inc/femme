//! The ENV section of an opened app: each variable's name, its value (a secret as dots until the
//! eye button shows it for 30 seconds, with copy), its state when it is not in step, and `edit`;
//! `+ add variable`; the conflict count, `undo`, and while there are conflicts `take Dokploy's` /
//! `keep the vault's` in the heading. `make secret` / `make plain` in a variable's edit row flags it
//! (plain on a second click: that shows the value). A copied value leaves the clipboard after 30
//! seconds if it is still there. Only Dokploy apps have an environment: for the others the daemon
//! answers 400 and there is no section.

use std::time::Instant;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, AnyElement, AppContext as _, ClipboardItem, Context, Div, Entity, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window,
};
use gpui_component::input::{Input, InputState};

use super::detail::Opened;
use super::model::{self, Env, Var};
use super::secret::{self, Whose};
use super::{meta, sel, small_button, small_off, Apps, Note};
use crate::theme::{bad, ink, muted, BODY_SIZE, FONT_MONO, META_SIZE};
use crate::ui;

/// What the ENV section shows.
pub(super) enum EnvView {
    Asking,
    /// This app has no environment (the daemon said 400): no section.
    Absent,
    Failed(String),
    Shown(Env),
}

/// A variable being written: `name` is `None` for a new one, typed in `name_field`.
pub(super) struct VarEdit {
    pub name: Option<String>,
    pub name_field: Option<Entity<InputState>>,
    pub value: Entity<InputState>,
    pub secret: bool,
    pub saving: bool,
}

const DOTS: &str = "••••••••";

impl Apps {
    pub(super) fn load_env(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let owned = id.to_owned();
        self.call(
            "GET",
            model::app_path(id, "/env"),
            String::new(),
            window,
            cx,
            move |this, answer, _, _| {
                let Some(o) = this.opened_as(&owned) else {
                    return;
                };
                let mut failed = None;
                o.env = match answer {
                    Ok(body) => match model::parse_env(&body) {
                        Ok(env) => EnvView::Shown(env),
                        Err(why) => EnvView::Failed(why),
                    },
                    Err(f) if f.status == Some(400) => EnvView::Absent,
                    // A reload that fails keeps the variables shown.
                    Err(f) => match std::mem::replace(&mut o.env, EnvView::Asking) {
                        EnvView::Shown(env) => {
                            failed = Some(f.why);
                            EnvView::Shown(env)
                        }
                        _ => EnvView::Failed(f.why),
                    },
                };
                if let Some(why) = failed {
                    this.note = Some(Note::Failed(why));
                }
            },
        );
    }

    /// Asks for variable `name`'s value: shown 30 seconds, then dropped.
    fn reveal_var(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.opened.as_ref().map(|o| o.id.clone()) else {
            return;
        };
        let path = model::app_path(&id, &format!("/env/{}/reveal", model::seg(&name)));
        self.call(
            "POST",
            path,
            String::new(),
            window,
            cx,
            move |this, answer, window, cx| match answer
                .map_err(|f| f.why)
                .and_then(|b| model::parse_revealed(&b))
            {
                Ok(value) => {
                    this.reveals
                        .put(Whose::Var { app: id, name }, value, Instant::now());
                    this.tick_reveals(window, cx);
                }
                Err(why) => this.note = Some(Note::Failed(format!("{name}: {why}"))),
            },
        );
    }

    /// Puts a value on show on the clipboard, and 30 seconds later empties the clipboard if it
    /// still holds that value. Only a fingerprint of it is kept meanwhile.
    pub(super) fn copy_shown(&mut self, whose: &Whose, cx: &mut Context<Self>) {
        let Some(v) = self.reveals.get(whose, Instant::now()) else {
            return;
        };
        let print = secret::fingerprint(v);
        cx.write_to_clipboard(ClipboardItem::new_string(v.to_owned()));
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(secret::SHOWN_FOR).await;
            cx.update(|cx| {
                let still = cx
                    .read_from_clipboard()
                    .and_then(|c| c.text())
                    .is_some_and(|t| secret::fingerprint(&t) == print);
                if still {
                    cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
                }
            });
        })
        .detach();
        self.note = Some(Note::Said(
            "copied: the clipboard is emptied in 30 s".into(),
        ));
        cx.notify();
    }

    /// Makes variable `name` a secret, or plain (on a second click: that shows its value).
    fn flag_var(
        &mut self,
        name: String,
        secret: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.opened.as_ref().map(|o| o.id.clone()) else {
            return;
        };
        if !secret && !self.second_click(&format!("plain:{id}:{name}")) {
            cx.notify();
            return;
        }
        let path = model::app_path(&id, &format!("/env/{}/flag", model::seg(&name)));
        self.call(
            "POST",
            path,
            model::flag_body(secret),
            window,
            cx,
            move |this, answer, window, cx| match answer {
                Ok(_) => {
                    if let Some(o) = this.opened_as(&id) {
                        o.edit = None;
                    }
                    let now = if secret { "a secret" } else { "plain" };
                    this.note = Some(Note::Said(format!("{name}: now {now}")));
                    this.load_env(&id, window, cx);
                }
                Err(f) => this.note = Some(Note::Failed(format!("{name}: {}", f.why))),
            },
        );
        cx.notify();
    }

    /// Settles the conflicts: `pull` takes Dokploy's values, `push` keeps the vault's.
    fn sync_env(&mut self, side: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.opened.as_ref().map(|o| o.id.clone()) else {
            return;
        };
        self.call(
            "POST",
            model::app_path(&id, "/env/sync"),
            model::sync_body(side),
            window,
            cx,
            move |this, answer, window, cx| match answer {
                Ok(_) => {
                    let what = if side == "pull" {
                        "took Dokploy's values"
                    } else {
                        "kept the vault's values"
                    };
                    this.note = Some(Note::Said(what.into()));
                    this.load_env(&id, window, cx);
                }
                Err(f) => this.note = Some(Note::Failed(format!("sync: {}", f.why))),
            },
        );
        cx.notify();
    }

    /// Opens the fields to write variable `var` (or a new one).
    fn edit_var(&mut self, var: Option<&Var>, window: &mut Window, cx: &mut Context<Self>) {
        let secret = var.is_some_and(|v| v.secret);
        let value = cx.new(|cx| {
            let mut s = InputState::new(window, cx)
                .placeholder(if secret { "new value" } else { "value" })
                .masked(secret);
            // A plain value is there to change; a secret's is never put in a field.
            if let Some(v) = var.and_then(|v| v.value.clone()) {
                s.set_value(v, window, cx);
            }
            s
        });
        let name_field = var
            .is_none()
            .then(|| cx.new(|cx| InputState::new(window, cx).placeholder("NAME")));
        let focus = name_field.clone().unwrap_or_else(|| value.clone());
        focus.update(cx, |f, cx| f.focus(window, cx));
        self.armed = None;
        if let Some(o) = self.opened.as_mut() {
            o.edit = Some(VarEdit {
                name: var.map(|v| v.name.clone()),
                name_field,
                value,
                secret: var.is_none_or(|v| v.secret),
                saving: false,
            });
        }
        cx.notify();
    }

    /// Writes the variable being edited; `deploy` restarts or redeploys the app with it.
    fn save_var(&mut self, deploy: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(o) = self.opened.as_mut() else {
            return;
        };
        let Some(e) = o.edit.as_mut() else { return };
        if e.saving {
            return;
        }
        let name = match (&e.name, &e.name_field) {
            (Some(n), _) => n.clone(),
            (None, Some(f)) => f.read(cx).value().trim().to_owned(),
            (None, None) => return,
        };
        if !model::valid_name(&name) {
            self.note = Some(Note::Failed(
                "a name is capitals, digits and _, not starting with a digit".into(),
            ));
            cx.notify();
            return;
        }
        let value = e.value.read(cx).value().to_string();
        // A new variable says whether it is a secret (it starts as one); an old one keeps what it
        // is: that changes with its own button (`flag`).
        let secret = e.name.is_none().then_some(e.secret);
        let body = model::env_body(&name, &value, secret, deploy);
        e.saving = true;
        let id = o.id.clone();
        self.call(
            "PUT",
            model::app_path(&id, "/env"),
            body,
            window,
            cx,
            move |this, answer, window, cx| match answer {
                Ok(body) => {
                    if let Some(o) = this.opened_as(&id) {
                        // The typed value leaves memory with its field.
                        o.edit = None;
                    }
                    this.reveals.hide(&Whose::Var {
                        app: id.clone(),
                        name: name.clone(),
                    });
                    let how = match model::parse_applied(&body) {
                        Some(a) => format!("saved, then {a}"),
                        None if deploy => "saved; the app was not restarted".to_owned(),
                        None => "saved".to_owned(),
                    };
                    this.note = Some(Note::Said(format!("{name}: {how}")));
                    this.load_env(&id, window, cx);
                }
                Err(f) => {
                    if let Some(e) = this.opened_as(&id).and_then(|o| o.edit.as_mut()) {
                        e.saving = false;
                    }
                    this.note = Some(Note::Failed(format!("{name}: {}", f.why)));
                }
            },
        );
        cx.notify();
    }

    /// Removes variable `name`, on the second click.
    fn remove_var(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.opened.as_ref().map(|o| o.id.clone()) else {
            return;
        };
        if !self.second_click(&format!("rm-var:{id}:{name}")) {
            cx.notify();
            return;
        }
        let path = model::app_path(&id, &format!("/env/{}", model::seg(&name)));
        self.call(
            "DELETE",
            path,
            String::new(),
            window,
            cx,
            move |this, answer, window, cx| match answer {
                Ok(_) => {
                    if let Some(o) = this.opened_as(&id) {
                        o.edit = None;
                    }
                    this.note = Some(Note::Said(format!("{name}: removed")));
                    this.load_env(&id, window, cx);
                }
                Err(f) => this.note = Some(Note::Failed(format!("{name}: {}", f.why))),
            },
        );
        cx.notify();
    }

    /// Takes the last change to the environment back.
    fn undo_env(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.opened.as_ref().map(|o| o.id.clone()) else {
            return;
        };
        self.call(
            "POST",
            model::app_path(&id, "/env/undo"),
            String::new(),
            window,
            cx,
            move |this, answer, window, cx| match answer {
                Ok(_) => {
                    this.note = Some(Note::Said("the last change is undone".into()));
                    this.load_env(&id, window, cx);
                }
                Err(f) => this.note = Some(Note::Failed(format!("undo: {}", f.why))),
            },
        );
    }

    /// The fields of the variable being written.
    fn edit_rows(&self, e: &VarEdit, cx: &mut Context<Self>) -> Div {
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
        let secret = e.secret;
        let toggle = match e.name.clone() {
            // A new variable: a box ticked before it is written.
            None => small_button(
                "env-secret",
                if secret { "[x] secret" } else { "[ ] secret" },
            )
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(e) = this.opened.as_mut().and_then(|o| o.edit.as_mut()) {
                    e.secret = !e.secret;
                    let masked = e.secret;
                    e.value.update(cx, |v, cx| v.set_masked(masked, window, cx));
                }
                cx.notify();
            })),
            // One there already: made a secret or plain at once.
            Some(name) => {
                let armed = self.opened.as_ref().is_some_and(|o| {
                    self.armed.as_deref() == Some(format!("plain:{}:{name}", o.id).as_str())
                });
                let label = match (secret, armed) {
                    (false, _) => "make secret",
                    (true, false) => "make plain",
                    (true, true) => "shows it: click again",
                };
                small_button("env-secret", label)
                    .when(armed, |b| b.text_color(bad()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.flag_var(name.clone(), !secret, window, cx)
                    }))
            }
        };
        let mut buttons = div().flex().flex_wrap().gap(px(4.)).pt(px(4.));
        if e.saving {
            buttons = buttons.child(small_off("env-saving", "saving…"));
        } else {
            buttons =
                buttons
                    .child(toggle)
                    .child(small_button("env-save", "save").on_click(
                        cx.listener(|this, _, window, cx| this.save_var(false, window, cx)),
                    ))
                    .child(
                        small_button("env-save-apply", "save + apply")
                            .tooltip(|window, cx| {
                                gpui_component::tooltip::Tooltip::new(
                                    "save, then restart or redeploy the app with it",
                                )
                                .build(window, cx)
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.save_var(true, window, cx)),
                            ),
                    )
                    .child(small_button("env-cancel", "cancel").on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Some(o) = this.opened.as_mut() {
                                o.edit = None;
                            }
                            cx.notify();
                        },
                    )));
            if let Some(name) = e.name.clone() {
                let armed = self.opened.as_ref().is_some_and(|o| {
                    self.armed.as_deref() == Some(format!("rm-var:{}:{name}", o.id).as_str())
                });
                // Short when armed: a longer label wraps the row and moves the button away
                // from under the pointer before the second click.
                buttons = buttons.child(
                    small_button("env-remove", if armed { "remove?" } else { "remove" })
                        .when(armed, |b| b.text_color(bad()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.remove_var(name.clone(), window, cx)
                        })),
                );
            }
        }
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .mx(px(6.))
            .my(px(4.))
            .p(px(6.))
            .bg(crate::theme::panel())
            .children(e.name_field.as_ref().map(|f| div().flex().child(field(f))))
            .child(div().flex().child(field(&e.value)))
            .child(buttons)
    }

    /// One variable's row: name, value or dots, its state, the eye and `edit`.
    fn var_row(&self, id: &str, v: &Var, now: Instant, cx: &mut Context<Self>) -> Div {
        let whose = Whose::Var {
            app: id.to_owned(),
            name: v.name.clone(),
        };
        let shown = self.reveals.get(&whose, now).map(str::to_owned);
        let value = match (&shown, &v.value) {
            (Some(s), _) => s.clone(),
            (None, Some(p)) => p.clone(),
            (None, None) if v.secret => DOTS.to_owned(),
            (None, None) => String::new(),
        };
        let mut right = div().flex().flex_none().items_center().gap(px(4.));
        if let Some(w) = model::state_word(&v.state) {
            right = right.child(
                div()
                    .font_family(FONT_MONO)
                    .text_size(META_SIZE)
                    .text_color(if v.state == "conflict" {
                        bad()
                    } else {
                        muted()
                    })
                    .child(w),
            );
        }
        if v.secret {
            if shown.is_some() {
                let left = self.reveals.left(&whose, now).unwrap_or(0);
                let (w1, w2) = (whose.clone(), whose.clone());
                right = right
                    .child(meta(format!("{left}s")))
                    .child(
                        small_button(format!("env-copy-{}", v.name), "copy")
                            .on_click(cx.listener(move |this, _, _, cx| this.copy_shown(&w1, cx))),
                    )
                    .child(
                        small_button(format!("env-hide-{}", v.name), "hide").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.reveals.hide(&w2);
                                cx.notify();
                            },
                        )),
                    );
            } else {
                let name = v.name.clone();
                right = right.child(
                    small_button(format!("env-eye-{}", v.name), "eye")
                        .tooltip(|window, cx| {
                            gpui_component::tooltip::Tooltip::new("show for 30 seconds")
                                .build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.reveal_var(name.clone(), window, cx)
                        })),
                );
            }
        }
        let var = v.clone();
        right = right.child(
            small_button(format!("env-edit-{}", v.name), "edit").on_click(
                cx.listener(move |this, _, window, cx| this.edit_var(Some(&var), window, cx)),
            ),
        );
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .min_h(px(26.))
            .px(px(6.))
            .border_b_1()
            .border_color(crate::theme::border())
            .font_family(FONT_MONO)
            .text_size(META_SIZE)
            .child(
                div()
                    .flex_none()
                    .w(px(150.))
                    .overflow_hidden()
                    .child(sel(format!("env-name-{}", v.name), v.name.clone())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .when(v.value.is_none() && shown.is_none(), |d| {
                        d.text_color(muted())
                    })
                    .child(sel(format!("env-value-{}", v.name), value)),
            )
            .child(right)
    }

    /// The ENV section, or nothing for an app without an environment.
    pub(super) fn env_section(
        &self,
        o: &Opened,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out: Vec<AnyElement> = Vec::new();
        match &o.env {
            EnvView::Absent => {}
            EnvView::Asking => {
                out.push(Self::heading("env".into(), None).into_any_element());
                out.push(div().px(px(6.)).child(meta("asking…")).into_any_element());
            }
            EnvView::Failed(why) => {
                out.push(Self::heading("env".into(), None).into_any_element());
                out.push(
                    div()
                        .px(px(6.))
                        .text_color(bad())
                        .child(sel("env-failed", why.clone()))
                        .into_any_element(),
                );
            }
            EnvView::Shown(env) => {
                let undo = small_button("env-undo", "undo")
                    .tooltip(|window, cx| {
                        gpui_component::tooltip::Tooltip::new("take the last change back")
                            .build(window, cx)
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.undo_env(window, cx)));
                let right = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .when(model::conflicts(env) > 0, |d| d.text_color(bad()))
                            .child(model::env_state(env)),
                    )
                    .child(undo);
                out.push(
                    Self::heading(
                        format!("env {}", env.vars.len()),
                        Some(right.into_any_element()),
                    )
                    .into_any_element(),
                );
                if model::conflicts(env) > 0 {
                    out.push(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(6.))
                            .pb(px(4.))
                            .child(meta("settle the conflicts:"))
                            .child(small_button("env-pull", "take Dokploy's").on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.sync_env("pull", window, cx)
                                }),
                            ))
                            .child(small_button("env-push", "keep the vault's").on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.sync_env("push", window, cx)
                                }),
                            ))
                            .into_any_element(),
                    );
                }
                if !env.imported {
                    out.push(
                        div()
                            .px(px(6.))
                            .child(meta("not in the vault yet: `femmed apps secrets import`"))
                            .into_any_element(),
                    );
                }
                let now = Instant::now();
                let editing = o.edit.as_ref();
                for v in &env.vars {
                    out.push(self.var_row(&o.id, v, now, cx).into_any_element());
                    if let Some(e) = editing.filter(|e| e.name.as_deref() == Some(&v.name)) {
                        out.push(self.edit_rows(e, cx).into_any_element());
                    }
                }
                match editing.filter(|e| e.name.is_none()) {
                    Some(e) => out.push(self.edit_rows(e, cx).into_any_element()),
                    None => out.push(
                        div()
                            .flex()
                            .px(px(6.))
                            .pt(px(4.))
                            .child(small_button("env-add", "+ add variable").on_click(
                                cx.listener(|this, _, window, cx| this.edit_var(None, window, cx)),
                            ))
                            .into_any_element(),
                    ),
                }
            }
        }
        out
    }
}
